"""Shrinks Kokoro-82M's float32 ONNX file to a smaller one.

    python3 tools/shrink_kokoro.py [--plain] <model.onnx> <out.onnx>

Every weight is stored small and computed in float32: the graph gets a node
that turns each stored weight back into its float32 tensor, under the tensor's
own name, so no node of the model changes.

- a weight one output channel at a time feeds (a Conv's, ConvTranspose's,
  LSTM's, Gemm's or MatMul's weight, a Gather's table) is stored as 8-bit
  integers with one float32 scale per output channel, its largest value mapped
  to 127 (`DequantizeLinear`).
- any other weight of 1024 values or more is stored as half floats (`Cast`).
- the iSTFT's `window_sum`, 20 MB that repeat every 5 values after a head, is
  stored as head, period and tail and rebuilt by `Tile` and `Concat`, exactly.
- the two generator convolutions that work at the iSTFT's 5-sample hop stay
  float32: 8 bits there raise the steady 4800 Hz tone that hop leaves, by up
  to 0.9 dB, and they hold 0.4 MB.
- a smaller weight, or one no node of the main graph reads, stays as it is.

The model's one output, `audio`, gets each token's duration ahead of the audio,
because sherpa-onnx hands back that output alone: a mark no audio sample comes
near (-1000000), the token count, then each token's frames (600 samples a
frame) as the model rounded them, all as float32. With `--plain`, the output
stays as the source model has it.

Only the standard library: the ONNX file is read and written as protobuf wire
data, and every number is computed in IEEE doubles, so the same input gives
the same bytes on every machine.
"""

import operator
import struct
import sys
import traceback
from array import array
from pathlib import Path

if sys.version_info < (3, 10):
    sys.exit("error: tools/shrink_kokoro.py needs Python 3.10 or newer\n"
             "fix: install a newer python3 and run tools/build.py again.")

# The exit status for a file that is not the model, or that stops this script
# on a fault of its own; memory and disk exit 1, or are the system's kill.
NOT_THE_MODEL = 3

# ONNX's field numbers (onnx/onnx.proto) and the types used here.
MODEL_GRAPH = 7
GRAPH_NODE, GRAPH_INITIALIZER = 1, 5
NODE_INPUT, NODE_OUTPUT, NODE_NAME, NODE_OP, NODE_ATTRIBUTE = 1, 2, 3, 4, 5
ATTR_NAME, ATTR_INT, ATTR_TYPE = 1, 3, 20
ATTR_TYPE_INT = 2
TENSOR_DIMS, TENSOR_TYPE, TENSOR_FLOATS, TENSOR_NAME, TENSOR_RAW = 1, 2, 4, 8, 9
TENSOR_EXTERNAL = 13
FLOAT, INT8, INT64, FLOAT16 = 1, 3, 7, 10

SMALL = 1024
# The generator's convolutions that work at the iSTFT's 5-sample hop: one
# makes each frame's spectrum, the other reads the harmonic source's.
FRAME_CONVS = ("/decoder/generator/conv_post/", "/decoder/generator/noise_convs.")
WINDOW_SUM = "window_sum"

# The output, and each token's frames: Cast(Clip(Round(durations / speed)), int64).
AUDIO = "audio"
DURATIONS = "/Cast_output_0"
DURATIONS_CHAIN = ("Cast", "Clip", "Round")
TIMES_MARK = -1000000.0


class Malformed(Exception):
    pass


# --- protobuf wire data --------------------------------------------------

def read_varint(buf, pos):
    value = shift = 0
    while True:
        if pos >= len(buf):
            raise Malformed("a varint runs past the end of its message")
        byte = buf[pos]
        pos += 1
        value |= (byte & 0x7F) << shift
        if not byte & 0x80:
            return value, pos
        shift += 7
        if shift > 63:
            raise Malformed("a varint longer than 10 bytes")


def fields(buf):
    """Each field of the message in `buf` as (number, wire type, value): an
    int for a varint, a memoryview of the bytes otherwise."""
    buf = memoryview(buf)
    pos = 0
    out = []
    while pos < len(buf):
        key, pos = read_varint(buf, pos)
        number, wire = key >> 3, key & 7
        if wire == 0:
            value, pos = read_varint(buf, pos)
        elif wire == 1:
            value, pos = buf[pos:pos + 8], pos + 8
        elif wire == 2:
            size, pos = read_varint(buf, pos)
            value, pos = buf[pos:pos + size], pos + size
        elif wire == 5:
            value, pos = buf[pos:pos + 4], pos + 4
        else:
            raise Malformed(f"wire type {wire} in field {number}")
        if pos > len(buf):
            raise Malformed(f"field {number} runs past the end of its message")
        out.append((number, wire, value))
    return out


