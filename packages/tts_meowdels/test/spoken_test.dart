import 'dart:math';
import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:tts_meowdels/kokoro.dart';
import 'package:tts_meowdels/src/kokoro_times.dart';
import 'package:tts_meowdels/tts_meowdels.dart';

import '../tool/trial.dart';

void main() {
  late Voice voice;
  setUpAll(() => voice = Voice.load(voiceFiles));

  /// The stretch of [text] lit for each word the voice says.
  List<Stretch> stretchesOf(String text) => spokenStretches(text, [
    for (final w in voice.read(text).words) w.word,
  ], voice.wordsOf);

  /// [text]'s said words with the stretch of [text] each is lit in.
  List<(String, String)> lit(String text) {
    final words = [for (final w in voice.read(text).words) w.word];
    final stretches = stretchesOf(text);
    return [
      for (final (i, s) in stretches.indexed)
        (words[i], text.substring(s.start, s.end)),
    ];
  }

  /// The shown runs lit, in order, each once.
  List<String> runs(String text) {
    final out = <String>[];
    for (final (_, run) in lit(text)) {
      if (out.isEmpty || out.last != run) out.add(run);
    }
    return out;
  }

  /// No stretch starts before the one before it.
  void forwardOnly(String text) {
    final stretches = stretchesOf(text);
    for (var i = 1; i < stretches.length; i++) {
      expect(
        stretches[i].start,
        greaterThanOrEqualTo(stretches[i - 1].start),
        reason: '$text: word $i',
      );
      if (stretches[i].start != stretches[i - 1].start) {
        expect(
          stretches[i].start,
          greaterThanOrEqualTo(stretches[i - 1].end),
          reason: '$text: word $i',
        );
      }
    }
  }

  group(
    'a written run said otherwise is lit as one run for all its words:',
    () {
      test('a path, said as its last part', () {
        const text = 'kubectl says check /etc/nginx/nginx.conf now.';
        expect(runs(text), [
          'kubectl',
          'says',
          'check',
          '/etc/nginx/nginx.conf',
          'now.',
        ]);
        expect([
          for (final (word, run) in lit(text))
            if (run == '/etc/nginx/nginx.conf') word,
        ], hasLength(greaterThanOrEqualTo(3)));
      });

      test('a URL', () {
        const text =
            'See https://github.com/k2-fsa/sherpa-onnx/issues/3754 for it.';
        final shown = runs(text);
        expect(shown.first, 'See');
        expect(
          shown,
          contains('https://github.com/k2-fsa/sherpa-onnx/issues/3754'),
        );
        expect(shown.sublist(shown.length - 2), ['for', 'it.']);
      });

      test('a hash, a number and a date', () {
        expect(runs('CI passed on commit 3114fda today.'), [
          'CI',
          'passed',
          'on',
          'commit',
          '3114fda',
          'today.',
        ]);
        expect(runs('148 tests passed and 2 failed.'), [
          '148',
          'tests',
          'passed',
          'and',
          '2',
          'failed.',
        ]);
        expect(runs('It shipped on 2026-12-14 at 14:32.'), [
          'It',
          'shipped',
          'on',
          '2026-12-14',
          'at',
          '14:32.',
        ]);
      });

      test('a code fence, its language left out', () {
        const text = 'Run this:\n```bash\nflutter test\n```\nthen tell me.';
        final shown = runs(text);
        expect(shown, isNot(contains('```bash')));
        expect(shown, containsAllInOrder(['Run', 'flutter', 'test', 'then']));
      });

      test('a table row, its bars left out', () {
        const text = '| task | state |\n|---|---|\n| build | green |';
        expect(runs(text), ['task', 'state', 'build', 'green']);
      });

      test('words the voice joins, an amount and camelCase', () {
        expect(runs(r'It costs $20/month now.'), [
          'It',
          'costs',
          r'$20/month',
          'now.',
        ]);
        expect(runs('The reviewer says setUserId() never checks.'), [
          'The',
          'reviewer',
          'says',
          'setUserId()',
          'never',
          'checks.',
        ]);
      });
    },
  );

  test('the lit stretch never goes back, over the sample texts', () {
    _callTexts.forEach(forwardOnly);
  });

  test('every run holding a word is lit, but what the voice leaves out', () {
    const text =
        'The deploy of acme v0.6.8 failed at 14:32 with exit code 137.';
    expect(runs(text), [
      'The',
      'deploy',
      'of',
      'acme',
      'v0.6.8',
      'failed',
      'at',
      '14:32',
      'with',
      'exit',
      'code',
      '137.',
    ]);
  });

  test("a run whose letters match its neighbour's lights in its own turn, "
      'whatever the punctuation between them', () {
    /// Where the stretch lit for each word said starts.
    List<int> starts(String text) => [
      for (final stretch in stretchesOf(text)) stretch.start,
    ];

    expect(starts('I think that that change broke it.'), [
      0,
      2,
      8,
      13,
      18,
      25,
      31,
    ]);
    expect(starts('It had had no effect.'), [0, 3, 7, 11, 14]);
    expect(starts('Run it again, again and again.'), [0, 4, 7, 14, 20, 24]);
    expect(starts('The the build passed.'), [0, 4, 8, 14]);
    expect(starts('Go. Go! Go, go?'), [0, 4, 8, 12]);
    expect(starts('It said "done" -- done.'), [0, 3, 8, 18]);
    // One run said as several words stays one run beside a neighbour that
    // says one of them.
    expect(starts('The reviewer says setUserId set it.'), [
      0,
      4,
      13,
      18,
      18,
      18,
      28,
      32,
    ]);
    expect(starts('Check /etc/nginx/nginx.conf, conf files too.'), [
      0,
      6,
      6,
      6,
      29,
      34,
      40,
    ]);
    expect(starts('Push it to main/main now.'), [0, 5, 8, 11, 11, 11, 21]);
  });

  test('a run lights in its own turn and from its first word said, also when '
      'it has no letters, its letters differ from what is said, or it is said '
      'as several words', () {
    /// Where the stretch lit for each word said starts.
    List<int> starts(String text) => [
      for (final stretch in stretchesOf(text)) stretch.start,
    ];

    // No letters: "eight thousand eighty", twice.
    expect(starts('Ports 8080 8080 and 9090 both answer.'), [
      0,
      6, 6, 6, //
      11, 11, 11,
      16,
      20, 20, 20,
      25,
      30,
    ]);
    expect(starts('2 2 retries were enough.'), [0, 2, 4, 12, 17]);
    // Letters that are not what is said: "milliseconds", "third".
    expect(starts('It took 812 ms ms in total.'), [
      0,
      3,
      8, 8, 8, //
      12,
      15,
      18,
      21,
    ]);
    expect(starts('It shipped January 3rd, 3rd, then again.'), [
      0,
      3,
      11,
      19,
      24,
      29,
      34,
    ]);
    expect(starts('It used 18.4 GB, gb of memory.'), [
      0,
      3,
      8, 8, 8, //
      13,
      17,
      20,
      23,
    ]);
    // Said as several words: each copy from its first.
    expect(starts('Run acme-cli acme-cli now.'), [0, 4, 4, 13, 13, 22]);
    expect(starts('The reviewer says setUserId() setUserId() never checks.'), [
      0,
      4,
      13,
      18,
      18,
      18,
      30,
      30,
      30,
      42,
      48,
    ]);
    expect(starts('CI passed on 3114fda 3114fda today.'), [
      0,
      3,
      10,
      ...List.filled(7, 13),
      ...List.filled(7, 21),
      29,
    ]);
  });

  test("the voice's words of a text are those it reads, up to a cut", () {
    final cutShort = List.filled(400, 'The build passed again.').join(' ');
    for (final text in [..._callTexts, cutShort]) {
      final reading = voice.reading(text);
      final said = [
        for (final w in reading.words.take(reading.cut ?? reading.words.length))
          w.word,
      ];
      final words = voice.wordsOf(text);
      expect(
        reading.cut == null ? words : words.take(said.length),
        said,
        reason: text,
      );
    }
    // Four words a sentence, past the cut too.
    expect(voice.wordsOf(cutShort).length, 400 * 4);
  });

  test('every run of the sample texts, written twice, lights each copy in its '
      'own turn', () {
    final run = RegExp(r'\S+');
    for (final text in _callTexts) {
      for (final m in run.allMatches(text)) {
        for (final between in [' ', ', ']) {
          final copy = m.end + between.length;
          final doubled =
              '${text.substring(0, m.end)}$between${m[0]}'
              '${text.substring(m.end)}';
          final lit = stretchesOf(doubled).toSet();
          final firstEnd = m.end + (between == ' ' ? 0 : 1);
          final copyEnd = copy + m[0]!.length;
          expect(
            lit,
            containsAll(<Stretch>[
              (start: m.start, end: firstEnd),
              (start: copy, end: copyEnd),
            ]),
            reason: doubled,
          );
        }
      }
    }
  });

  group('a text cut short:', () {
    test('its "and so on" lights nothing and says when it starts', () {
      final text = List.filled(400, 'The build passed again.').join(' ');
      final reading = voice.reading(text);
      expect(reading.cut, isNotNull);
      final phonemes = reading.passes.fold<int>(0, (n, p) => n + p.length);
      // A made-up render: each phoneme 2.4 ms after the last.
      final speech = KokoroSpeech(
        samples: Float32List(phonemes * 60),
        sampleRate: 24000,
        starts: [for (var i = 0; i < phonemes; i++) i * 60],
      );

      final track = spokenTrack(text, reading, speech, voice.wordsOf);

      final cut = track.cut!;
      expect(
        cut,
        Duration(
          milliseconds: speech.ms(speech.starts[reading.starts[reading.cut!]]),
        ),
      );
      // The last stretch lit starts before the cut and ends in the text.
      expect(track.words.last.$2, lessThan(cut));
      expect(track.words.last.$1.end, lessThanOrEqualTo(text.length));
      expect(track.stretchAt(cut), isNull);
    });
  });

  group('Track.stretchAt:', () {
    const first = (start: 0, end: 4);
    const second = (start: 5, end: 7);
    const third = (start: 8, end: 12);
    final track = Track(
      words: const [
        (first, Duration(milliseconds: 300)),
        (second, Duration(milliseconds: 600)),
        (third, Duration(milliseconds: 900)),
      ],
      cut: null,
      loudness: Uint8List(0),
    );

    test('is null before the first word', () {
      expect(track.stretchAt(Duration.zero), isNull);
      expect(track.stretchAt(const Duration(milliseconds: 299)), isNull);
    });

    test('is the last stretch whose start has been heard', () {
      expect(track.stretchAt(const Duration(milliseconds: 300)), first);
      expect(track.stretchAt(const Duration(milliseconds: 450)), first);
      expect(track.stretchAt(const Duration(milliseconds: 599)), first);
      expect(track.stretchAt(const Duration(milliseconds: 600)), second);
      expect(track.stretchAt(const Duration(milliseconds: 899)), second);
      expect(track.stretchAt(const Duration(milliseconds: 900)), third);
      expect(track.stretchAt(const Duration(seconds: 10)), third);
    });

    test('is null for a track without words', () {
      final empty = Track(words: [], cut: null, loudness: Uint8List(0));
      expect(empty.stretchAt(const Duration(seconds: 1)), isNull);
    });

    test('is null from cut on', () {
      final cut = Track(
        words: const [
          (first, Duration(milliseconds: 300)),
          (second, Duration(milliseconds: 600)),
          (third, Duration(milliseconds: 900)),
        ],
        cut: const Duration(milliseconds: 1400),
        loudness: Uint8List(0),
      );
      expect(cut.stretchAt(const Duration(milliseconds: 1300)), third);
      expect(cut.stretchAt(const Duration(milliseconds: 1400)), isNull);
      expect(cut.stretchAt(const Duration(seconds: 5)), isNull);
    });

    test('shows the word said when its start is already past', () {
      // Twelve runs, a stretch every 300 ms from 300 ms: at 2400 ms the
      // eighth run is said, the ninth starts at 2700 ms.
      final words = [
        for (var i = 0; i < 12; i++)
          (
            (start: i * 5, end: i * 5 + 3),
            Duration(milliseconds: 300 + i * 300),
          ),
      ];
      final track = Track(words: words, cut: null, loudness: Uint8List(0));
      expect(track.stretchAt(const Duration(milliseconds: 2400)), words[7].$1);
      expect(track.stretchAt(const Duration(milliseconds: 100)), isNull);
    });
  });

  test('Track.loudnessAt reads the loudness frames at the moment', () {
    final frames = Uint8List.fromList([0, 100, 200, 255]);
    final track = Track(words: const [], cut: null, loudness: frames);
    expect(
      track.loudnessAt(const Duration(milliseconds: 20)),
      loudnessAt(frames, 20),
    );
  });

  test("the system voice's reported range lights the runs it touches", () {
    const text = 'Restart /etc/nginx/nginx.conf now.';
    expect(stretchAround(text, 12, 17), (start: 8, end: 29));
    expect(stretchAround(text, 0, 7), (start: 0, end: 7));
  });

  group("sherpa-onnx's pause shortening, done by the package:", () {
    test('a pause over 0.2 s keeps a fifth, a shorter one stays, and each '
        'mark lands where its sample went', () {
      // 0.1 s of sound, a 1 s pause, 0.1 s of sound, a 0.15 s pause, 0.1 s.
      final audio = Float32List.fromList([
        ...List.filled(2400, 0.5),
        ...List.filled(24000, 0),
        ...List.filled(2400, 0.5),
        ...List.filled(3600, 0),
        ...List.filled(2400, 0.5),
      ]);

      final (:samples, :at) = shortenPauses(audio, [
        0,
        2400,
        2400 + 4800,
        2400 + 20000,
        26400,
        28800 + 3600,
      ], 24000);

      expect(samples.length, audio.length - 24000 + 4800);
      expect(at, [0, 2400, 7200, 7200, 7200, 7200 + 2400 + 3600]);
    });

    test('the same pauses wherever the samples lie and wherever a pause '
        'starts: 0.01 is quiet, anything past it sound', () {
      List<double> run(int n, double Function(int i) sample) => [
        for (var i = 0; i < n; i++) sample(i),
      ];
      final audio = [
        ...run(2401, (_) => 0.5),
        // A pause of 5003 samples keeps 5003 * 0.2 as a float32: 1000.
        ...run(5003, (i) => const [0.01, -0.01, 0.0][i % 3]),
        ...run(3, (_) => 0.0100001),
        // 4799 samples are no pause, and neither are 4800 at the end.
        ...run(4799, (_) => 0.0),
        ...run(2, (_) => -0.7),
        ...run(4800, (_) => 0.005),
      ];
      for (var offset = 0; offset < 4; offset++) {
        final buffer = Float32List(audio.length + 8)..setAll(offset, audio);
        final (:samples, :at) = shortenPauses(
          Float32List.sublistView(buffer, offset, offset + audio.length),
          [0, 2401, 2401 + 2000, 2401 + 500, 7404, 7407],
          24000,
        );

        expect(samples.length, 2401 + 1000 + 3 + 4799 + 2 + 4800);
        expect(at, [0, 2401, 3401, 2901, 3401, 3404], reason: '$offset');
        expect(
          samples.sublist(3399, 3405),
          Float32List.fromList([0, 0.01, 0.0100001, 0.0100001, 0.0100001, 0]),
          reason: '$offset',
        );
      }
    });

    test("the parts are joined over the model's output, each sample where a "
        'copy would have it', () {
      // Two parts of sound, each a pad, a phoneme of 2 frames and a pad.
      List<double> part(int from) => [
        kokoroTimesMark,
        3,
        1,
        2,
        1,
        for (var i = 0; i < 4 * kokoroFrameSamples; i++) 0.5 + (from + i) / 1e5,
      ];
      final output = Float32List.fromList([...part(0), ...part(5000)]);
      final joined = Float32List.fromList([
        ...part(0).skip(5),
        ...part(5000).skip(5),
      ]);

      final speech = kokoroTimes(
        kokoroParts(output),
        phonemes: 2,
        sampleRate: 24000,
        over: output,
      );

      expect(speech.samples, joined);
      // Each phoneme starts after its part's one-frame pad.
      expect(speech.starts, [600, 2400 + 600]);
      // No copy: the joined audio is the output's own start.
      speech.samples[0] = 9;
      expect(output[0], 9);
    });

    test("the model's output parts are read whole, and a model without "
        'durations fails', () {
      final part = <double>[
        kokoroTimesMark,
        3,
        1,
        2,
        1,
        ...List.filled(4 * kokoroFrameSamples, 0.1),
      ];
      final parts = kokoroParts(Float32List.fromList([...part, ...part]));
      expect(parts, hasLength(2));
      expect(parts.first.frames, [1, 2, 1]);

      expect(
        () => kokoroParts(Float32List.fromList(List.filled(2400, 0.1))),
        throwsFormatException,
      );
      expect(
        () => kokoroParts(Float32List.fromList(part.sublist(0, 100))),
        throwsFormatException,
      );
    });
  });

  group('the loudness the light and the bars follow:', () {
    /// [seconds] of a 200 Hz tone at [level], as 24 kHz samples.
    List<double> tone(double seconds, double level) => [
      for (var i = 0; i < seconds * 24000; i++)
        level * sin(2 * pi * 200 * i / 24000),
    ];

    test('a pause falls to nothing, and loud and quiet words differ', () {
      final frames = loudnessFrames(
        Float32List.fromList([
          ...tone(0.3, 0.3),
          ...tone(0.3, 0),
          ...tone(0.3, 0.03),
        ]),
        24000,
      );
      final loud = loudnessAt(frames, 150);
      final pause = loudnessAt(frames, 450);
      final quiet = loudnessAt(frames, 750);
      expect(pause, 0);
      expect(loud - quiet, greaterThan(0.3));
      expect(quiet, greaterThan(0.1));
    });

    test('it follows the audio heard within 80 ms, either way', () {
      final frames = loudnessFrames(
        Float32List.fromList([...tone(0.5, 0), ...tone(0.5, 0.3)]),
        24000,
      );
      final top = loudnessAt(frames, 900);
      // Half way up within 80 ms of the onset, and down after the end.
      expect(loudnessAt(frames, 500 + 80), greaterThan(top / 2));
      expect(loudnessAt(frames, 500 - 80), lessThan(top / 2));
    });
  });
}

const _callTexts = [
  'acme-cli is done. build_runner passed, but design_kit needs you.',
  'kubectl says the pod is in CrashLoopBackOff, check /etc/nginx/nginx.conf.',
  'PR #148 is green and ready to merge. CI passed on commit 3114fda.',
  'The deploy of acme v0.6.8 failed at 14:32 with exit code 137.',
  'The migration finished in 12 minutes. 3,482 rows moved, 0 lost.',
  'The reviewer marked one blocker: setUserId() never checks for null.',
  'Release notes for 2.1.0 are drafted. They go live at 5pm.',
  'Nginx returns a 502 on localhost:80',
];
