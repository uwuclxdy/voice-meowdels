import 'dart:convert';
import 'dart:math';
import 'dart:typed_data';

import 'package:tts_meowdels/src/voice/phones.dart' as arpabet;

/// The letter-to-sound model: a transformer small enough to run as plain Dart.
/// `tool/export.py` writes its file: int8 rows, each with a float scale,
/// that unpack to floats on load.
final class G2p {
  factory load(Uint8List file) {
    final headLength = ByteData.sublistView(file).getUint32(0, Endian.little);
    final head = utf8.decode(Uint8List.sublistView(file, 4, 4 + headLength));
    final config = (jsonDecode(head) as Map<String, Object?>)
        .cast<String, int>();
    final reader = _Reader(file, 4 + headLength);
    final d = config['d']!;
    _Layer layer({required bool cross}) => _Layer(
      reader,
      d: d,
      heads: config['heads']!,
      ff: config['ff']!,
      cross: cross,
    );
    // The arguments run in this order, which is the file's.
    return G2p._(
      d,
      letters: reader.matrix(_letterIds, d),
      letterPlaces: reader.matrix(_places, d),
      phones: reader.matrix(_outputs.length, d),
      phonePlaces: reader.matrix(_places, d),
      encoder: [for (var i = 0; i < config['enc']!; i++) layer(cross: false)],
      decoder: [for (var i = 0; i < config['dec']!; i++) layer(cross: true)],
      encoderNorm: _Norm(reader, d),
      decoderNorm: _Norm(reader, d),
      out: _Linear(reader, d, _outputs.length),
    );
  }

  new _(
    this._d, {
    required this._letters,
    required this._letterPlaces,
    required this._phones,
    required this._phonePlaces,
    required this._encoder,
    required this._decoder,
    required this._encoderNorm,
    required this._decoderNorm,
    required this._out,
  });

  final int _d;
  final Float32x4List _letters;
  final Float32x4List _letterPlaces;
  final Float32x4List _phones;
  final Float32x4List _phonePlaces;
  final List<_Layer> _encoder;
  final List<_Layer> _decoder;
  final _Norm _encoderNorm;
  final _Norm _decoderNorm;
  final _Linear _out;

  /// Padding, a to z, the apostrophe.
  static const _letterIds = 28;

  /// The positions the model learned, for letters and phones alike.
  static const _places = 48;
  static final List<String> _outputs = [
    '<pad>',
    '<s>',
    '</s>',
    ...arpabet.phones,
  ];
  static const _start = 1;
  static const _end = 2;

  /// The length real words stop at: the model skips letters of a longer one, so
  /// the caller hands it over in pieces.
  static const maxLetters = 20;

  /// How many readings the search keeps at each step.
  static const _beamWidth = 4;

  /// The phones of [word], which holds a to z and the apostrophe alone and at
  /// most [maxLetters] of them. Never empty.
  List<String> call(String word) {
    final memory = _encode(word);
    final cross = [for (final layer in _decoder) layer.cross!.remember(memory)];
    var beams = [
      _Beam(const [], 0, [for (final _ in _decoder) _Memory()], _start),
    ];
    _Beam? best;
    for (var step = 0; step < _places - 2 && beams.isNotEmpty; step++) {
      final grown = [for (final beam in beams) ..._grow(beam, step, cross)]
        ..sort((a, b) => b.score.compareTo(a.score));
      beams = [];
      for (final next in grown.take(_beamWidth)) {
        if (best != null && next.score <= best.score) break;
        if (next.last == _end) {
          best = next;
        } else {
          beams.add(next);
        }
      }
    }
    return [for (final id in (best ?? beams.first).ids) _outputs[id]];
  }

  List<Float32x4List> _encode(String word) {
    var x = [
      for (final (i, unit) in word.codeUnits.indexed)
        _sum(
          _row(_letters, unit == 0x27 ? _letterIds - 1 : unit - 0x60),
          _row(_letterPlaces, i),
        ),
    ];
    for (final layer in _encoder) {
      x = layer.encode(x);
    }
    return [for (final v in x) _encoderNorm(v)];
  }

