import 'dart:io';

import 'package:tts_meowdels/tts_meowdels.dart';

/// A child process for `kokoro_test.dart`. With mode `stop` it warms one
/// speaker, closes it 300 ms into a long render and prints the outcome, then
/// ends so the process exit shows the isolate ended too. With mode `memory`
/// it prints the process RSS after each spawn, speak and close round.
Future<void> main(List<String> args) async {
  final mode = args[0];
  final model = args[1];
  final words = args[2];
  final out = args[3];
  final rest = args.sublist(4);
  switch (mode) {
    case 'stop':
      final text = File(rest[0]).readAsLinesSync().join(' ').substring(0, 1000);
      final speaker = await Speaker.spawn();
      await speaker.speak(
        'Done.',
        model: model,
        words: words,
        out: '$out/warm.wav',
      );
      final watch = Stopwatch()..start();
      final pending = speaker.speak(
        text,
        model: model,
        words: words,
        out: '$out/long.wav',
      );
      var kind = 'ok';
      final failed = pending.then(
        (_) {},
        onError: (Object error) {
          kind = (error as SpeakException).kind.name;
        },
      );
      await Future<void>.delayed(const Duration(milliseconds: 300));
      final closing = Stopwatch()..start();
      await speaker.close();
      final closeMs = closing.elapsedMilliseconds;
      await failed;
      stdout.writeln(
        'kind=$kind closeMs=$closeMs totalMs=${watch.elapsedMilliseconds}',
      );
    case 'memory':
      final rounds = int.parse(rest[0]);
      final watch = Stopwatch()..start();
      for (var round = 1; round <= rounds; round++) {
        final speaker = await Speaker.spawn();
        await speaker.speak(
          'Version 3.5 is in src/main.rs.',
          model: model,
          words: words,
          out: '$out/round.wav',
        );
        await speaker.close();
        stdout.writeln(
          'RSS $round ${ProcessInfo.currentRss} '
          'ms=${watch.elapsedMilliseconds}',
        );
        await stdout.flush();
      }
  }
  await stdout.flush();
}