def varint(value):
    if value < 0:
        value += 1 << 64
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        if value:
            out.append(byte | 0x80)
        else:
            out.append(byte)
            return bytes(out)


def field(number, wire, value):
    if wire == 0:
        return varint(number << 3) + varint(value)
    if wire == 2:
        return varint(number << 3 | 2) + varint(len(value)) + bytes(value)
    return varint(number << 3 | wire) + bytes(value)


def text(number, value):
    return field(number, 2, value.encode())


def ints_of(number, entries):
    """A repeated int64 field, packed or not."""
    out = []
    for n, wire, value in entries:
        if n != number:
            continue
        if wire == 0:
            out.append(value)
        else:
            pos = 0
            while pos < len(value):
                item, pos = read_varint(value, pos)
                out.append(item)
    return out


def payloads(number, entries):
    """The values of field `number`, each a string, bytes or a message: wire
    type 2, which ONNX writes for all three."""
    found = []
    for n, wire, value in entries:
        if n != number:
            continue
        if wire != 2:
            raise Malformed(f"field {number} has wire type {wire}, not 2")
        found.append(value)
    return found


def utf8(value):
    try:
        return bytes(value).decode()
    except UnicodeDecodeError:
        raise Malformed("a name is not UTF-8") from None


def string_of(number, entries):
    found = payloads(number, entries)
    return utf8(found[0]) if found else ""


# --- the model -----------------------------------------------------------

class Tensor:
    def __init__(self, entries):
        self.entries = entries
        self.name = string_of(TENSOR_NAME, entries)
        self.dims = ints_of(TENSOR_DIMS, entries)
        types = [v for n, w, v in entries if n == TENSOR_TYPE]
        self.type = types[0] if types else 0
        self.size = 1
        for dim in self.dims:
            self.size *= dim

    def floats(self):
        if any(n == TENSOR_EXTERNAL for n, w, v in self.entries):
            raise Malformed(f"{self.name} keeps its data in another file")
        raw = payloads(TENSOR_RAW, self.entries)
        # float_data is packed (wire type 2) or one float at a time (5).
        floats = [(w, v) for n, w, v in self.entries if n == TENSOR_FLOATS]
        if any(w not in (2, 5) for w, v in floats):
            raise Malformed(f"{self.name}'s float_data is not float32 values")
        values = array("f")
        for data in raw[:1] or [v for w, v in floats]:
            if len(data) % values.itemsize:
                raise Malformed(f"{self.name}'s data is not whole float32 values")
            values.frombytes(data)
        if sys.byteorder == "big":
            values.byteswap()
        if len(values) != self.size:
            raise Malformed(f"{self.name} holds {len(values)} values for dims {self.dims}")
        return values


def tensor(name, dims, kind, raw):
    out = b"".join(field(TENSOR_DIMS, 0, d) for d in dims)
    return out + field(TENSOR_TYPE, 0, kind) + text(TENSOR_NAME, name) + field(TENSOR_RAW, 2, raw)


def node(op, inputs, outputs, name, **attributes):
    out = b"".join(text(NODE_INPUT, i) for i in inputs)
    out += b"".join(text(NODE_OUTPUT, o) for o in outputs)
    out += text(NODE_NAME, name) + text(NODE_OP, op)
    for key, value in sorted(attributes.items()):
        attribute = text(ATTR_NAME, key) + field(ATTR_INT, 0, value) + field(ATTR_TYPE, 0, ATTR_TYPE_INT)
        out += field(NODE_ATTRIBUTE, 2, attribute)
    return out


def little_endian(values):
    if sys.byteorder == "big":
        values = array(values.typecode, values)
        values.byteswap()
    return values.tobytes()


def int64s(values):
    return struct.pack(f"<{len(values)}q", *values)


def float32(value):
    return struct.unpack("<f", struct.pack("<f", value))[0]


class Consumer:
    def __init__(self, entries):
        self.op = string_of(NODE_OP, entries)
        self.name = string_of(NODE_NAME, entries)
        self.inputs = [utf8(v) for v in payloads(NODE_INPUT, entries)]
        self.outputs = [utf8(v) for v in payloads(NODE_OUTPUT, entries)]
        self.attributes = {}
        for v in payloads(NODE_ATTRIBUTE, entries):
            attribute = fields(v)
            ints = [x for k, wt, x in attribute if k == ATTR_INT]
            if ints:
                self.attributes[string_of(ATTR_NAME, attribute)] = ints[0]


