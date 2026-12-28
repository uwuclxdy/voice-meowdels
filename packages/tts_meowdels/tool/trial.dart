import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:tts_meowdels/src/voice/phones.dart';
import 'package:tts_meowdels/tts_meowdels.dart';

/// The voice's files in the package's folder.
const voiceFiles = 'data';

/// The line in names.tsv above the names added once `agent_words.txt` had been
/// scored: a score that counts them says nothing about unseen words.
const scoredMark = '# added after the agent words were scored';

/// The voice, with [without] taken out of its lexicon, and without the names
/// below [scoredMark] when [beforeScoring].
Voice trialVoice({Set<String> without = const {}, bool beforeScoring = false}) {
  final names = File('$voiceFiles/names.tsv').readAsStringSync();
  return Voice.from(
    lexicon: _lexiconWithout(without),
    model: File('$voiceFiles/g2p.bin').readAsBytesSync(),
    names: beforeScoring
        ? names.substring(0, names.indexOf(scoredMark))
        : names,
    shapes: File('$voiceFiles/shapes.txt').readAsStringSync(),
  );
}

Uint8List _lexiconWithout(Set<String> words) {
  final bytes = File('$voiceFiles/lexicon.bin').readAsBytesSync();
  if (words.isEmpty) return bytes;
  return ascii.encode(
    ascii
        .decode(bytes)
        .split('\n')
        .where((line) => !words.contains(line.split('\t').first))
        .join('\n'),
  );
}

final _oneWord = RegExp(r"^'*[A-Za-z][A-Za-z']*$");

/// How [voice] says [word]: the word, the reading's source, its phones, its
/// IPA. "R5" and "wi-fi" are several words to the voice.
String reading(Voice voice, String word) {
  if (!voice.words.hasName(word) && !_oneWord.hasMatch(word)) {
    throw FormatException('not one word of letters', word);
  }
  final (:phones, :source) = voice.words.read(word);
  return [word, source.name, phones.join(' '), toIpa(phones)].join('\t');
}
