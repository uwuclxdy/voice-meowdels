#!/usr/bin/env python3
"""Shrink Parakeet TDT models (sherpa-onnx fp32 export) into small ONNX packages.

    python shrink_parakeet.py <fp32-dir> <out-dir>

Input directory holds encoder.onnx, decoder.onnx, joiner.onnx and tokens.txt.
Output directory gets single-file encoder.onnx, decoder.onnx, joiner.onnx and
tokens.txt that sherpa-onnx loads with --model-type=nemo_transducer.

What it does, deterministically (same input bytes -> same output bytes):

- Encoder MatMuls with a 2D float weight become com.microsoft.MatMulNBits:
  weights quantized in blocks of 128 along K, 4 bits, asymmetric (scale and
  packed zero points); accuracy_level 4 lets ORT quantize the activation to
  int8 per block.
- The pointwise (1x1) convolutions of the Conformer conv modules are rewritten
  as MatMulNBits too, keeping any bias.
- The encoder's [1, 9999, 1024] sinusoidal positional table Constant is
  replaced by a graph (Range/Sin/Cos/Concat/Reshape) that computes the 2L-1
  rows the attention reads for any input length L.
- Decoder and joiner use ONNX Runtime's quantize_dynamic.
"""
import argparse
import json
import os
import re
import shutil

import numpy as np
import onnx
from onnx import TensorProto, helper, numpy_helper

BLOCK_SIZE = 128
BITS = 4


