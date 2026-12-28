import 'dart:math';
import 'dart:typed_data';

import 'package:sherpa_onnx/sherpa_onnx.dart' as sherpa;
import 'package:tts_meowdels/src/hop_tones.dart';

/// What the shipped model writes ahead of each part's audio, then the part's
/// token count and each token's duration in frames (`tools/shrink_kokoro.py`):
/// no sample of audio is that far from zero.
const double kokoroTimesMark = -1000000;

/// Samples of audio per frame of a token's duration: the model's audio is its
/// tokens' frames times this, exactly.
const int kokoroFrameSamples = 600;

/// sherpa-onnx shortens every pause of a part longer than this share of a
/// second to [_pauseScale] of it, unless told not to; `kokoroSpeak` does that
/// itself, so that it knows where each token went.
const double _pauseLeast = 0.2;

/// sherpa-onnx's own default for a pause's new length, as a float32.
final double _pauseScale = Float32List.fromList([0.2])[0];

/// One part as sherpa-onnx runs it through the model: its tokens' durations,
/// the pad before and after included, and its audio.
final class KokoroPart {
  const new(this.frames, this.audio);

  final List<int> frames;
  final Float32List audio;
}

/// A text read by Kokoro: the audio as it plays, and where in it each phoneme
/// the text was read as starts, in samples.
final class KokoroSpeech {
  const new({
    required this.samples,
    required this.sampleRate,
    required this.starts,
  });

  final Float32List samples;
  final int sampleRate;

  /// One entry per phoneme of every pass, in order: the sample it starts at.
  final List<int> starts;

  /// [sample] in whole milliseconds.
  int ms(int sample) => sample * 1000 ~/ sampleRate;
}

/// Reads [passes] (phonemes, one list per pass) with [tts], in speaker [sid]
/// at [speed]: the audio without the decoder's hop tones and with sherpa-onnx's
/// own pause shortening, and when each phoneme starts, from the durations the
/// model hands over ahead of each part's audio. [onTimes] hears how long the
/// reading of the durations and the pause shortening took, in µs. When [stop]
/// returns true after a pass, no later pass is read.
KokoroSpeech kokoroSpeak(
  sherpa.OfflineTts tts,
  List<List<int>> passes, {
  int sid = 0,
  double speed = 1,
  void Function(int micros)? onTimes,
  bool Function()? stop,
}) {
  final audio = tts.generateWithConfig(
    text: '',
    config: sherpa.OfflineTtsGenerationConfig(
      sid: sid,
      speed: speed,
      // 1 leaves the pauses as the model made them, for [kokoroTimes] to
      // shorten while it keeps the times.
      silenceScale: 1,
      phonemeCodepoints: passes,
    ),
    onProgress: stop == null ? null : (_, _) => stop() ? 0 : 1,
  );
  if (audio.samples.isEmpty) {
    throw StateError('Kokoro rendered no audio for the text');
  }
  final watch = Stopwatch()..start();
  final speech = kokoroTimes(
    kokoroParts(audio.samples),
    phonemes: passes.fold<int>(0, (sum, pass) => sum + pass.length),
    sampleRate: audio.sampleRate,
    over: audio.samples,
  );
  onTimes?.call(watch.elapsedMicroseconds);
  // The joined audio is this render's own: filtered where it lies.
  removeHopTones(speech.samples);
  return speech;
}

/// The parts of what sherpa-onnx returned for one render: it runs each pass
/// through the model in parts and joins their outputs, and each output is the
/// mark, the token count, the durations, then the audio. Throws a
/// [FormatException] for anything else, the output of a model that hands no
/// durations over included.
List<KokoroPart> kokoroParts(Float32List output) {
  final parts = <KokoroPart>[];
  var at = 0;
  while (at < output.length) {
    if (output[at] != kokoroTimesMark) {
      throw FormatException(
        'the Kokoro model hands over no token durations at sample $at',
      );
    }
    final count = at + 1 < output.length ? output[at + 1] : -1.0;
    if (count < 3 || count != count.roundToDouble()) {
      throw FormatException('a part of $count tokens at sample $at');
    }
    final tokens = count.toInt();
    final audioAt = at + 2 + tokens;
    if (audioAt > output.length) {
      throw FormatException('a part of $tokens tokens runs past the output');
    }
    final frames = <int>[];
    for (final frame in Float32List.sublistView(output, at + 2, audioAt)) {
      if (frame < 1 || frame != frame.roundToDouble()) {
        throw FormatException('a token of $frame frames at sample $at');
      }
      frames.add(frame.toInt());
    }
    final length =
        kokoroFrameSamples * frames.fold<int>(0, (sum, f) => sum + f);
    if (audioAt + length > output.length) {
      throw FormatException(
        'a part of ${frames.length} tokens wants $length samples of audio, '
        'and ${output.length - audioAt} are left',
      );
    }
    parts.add(
      KokoroPart(
        frames,
        Float32List.sublistView(output, audioAt, audioAt + length),
      ),
    );
    at = audioAt + length;
  }
  return parts;
}