def channel_axis(uses, rank):
    """The axis of a weight's output channels, from the nodes that read it, or
    None when its readers do not agree on one."""
    axes = set()
    for consumer, slot in uses:
        op = consumer.op
        if op == "Conv" and slot == 1:
            axes.add(0)
        elif op == "ConvTranspose" and slot == 1:
            axes.add(1)
        elif op == "LSTM" and slot in (1, 2):
            axes.add(1)
        elif op == "Gemm" and slot == 1:
            axes.add(0 if consumer.attributes.get("transB", 0) else 1)
        elif op == "MatMul" and slot == 1 and rank == 2:
            axes.add(1)
        elif op == "Gather" and slot == 0:
            axes.add(0)
        elif op == "Identity":
            continue
        else:
            return None
    return axes.pop() if len(axes) == 1 else None


def quantize(values, dims, axis):
    """8-bit integers and one float32 scale per index of `axis`."""
    channels = dims[axis]
    inner = 1
    for dim in dims[axis + 1:]:
        inner *= dim
    block = channels * inner
    blocks = len(values) // block
    view = memoryview(values)
    largest = [0.0] * channels
    for b in range(blocks):
        part = view[b * block:(b + 1) * block]
        if inner == 1:
            largest = list(map(max, largest, map(abs, part)))
            continue
        for c in range(channels):
            run = part[c * inner:(c + 1) * inner]
            largest[c] = max(largest[c], max(map(abs, run)))
    scales = [float32(m / 127) if m else 1.0 for m in largest]
    spread = [s for s in scales for _ in range(inner)]
    out = array("b")
    for b in range(blocks):
        part = view[b * block:(b + 1) * block]
        steps = map(round, map(operator.truediv, part, spread))
        out.extend(min(127, max(-127, q)) for q in steps)
    return out.tobytes(), array("f", scales)


def half_floats(values):
    try:
        return struct.pack(f"<{len(values)}e", *values)
    except OverflowError:
        raise Malformed("a weight is too large for a half float") from None


def window_sum(values):
    """The head, the 5-value period and the tail that rebuild `values`, and
    how often the period repeats."""
    total = len(values)
    for head in range(200):
        period = values[head:head + 5]
        repeats = (total - head) // 5 - 10
        tail = values[head + 5 * repeats:]
        if len(period) == 5 and values == values[:head] + period * repeats + tail:
            return values[:head], period, repeats, tail
    raise Malformed("window_sum does not repeat every 5 values")


def with_durations(nodes):
    """The nodes, and the initializers they read, that make the output `audio`
    the mark, the token count, each token's frames, then the audio the graph
    made, which goes by `audio_samples` instead."""
    made = {name: n for n in nodes for name in n.outputs}
    name = DURATIONS
    for op in DURATIONS_CHAIN:
        producer = made.get(name)
        if producer is None or producer.op != op:
            raise Malformed(f"the model has no per-token durations: {name} is not a {op}'s")
        name = producer.inputs[0] if producer.inputs else ""
    if AUDIO not in made:
        raise Malformed(f"no node makes the output {AUDIO}")
    initializers = [
        tensor("times_mark", [1], FLOAT, struct.pack("<f", TIMES_MARK)),
        tensor("times_flat", [1], INT64, int64s([-1])),
    ]
    added = [
        node("Reshape", ["audio_samples", "times_flat"], ["times_audio"], "times_audio_flat"),
        node("Cast", [DURATIONS], ["times_frames_float"], "times_frames_cast", to=FLOAT),
        node("Reshape", ["times_frames_float", "times_flat"], ["times_frames"], "times_frames_flat"),
        node("Size", [DURATIONS], ["times_count_scalar"], "times_count"),
        node("Reshape", ["times_count_scalar", "times_flat"], ["times_count_int"], "times_count_flat"),
        node("Cast", ["times_count_int"], ["times_count"], "times_count_cast", to=FLOAT),
        node("Concat", ["times_mark", "times_count", "times_frames", "times_audio"], [AUDIO],
             "times_concat", axis=0),
    ]
    return added, initializers


def renamed_audio(entries):
    """A node's fields with its output `audio` renamed `audio_samples`."""
    return b"".join(
        field(n, w, b"audio_samples" if n == NODE_OUTPUT and utf8(v) == AUDIO else v)
        for n, w, v in entries
    )


