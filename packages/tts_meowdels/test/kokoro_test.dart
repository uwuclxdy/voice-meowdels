import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:sherpa_onnx/sherpa_onnx.dart' as sherpa;
import 'package:test/test.dart';
import 'package:tts_meowdels/kokoro.dart';
import 'package:tts_meowdels/src/kokoro_times.dart';
import 'package:tts_meowdels/tts_meowdels.dart';

import '../tool/host.dart';
import '../tool/trial.dart';

const String _text = 'Kokoro. This is how the voice sounds.';

Matcher speakerError(SpeakKind kind) =>
    isA<SpeakException>().having((e) => e.kind, 'kind', kind);

void main() {
  final model = findModel();
  final noModel = model == null
      ? 'no model at $modelPath (set TTS_MEOWDELS_MODEL)'
      : null;
  late Speaker speaker;
  late Directory dir;

  setUpAll(() async {
    speaker = await Speaker.spawn();
  });
  tearDownAll(() => speaker.close());

  setUp(() {
    dir = Directory.systemTemp.createTempSync('tts-meowdels-kokoro-');
    addTearDown(() => dir.deleteSync(recursive: true));
  });

  Future<Speech> say(
    String text, {
    String? words,
    int voiceId = 0,
    double speed = 1,
    String out = 'speech.wav',
  }) => speaker.speak(
    text,
    model: model!,
    words: words ?? voiceFiles,
    voiceId: voiceId,
    speed: speed,
    out: '${dir.path}/$out',
  );

  /// The WAV header's sample rate, little-endian at byte 24.
  int sampleRate(String path) {
    final bytes = File(path).readAsBytesSync();
    return ByteData.sublistView(bytes).getUint32(24, Endian.little);
  }

  /// Runs `tool/speak.dart` with [input] on stdin and [args] after its name.
  ProcessResult speakTool(String input, List<String> args) =>
      Process.runSync('bash', [
        '-c',
        r'printf %s "$1" | "$0" run tool/speak.dart "${@:2}"',
        Platform.resolvedExecutable,
        input,
        ...args,
      ]);

  /// The failure [call] throws, failing when it returns a speech instead.
  Future<SpeakException> failure(Future<Speech> call) async {
    try {
      await call;
    } on SpeakException catch (e) {
      return e;
    }
    fail('the call should have failed');
  }

  /// A folder of symlinks to the model's files and the word data's files.
  String bothFolders(String name) {
    final path = '${dir.path}/$name';
    Directory(path).createSync();
    for (final file in ['model.w8.onnx', 'voices.bin', 'tokens.txt']) {
      Link('$path/$file')
          .createSync('${Directory(model!).absolute.path}/$file');
    }
    final data = Directory(voiceFiles).absolute.path;
    for (final file in ['lexicon.bin', 'g2p.bin', 'names.tsv', 'shapes.txt']) {
      Link('$path/$file').createSync('$data/$file');
    }
    return path;
  }

  test(
    'renders a text to a 24 kHz WAV in the requested voice and speed',
    () async {
      final first = await say(_text, out: 'a.wav');
      final faster = await say(_text, speed: 2, out: 'b.wav');
      final other = await say(_text, voiceId: 10, out: 'c.wav');
      final again = await say(_text, out: 'd.wav');

      expect(
        String.fromCharCodes(
          File('${dir.path}/a.wav').readAsBytesSync().take(4),
        ),
        'RIFF',
      );
      expect(sampleRate('${dir.path}/a.wav'), 24000);
      expect(first.length, greaterThan(Duration.zero));
      // Twice the speed reads the same text in about half the time.
      expect(
        faster.length.inMicroseconds / first.length.inMicroseconds,
        inInclusiveRange(0.4, 0.65),
      );
      // A voice reads a text in the same time on every render, within a few
      // ms; voices 0 and 10 differ by 120-128 ms here (measured 2026-12-10).
      final length = first.length.inMilliseconds;
      expect(
        (again.length.inMilliseconds - length).abs(),
        lessThanOrEqualTo(20),
      );
      expect(
        (other.length.inMilliseconds - length).abs(),
        greaterThanOrEqualTo(60),
      );
    },
    skip: noModel,
  );

  test('reads words no dictionary holds, as developers write them', () async {
    // The same sentence, its identifiers swapped for dictionary words of
    // the same length: a reader that skips the identifiers renders far
    // less.
    final named = await say(
      'acme-cli says build_runner finished on widget_kit.',
      out: 'a.wav',
    );
    final plain = await say(
      'the phone says that build finished on the server.',
      out: 'b.wav',
    );

    expect(
      named.length.inMicroseconds / plain.length.inMicroseconds,
      greaterThan(0.8),
    );
  }, skip: noModel);

  test('the tool that shows a reading renders it for whoever adds a name', () {
    final out = '${dir.path}/name.wav';
    final spoken = speakTool('kubectl', ['--wav=$out']);
    expect(spoken.exitCode, 0, reason: '${spoken.stderr}');
    expect(sampleRate(out), 24000);
    // A word takes over a third of a second: 2 bytes a sample.
    expect(File(out).lengthSync(), greaterThan(24000 * 2 ~/ 3));
  }, skip: noModel);

  test('the tool that shows a reading refuses what is not one word', () {
    final refused = speakTool('R5', []);
    expect(refused.exitCode, 64);
    expect(
      refused.stderr,
      'error: not one word of letters: "R5"; add --texts for a text\n',
    );
  });

  test("the model hands over each token's duration ahead of its audio, which "
      'they add up to', () {
    sherpa.initBindings(hostLibrary());
    final tts = sherpa.OfflineTts(kokoroConfig(model!));
    addTearDown(tts.free);
    final voice = Voice.load(voiceFiles);
    const text =
        'The deploy of acme v0.6.8 failed at 14:32 with exit code 137. '
        'Should I roll it back?';
    final passes = voice.codepoints(text);

    final output = tts
        .generateWithConfig(
          text: '',
          config: sherpa.OfflineTtsGenerationConfig(
            silenceScale: 1,
            phonemeCodepoints: passes,
          ),
        )
        .samples;

    final parts = kokoroParts(output);
    expect(parts, hasLength(greaterThanOrEqualTo(passes.length)));
    // Each part's tokens: a pad, its phonemes, a pad.
    expect(
      parts.fold<int>(0, (sum, part) => sum + part.frames.length - 2),
      passes.fold<int>(0, (sum, pass) => sum + pass.length),
    );
    for (final part in parts) {
      expect(
        part.audio.length,
        kokoroFrameSamples * part.frames.reduce((a, b) => a + b),
      );
    }
  }, skip: noModel);

  test('a render hands its audio back before its track, and a render asked '
      'for meanwhile before that track', () async {
    final events = <String>[];
    Future<Track> ask(String name, String text, String out) async {
      final speech = await say(text, out: out);
      events.add('$name audio');
      final track = await speech.track;
      events.add('$name track');
      return track;
    }

    final long = ask(
      'a',
      'The deploy of acme v0.6.8 failed at 14:32 with exit code 137, '
          'and the rollback is waiting for you.',
      'a.wav',
    );
    // Sent while the first renders: it renders before the first's track.
    await Future<void>.delayed(const Duration(milliseconds: 100));
    final short = ask('b', 'Done.', 'b.wav');
    final tracks = await Future.wait([long, short]);

    expect(events, ['a audio', 'b audio', 'a track', 'b track']);
    expect(tracks[0].words, isNotEmpty);
    expect(tracks[0].loudness, isA<Uint8List>());
    expect(tracks[0].cut, isNull);
    expect(tracks[1].words, isNotEmpty);
  }, skip: noModel);

  test('a render says when each stretch of the text is said, from the '
      "model's own durations", () async {
    const text = 'This is how the voice sounds.';
    final normal = await say(text, out: 'a.wav');
    final track = await normal.track;
    final fast = await say(text, speed: 2, out: 'b.wav');
    final fastTrack = await fast.track;

    expect(
      [
        for (final (stretch, _) in track.words)
          text.substring(stretch.start, stretch.end),
      ],
      ['This', 'is', 'how', 'the', 'voice', 'sounds.'],
    );
    final starts = [for (final (_, start) in track.words) start];
    // Kokoro's pad and the first word's onset come first.
    expect(starts.first, greaterThan(Duration.zero));
    for (var i = 1; i < starts.length; i++) {
      expect(starts[i], greaterThan(starts[i - 1]), reason: '$starts');
    }
    expect(starts.last, lessThan(normal.length));
    expect(track.cut, isNull);
    // At twice the speed the model gives each token half the frames.
    final fastStarts = [
      for (final (_, start) in fastTrack.words) start.inMicroseconds,
    ];
    expect(
      fastStarts.last / starts.last.inMicroseconds,
      inInclusiveRange(0.4, 0.6),
    );
    // Ten ms a frame of loudness.
    expect(
      track.loudness.length,
      closeTo(normal.length.inMilliseconds / 10, 1),
    );
    // The stretch lit at a word's start is that word's, and none before
    // the first word or past the text.
    expect(track.stretchAt(starts[2]), track.words[2].$1);
    expect(
      track.stretchAt(starts.first - const Duration(milliseconds: 1)),
      isNull,
    );
    expect(track.stretchAt(normal.length), track.words.last.$1);
    expect(
      track.loudnessAt(const Duration(milliseconds: 500)),
      inInclusiveRange(0, 1),
    );
  }, skip: noModel);

  test(
    'a text of 1,000 characters renders and its track holds every word',
    () async {
      final text = File('tool/call_texts.txt')
          .readAsLinesSync()
          .join(' ')
          .substring(0, 1000);
      final speech = await say(text, out: 'a.wav');
      final track = await speech.track;

      expect(speech.length, greaterThan(Duration.zero));
      expect(speech.length, lessThan(const Duration(minutes: 3)));
      expect(track.words, isNotEmpty);
      expect(track.words.first.$1.start, 0);
      expect(track.words.last.$2, lessThan(speech.length));
      expect(track.cut, isNull);
      expect(
        track.loudness.length,
        closeTo(speech.length.inMilliseconds / 10, 1),
      );
      expect(File('${dir.path}/a.wav').lengthSync(), greaterThan(0));
      expect(track.stretchAt(track.words.first.$2), track.words.first.$1);
    },
    skip: noModel,
    timeout: const Timeout(Duration(minutes: 10)),
  );

  test('sherpa-onnx prints no text it reads', () {
    expect(kokoroConfig(model ?? modelPath).model.debug, isFalse);
  });

  test('words left out are read from the model folder', () async {
    final both = bothFolders('both');
    final speech = await speaker.speak(
      'Kokoro.',
      model: both,
      out: '${dir.path}/a.wav',
    );
    expect(speech.length, greaterThan(Duration.zero));
    expect(File('${dir.path}/a.wav').existsSync(), isTrue);
  }, skip: noModel);

  test(
    'a changed folder is read again and a failed folder leaves the loaded '
    'one in place',
    () async {
      final data = Directory(voiceFiles).absolute.path;
      final words = '${dir.path}/words';
      Directory(words).createSync();
      for (final file in [
        'lexicon.bin',
        'g2p.bin',
        'names.tsv',
        'shapes.txt',
      ]) {
        File('$data/$file').copySync('$words/$file');
      }
      // In this folder zebra is read as "cat": a shorter word, less audio.
      final names = File('$words/names.tsv');
      names.writeAsStringSync('${names.readAsStringSync()}zebra\t= cat\n');
      final normal = await say('zebra.', out: 'a.wav');
      final changed = await say('zebra.', words: words, out: 'b.wav');
      expect(
        (normal.length - changed.length).abs(),
        greaterThan(const Duration(milliseconds: 100)),
      );
      // The same folders stay loaded, even after the file changes.
      names.writeAsStringSync(
        names.readAsStringSync().replaceFirst('zebra\t= cat\n', ''),
      );
      final kept = await say('zebra.', words: words, out: 'c.wav');
      expect(
        (kept.length - changed.length).abs(),
        lessThanOrEqualTo(const Duration(milliseconds: 20)),
      );
      // A changed model folder reads both folders again.
      final otherModel = bothFolders('other-model');
      final reloaded = await speaker.speak(
        'zebra.',
        model: otherModel,
        words: words,
        out: '${dir.path}/d.wav',
      );
      expect(
        (reloaded.length - normal.length).abs(),
        lessThanOrEqualTo(const Duration(milliseconds: 20)),
      );
      // A folder that fails to load leaves the loaded pair in place.
      await expectLater(
        speaker.speak(
          'zebra?',
          model: otherModel,
          words: '${dir.path}/no-words',
          out: '${dir.path}/e.wav',
        ),
        throwsA(speakerError(SpeakKind.words)),
      );
      final again = await speaker.speak(
        'zebra.',
        model: otherModel,
        words: words,
        out: '${dir.path}/f.wav',
      );
      expect(
        (again.length - reloaded.length).abs(),
        lessThanOrEqualTo(const Duration(milliseconds: 20)),
      );
    },
    skip: noModel,
    timeout: const Timeout(Duration(minutes: 5)),
  );

  test('a model that cannot load fails with model and leaves the loaded one '
      'rendering', () async {
    final good = await say(_text, out: 'a.wav');
    final missing = '${dir.path}/missing';
    final missingError = await failure(
      speaker.speak(
        'zebra?',
        model: missing,
        words: voiceFiles,
        out: '${dir.path}/b.wav',
      ),
    );
    expect(missingError.kind, SpeakKind.model);
    expect(File('${dir.path}/b.wav').existsSync(), isFalse);
    final again = await say(_text, out: 'c.wav');
    expect(
      (again.length - good.length).abs(),
      lessThanOrEqualTo(const Duration(milliseconds: 20)),
    );
    // The model is looked at before the words.
    await expectLater(
      speaker.speak(
        'zebra?',
        model: missing,
        words: '${dir.path}/no-words',
        out: '${dir.path}/d.wav',
      ),
      throwsA(speakerError(SpeakKind.model)),
    );
    // A model file that does not load is a model failure too.
    final broken = '${dir.path}/broken';
    Directory(broken).createSync();
    File('$broken/model.w8.onnx').writeAsStringSync('');
    for (final file in ['voices.bin', 'tokens.txt']) {
      Link('$broken/$file')
          .createSync('${Directory(model!).absolute.path}/$file');
    }
    await expectLater(
      speaker.speak(
        'zebra?',
        model: broken,
        words: voiceFiles,
        out: '${dir.path}/e.wav',
      ),
      throwsA(speakerError(SpeakKind.model)),
    );
    final last = await say(_text, out: 'f.wav');
    expect(last.length, greaterThan(Duration.zero));
  }, skip: noModel);

  test('a failed text holds no piece of it in the message and the next text is '
      'spoken', () async {
    const text = 'zebra?';
    void checkLeak(SpeakException error) {
      for (final part in ['zebra', '?']) {
        expect(error.message, isNot(contains(part)));
        expect(error.toString(), isNot(contains(part)));
      }
    }

    final modelError = await failure(
      speaker.speak(
        text,
        model: '${dir.path}/missing',
        words: voiceFiles,
        out: '${dir.path}/m.wav',
      ),
    );
    expect(modelError.kind, SpeakKind.model);
    checkLeak(modelError);
    expect(
      (await say('zebra.', out: 'a.wav')).length,
      greaterThan(Duration.zero),
    );

    // Missing words after a good call with the same model.
    await say('zebra.', out: 'b.wav');
    final wordsError = await failure(
      speaker.speak(
        text,
        model: model!,
        words: '${dir.path}/no-words',
        out: '${dir.path}/w.wav',
      ),
    );
    expect(wordsError.kind, SpeakKind.words);
    checkLeak(wordsError);
    expect(
      (await say('zebra.', out: 'c.wav')).length,
      greaterThan(Duration.zero),
    );

    final outputError = await failure(
      speaker.speak(
        text,
        model: model,
        words: voiceFiles,
        out: '${dir.path}/no-folder/s.wav',
      ),
    );
    expect(outputError.kind, SpeakKind.output);
    checkLeak(outputError);
    expect(
      (await say('zebra.', out: 'd.wav')).length,
      greaterThan(Duration.zero),
    );

    final engineError = await failure(
      speaker.speak(
        text,
        model: model,
        words: voiceFiles,
        speed: -1,
        out: '${dir.path}/e.wav',
      ),
    );
    expect(engineError.kind, SpeakKind.engine);
    checkLeak(engineError);
    expect(File('${dir.path}/e.wav').existsSync(), isFalse);
    expect(
      (await say('zebra.', out: 'f.wav')).length,
      greaterThan(Duration.zero),
    );
  }, skip: noModel);

  test('an empty text fails with nothingToSay before a model loads', () async {
    for (final text in ['', ' \n']) {
      final error = await failure(
        speaker.speak(
          text,
          model: '${dir.path}/missing',
          words: voiceFiles,
          out: '${dir.path}/a.wav',
        ),
      );
      expect(error.kind, SpeakKind.nothingToSay);
      expect(error.message, isNot(contains('\n')));
      expect(File('${dir.path}/a.wav').existsSync(), isFalse);
    }
  });

  test(
    'a text without a word fails with nothingToSay, its marks in no message',
    () async {
      for (final text in ['...', '\u{1F389}\u{1F389}', '—']) {
        final error = await failure(say(text, out: 'a.wav'));
        expect(error.kind, SpeakKind.nothingToSay, reason: text);
        expect(error.message, isNot(contains('.')));
        expect(error.message, isNot(contains('\u{1F389}')));
        expect(error.message, isNot(contains('—')));
        expect(File('${dir.path}/a.wav').existsSync(), isFalse);
      }
      expect(
        (await say('zebra.', out: 'b.wav')).length,
        greaterThan(Duration.zero),
      );
    },
    skip: noModel,
  );

  test('close ends a text being spoken with closed within 5 s, and a speak '
      'afterwards fails at once', () async {
    final own = await Speaker.spawn();
    addTearDown(own.close);
    final text = File('tool/call_texts.txt')
        .readAsLinesSync()
        .join(' ')
        .substring(0, 1000);
    final out = '${dir.path}/a.wav';
    final watch = Stopwatch()..start();
    final pending = own.speak(text, model: model!, words: voiceFiles, out: out);
    final failed = expectLater(
      pending,
      throwsA(speakerError(SpeakKind.closed)),
    );
    await Future<void>.delayed(const Duration(milliseconds: 200));
    await own.close();
    await failed;
    expect(watch.elapsed, lessThan(const Duration(seconds: 5)));
    final after = Stopwatch()..start();
    await expectLater(
      own.speak(
        'zebra?',
        model: model,
        words: voiceFiles,
        out: '${dir.path}/b.wav',
      ),
      throwsA(speakerError(SpeakKind.closed)),
    );
    expect(after.elapsed, lessThan(const Duration(seconds: 1)));
    expect(File(out).existsSync(), isFalse);
  }, skip: noModel);

  test('close fails a track that has not come back with closed', () async {
    final own = await Speaker.spawn();
    addTearDown(own.close);
    final text = File('tool/call_texts.txt')
        .readAsLinesSync()
        .join(' ')
        .substring(0, 1000);
    final first = own.speak(
      _text,
      model: model!,
      words: voiceFiles,
      out: '${dir.path}/a.wav',
    );
    final second = own.speak(
      text,
      model: model,
      words: voiceFiles,
      out: '${dir.path}/b.wav',
    );
    final speech = await first;
    final trackFailed = expectLater(
      speech.track,
      throwsA(speakerError(SpeakKind.closed)),
    );
    final secondFailed = expectLater(
      second,
      throwsA(speakerError(SpeakKind.closed)),
    );
    await own.close();
    await trackFailed;
    await secondFailed;
  }, skip: noModel);

  test(
    'the isolate killed from outside fails the speak and the next speak with '
    'closed',
    () async {
      final script =
          '${Directory.current.path}/test/support/speaking_child.dart';
      final packages =
          '${Directory.current.path}/.dart_tool/package_config.json';
      final child = await Process.start(Platform.resolvedExecutable, [
        '--enable-vm-service=0',
        '--disable-service-auth-codes',
        '--packages=$packages',
        script,
        dir.path,
        Directory(model!).absolute.path,
        Directory(voiceFiles).absolute.path,
      ]);
      addTearDown(child.kill);
      final errors = StringBuffer();
      child.stderr.transform(utf8.decoder).listen(errors.write);
      final output = StreamIterator(
        child.stdout.transform(utf8.decoder).transform(const LineSplitter()),
      );
      addTearDown(output.cancel);
      Future<String> nextLine() async {
        if (!await output.moveNext()) {
          fail('the child stopped early: $errors');
        }
        return output.current;
      }

      String? service;
      while (true) {
        final line = await nextLine();
        final match = RegExp(r'(http://\S+)').firstMatch(line);
        if (match != null) {
          service ??= match.group(1);
        } else if (line == 'SPEAK') {
          break;
        }
      }
      expect(service, isNotNull, reason: '$errors');
      final socket = await WebSocket.connect(
        '${service!.replaceFirst('http://', 'ws://')}ws',
      );
      addTearDown(socket.close);
      var nextId = 0;
      final pending = <int, Completer<Map<String, Object?>>>{};
      socket.listen((data) {
        final message = jsonDecode(data as String) as Map<String, Object?>;
        final id = message['id'];
        if (id is int) pending.remove(id)?.complete(message);
      });
      Future<Map<String, Object?>> call(
        String method, [
        Map<String, Object?>? params,
      ]) {
        final id = nextId++;
        final completer = Completer<Map<String, Object?>>();
        pending[id] = completer;
        socket.add(
          jsonEncode({
            'jsonrpc': '2.0',
            'id': id,
            'method': method,
            'params': ?params,
          }),
        );
        return completer.future;
      }

      final vm = await call('getVM');
      final isolates =
          ((vm['result']! as Map<String, Object?>)['isolates']!
                  as List<Object?>)
              .cast<Map<String, Object?>>();
      final target = isolates.firstWhere((i) => i['name'] == 'tts_meowdels');
      final watch = Stopwatch()..start();
      await call('kill', {'isolateId': target['id']});
      final results = <String>[];
      while (results.length < 2) {
        final line = await nextLine();
        if (line.startsWith('FAILED') || line.startsWith('AFTER')) {
          results.add(line);
        } else if (line.startsWith('SPOKE') || line.startsWith('AFTER_SPOKE')) {
          fail('the speak finished before the kill: $line');
        }
      }
      expect(watch.elapsed, lessThan(const Duration(seconds: 5)));
      expect(results[0], startsWith('FAILED closed '));
      expect(results[1], startsWith('AFTER closed '));
      expect(int.parse(results[1].split(' ').last), lessThan(1000));
    },
    skip: noModel,
  );

  test(
    'damaged model files fail with model without ending the process',
    () async {
      final script = '${Directory.current.path}/test/support/model_child.dart';
      final packages =
          '${Directory.current.path}/.dart_tool/package_config.json';
      final source = Directory(model!).absolute.path;
      final folder = '${dir.path}/model';
      Directory(folder).createSync();
      // Copies: the test writes its own model files and links none to the
      // real model's files.
      for (final name in ['model.w8.onnx', 'voices.bin', 'tokens.txt']) {
        File('$source/$name').copySync('$folder/$name');
      }
      final voices = File('$folder/voices.bin').readAsBytesSync();
      final tokens = File('$folder/tokens.txt').readAsBytesSync();
      final modelFile = File('$folder/model.w8.onnx');
      final modelLength = modelFile.lengthSync();

      // Each case starts a child process (about 1 s each) because a native
      // exit on a damaged model file cannot be caught in the test process.
      Future<void> speakFailsWithModel() async {
        final result = await Process.run(Platform.resolvedExecutable, [
          '--packages=$packages',
          script,
          folder,
          Directory(voiceFiles).absolute.path,
          '${dir.path}/out.wav',
        ]);
        expect(
          result.exitCode,
          0,
          reason:
              'the speaker process exited ${result.exitCode}: '
              '${result.stderr}',
        );
        expect((result.stdout as String).trim(), 'KIND model');
      }

      void restore() {
        File('$folder/voices.bin').writeAsBytesSync(voices);
        File('$folder/tokens.txt').writeAsBytesSync(tokens);
      }

      restore();
      File('$folder/voices.bin').writeAsBytesSync(const []);
      await speakFailsWithModel();

      restore();
      File('$folder/voices.bin').writeAsBytesSync(voices.sublist(0, 1000));
      await speakFailsWithModel();

      // A whole number of voices, fewer than the model's speaker count.
      restore();
      File('$folder/voices.bin')
          .writeAsBytesSync(voices.sublist(0, 511 * 256 * 4 * 5));
      await speakFailsWithModel();

      restore();
      final lines = const LineSplitter().convert(utf8.decode(tokens));
      File('$folder/tokens.txt')
          .writeAsStringSync('${lines.take(20).join('\n')}\n');
      await speakFailsWithModel();

      restore();
      File('$folder/tokens.txt')
          .writeAsStringSync('${utf8.decode(tokens)}a 17 extra\n');
      await speakFailsWithModel();

      // Cut the model before the sample_rate metadata sherpa-onnx reads.
      restore();
      final reader = modelFile.openSync();
      final tailStart = modelLength - 4096;
      reader.setPositionSync(tailStart);
      final tail = reader.readSync(modelLength - tailStart);
      reader.closeSync();
      final key = utf8.encode('sample_rate');
      var found = -1;
      for (var i = 0; i + key.length <= tail.length; i++) {
        var same = true;
        for (var j = 0; j < key.length; j++) {
          if (tail[i + j] != key[j]) {
            same = false;
            break;
          }
        }
        if (same) {
          found = i;
          break;
        }
      }
      expect(found, greaterThanOrEqualTo(4));
      modelFile.openSync(mode: FileMode.append)
        ..truncateSync(tailStart + found - 4)
        ..closeSync();
      await speakFailsWithModel();
    },
    skip: noModel,
    timeout: const Timeout(Duration(minutes: 3)),
  );

  test(
    'damaged word files fail with words and an added name still loads',
    () async {
      final data = Directory(voiceFiles).absolute.path;
      final lexicon = File('$data/lexicon.bin').readAsBytesSync();
      final names = File('$data/names.tsv').readAsBytesSync();
      String copy(String name) {
        final path = '${dir.path}/$name';
        Directory(path).createSync();
        for (final file in [
          'lexicon.bin',
          'g2p.bin',
          'names.tsv',
          'shapes.txt',
        ]) {
          File('$data/$file').copySync('$path/$file');
        }
        return path;
      }

      // Each broken folder makes the worker load the model again before the
      // word files are refused (about 1 s each).
      Future<void> speakFailsWithWords(String words, {String? message}) async {
        final error = await failure(
          speaker.speak(
            'zebra and the build passed.',
            model: model!,
            words: words,
            out: '${dir.path}/out.wav',
          ),
        );
        expect(error.kind, SpeakKind.words);
        expect(error.message, message ?? 'a word file is missing or is broken');
      }

      final lineCut = lexicon.indexOf(10, 200000) + 1;
      final cut = copy('line');
      File('$cut/lexicon.bin').writeAsBytesSync(lexicon.sublist(0, lineCut));
      await speakFailsWithWords(cut);

      final mid = copy('mid');
      File('$mid/lexicon.bin')
          .writeAsBytesSync(lexicon.sublist(0, lineCut - 1));
      await speakFailsWithWords(mid);

      final empty = copy('empty');
      File('$empty/lexicon.bin').writeAsBytesSync(const []);
      await speakFailsWithWords(empty);

      final badNames = copy('names');
      File('$badNames/names.tsv')
          .writeAsBytesSync(names.sublist(0, names.indexOf(9) + 1));
      await speakFailsWithWords(badNames);

      final g2pCut = copy('g2p');
      final g2p = File('$data/g2p.bin').readAsBytesSync();
      File('$g2pCut/g2p.bin').writeAsBytesSync(g2p.sublist(0, g2p.length ~/ 2));
      await speakFailsWithWords(g2pCut);

      final shapesCut = copy('shapes');
      File('$shapesCut/shapes.txt').writeAsStringSync('b bh');
      await speakFailsWithWords(shapesCut);

      final lineNames = copy('line-names');
      File('$lineNames/names.tsv').writeAsStringSync(
        '${File('$data/names.tsv').readAsStringSync()}'
        'private.name\t*\nprivate.name-\t*\n',
      );
      await speakFailsWithWords(
        lineNames,
        message: 'names.tsv line 617: expected a word, a tab and a reading',
      );

      final added = copy('added');
      File('$added/names.tsv').writeAsStringSync(
        '${File('$data/names.tsv').readAsStringSync()}myword\tM AY1 W ER2 D\n',
      );
      expect(() => Voice.load(added), returnsNormally);
    },
    skip: noModel,
    timeout: const Timeout(Duration(minutes: 2)),
  );

  test(
    'close stops a render at the end of its pass and ends the isolate',
    () async {
      final out = '${dir.path}/out';
      Directory(out).createSync();
      final script = '${Directory.current.path}/test/support/close_child.dart';
      final packages =
          '${Directory.current.path}/.dart_tool/package_config.json';
      final child = await Process.start(Platform.resolvedExecutable, [
        '--packages=$packages',
        script,
        'stop',
        Directory(model!).absolute.path,
        Directory(voiceFiles).absolute.path,
        out,
        '${Directory.current.path}/tool/call_texts.txt',
      ]);
      addTearDown(child.kill);
      final output = StringBuffer();
      child.stdout.transform(utf8.decoder).listen(output.write);
      child.stderr.transform(utf8.decoder).listen(output.write);
      final code = await child.exitCode.timeout(
        const Duration(seconds: 20),
        onTimeout: () {
          child.kill();
          fail('the speaker isolate outlived close: $output');
        },
      );
      expect(code, 0, reason: '$output');
      expect(output.toString(), contains('kind=closed'));
      expect(File('$out/long.wav').existsSync(), isFalse);
    },
    skip: noModel,
    timeout: const Timeout(Duration(minutes: 1)),
  );

  test(
    'spawn, speak and close frees the model memory',
    () async {
      final out = '${dir.path}/out';
      Directory(out).createSync();
      final script = '${Directory.current.path}/test/support/close_child.dart';
      final packages =
          '${Directory.current.path}/.dart_tool/package_config.json';
      // Four rounds load the model and speak in child processes (about 10 s).
      final child = await Process.start(
        Platform.resolvedExecutable,
        [
          '--packages=$packages',
          script,
          'memory',
          Directory(model!).absolute.path,
          Directory(voiceFiles).absolute.path,
          out,
          '4',
        ],
        environment: {...Platform.environment, 'MALLOC_ARENA_MAX': '1'},
      );
      addTearDown(child.kill);
      final output = StringBuffer();
      child.stdout.transform(utf8.decoder).listen(output.write);
      child.stderr.transform(utf8.decoder).listen(output.write);
      final code = await child.exitCode.timeout(
        const Duration(seconds: 120),
        onTimeout: () {
          child.kill();
          fail('the memory rounds did not end: $output');
        },
      );
      expect(code, 0, reason: '$output');
      final rss = [
        for (final match in RegExp(
          r'RSS \d+ (\d+)',
        ).allMatches(output.toString()))
          int.parse(match[1]!),
      ];
      expect(rss, hasLength(4), reason: '$output');
      // The first round leaves the allocator's high-water mark behind; the
      // later rounds reuse it. Without free each round adds about 226 MB.
      expect(
        rss.last - rss.first,
        lessThan(120 * 1024 * 1024),
        reason: 'RSS $rss',
      );
    },
    skip: noModel,
    timeout: const Timeout(Duration(minutes: 3)),
  );
}