# --------------------------------------------------------------------- bits
def quantize_nbits(W):
    """Block-wise 4-bit asymmetric quantize a [K, N] float32 matrix.

    Returns (packed uint8 [N, kb, bs/2], scales float32 [N, kb], zero_points
    uint8 [N, kb/2]). Layout and conventions match ORT's MatMulNBits kernel:
    packed along K inside each block (low nibble first), one scale and zero
    point per (block, output column).
    """
    W = np.asarray(W, dtype=np.float32)
    if W.ndim != 2:
        raise ValueError(f"weight matrix must be 2-D, got shape {W.shape}")
    K, N = W.shape
    kb = (K + BLOCK_SIZE - 1) // BLOCK_SIZE
    if kb * BLOCK_SIZE != K:
        Wp = np.zeros((kb * BLOCK_SIZE, N), dtype=np.float32)
        Wp[:K] = W
    else:
        Wp = W
    Wb = Wp.reshape(kb, BLOCK_SIZE, N).transpose(0, 2, 1)  # (kb, N, bs)
    maxq = (1 << BITS) - 1
    mn = np.minimum(np.min(Wb, axis=2), np.float32(0.0)).astype(np.float32)
    mx = np.maximum(np.max(Wb, axis=2), np.float32(0.0)).astype(np.float32)
    scale = ((mx - mn) / np.float32(maxq)).astype(np.float32)
    default_zp = np.float32(1 << (BITS - 1))
    safe = np.where(scale == 0, np.float32(1.0), scale)
    zp_f = np.where(scale == 0, default_zp, np.round(-mn / safe)).clip(0, maxq)
    zp = zp_f.astype(np.uint8)
    qf = np.where(scale[:, :, None] == 0, zp[:, :, None],
                  np.round(Wb / safe[:, :, None]) + zp[:, :, None])
    q = qf.clip(0, maxq).astype(np.uint8)
    qT = q.transpose(1, 0, 2)  # (N, kb, bs)
    qp = qT.reshape(N, kb, BLOCK_SIZE // 2, 2)
    packed = (qp[..., 0] | (qp[..., 1] << 4)).astype(np.uint8)
    scales = np.ascontiguousarray(scale.T.astype(np.float32))  # (N, kb)
    zpT = zp.T  # (N, kb)
    if kb % 2:
        zpT = np.concatenate([zpT, np.zeros((N, 1), dtype=np.uint8)], axis=1)
    zp_packed = (zpT[:, 0::2] | (zpT[:, 1::2] << 4)).astype(np.uint8)
    return np.ascontiguousarray(packed), scales, np.ascontiguousarray(zp_packed)


# -------------------------------------------------------------- node helpers
def make_nbits_node(name, a_name, b_name, scales_name, zp_name, out_name, K, N, bias_name=None):
    inputs = [a_name, b_name, scales_name]
    if zp_name is not None:
        inputs.append(zp_name)
    if bias_name is not None:
        # Inputs 3 to 5 are zero_points, group_idx and bias; "" leaves one out.
        inputs += [""] * (5 - len(inputs)) + [bias_name]
    node = helper.make_node("MatMulNBits", inputs, [out_name], name=name, domain="com.microsoft",
                            K=int(K), N=int(N), bits=BITS, block_size=BLOCK_SIZE)
    node.attribute.append(helper.make_attribute("accuracy_level", 4))
    return node


def ensure_ms_opset(model):
    for o in model.opset_import:
        if o.domain == "com.microsoft":
            return
    model.opset_import.append(helper.make_opsetid("com.microsoft", 1))


def is_shrunk_matmul(name):
    if name == "/pre_encode/out/MatMul":
        return True
    return re.match(r"/layers\.(\d+)/(feed_forward1|feed_forward2|self_attn)/(.*)/MatMul$",
                    name) is not None


# ---------------------------------------------------------- positional table
def rewrite_pos_table(g, new_inits):
    """Replace the [1, 9999, 1024] positional table Constant and its Slice by a
    generated table of the 2L-1 sinusoidal rows the attention needs."""
    target = None
    table_dim = None
    for n in g.node:
        if n.op_type == "Constant":
            for a in n.attribute:
                if (a.type == onnx.AttributeProto.TENSOR and len(a.t.dims) == 3
                        and a.t.dims[0] == 1 and a.t.dims[1] >= 1000
                        and a.t.dims[2] >= 256 and a.t.dims[2] % 2 == 0
                        and a.t.data_type == TensorProto.FLOAT):
                    target = n
                    table_dim = int(a.t.dims[2])
                    break
    if target is None:
        return
    data_out = target.output[0]
    slice_node = None
    for n in g.node:
        if n.op_type == "Slice" and n.input[0] == data_out:
            slice_node = n
            break
    if slice_node is None:
        return
    producers = {}
    for n in g.node:
        for o in n.output:
            producers[o] = n
    starts = slice_node.input[1]
    depth = 0
    while starts in producers and producers[starts].op_type in ("Unsqueeze", "Reshape") and depth < 4:
        starts = producers[starts].input[0]
        depth += 1
    sub_node = producers.get(starts)
    if sub_node is None or sub_node.op_type not in ("Sub", "Add"):
        return
    L_name = None
    for inp in sub_node.input:
        p = producers.get(inp)
        if p is None or p.op_type != "Constant":
            L_name = inp
    if L_name is None:
        return

    pfx = "/pos_enc/gen/"
    holder = {}

    def add_init(name, arr):
        arr = np.asarray(arr)
        holder[pfx + name] = arr if arr.ndim == 0 else np.ascontiguousarray(arr)
        return pfx + name

    i_one = add_init("one", np.array(1, dtype=np.int64))
    i_axes0 = add_init("axes0", np.array([0], dtype=np.int64))
    i_axes1 = add_init("axes1", np.array([1], dtype=np.int64))
    i_axes2 = add_init("axes2", np.array([2], dtype=np.int64))
    i_dim1 = add_init("dim1", np.array([1], dtype=np.int64))
    i_dimo = add_init(f"dim{table_dim}", np.array([table_dim], dtype=np.int64))
    nfreq = table_dim // 2
    w = np.exp(-np.log(10000.0) * (2.0 * np.arange(nfreq, dtype=np.float64)) / float(table_dim)).astype(np.float32)
    i_freq = add_init("freq", w)

    nodes = []

    def node(op, inputs, outputs, nm, **attrs):
        nodes.append(helper.make_node(op, inputs, [pfx + outputs], name=pfx + nm, **attrs))
        return pfx + outputs

    r_start = node("Sub", [i_one, L_name], "r_start", "sub")
    r_out = node("Range", [r_start, L_name, i_one], "r", "range")
    p32 = node("Cast", [r_out], "p32", "cast", to=TensorProto.FLOAT)
    pcol = node("Unsqueeze", [p32, i_axes1], "pcol", "unsq0")
    ang = node("Mul", [pcol, i_freq], "ang", "mul")
    s = node("Sin", [ang], "sin", "sin")
    c = node("Cos", [ang], "cos", "cos")
    ns = node("Neg", [s], "nsin", "neg")
    ns3 = node("Unsqueeze", [ns, i_axes2], "nsin3", "unsq_ns")
    c3 = node("Unsqueeze", [c, i_axes2], "cos3", "unsq_c")
    inter = node("Concat", [ns3, c3], "inter", "concat", axis=2)
    m2l = node("Add", [L_name, L_name], "m2l", "add_m")
    m = node("Sub", [m2l, i_one], "m", "sub_m")
    m1 = node("Unsqueeze", [m, i_axes0], "m1", "unsq_m")
    new_shp = node("Concat", [i_dim1, m1, i_dimo], "new_shape", "concat_shape", axis=0)
    nodes.append(helper.make_node("Reshape", [inter, new_shp], [slice_node.output[0]],
                                  name=pfx + "reshape"))

    new_node_list = []
    for n in g.node:
        if n is target:
            new_node_list.extend(nodes)
        elif n is slice_node:
            continue
        else:
            new_node_list.append(n)
    del g.node[:]
    g.node.extend(new_node_list)
    for k, v in holder.items():
        new_inits.append(numpy_helper.from_array(v, k))


# ------------------------------------------------------------------ encoder
def shrink_encoder(in_path, out_path):
    model = onnx.load(in_path)
    g = model.graph
    new_inits = []
    rewrite_pos_table(g, new_inits)

    inits = {t.name: t for t in g.initializer}
    node_by_name = {n.name: n for n in g.node}

    # ---- find units
    matmuls = []
    conv_units = {}
    for n in g.node:
        if n.op_type == "MatMul":
            if len(n.input) < 2 or not is_shrunk_matmul(n.name):
                continue
            wt = inits.get(n.input[1])
            if wt is None or wt.data_type != TensorProto.FLOAT or len(wt.dims) != 2:
                continue
            matmuls.append({"name": n.name, "weight": n.input[1],
                            "K": int(wt.dims[0]), "N": int(wt.dims[1])})
        elif n.op_type == "Conv":
            m = re.match(r"/layers\.(\d+)/conv/(pointwise_conv[12])/Conv$", n.name)
            if not m:
                continue
            wt = inits.get(n.input[1])
            if wt is None or wt.data_type != TensorProto.FLOAT or len(wt.dims) != 3 or wt.dims[2] != 1:
                continue
            layer = int(m.group(1))
            sub = "pw1" if "conv1" in m.group(2) else "pw2"
            conv_units.setdefault(layer, {})[sub] = {
                "name": n.name, "weight": n.input[1],
                "K": int(wt.dims[1]), "N": int(wt.dims[0]),
            }

    removed = set()
    pending = set()

    def add_quant_init(arr, name):
        if name in inits or name in pending:
            raise RuntimeError(f"initializer name collision: {name}")
        pending.add(name)
        new_inits.append(numpy_helper.from_array(arr, name))
        return name

    # ---- MatMul units (mutate nodes in place)
    for u in matmuls:
        W = numpy_helper.to_array(inits[u["weight"]])
        packed, scales, zp = quantize_nbits(W)
        removed.add(u["weight"])
        b_name = add_quant_init(packed, u["weight"] + f"_Q{BITS}")
        s_name = add_quant_init(scales, u["weight"] + "_scales")
        z_name = add_quant_init(zp, u["weight"] + "_zp")
        node = node_by_name[u["name"]]
        node.CopyFrom(make_nbits_node(node.name, node.input[0], b_name, s_name, z_name,
                                      node.output[0], u["K"], u["N"]))

    # ---- conv units
    def perm_of(node):
        for a in node.attribute:
            if a.name == "perm":
                return list(a.ints)
        return None

    conv_rewrites = {}
    for layer in sorted(conv_units):
        pair = conv_units[layer]
        if set(pair) != {"pw1", "pw2"}:
            raise RuntimeError(f"layer {layer}: expected pointwise_conv1 and pointwise_conv2")
        trans_name = f"/layers.{layer}/conv/Transpose"
        trans1_name = f"/layers.{layer}/conv/Transpose_1"
        for name in (trans_name, trans1_name):
            if name not in node_by_name:
                raise RuntimeError(f"missing {name}")
        trans = node_by_name[trans_name]
        trans1 = node_by_name[trans1_name]
        p1 = node_by_name[pair["pw1"]["name"]]
        p2 = node_by_name[pair["pw2"]["name"]]
        if (perm_of(trans) != [0, 2, 1] or perm_of(trans1) != [0, 2, 1]
                or len(p1.input) not in (2, 3) or len(p2.input) not in (2, 3)
                or p1.input[0] != trans.output[0] or trans1.input[0] != p2.output[0]):
            raise RuntimeError(f"layer {layer}: unexpected pointwise conv wiring")
        for sub in ("pw1", "pw2"):
            u = pair[sub]
            Wraw = numpy_helper.to_array(inits[u["weight"]])  # [out, in, 1]
            W = np.ascontiguousarray(Wraw.reshape(Wraw.shape[0], Wraw.shape[1]).T)
            packed, scales, zp = quantize_nbits(W)
            removed.add(u["weight"])
            b_name = add_quant_init(packed, u["weight"] + f"_Q{BITS}")
            s_name = add_quant_init(scales, u["weight"] + "_scales")
            z_name = add_quant_init(zp, u["weight"] + "_zp")
            conv_node = node_by_name[u["name"]]
            # The 110m export's pointwise convs have a bias, the 0.6B's have none.
            bias = conv_node.input[2] if len(conv_node.input) == 3 else None
            if sub == "pw1":
                trans = node_by_name[trans_name]
                z1 = f"/layers.{layer}/conv/pointwise_conv1/MatMulNBits_output_0"
                m1 = make_nbits_node(f"/layers.{layer}/conv/pointwise_conv1/MatMulNBits",
                                     trans.input[0], b_name, s_name, z_name, z1,
                                     u["K"], u["N"], bias)
                new_trans = helper.make_node("Transpose", [z1], [conv_node.output[0]],
                                             name=trans.name, perm=[0, 2, 1])
                conv_rewrites[trans.name] = m1
                conv_rewrites[u["name"]] = new_trans
            else:
                trans1 = node_by_name[trans1_name]
                z2 = f"/layers.{layer}/conv/pointwise_conv2/Transpose_input_0"
                new_trans = helper.make_node("Transpose", [conv_node.input[0]], [z2],
                                             name=trans1.name, perm=[0, 2, 1])
                m2 = make_nbits_node(f"/layers.{layer}/conv/pointwise_conv2/MatMulNBits",
                                     z2, b_name, s_name, z_name, trans1.output[0],
                                     u["K"], u["N"], bias)
                conv_rewrites[u["name"]] = new_trans
                conv_rewrites[trans1.name] = m2

    index_by_name = {n.name: i for i, n in enumerate(g.node)}
    for layer in sorted(conv_units):
        t_name = f"/layers.{layer}/conv/Transpose"
        p1 = f"/layers.{layer}/conv/pointwise_conv1/Conv"
        p2 = f"/layers.{layer}/conv/pointwise_conv2/Conv"
        t1 = f"/layers.{layer}/conv/Transpose_1"
        if not (index_by_name[t_name] < index_by_name[p1]
                and index_by_name[p2] < index_by_name[t1]):
            raise RuntimeError(f"unexpected conv node order in layer {layer}")
    new_nodes = []
    for n in g.node:
        new_nodes.append(conv_rewrites.get(n.name, n))
    del g.node[:]
    g.node.extend(new_nodes)

    kept = [t for t in g.initializer if t.name not in removed]
    del g.initializer[:]
    g.initializer.extend(kept)
    g.initializer.extend(new_inits)

    used = set()
    for n in g.node:
        used.update(n.input)
    for vi in g.output:
        used.add(vi.name)
    kept = [t for t in g.initializer if t.name in used]
    del g.initializer[:]
    g.initializer.extend(kept)

    if any(n.domain == "com.microsoft" for n in g.node):
        ensure_ms_opset(model)
    onnx.save_model(model, out_path)


# ------------------------------------------------------------------ decoder
def shrink_decoder(in_path, out_path):
    from onnxruntime.quantization import QuantType, quantize_dynamic
    quantize_dynamic(model_input=in_path, model_output=out_path, weight_type=QuantType.QInt8)


# ------------------------------------------------------------------- joiner
def shrink_joiner(in_path, out_path):
    from onnxruntime.quantization import QuantType, quantize_dynamic
    quantize_dynamic(model_input=in_path, model_output=out_path, weight_type=QuantType.QInt8)


# --------------------------------------------------------------------- main
def main():
    ap = argparse.ArgumentParser(description="Shrink a Parakeet TDT model (sherpa-onnx fp32 package).")
    ap.add_argument("input_dir")
    ap.add_argument("output_dir")
    cfg = ap.parse_args()

    os.makedirs(cfg.output_dir, exist_ok=True)
    paths = {name: os.path.join(cfg.input_dir, name)
             for name in ("encoder.onnx", "decoder.onnx", "joiner.onnx", "tokens.txt")}
    for name, p in paths.items():
        if not os.path.exists(p):
            raise SystemExit(f"missing input file: {p}")
    shrink_encoder(paths["encoder.onnx"], os.path.join(cfg.output_dir, "encoder.onnx"))
    shrink_decoder(paths["decoder.onnx"], os.path.join(cfg.output_dir, "decoder.onnx"))
    shrink_joiner(paths["joiner.onnx"], os.path.join(cfg.output_dir, "joiner.onnx"))
    shutil.copyfile(paths["tokens.txt"], os.path.join(cfg.output_dir, "tokens.txt"))
    sizes = {}
    for name in ("encoder.onnx", "decoder.onnx", "joiner.onnx", "tokens.txt"):
        sizes[name] = os.path.getsize(os.path.join(cfg.output_dir, name))
    print(json.dumps({"sizes": sizes, "total_bytes": sum(sizes.values())}))


if __name__ == "__main__":
    main()
