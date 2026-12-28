import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:tts_meowdels/src/voice/phones.dart';

/// Checks the model folder's files before sherpa-onnx loads them: its Kokoro
/// loader exits the process when the metadata `model.w8.onnx` holds is missing
/// or does not match `voices.bin`, or when a line of `tokens.txt` does not
/// parse.
void checkKokoroModel(String dir) {
  final meta = _readMetaData('$dir/model.w8.onnx');
  final voices = File('$dir/voices.bin').lengthSync();
  final dims = meta.styleDim;
  if (meta.speakers < 1 ||
      dims.length != 3 ||
      dims[0] < 1 ||
      dims[1] != 1 ||
      dims[2] < 1 ||
      voices != dims[0] * dims[2] * meta.speakers * 4) {
    throw const FormatException('voices.bin does not match the model');
  }
  _checkTokens(File('$dir/tokens.txt').readAsBytesSync());
}

({int speakers, List<int> styleDim}) _readMetaData(String path) {
  final file = File(path).openSync();
  try {
    final length = file.lengthSync();
    final metadata = <String, String>{};
    var at = 0;
    int varint() {
      var value = 0;
      var shift = 0;
      for (;;) {
        if (at >= length) throw const FormatException('truncated model file');
        final byte = file.readByteSync();
        at++;
        value |= (byte & 0x7f) << shift;
        if (byte & 0x80 == 0) return value;
        shift += 7;
        if (shift > 63) throw const FormatException('bad model file');
      }
    }

    void skip(int bytes) {
      if (bytes < 0 || at + bytes > length) {
        throw const FormatException('truncated model file');
      }
      file.setPositionSync(at += bytes);
    }

    while (at < length) {
      final tag = varint();
      switch (tag & 7) {
        case 0:
          varint();
        case 1:
          skip(8);
        case 2:
          final size = varint();
          if (at + size > length) {
            throw const FormatException('truncated model file');
          }
          if (tag >> 3 == 14) {
            final bytes = file.readSync(size);
            at += size;
            final (key, value) = _entry(bytes);
            metadata[key] = value;
          } else {
            skip(size);
          }
        case 5:
          skip(4);
        default:
          throw const FormatException('bad model file');
      }
    }

    final rate = _int(metadata['sample_rate']);
    final speakers = _int(metadata['n_speakers']);
    final style = metadata['style_dim'];
    if (rate == null || rate < 0 || speakers == null || speakers < 0) {
      throw const FormatException('the model has no sample rate or speakers');
    }
    for (final key in const ['version', 'has_espeak']) {
      final value = metadata[key];
      if (value != null && value.isNotEmpty && (_int(value) ?? -1) < 0) {
        throw FormatException('bad $key in the model');
      }
    }
    if (style == null) {
      throw const FormatException('the model has no style_dim');
    }
    final dims = [for (final part in style.split(',')) _int(part) ?? -1];
    if (dims.length != 3 || dims.any((value) => value < 0)) {
      throw const FormatException('bad style_dim in the model');
    }
    return (speakers: speakers, styleDim: dims);
  } finally {
    file.closeSync();
  }
}

(String, String) _entry(Uint8List bytes) {
  String? key;
  String? value;
  var at = 0;
  int varint() {
    var result = 0;
    var shift = 0;
    for (;;) {
      if (at >= bytes.length) {
        throw const FormatException('truncated metadata entry');
      }
      final byte = bytes[at++];
      result |= (byte & 0x7f) << shift;
      if (byte & 0x80 == 0) return result;
      shift += 7;
      if (shift > 63) throw const FormatException('bad metadata entry');
    }
  }

  while (at < bytes.length) {
    final tag = varint();
    if (tag & 7 != 2) throw const FormatException('bad metadata entry');
    final size = varint();
    if (at + size > bytes.length) {
      throw const FormatException('truncated metadata entry');
    }
    final text = utf8.decode(Uint8List.sublistView(bytes, at, at + size));
    at += size;
    if (tag >> 3 == 1) key = text;
    if (tag >> 3 == 2) value = text;
  }
  if (key == null || value == null) {
    throw const FormatException('bad metadata entry');
  }
  return (key, value);
}

int? _int(String? text) => text == null ? null : int.tryParse(text.trim());

void _checkTokens(Uint8List bytes) {
  // A cut inside the last line can still look like a line.
  if (bytes.isEmpty || bytes.last != 0x0a) {
    throw const FormatException('tokens.txt was cut');
  }
  final symbols = <String>{};
  for (final raw in utf8.decode(bytes).split('\n')) {
    final line = raw.trim();
    if (line.isEmpty) continue;
    final parts = line.split(RegExp(r'\s+'));
    final id = int.tryParse(parts.last);
    if (id == null || id < 0 || parts.length > 2) {
      throw const FormatException('bad tokens.txt line');
    }
    symbols.add(parts.length == 1 ? ' ' : parts.first);
  }
  for (final rune in speechSymbols.runes) {
    if (!symbols.contains(String.fromCharCode(rune))) {
      throw const FormatException('tokens.txt lacks a symbol');
    }
  }
}