def shrink(model, plain=False):
    top = fields(model)
    graphs = payloads(MODEL_GRAPH, top)
    if len(graphs) != 1:
        raise Malformed("the file holds no single graph")
    graph = fields(graphs[0])

    uses = {}
    nodes = []
    for v in payloads(GRAPH_NODE, graph):
        consumer = Consumer(fields(v))
        nodes.append(consumer)
        for slot, name in enumerate(consumer.inputs):
            uses.setdefault(name, []).append((consumer, slot))
    if plain:
        times_nodes, times_initializers = [], []
    else:
        times_nodes, times_initializers = with_durations(nodes)

    added_nodes = []
    replaced = {}
    count = {"int8": 0, "half": 0, "window": 0, "kept": 0}
    for v in payloads(GRAPH_INITIALIZER, graph):
        weight = Tensor(fields(v))
        users = uses.get(weight.name, [])
        frame_conv = any(part in user.name for user, _ in users for part in FRAME_CONVS)
        if weight.type != FLOAT or weight.size < SMALL or not users or frame_conv:
            count["kept"] += 1
            continue
        values = weight.floats()
        name = weight.name
        if name.endswith(WINDOW_SUM):
            if len(weight.dims) != 1:
                raise Malformed(f"{name} has dims {weight.dims}")
            head, period, repeats, tail = window_sum(values)
            parts = [(f"{name}_head", head), (f"{name}_period", period), (f"{name}_tail", tail)]
            replaced[name] = [tensor(part, [len(data)], FLOAT, little_endian(data)) for part, data in parts]
            replaced[name].append(tensor(f"{name}_repeats", [1], INT64, int64s([repeats])))
            added_nodes.append(node("Tile", [f"{name}_period", f"{name}_repeats"], [f"{name}_body"], f"{name}_tile"))
            added_nodes.append(node("Concat", [f"{name}_head", f"{name}_body", f"{name}_tail"], [name], f"{name}_concat", axis=0))
            count["window"] += 1
            continue
        axis = channel_axis(users, len(weight.dims))
        if axis is not None and axis >= len(weight.dims):
            raise Malformed(f"{name} has dims {weight.dims} where its nodes read output channels")
        if axis is None:
            replaced[name] = [tensor(f"{name}_half", weight.dims, FLOAT16, half_floats(values))]
            added_nodes.append(node("Cast", [f"{name}_half"], [name], f"{name}_cast", to=FLOAT))
            count["half"] += 1
            continue
        stored, scales = quantize(values, weight.dims, axis)
        replaced[name] = [
            tensor(f"{name}_int8", weight.dims, INT8, stored),
            tensor(f"{name}_scale", [len(scales)], FLOAT, little_endian(scales)),
            tensor(f"{name}_zero", [len(scales)], INT8, bytes(len(scales))),
        ]
        added_nodes.append(node(
            "DequantizeLinear", [f"{name}_int8", f"{name}_scale", f"{name}_zero"], [name],
            f"{name}_dequantize", axis=axis,
        ))
        count["int8"] += 1

    out_graph = []
    nodes_placed = False
    for n, w, v in graph:
        if n == GRAPH_NODE and not nodes_placed:
            out_graph.extend(field(GRAPH_NODE, 2, added) for added in added_nodes)
            nodes_placed = True
        if n == GRAPH_NODE:
            entries = fields(v)
            if not plain and AUDIO in (utf8(o) for o in payloads(NODE_OUTPUT, entries)):
                v = renamed_audio(entries)
        if n == GRAPH_INITIALIZER:
            name = string_of(TENSOR_NAME, fields(v))
            if name in replaced:
                out_graph.extend(field(GRAPH_INITIALIZER, 2, t) for t in replaced[name])
                continue
        out_graph.append(field(n, w, v))
    if not nodes_placed:
        raise Malformed("the graph has no node")
    # After every node of the graph, which they read.
    out_graph.extend(field(GRAPH_NODE, 2, added) for added in times_nodes)
    out_graph.extend(field(GRAPH_INITIALIZER, 2, t) for t in times_initializers)
    new_graph = b"".join(out_graph)
    out = b"".join(field(n, w, new_graph if n == MODEL_GRAPH else v) for n, w, v in top)
    return out, count


def main(argv):
    args = argv[1:]
    plain = "--plain" in args
    args = [a for a in args if a != "--plain"]
    if len(args) != 2:
        sys.exit("usage: python3 tools/shrink_kokoro.py [--plain] <model.onnx> <out.onnx>")
    source, target = Path(args[0]), Path(args[1])
    model = source.read_bytes()
    try:
        out, count = shrink(model, plain=plain)
    except MemoryError:
        raise
    except Malformed as e:
        print(f"error: {source} is not the Kokoro model this script shrinks: {e}", file=sys.stderr)
        sys.exit(NOT_THE_MODEL)
    except Exception as e:
        traceback.print_exc()
        print(f"error: tools/shrink_kokoro.py stopped on a fault of its own: "
              f"{type(e).__name__}: {e}", file=sys.stderr)
        sys.exit(NOT_THE_MODEL)
    partial = target.with_name(target.name + ".partial")
    partial.write_bytes(out)
    partial.replace(target)
    print(f"shrank {source} to {target}: {len(out)} bytes; weights as 8 bits {count['int8']}, "
          f"as half floats {count['half']}, rebuilt {count['window']}, kept {count['kept']}")


if __name__ == "__main__":
    main(sys.argv)