  /// [beam] with every phone that may come next, or its end.
  Iterable<_Beam> _grow(_Beam beam, int step, List<_Memory> cross) {
    var x = _sum(_row(_phones, beam.last), _row(_phonePlaces, step));
    final own = [for (final memory in beam.own) memory.copy()];
    for (final (i, layer) in _decoder.indexed) {
      x = layer.decode(x, own[i], cross[i]);
    }
    final scores = _out(_decoderNorm(x)).buffer
        .asFloat32List(0, _outputs.length);
    final top = scores.reduce(max);
    var sum = 0.0;
    for (final score in scores) {
      sum += exp(score - top);
    }
    final total = top + log(sum);
    return [
      // A word has at least one phone.
      for (var id = step == 0 ? _end + 1 : _end; id < scores.length; id++)
        _Beam(
          id == _end ? beam.ids : [...beam.ids, id],
          beam.score + scores[id] - total,
          own,
          id,
        ),
    ];
  }

  Float32x4List _row(Float32x4List matrix, int row) =>
      Float32x4List.sublistView(matrix, row * (_d >> 2), (row + 1) * (_d >> 2));
}

/// One reading in progress: its phones so far and how likely they are.
final class _Beam {
  new(this.ids, this.score, this.own, this.last);

  final List<int> ids;
  final double score;

  /// What each decoder layer remembers of [ids].
  final List<_Memory> own;
  final int last;
}

/// The keys and values an attention looks through.
final class _Memory {
  new([this.keys = const [], this.values = const []]);

  List<Float32x4List> keys;
  List<Float32x4List> values;

  _Memory copy() => _Memory(keys, values);

  void add(Float32x4List key, Float32x4List value) {
    keys = [...keys, key];
    values = [...values, value];
  }
}

Float32x4List _sum(Float32x4List a, Float32x4List b) {
  final out = Float32x4List(a.length);
  for (var i = 0; i < a.length; i++) {
    out[i] = a[i] + b[i];
  }
  return out;
}

double _lanes(Float32x4 v) => v.x + v.y + v.z + v.w;

final class _Reader {
  new(this._file, this._at);

  final Uint8List _file;
  int _at;

  Float32List floats(int n) {
    final data = ByteData.sublistView(_file, _at, _at += 4 * n);
    return Float32List.fromList([
      for (var i = 0; i < n; i++) data.getFloat32(4 * i, Endian.little),
    ]);
  }

  Float32x4List vector(int n) => floats(n).buffer.asFloat32x4List();

  Float32x4List matrix(int rows, int columns) {
    final scale = floats(rows);
    final cells = Int8List.sublistView(_file, _at, _at += rows * columns);
    final out = Float32List(rows * columns);
    for (var i = 0; i < out.length; i++) {
      out[i] = cells[i] * scale[i ~/ columns];
    }
    return out.buffer.asFloat32x4List();
  }
}

final class _Linear {
  new(_Reader reader, this._inputs, this._outputs)
    : _weights = reader.matrix(_outputs, _inputs),
      _bias = reader.floats(_outputs);

  final int _inputs;
  final int _outputs;
  final Float32x4List _weights;
  final Float32List _bias;

  Float32x4List call(Float32x4List x) {
    final n = _inputs >> 2;
    final out = Float32List((_outputs + 3) & ~3);
    for (var row = 0, at = 0; row < _outputs; row++) {
      // Two sums at once keep the processor's multiply units busy.
      var even = Float32x4.zero();
      var odd = Float32x4.zero();
      for (var i = 0; i < n; i += 2, at += 2) {
        even += _weights[at] * x[i];
        odd += _weights[at + 1] * x[i + 1];
      }
      out[row] = _lanes(even + odd) + _bias[row];
    }
    return out.buffer.asFloat32x4List();
  }
}

final class _Norm {
  new(_Reader reader, this._n)
    : _gain = reader.vector(_n),
      _bias = reader.vector(_n);

  final int _n;
  final Float32x4List _gain;
  final Float32x4List _bias;

