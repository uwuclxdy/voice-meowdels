import 'dart:typed_data';

import 'package:tts_meowdels/src/voice/phones.dart';

/// A word's phones and how common it is: 1 (everyday) to 5 (rare, or a name).
typedef Entry = ({List<String> phones, int level});

/// CMUDict as one sorted byte block, searched in place: nothing is parsed at
/// start and no map is built. `tool/build_lexicon.py` writes it, a line
/// per word: `word<TAB>level phones<LF>`, each phone one printable byte.
final class Lexicon {
  new(this._bytes);

  final Uint8List _bytes;

  static const _tab = 9;
  static const _newline = 10;
  static const _firstPhone = 0x21;

  Entry? find(String word) {
    final key = word.codeUnits;
    var low = 0;
    var high = _bytes.length;
    while (low < high) {
      var line = (low + high) >> 1;
      while (line > low && _bytes[line - 1] != _newline) {
        line--;
      }
      final order = _compare(key, line);
      if (order == 0) return _read(line + key.length + 1);
      if (order < 0) {
        high = line;
      } else {
        final end = _bytes.indexOf(_newline, line);
        low = end < 0 ? _bytes.length : end + 1;
      }
    }
    return null;
  }

  int _compare(List<int> key, int line) {
    for (var i = 0; i < key.length; i++) {
      final at = line + i;
      if (at >= _bytes.length) return 1;
      final byte = _bytes[at];
      if (byte == _tab) return 1;
      if (key[i] != byte) return key[i] - byte;
    }
    final at = line + key.length;
    if (at >= _bytes.length) return -1;
    return _bytes[at] == _tab ? 0 : -1;
  }

  Entry? _read(int at) {
    if (at >= _bytes.length) return null;
    var end = _bytes.indexOf(_newline, at);
    if (end < 0) end = _bytes.length;
    if (at >= end) return null;
    final level = _bytes[at] - 0x30;
    if (level < 1 || level > 5) return null;
    final reading = <String>[];
    for (var i = at + 1; i < end; i++) {
      final phone = _bytes[i] - _firstPhone;
      if (phone < 0 || phone >= phones.length) return null;
      reading.add(phones[phone]);
    }
    return (phones: reading, level: level);
  }
}
