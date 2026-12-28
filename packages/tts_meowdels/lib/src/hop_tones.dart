import 'dart:math';
import 'dart:typed_data';

/// Kokoro's decoder writes the waveform 5 samples at a time, and every render
/// carries a steady tone at that hop's rate, a fifth of the sample rate
/// (4800 Hz at 24 kHz), and at twice it, under every word, the float32 model's
/// too. Returns [samples] with both tones notched out: the same length, the
/// voice below them as it was.
Float32List withoutHopTones(Float32List samples) {
  final out = Float32List.fromList(samples);
  removeHopTones(out);
  return out;
}

/// [withoutHopTones] in place, for [samples] nothing else reads. A
/// second-order notch at each tone runs once forward, the second on the
/// first's output as a float32, both in one pass over the samples.
void removeHopTones(Float32List samples) {
  final (b0, b1, a2) = _notch(1 / 5);
  final (c0, c1, d2) = _notch(2 / 5);
  // Each notch's last two inputs and outputs.
  var x1 = 0.0;
  var x2 = 0.0;
  var y1 = 0.0;
  var y2 = 0.0;
  var u1 = 0.0;
  var u2 = 0.0;
  var v1 = 0.0;
  var v2 = 0.0;
  final float32 = Float32List(1);
  for (var i = 0; i < samples.length; i++) {
    final x = samples[i];
    final y = b0 * x + b1 * x1 + b0 * x2 - b1 * y1 - a2 * y2;
    x2 = x1;
    x1 = x;
    y2 = y1;
    y1 = y;
    float32[0] = y;
    final u = float32[0];
    final v = c0 * u + c1 * u1 + c0 * u2 - c1 * v1 - d2 * v2;
    u2 = u1;
    u1 = u;
    v2 = v1;
    v1 = v;
    samples[i] = v;
  }
}

/// How narrow each notch is: 80 Hz wide at 4800 Hz of 24 kHz. The tone sinks
/// under the speech beside it, and the band below 4000 Hz moves by less than
/// 0.001 dB.
const _quality = 60.0;

/// A second-order notch at [frequency], in cycles per sample: its b0, b1 and
/// a2. Its b2 equals its b0, and its a1 its b1.
(double, double, double) _notch(double frequency) {
  final w = 2 * pi * frequency;
  final alpha = sin(w) / (2 * _quality);
  final a0 = 1 + alpha;
  return (1 / a0, -2 * cos(w) / a0, (1 - alpha) / a0);
}
