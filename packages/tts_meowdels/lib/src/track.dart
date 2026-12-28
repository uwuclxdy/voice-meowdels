import 'dart:typed_data';

import 'package:tts_meowdels/src/kokoro_times.dart';
import 'package:tts_meowdels/src/speech_loudness.dart' as levels;
import 'package:tts_meowdels/src/spoken_runs.dart';
import 'package:tts_meowdels/src/voice/voice.dart';

/// Where the voice is in a text while it plays: the stretch of the text lit
/// for each word said and when it starts, the moment a text cut short starts
/// its "and so on", and the loudness frames of the audio.
final class Track {
  const new({required this.words, required this.cut, required this.loudness});

  /// One entry per stretch of the text lit, at its first word's start: a
  /// stretch said as several words has one entry.
  final List<(Stretch, Duration)> words;

  /// When the "and so on" of a text cut short starts, or null for a text said
  /// whole.
  final Duration? cut;

  /// How loud the voice is, from `loudnessFrames`.
  final Uint8List loudness;

  /// The stretch said at [moment]: null before the first word, from [cut] on,
  /// and for a track without words; otherwise the last stretch whose start has
  /// been heard.
  Stretch? stretchAt(Duration moment) {
    if (cut case final cut? when moment >= cut) return null;
    if (words.isEmpty || moment < words.first.$2) return null;
    // The last stretch whose start has been heard.
    var low = 0;
    var high = words.length - 1;
    while (low < high) {
      final mid = (low + high + 1) ~/ 2;
      if (words[mid].$2 <= moment) {
        low = mid;
      } else {
        high = mid - 1;
      }
    }
    return words[low].$1;
  }

  /// The loudness heard at [moment], 0 to 1, as `loudnessAt` reads [loudness].
  double loudnessAt(Duration moment) =>
      levels.loudnessAt(loudness, moment.inMicroseconds / 1000);
}

/// What [text] says while it plays, read as [reading] by a voice whose words of
/// a text are [wordsOf], from the audio [speech]: the stretches lit, the moment
/// its "and so on" starts when it was cut short, and its loudness frames.
Track spokenTrack(
  String text,
  VoiceReading reading,
  KokoroSpeech speech,
  List<String> Function(String text) wordsOf,
) {
  final cut = reading.cut ?? reading.words.length;
  final stretches = spokenStretches(text, [
    for (final word in reading.words.take(cut)) word.word,
  ], wordsOf);
  Duration start(int word) =>
      Duration(milliseconds: speech.ms(speech.starts[reading.starts[word]]));
  final words = <(Stretch, Duration)>[];
  for (final (i, stretch) in stretches.indexed) {
    // A run said as several words lights as one stretch, at its first word.
    if (words.isNotEmpty && words.last.$1.start == stretch.start) continue;
    words.add((stretch, start(i)));
  }
  return Track(
    words: words,
    cut: cut < reading.words.length ? start(cut) : null,
    loudness: levels.loudnessFrames(speech.samples, speech.sampleRate),
  );
}
