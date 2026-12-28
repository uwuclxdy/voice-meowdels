import 'dart:convert';
import 'dart:io';

import 'package:sherpa_onnx/sherpa_onnx.dart' as sherpa;
import 'package:test/test.dart';
import 'package:tts_meowdels/kokoro.dart';
import 'package:tts_meowdels/tts_meowdels.dart';

import '../tool/host.dart';
import '../tool/trial.dart';
import '../tool/word_times.dart';

/// When each word of the sample texts starts in Kokoro's audio, by a forced
/// aligner that knows nothing of the package's times (`tool/align.py` wrote it
/// from renders of the same phonemes).
final List<Map<String, Object?>> _aligned = (jsonDecode(
  File('test/fixtures/word_times.json').readAsStringSync(),
) as List<Object?>).cast<Map<String, Object?>>();

/// FNV-1a over [text]'s UTF-16 units, as `align.py` writes it.
String _fingerprint(String text) {
  var value = 0x811C9DC5;
  for (final unit in text.codeUnits) {
    value = ((value ^ unit) * 0x01000193) & 0xFFFFFFFF;
  }
  return value.toRadixString(16).padLeft(8, '0');
}

void main() {
  final model = findModel();
  test(
    'in the sample texts a word lights up within 100 ms of its start in the '
    'median and within 250 ms in 95 % of words, at each speed',
    () {
      sherpa.initBindings(hostLibrary());
      final tts = sherpa.OfflineTts(kokoroConfig(model!));
      addTearDown(tts.free);
      final voice = Voice.load(voiceFiles);
      final texts = File('tool/call_texts.txt').readAsLinesSync();
      expect(texts, hasLength(20));
      final off = <double, List<int>>{};
      for (final row in _aligned) {
        final speed = (row['speed']! as num).toDouble();
        final times = wordTimes(
          tts,
          voice,
          texts[row['text']! as int],
          speed: speed,
        );
        expect(
          _fingerprint(times.phonemes),
          row['phonemes'],
          reason:
              'the voice reads text ${row['text']} otherwise than when it was '
              'aligned: run tool/word_times.dart and tool/align.py again',
        );
        final aligned = (row['aligned']! as List<Object?>).cast<int?>();
        for (final (i, at) in aligned.indexed) {
          if (at != null) {
            off.putIfAbsent(speed, () => []).add((times.model[i] - at).abs());
          }
        }
      }
      expect(off.keys, unorderedEquals(speeds));
      for (final MapEntry(key: speed, value: distances) in off.entries) {
        distances.sort();
        final median = distances[distances.length ~/ 2];
        final most = distances[(distances.length * 0.95).floor()];
        expect(median, lessThanOrEqualTo(100), reason: '${speed}x median');
        expect(
          most,
          lessThanOrEqualTo(250),
          reason: '${speed}x 95th percentile',
        );
      }
    },
    timeout: const Timeout(Duration(minutes: 10)),
    skip: model == null
        ? 'no model at $modelPath (set TTS_MEOWDELS_MODEL)'
        : null,
  );
}
