import 'dart:math';
import 'dart:typed_data';

/// How loud the voice is, a byte per [loudnessFrameMs] of audio: 0 at
/// [_floorDb] and below, 255 at [_floorDb] + [_rangeDb] and above. A system
/// voice is measured the same way.
const int loudnessFrameMs = 10;
const double _floorDb = -52;
const double _rangeDb = 40;

/// [samples], at [sampleRate], as loudness frames.
Uint8List loudnessFrames(Float32List samples, int sampleRate) {
  final size = sampleRate * loudnessFrameMs ~/ 1000;
  final out = Uint8List((samples.length + size - 1) ~/ size);
  for (var f = 0; f < out.length; f++) {
    final end = min(samples.length, (f + 1) * size);
    var sum = 0.0;
    for (var i = f * size; i < end; i++) {
      sum += samples[i] * samples[i];
    }
    final rms = sqrt(sum / (end - f * size));
    final db = rms > 0 ? 20 * log(rms) / ln10 : -200.0;
    out[f] = (255 * ((db - _floorDb) / _rangeDb).clamp(0.0, 1.0)).round();
  }
  return out;
}

/// The loudness heard [ms] into [frames], 0 to 1: the frames around it
/// weighed by a 90 ms window centred on it, so the light neither leads nor
/// trails the voice and no single frame shows.
double loudnessAt(Uint8List frames, double ms) {
  final at = ms / loudnessFrameMs;
  var sum = 0.0;
  var weights = 0.0;
  for (var f = (at - _reach).ceil(); f <= (at + _reach).floor(); f++) {
    final weight = 0.5 + 0.5 * cos(pi * (f - at) / _reach);
    weights += weight;
    if (f >= 0 && f < frames.length) sum += weight * frames[f];
  }
  return weights == 0 ? 0 : sum / weights / 255;
}

/// Half the window's width, in frames.
const double _reach = 4.5;
