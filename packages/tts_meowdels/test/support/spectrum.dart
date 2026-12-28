import 'dart:math';
import 'dart:typed_data';

/// Measures of a render's sound, at Kokoro's 24 kHz.
const sampleRate = 24000;

/// The long-term spectrum of [renders] together, in dB of the total power per
/// bin of a 1024-sample Hann window moved 256 samples at a time.
List<double> longTermSpectrum(Iterable<Float32List> renders) {
  const n = 1024;
  final window = _hann(n);
  final power = List<double>.filled(n ~/ 2 + 1, 0);
  for (final x in renders) {
    for (var at = 0; at + n < x.length; at += 256) {
      final re = Float64List(n);
      final im = Float64List(n);
      for (var i = 0; i < n; i++) {
        re[i] = x[at + i] * window[i];
      }
      _fft(re, im);
      for (var k = 0; k < power.length; k++) {
        power[k] += re[k] * re[k] + im[k] * im[k];
      }
    }
  }
  final total = power.fold<double>(0, (a, b) => a + b);
  return [for (final p in power) decibels(p / total + 1e-15)];
}

/// How far two long-term spectra are apart bin by bin from 100 Hz to 11 kHz:
/// the root mean square of their difference in dB.
double fineGrainDifference(List<double> a, List<double> b) {
  var sum = 0.0;
  var count = 0;
  for (var k = 0; k < a.length; k++) {
    final hz = k * sampleRate / 1024;
    if (hz <= 100 || hz >= 11000) continue;
    sum += pow(a[k] - b[k], 2);
    count++;
  }
  return sqrt(sum / count);
}

/// A steady tone at [hz] in [x], over the louder 60 % of its 4800-sample Hann
/// windows (moved by half a window): its level against all of their power
/// and against the spectrum 30 to 125 Hz to each side of it, in dB.
({double level, double overNeighbours}) tone(Float32List x, int hz) {
  const n = 4800;
  // Bins 5 Hz apart: the tone's 3 bins, and 20 to each side of it.
  final k = hz ~/ 5;
  final window = _hann(n);
  final frames = <({double energy, List<double> bins})>[];
  for (var at = 0; at + n < x.length; at += n ~/ 2) {
    final frame = Float64List(n);
    var energy = 0.0;
    for (var i = 0; i < n; i++) {
      frame[i] = x[at + i] * window[i];
      energy += frame[i] * frame[i];
    }
    frames.add((
      energy: energy,
      bins: [for (var j = k - 25; j <= k + 25; j++) _goertzel(frame, j)],
    ));
  }
  final threshold = _percentile([for (final f in frames) f.energy], 40);
  var line = 0.0;
  var side = 0.0;
  var total = 0.0;
  for (final frame in frames.where((f) => f.energy > threshold)) {
    // A frame's power over the half spectrum, by Parseval.
    total += frame.energy * n / 2;
    for (var j = -25; j <= 25; j++) {
      final p = frame.bins[j + 25];
      if (j.abs() <= 1) line += p;
      if (j.abs() >= 6) side += p;
    }
  }
  return (
    level: decibels(line / total),
    overNeighbours: decibels(line / (side * 3 / 40)),
  );
}

/// The power in [x]'s whole length from [low] to [high] Hz.
double bandPower(Float32List x, double low, double high) {
  final n = 1 << (log(x.length) / ln2).ceil();
  final re = Float64List(n);
  final im = Float64List(n);
  for (var i = 0; i < x.length; i++) {
    re[i] = x[i];
  }
  _fft(re, im);
  var power = 0.0;
  for (var k = 0; k <= n ~/ 2; k++) {
    final hz = k * sampleRate / n;
    if (hz >= low && hz <= high) power += re[k] * re[k] + im[k] * im[k];
  }
  return power;
}

double decibels(double ratio) => 10 * log(ratio) / ln10;

/// numpy's `hanning`: symmetric, zero at both ends.
List<double> _hann(int n) => [
  for (var i = 0; i < n; i++) 0.5 - 0.5 * cos(2 * pi * i / (n - 1)),
];

/// numpy's `percentile`, interpolating linearly between ranks.
double _percentile(List<double> values, double percent) {
  final sorted = [...values]..sort();
  final rank = (sorted.length - 1) * percent / 100;
  final low = rank.floor();
  final high = min(low + 1, sorted.length - 1);
  return sorted[low] + (sorted[high] - sorted[low]) * (rank - low);
}

/// The power of bin [k] of [frame]'s discrete Fourier transform.
double _goertzel(Float64List frame, int k) {
  final w = 2 * pi * k / frame.length;
  final c = 2 * cos(w);
  var s1 = 0.0;
  var s2 = 0.0;
  for (final v in frame) {
    final s = v + c * s1 - s2;
    s2 = s1;
    s1 = s;
  }
  return s1 * s1 + s2 * s2 - c * s1 * s2;
}

/// An in-place radix-2 FFT of a power-of-two length.
void _fft(Float64List re, Float64List im) {
  final n = re.length;
  for (var i = 1, j = 0; i < n; i++) {
    var bit = n >> 1;
    for (; j & bit != 0; bit >>= 1) {
      j ^= bit;
    }
    j ^= bit;
    if (i < j) {
      final r = re[i];
      re[i] = re[j];
      re[j] = r;
      final m = im[i];
      im[i] = im[j];
      im[j] = m;
    }
  }
  for (var size = 2; size <= n; size <<= 1) {
    final angle = -2 * pi / size;
    for (var m = 0; m < size ~/ 2; m++) {
      final wr = cos(angle * m);
      final wi = sin(angle * m);
      for (var start = 0; start < n; start += size) {
        final a = start + m;
        final b = a + size ~/ 2;
        final tr = re[b] * wr - im[b] * wi;
        final ti = re[b] * wi + im[b] * wr;
        re[b] = re[a] - tr;
        im[b] = im[a] - ti;
        re[a] += tr;
        im[a] += ti;
      }
    }
  }
}
