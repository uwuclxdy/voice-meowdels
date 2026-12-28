// Renders the sample texts with Kokoro and writes, for each text and speed,
// the audio and when each word said starts: by the model's own durations, as
// the package lights it, and by an estimate that spreads each part's audio
// evenly over its phonemes. `align.py` measures both against a forced aligner
// that uses neither.
//
//     dart run tool/word_times.dart <out dir>
//
// Writes <out dir>/<text>-<speed>.wav and <out dir>/times.json.
import 'dart:convert';
import 'dart:io';

import 'package:sherpa_onnx/sherpa_onnx.dart' as sherpa;
import 'package:tts_meowdels/kokoro.dart';
import 'package:tts_meowdels/src/kokoro_times.dart'
    show kokoroParts, kokoroTimes, shortenPauses;
import 'package:tts_meowdels/tts_meowdels.dart';

import 'host.dart';
import 'trial.dart';

/// The speeds Settings offers, slowest, plain and fastest.
const speeds = [0.5, 1.0, 2.0];

/// One render: each word said, with its start in ms by the model's durations
/// and by the estimate.
typedef WordTimes = ({
  List<String> words,
  List<int> model,
  List<int> estimate,
  String phonemes,
});

/// Renders [text] at [speed] in speaker [sid], writing its audio to [wav] when
/// given.
WordTimes wordTimes(
  sherpa.OfflineTts tts,
  Voice voice,
  String text, {
  required double speed,
  int sid = 0,
  String? wav,
}) {
  final reading = voice.reading(text);
  final passes = reading.codepoints;
  final audio = tts.generateWithConfig(
    text: '',
    config: sherpa.OfflineTtsGenerationConfig(
      sid: sid,
      speed: speed,
      silenceScale: 1,
      phonemeCodepoints: passes,
    ),
  );
  final parts = kokoroParts(audio.samples);
  final phonemes = passes.fold<int>(0, (n, pass) => n + pass.length);
  final speech = kokoroTimes(
    parts,
    phonemes: phonemes,
    sampleRate: audio.sampleRate,
  );
  // The estimate: each part's audio, as played, spread evenly over its tokens.
  final estimate = <int>[];
  var offset = 0;
  for (final part in parts) {
    final length = shortenPauses(
      part.audio,
      const [],
      audio.sampleRate,
    ).samples.length;
    final tokens = part.frames.length;
    for (var k = 1; k < tokens - 1; k++) {
      estimate.add(offset + length * k ~/ tokens);
    }
    offset += length;
  }
  if (wav != null) {
    sherpa.writeWave(
      filename: wav,
      samples: speech.samples,
      sampleRate: speech.sampleRate,
    );
  }
  final said = reading.cut ?? reading.words.length;
  return (
    words: [for (final w in reading.words.take(said)) w.word],
    model: [
      for (final at in reading.starts.take(said)) speech.ms(speech.starts[at]),
    ],
    estimate: [
      for (final at in reading.starts.take(said)) speech.ms(estimate[at]),
    ],
    phonemes: reading.passes.join('|'),
  );
}

void main(List<String> args) {
  if (args.length != 1) {
    stderr.writeln('usage: dart run tool/word_times.dart <out dir>');
    exit(64);
  }
  final model = findModel();
  if (model == null) {
    stderr.writeln(
      'error: no model: set TTS_MEOWDELS_MODEL or put it in $modelPath',
    );
    exit(64);
  }
  final out = Directory(args.single)..createSync(recursive: true);
  sherpa.initBindings(hostLibrary());
  final tts = sherpa.OfflineTts(kokoroConfig(model));
  final voice = Voice.load(voiceFiles);
  final texts = File('tool/call_texts.txt').readAsLinesSync();
  final rows = <Map<String, Object?>>[];
  for (final (i, text) in texts.indexed) {
    for (final speed in speeds) {
      final wav = '${out.path}/$i-$speed.wav';
      final times = wordTimes(tts, voice, text, speed: speed, wav: wav);
      rows.add({
        'text': i,
        'speed': speed,
        'wav': wav,
        'words': times.words,
        'model': times.model,
        'estimate': times.estimate,
        'phonemes': times.phonemes,
      });
    }
  }
  tts.free();
  File('${out.path}/times.json').writeAsStringSync(jsonEncode(rows));
}