/// [parts] as one render of [phonemes] phonemes: each part's pauses shortened
/// as sherpa-onnx does it, the parts joined, and the sample each phoneme starts
/// at. Each part holds a pad token at either end.
///
/// With [over], the output [kokoroParts] read [parts] from, the joined audio
/// is written over its start, which takes no new memory: a part's audio then
/// holds what it held only until this returns.
KokoroSpeech kokoroTimes(
  List<KokoroPart> parts, {
  required int phonemes,
  required int sampleRate,
  Float32List? over,
}) {
  final read = parts.fold<int>(0, (sum, part) => sum + part.frames.length - 2);
  if (read != phonemes) {
    throw FormatException('Kokoro read $read phonemes of $phonemes');
  }
  final kept = [for (final part in parts) _kept(part.audio, sampleRate)];
  final length = kept
      .expand((spans) => spans)
      .fold(0, (sum, span) => sum + span.$2 - span.$1);
  // Each kept span goes straight to its place in the joined audio. Over the
  // output, that place is never past the span's own: the marks, counts and
  // durations go, and the pauses shrink.
  final samples = over == null
      ? Float32List(length)
      : Float32List.sublistView(over, 0, length);
  final starts = <int>[];
  var offset = 0;
  for (final (i, part) in parts.indexed) {
    final marks = <int>[];
    var frame = part.frames.first;
    for (final frames in part.frames.skip(1).take(part.frames.length - 2)) {
      marks.add(frame * kokoroFrameSamples);
      frame += frames;
    }
    final (:at, :length) = _join(part.audio, kept[i], marks, samples, offset);
    starts.addAll(at);
    offset += length;
  }
  return KokoroSpeech(samples: samples, sampleRate: sampleRate, starts: starts);
}

/// [audio] with every pause longer than 0.2 s cut to a fifth, as sherpa-onnx's
/// `GeneratedAudio::ScaleSilence` does it, sample for sample; and where each
/// of [marks], a sample of [audio], lands in the result. A mark inside a cut
/// lands where the cut's kept part ends, at most.
({Float32List samples, List<int> at}) shortenPauses(
  Float32List audio,
  List<int> marks,
  int sampleRate,
) {
  final kept = _kept(audio, sampleRate);
  final samples = Float32List(
    kept.fold<int>(0, (sum, span) => sum + span.$2 - span.$1),
  );
  final (:at, length: _) = _join(audio, kept, marks, samples, 0);
  return (samples: samples, at: at);
}

/// The spans of [audio] sherpa-onnx's pause shortening keeps, in order.
List<(int, int)> _kept(Float32List audio, int sampleRate) {
  final least = (sampleRate * _pauseLeast).toInt();
  final pauses = <(int, int)>[];
  var last = -1;
  // At sample [i], which is not part of a pause: ends the one open there.
  void sound(int i) {
    if (last == -1) return;
    if (i - last >= least) pauses.add((last, i));
    last = -1;
  }

  // A sample is quiet within 0.01 of 0. Four at a time where the samples
  // lie on a 16-byte line: 0.01 as a float32 is the largest float32 at or
  // below it, so their test is the double's.
  final head = min(audio.length, (-audio.offsetInBytes ~/ 4) % 4);
  final blocks = (audio.length - head) ~/ 4;
  final quads = audio.buffer.asFloat32x4List(
    audio.offsetInBytes + head * 4,
    blocks,
  );
  final quiet = Float32x4.splat(0.01);
  for (var i = 0; i < audio.length; i++) {
    final block = (i - head) ~/ 4;
    if (i >= head && i == head + block * 4 && block < blocks) {
      final mask = quads[block].abs().lessThanOrEqual(quiet).signMask;
      if (mask == 15) {
        if (last == -1) last = i;
        i += 3;
        continue;
      }
      if (mask == 0) {
        sound(i);
        i += 3;
        continue;
      }
    }
    if (audio[i].abs() <= 0.01) {
      if (last == -1) last = i;
    } else {
      sound(i);
    }
  }
  if (last != -1 && audio.length - last > least) {
    pauses.add((last, audio.length));
  }

  final kept = <(int, int)>[];
  var from = 0;
  for (final (start, end) in pauses) {
    kept.add((from, start));
    final length = end - start;
    // A float32 product, as the C++ computes it, then truncated.
    final n = Float32List.fromList([length * _pauseScale])[0].toInt();
    kept.add((start, start + min(n, length)));
    from = end;
  }
  if (from < audio.length) kept.add((from, audio.length));
  return kept;
}

/// Copies the [kept] spans of [audio] into [into] from [offset]; returns where
/// each of [marks], a sample of [audio], lands there, and how many samples it
/// wrote.
({List<int> at, int length}) _join(
  Float32List audio,
  List<(int, int)> kept,
  List<int> marks,
  Float32List into,
  int offset,
) {
  var out = offset;
  final outAt = <int>[];
  for (final (start, end) in kept) {
    into.setRange(out, out + end - start, audio, start);
    outAt.add(out);
    out += end - start;
  }
  return (
    at: [for (final mark in marks) _landing(mark, kept, outAt, out)],
    length: out - offset,
  );
}

int _landing(int mark, List<(int, int)> kept, List<int> outAt, int end) {
  for (final (i, (start, stop)) in kept.indexed) {
    if (mark < start) return outAt[i];
    if (mark < stop) return outAt[i] + mark - start;
  }
  return end;
}
