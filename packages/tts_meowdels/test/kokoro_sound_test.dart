import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:sherpa_onnx/sherpa_onnx.dart' as sherpa;
import 'package:test/test.dart';
import 'package:tts_meowdels/kokoro.dart';
import 'package:tts_meowdels/src/hop_tones.dart';
import 'package:tts_meowdels/src/kokoro_times.dart';
import 'package:tts_meowdels/tts_meowdels.dart';

import '../tool/host.dart';
import '../tool/trial.dart';
import 'support/spectrum.dart';

/// Texts as developers write them, one a line: the first four were listened to
/// when the shipped model was picked.
final List<String> _texts = File('test/fixtures/sound_texts.txt')
    .readAsLinesSync();

/// A voice of each kind, by speaker id.
const _speakers = {'af': 0, 'bm_george': 9};

/// The hop tones: a fifth of the sample rate and twice that.
const _tones = [4800, 9600];

/// Each render takes seconds: the models render every text once per test run.
const _slow = Timeout(Duration(minutes: 10));

void main() {
  final model = findModel();
  final float32 = findFloat32();
  final noModel = model == null
      ? 'no model at $modelPath (set TTS_MEOWDELS_MODEL)'
      : null;
  final noFloat32 = float32 == null
      ? 'no float32 model at $float32Path (set TTS_MEOWDELS_FLOAT32)'
      : null;
  late Voice voice;
  final renders = <(String, int), List<Float32List>>{};

  setUpAll(() {
    voice = Voice.load(voiceFiles);
    if (model != null) sherpa.initBindings(hostLibrary());
  });

  /// Every text read by [speaker] with the model of [config], unfiltered,
  /// each output as [audio] takes it.
  List<Float32List> rendered(
    String name,
    sherpa.OfflineTtsConfig Function() config,
    int speaker, {
    required double silenceScale,
    required Float32List Function(Float32List output, List<int> phonemes) audio,
  }) => renders.putIfAbsent((name, speaker), () {
    final tts = sherpa.OfflineTts(config());
    try {
      return [
        for (final text in _texts)
          audio(
            tts
                .generateWithConfig(
                  text: '',
                  config: sherpa.OfflineTtsGenerationConfig(
                    sid: speaker,
                    silenceScale: silenceScale,
                    phonemeCodepoints: voice.codepoints(text),
                  ),
                )
                .samples,
            [for (final pass in voice.codepoints(text)) ...pass],
          ),
      ];
    } finally {
      tts.free();
    }
  });

  /// The shipped model's audio, its token durations taken off and its pauses
  /// shortened as the package does it.
  List<Float32List> shipped(int speaker) => rendered(
    'shipped',
    () => kokoroConfig(model!),
    speaker,
    silenceScale: 1,
    audio: (output, phonemes) => kokoroTimes(
      kokoroParts(output),
      phonemes: phonemes.length,
      sampleRate: sampleRate,
    ).samples,
  );

  List<Float32List> float32Model(int speaker) => rendered(
    'float32',
    () => sherpa.OfflineTtsConfig(
      model: sherpa.OfflineTtsModelConfig(
        kokoro: sherpa.OfflineTtsKokoroModelConfig(
          model: '$float32/model.onnx',
          voices: '$float32/voices.bin',
          tokens: '$float32/tokens.txt',
        ),
        numThreads: 2,
      ),
    ),
    speaker,
    // sherpa-onnx's own pause shortening, which the package does for the
    // shipped model.
    silenceScale: 0.2,
    audio: (output, _) => output,
  );

  /// A tone's level over [renders], averaged as each render's.
  double level(List<Float32List> renders, int hz) =>
      renders.map((x) => tone(x, hz).level).reduce((a, b) => a + b) /
      renders.length;

  group('the shipped model sounds like the float32 one it is made from:', () {
    for (final MapEntry(key: name, value: speaker) in _speakers.entries) {
      test(
        'in $name, its spectrum within 0.4 dB of the float32 one, and the '
        'hop tones no louder by more than 1 dB',
        () {
          final ours = shipped(speaker);
          final theirs = float32Model(speaker);

          // Two renders of the float32 model differ by 0.05-0.09 dB, the
          // shipped model is 0.13-0.21 dB off, sherpa-onnx's int8 one
          // 2.6-3.6 dB (measured 2026-12-11).
          expect(
            fineGrainDifference(
              longTermSpectrum(ours),
              longTermSpectrum(theirs),
            ),
            lessThanOrEqualTo(0.4),
          );
          for (final hz in _tones) {
            // The int8 model's tones were 8-11 dB louder.
            expect(
              level(ours, hz) - level(theirs, hz),
              lessThanOrEqualTo(1),
              reason: '$hz Hz',
            );
          }
        },
        timeout: _slow,
        skip: noModel ?? noFloat32,
      );
    }
  });

  group('the hop tones go and the voice stays:', () {
    for (final MapEntry(key: name, value: speaker) in _speakers.entries) {
      test(
        'in $name, each tone at most 3 dB over the spectrum beside it, '
        'the voice band within 0.1 dB, the length the same',
        () {
          for (final (i, x) in shipped(speaker).indexed) {
            final filtered = withoutHopTones(x);

            expect(filtered.length, x.length);
            for (final hz in _tones) {
              // Unfiltered, the lines stand 6-10 dB over their neighbours.
              expect(tone(x, hz).overNeighbours, greaterThan(3), reason: '$i');
              expect(
                tone(filtered, hz).overNeighbours,
                lessThanOrEqualTo(3),
                reason: 'text $i, $hz Hz',
              );
            }
            expect(
              decibels(bandPower(filtered, 100, 4000) / bandPower(x, 100, 4000))
                  .abs(),
              lessThanOrEqualTo(0.1),
              reason: 'text $i',
            );
          }
        },
        timeout: _slow,
        skip: noModel,
      );
    }

    test('two tones under a voice: the tones go, the voice is left', () {
      // 1 s of a 1000 Hz and a 4000 Hz voice under both hop tones.
      Float32List sines(List<(double, double)> parts) => Float32List.fromList([
        for (var i = 0; i < sampleRate; i++)
          parts.fold(
            0,
            (sum, p) => sum + p.$2 * sin(2 * pi * p.$1 * i / sampleRate),
          ),
      ]);
      final voiceOnly = sines([(1000, 0.3), (4000, 0.1)]);
      final mixed = sines([
        (1000, 0.3),
        (4000, 0.1),
        (4800, 0.05),
        (9600, 0.05),
      ]);

      final filtered = withoutHopTones(mixed);

      expect(filtered.length, mixed.length);
      // Past the filters' first 0.25 s, which ring in.
      final settled = Float32List.sublistView(filtered, sampleRate ~/ 4);
      final reference = Float32List.sublistView(voiceOnly, sampleRate ~/ 4);
      for (final band in [(900.0, 1100.0), (3900.0, 4100.0)]) {
        expect(
          decibels(
            bandPower(settled, band.$1, band.$2) /
                bandPower(reference, band.$1, band.$2),
          ).abs(),
          lessThan(0.1),
          reason: '$band',
        );
      }
      for (final hz in _tones) {
        expect(
          decibels(
            bandPower(settled, hz - 20.0, hz + 20.0) /
                bandPower(
                  Float32List.sublistView(mixed, sampleRate ~/ 4),
                  hz - 20.0,
                  hz + 20.0,
                ),
          ),
          lessThan(-30),
          reason: '$hz Hz',
        );
      }
    });

    test(
      'the WAV the package renders carries no hop tone',
      () async {
        final speaker = await Speaker.spawn();
        addTearDown(speaker.close);
        final dir = Directory.systemTemp.createTempSync('tts-meowdels-sound-');
        addTearDown(() => dir.deleteSync(recursive: true));
        final out = '${dir.path}/speech.wav';

        await speaker.speak(
          _texts.first,
          model: model!,
          words: voiceFiles,
          out: out,
        );

        final played = _wavSamples(File(out).readAsBytesSync());
        for (final hz in _tones) {
          expect(
            tone(played, hz).overNeighbours,
            lessThanOrEqualTo(3),
            reason: '$hz Hz',
          );
        }
      },
      timeout: _slow,
      skip: noModel,
    );
  });
}

/// The samples of a 16-bit PCM WAV file, as floats.
Float32List _wavSamples(Uint8List bytes) {
  final data = ByteData.sublistView(bytes);
  expect(String.fromCharCodes(bytes.sublist(0, 4)), 'RIFF');
  var at = 12;
  while (String.fromCharCodes(bytes.sublist(at, at + 4)) != 'data') {
    if (String.fromCharCodes(bytes.sublist(at, at + 4)) == 'fmt ') {
      expect(data.getUint16(at + 22, Endian.little), 16, reason: 'bits');
    }
    at += 8 + data.getUint32(at + 4, Endian.little);
  }
  final count = data.getUint32(at + 4, Endian.little) ~/ 2;
  return Float32List.fromList([
    for (var i = 0; i < count; i++)
      data.getInt16(at + 8 + 2 * i, Endian.little) / 32768,
  ]);
}
