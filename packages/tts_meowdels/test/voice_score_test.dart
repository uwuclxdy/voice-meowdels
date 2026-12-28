import 'dart:convert';
import 'dart:io';
import 'dart:isolate';

import 'package:test/test.dart';

import '../tool/trial.dart';

/// How well the voice says words it never saw, scored by `tool/measure.py`:
/// no change may say them worse.
void main() {
  List<String> measure(List<String> args) {
    final result = Process.runSync('python3', [
      '-B',
      'tool/measure.py',
      ...args,
    ]);
    expect(result.exitCode, 0, reason: '${result.stderr}');
    return const LineSplitter().convert('${result.stdout}');
  }

  /// The share of [set]'s words said right, and the share of wrong phones.
  ({double right, double phoneError}) score(String set, List<String> readings) {
    final dir = Directory.systemTemp.createTempSync('tts-meowdels-voice-');
    addTearDown(() => dir.deleteSync(recursive: true));
    final file = File('${dir.path}/said.tsv')
      ..writeAsStringSync(readings.map((r) => '$r\n').join());
    final result = jsonDecode(
      measure(['score', set, file.path]).single,
    ) as Map<String, Object?>;
    return (
      right: result['right']! as double,
      phoneError: result['phone_error']! as double,
    );
  }

  test('the words agents write', () {
    final words = measure(['words', 'agent']);
    expect(words, hasLength(319));
    double right({required bool beforeScoring}) {
      final voice = trialVoice(beforeScoring: beforeScoring);
      return score('agent', [for (final w in words) reading(voice, w)]).right;
    }

    // 293 of them, the score the voice was accepted on.
    expect(right(beforeScoring: true), greaterThanOrEqualTo(293 / 319));
    expect(right(beforeScoring: false), greaterThanOrEqualTo(293 / 319));
  });

  test('dictionary words taken out of its lexicon', () async {
    final words = measure(['words', 'test']);
    expect(words, hasLength(3500));
    const workers = 4;
    final parts = await Future.wait([
      for (var part = 0; part < workers; part++)
        Isolate.run(() {
          final voice = trialVoice(without: words.toSet());
          return [
            for (var i = part; i < words.length; i += workers)
              reading(voice, words[i]),
          ];
        }),
    ]);
    final (:right, :phoneError) = score(
      'test',
      parts.expand((p) => p).toList(),
    );
    expect(right, greaterThanOrEqualTo(0.684));
    expect(phoneError, lessThanOrEqualTo(0.0874));
  }, timeout: const Timeout(Duration(minutes: 15)));
}
