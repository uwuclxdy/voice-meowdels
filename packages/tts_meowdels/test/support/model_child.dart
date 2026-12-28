import 'dart:io';

import 'package:tts_meowdels/tts_meowdels.dart';

/// A child process for `kokoro_test.dart`: speaks one short text with the
/// model folder [args]`[0]`, the word data in [args]`[1]` and the output
/// [args]`[2]`, and prints the outcome, so a native exit on a damaged model
/// file fails the test's assertion instead of the test process.
Future<void> main(List<String> args) async {
  final [model, words, out] = args;
  final speaker = await Speaker.spawn();
  try {
    await speaker.speak('Done.', model: model, words: words, out: out);
    stdout.writeln('OK');
  } on SpeakException catch (e) {
    stdout.writeln('KIND ${e.kind.name}');
  } finally {
    await speaker.close();
  }
  await stdout.flush();
}