  Float32x4List call(Float32x4List x) {
    // By index: a for-in over SIMD values boxes each one.
    var sum = Float32x4.zero();
    for (var i = 0; i < x.length; i++) {
      sum += x[i];
    }
    final mean = Float32x4.splat(_lanes(sum) / _n);
    var squares = Float32x4.zero();
    for (var i = 0; i < x.length; i++) {
      final off = x[i] - mean;
      squares += off * off;
    }
    final scale = Float32x4.splat(1 / sqrt(_lanes(squares) / _n + 1e-5));
    final out = Float32x4List(x.length);
    for (var i = 0; i < x.length; i++) {
      out[i] = (x[i] - mean) * scale * _gain[i] + _bias[i];
    }
    return out;
  }
}

final class _Attention {
  new(_Reader reader, this._d, this._heads)
    : _query = _Linear(reader, _d, _d),
      _key = _Linear(reader, _d, _d),
      _value = _Linear(reader, _d, _d),
      _out = _Linear(reader, _d, _d);

  final int _d;
  final int _heads;
  final _Linear _query;
  final _Linear _key;
  final _Linear _value;
  final _Linear _out;

  _Memory remember(List<Float32x4List> states) => _Memory(
    [for (final s in states) _key(s)],
    [for (final s in states) _value(s)],
  );

  void add(_Memory memory, Float32x4List state) =>
      memory.add(_key(state), _value(state));

  Float32x4List call(Float32x4List x, _Memory memory) {
    final query = _query(x);
    final lanes = _d ~/ _heads >> 2;
    final scale = 1 / sqrt(_d / _heads);
    final out = Float32x4List(_d >> 2);
    final weights = Float64List(memory.keys.length);
    for (var head = 0; head < _heads; head++) {
      final from = head * lanes;
      for (final (j, key) in memory.keys.indexed) {
        var dot = Float32x4.zero();
        for (var i = from; i < from + lanes; i++) {
          dot += query[i] * key[i];
        }
        weights[j] = _lanes(dot) * scale;
      }
      final top = weights.reduce(max);
      var sum = 0.0;
      for (var j = 0; j < weights.length; j++) {
        sum += weights[j] = exp(weights[j] - top);
      }
      for (final (j, value) in memory.values.indexed) {
        final weight = Float32x4.splat(weights[j] / sum);
        for (var i = from; i < from + lanes; i++) {
          out[i] += value[i] * weight;
        }
      }
    }
    return _out(out);
  }
}

final class _Layer {
  new(
    _Reader reader, {
    required int d,
    required int heads,
    required int ff,
    required bool cross,
  }) : _norm = _Norm(reader, d),
       _self = _Attention(reader, d, heads),
       _crossNorm = cross ? _Norm(reader, d) : null,
       cross = cross ? _Attention(reader, d, heads) : null,
       _feedNorm = _Norm(reader, d),
       _up = _Linear(reader, d, ff),
       _down = _Linear(reader, ff, d);

  final _Norm _norm;
  final _Attention _self;
  final _Norm? _crossNorm;

  /// A decoder layer's look at the letters.
  final _Attention? cross;
  final _Norm _feedNorm;
  final _Linear _up;
  final _Linear _down;

  List<Float32x4List> encode(List<Float32x4List> x) {
    final normed = [for (final v in x) _norm(v)];
    final memory = _self.remember(normed);
    return [
      for (var i = 0; i < x.length; i++)
        _feed(_sum(x[i], _self(normed[i], memory))),
    ];
  }

  Float32x4List decode(Float32x4List x, _Memory own, _Memory letters) {
    final normed = _norm(x);
    _self.add(own, normed);
    final after = _sum(x, _self(normed, own));
    return _feed(_sum(after, cross!(_crossNorm!(after), letters)));
  }

  Float32x4List _feed(Float32x4List x) {
    final hidden = _up(_feedNorm(x));
    final zero = Float32x4.zero();
    for (var i = 0; i < hidden.length; i++) {
      hidden[i] = hidden[i].max(zero);
    }
    return _sum(x, _down(hidden));
  }
}
