import 'dart:convert';
import 'dart:io';

import 'host.dart';
import 'trial.dart';

/// Shows or plays how the package reads words or texts, from the package root:
///
///     dart run tool/speak.dart [--texts] [--without=FILE] [--before-scoring]
///     dart run tool/speak.dart --wav=FILE
///
/// Each line on stdin is one word; with `--texts` a whole text. Each line out
/// is tab-separated: a word, where its reading comes from, its phones and its
/// IPA, or a text's passes. `--wav` reads all of stdin as one text into an
/// audio file instead. `--without` takes a file's words out of the lexicon,
/// `--before-scoring` the names added since `agent_words.txt` was scored:
/// measure.py uses both.
Future<void> main(List<String> args) async {
  Iterable<String> files(String flag) => args
      .where((a) => a.startsWith(flag))
      .map((a) => a.substring(flag.length));
  final voice = trialVoice(
    without: files('--without=')
        .expand((file) => File(file).readAsLinesSync())
        .toSet(),
    beforeScoring: args.contains('--before-scoring'),
  );
  final wav = files('--wav=').lastOrNull;
  if (wav != null) {
    final phonemes = voice.codepoints(
      await stdin.transform(utf8.decoder).join(),
    );
    if (phonemes.isEmpty) return _refuse('there is no word on stdin');
    final model = findModel();
    if (model == null) {
      return _refuse(
        'no model: set TTS_MEOWDELS_MODEL or put it in $modelPath',
      );
    }
    render(phonemes, wav, model);
    stdout.writeln('wrote $wav');
    return;
  }
  final lines = stdin.transform(utf8.decoder).transform(const LineSplitter());
  await for (final line in lines) {
    try {
      stdout.writeln(
        args.contains('--texts')
            ? voice.read(line).passes.join('\t')
            : reading(voice, line),
      );
    } on FormatException catch (e) {
      return _refuse('${e.message}: "${e.source}"; add --texts for a text');
    }
  }
}

/// 64 is how a command says it was used wrongly.
void _refuse(String reason) {
  stderr.writeln('error: $reason');
  exitCode = 64;
}
