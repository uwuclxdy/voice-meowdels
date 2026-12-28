import 'dart:async';
import 'dart:io';

import 'package:tts_meowdels/tts_meowdels.dart';

/// A child process for `kokoro_test.dart`: starts a speaker, asks for one text
/// and writes the outcome of that speak and of the next one to stdout, so the
/// test can kill the speaker's isolate from outside and read what happens.
Future<void> main(List<String> args) async {
  final [out, model, words] = args;
  final speaker = await Speaker.spawn();
  stdout.writeln('SPEAK');
  await stdout.flush();
  final watch = Stopwatch()..start();
  try {
    await speaker.speak('Done.', model: model, words: words, out: '$out/a.wav');
    stdout.writeln('SPOKE');
  } on SpeakException catch (e) {
    stdout.writeln('FAILED ${e.kind.name} ${watch.elapsedMilliseconds}');
  }
  final after = Stopwatch()..start();
  try {
    await speaker.speak('Done.', model: model, words: words, out: '$out/b.wav');
    stdout.writeln('AFTER_SPOKE');
  } on SpeakException catch (e) {
    stdout.writeln('AFTER ${e.kind.name} ${after.elapsedMilliseconds}');
  }
  await stdout.flush();
  await speaker.close();
}
