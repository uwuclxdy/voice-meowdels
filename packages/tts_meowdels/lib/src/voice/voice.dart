import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:tts_meowdels/src/voice/g2p.dart';
import 'package:tts_meowdels/src/voice/homographs.dart';
import 'package:tts_meowdels/src/voice/lexicon.dart';
import 'package:tts_meowdels/src/voice/normalize.dart';
import 'package:tts_meowdels/src/voice/phones.dart';
import 'package:tts_meowdels/src/voice/word_set.dart';
import 'package:tts_meowdels/src/voice/words.dart';

/// Byte sizes of the word files the package ships in `data/`: an app copies
/// them unchanged. `names.tsv` is left out because an app may add names to it.
const int lexiconBytes = 2098941;
const int g2pBytes = 2662537;
const int shapesBytes = 1269;

/// The line that ends the shipped part of `names.tsv`: a file without it was
/// cut.
const namesEnd = '# own names go below this line';

/// One word as it will be said.
typedef Spoken = ({String word, List<String> phones, Source source});

/// Turns a text into the phonemes Kokoro v0.19 reads.
final class Voice {
  factory from({
    required Uint8List lexicon,
    required Uint8List model,
    required String names,
    required String shapes,
  }) => Voice._(
    Pronouncer(
      lexicon: Lexicon(lexicon),
      model: G2p.load(model),
      names: names,
      shapes: shapes,
    ),
  );

  /// Reads the voice's four files from [dir].
  factory load(String dir) => Voice.from(
    lexicon: _shipped('$dir/lexicon.bin', lexiconBytes),
    model: _shipped('$dir/g2p.bin', g2pBytes),
    names: _names('$dir/names.tsv'),
    shapes: utf8.decode(_shipped('$dir/shapes.txt', shapesBytes)),
  );

  new _(this.words)
    : _normalizer = Normalizer(isName: words.hasName, isWord: words.knows);

  static Uint8List _shipped(String path, int bytes) {
    final data = File(path).readAsBytesSync();
    // A download that reserved its space first ends in zeros when it is cut.
    if (data.length != bytes || data.sublist(bytes - 16).every((b) => b == 0)) {
      throw FormatException('$path is not the shipped word file');
    }
    return data;
  }

  static String _names(String path) {
    final names = File(path).readAsStringSync();
    if (!names.contains('\n$namesEnd\n')) {
      throw FormatException('$path was cut');
    }
    return names;
  }

  final Pronouncer words;
  final Normalizer _normalizer;

  /// What Kokoro reads in one pass. A pass breaks between two words once it
  /// holds [_full] symbols, and at a pause once it holds [_nearlyFull].
  static const _limit = 510;
  static const _full = 400;
  static const _nearlyFull = 300;

  /// A sentence shorter than this many symbols ("Done.") has no pace of its
  /// own and shares the next one's pass.
  static const _tiny = 12;

  /// The most symbols of one text, nearly three minutes of speech: a longer
  /// text is cut there and ends on "and so on". 1000 characters, the longest
  /// text, are about 1250 symbols of prose, and the densest table of figures
  /// among 9000 texts agents wrote took 3482 (measured 2026-12-11).
  static const _most = 4500;
  static const List<Token> _andSoOn = [
    Word('and'),
    Word('so'),
    Word('on'),
    Pause('.'),
  ];

  /// [text] as IPA, one string per pass through Kokoro, and every word said.
  /// A sentence gets a pass of its own, which is what makes its full stop rest
  /// (about 270 ms against 110 inside a pass, measured 2026-12-10).
  ({List<String> passes, List<Spoken> words}) read(String text) {
    final VoiceReading(:passes, :words) = reading(text);
    return (passes: passes, words: words);
  }

  /// [read], with where each word's phonemes start.
  VoiceReading reading(String text) {
    final said = <Spoken>[];
    final starts = <int>[];
    final passes = <String>[];
    // Every phoneme of the passes before, a space joining two included.
    var before = 0;
    void add(String ipa, _Pass pass) {
      var from = before;
      if (passes.isNotEmpty && passes.last.length < _tiny) {
        passes.last += ' $ipa';
        from++;
      } else {
        passes.add(ipa);
      }
      before = from + ipa.length;
      said.addAll(pass.words);
      starts.addAll(pass.at.map((at) => from + at));
    }

    var left = _most;
    int? cut;
    final read = _sentences(_normalizer(text))
        .expand((sentence) => _ipa(sentence, _pronounce(sentence)));
    for (final pass in read) {
      final ipa = '${pass.ipa}';
      if (ipa.length <= left) {
        left -= ipa.length;
        add(ipa, pass);
        continue;
      }
      // One endless word is said as far as it fits.
      if (pass.words.length == 1) add(ipa.substring(0, left), pass);
      cut = said.length;
      final end = _ipa(_andSoOn, _pronounce(_andSoOn)).single;
      add('${end.ipa}', end);
      break;
    }
    // Kokoro's phonemes are one UTF-16 unit each, so a string's length counts
    // them; a phoneme past that would shift every word's start after it.
    if (passes.any((pass) => pass.runes.length != pass.length)) {
      throw StateError('a phoneme outside the Basic Multilingual Plane');
    }
    return VoiceReading._(
      passes: [
        for (final pass in passes)
          // Only one endless word makes a pass too long for Kokoro.
          for (var i = 0; i < pass.length; i += _limit)
            pass.substring(i, min(i + _limit, pass.length)),
      ],
      words: said,
      starts: starts,
      cut: cut,
    );
  }

  /// The words [reading] says for [text], each spelled as its `word`, and of a
  /// text cut short those past the cut too, without the work of saying them.
  List<String> wordsOf(String text) => [
    for (final token in _normalizer(text))
      if (token is Word) token.text,
  ];

  /// [text] as `OfflineTtsGenerationConfig.phonemeCodepoints` takes it; empty
  /// when it holds nothing to say.
  List<List<int>> codepoints(String text) => reading(text).codepoints;

  /// [tokens] cut after each sentence, those without a word left out.
  static Iterable<List<Token>> _sentences(List<Token> tokens) sync* {
    var sentence = <Token>[];
    for (final token in tokens) {
      sentence.add(token);
      if (token is Pause && token.endsSentence) {
        if (sentence.any((t) => t is Word)) yield sentence;
        sentence = [];
      }
    }
    if (sentence.any((t) => t is Word)) yield sentence;
  }

  /// Little words a sentence runs over without stress.
  static final Set<String> _weak = wordSet(
    'a an the and or but nor of to in on at by for from with as is are was '
    'were be been am has have had can could will would shall should '
    'may must i he she it we they you me him her us them my your his '
    "its our their than if that do does it's i'm that's i've we're "
    "you're i'll we'll",
  );

  /// Weak words that take their stress back before a pause.
  static final Set<String> _strongLast = wordSet(
    'in on at by for from with of to is are was were be been has have had '
    'can could will would should do does that am',
  );

  List<Spoken> _pronounce(List<Token> sentence) {
    final words = sentence.whereType<Word>().toList();
    final lower = [
      for (final w in words)
        if (w.spell) '' else w.text.toLowerCase(),
    ];
    final beforePause = [
      for (final (i, token) in sentence.indexed)
        if (token is Word) i + 1 == sentence.length || sentence[i + 1] is Pause,
    ];
    return [
      for (final (i, word) in words.indexed)
        _pronounceWord(word, lower, i, beforePause: beforePause[i]),
    ];
  }

  Spoken _pronounceWord(
    Word word,
    List<String> sentence,
    int i, {
    required bool beforePause,
  }) {
    final text = word.text;
    Spoken as(List<String> phones, Source source) =>
        (word: text, phones: phones, source: source);

    if (word.spell) return as(words.letters(text), Source.spelled);
    if (text == 'A' && i > 0) return as(const ['EY1'], Source.spelled);
    if (text == 'I') return as(const ['AY0'], Source.lexicon);
    final byNeighbours = homograph(sentence, i);
    if (byNeighbours != null) return as(byNeighbours, Source.lexicon);
    final (:phones, :source) = words.read(text);
    final weak =
        source == Source.lexicon &&
        _weak.contains(sentence[i]) &&
        !(beforePause && _strongLast.contains(sentence[i]));
    return as(weak ? unstressed(phones) : _stressed(phones), source);
  }

  /// [phones] with a beat: CMUDict leaves a few words without one.
  static List<String> _stressed(List<String> phones) {
    if (phones.any((p) => stressOf(p) == 1)) return phones;
    final at = phones.indexWhere((p) => isVowel(p) && p != 'AH0');
    if (at < 0) return phones;
    return [...phones]..[at] = '${baseOf(phones[at])}1';
  }

  static List<_Pass> _ipa(List<Token> sentence, List<Spoken> words) {
    final passes = [_Pass()];
    var next = 0;
    for (final (i, token) in sentence.indexed) {
      switch (token) {
        case Pause(:final mark):
          passes.last.ipa.write(mark == '—' ? ' —' : mark);
          if (passes.last.ipa.length > _nearlyFull) passes.add(_Pass());
        case Word():
          if (passes.last.ipa.length > _full) passes.add(_Pass());
          if (passes.last.ipa.isNotEmpty) passes.last.ipa.write(' ');
          final word = words[next++];
          passes.last.words.add(word);
          passes.last.at.add(passes.last.ipa.length);
          final beforeVowel =
              i + 1 < sentence.length &&
              sentence[i + 1] is Word &&
              isVowel(words[next].phones.first);
          final phones = switch (word.word.toLowerCase()) {
            'the' when beforeVowel => const ['DH', 'IY0'],
            'to' when beforeVowel => const ['T', 'UH0'],
            _ => word.phones,
          };
          passes.last.ipa.write(toIpa(phones, linkR: beforeVowel));
      }
    }
    return [
      for (final pass in passes)
        if (pass.ipa.isNotEmpty) pass,
    ];
  }
}

/// What Kokoro reads at once, and the words in it.
final class _Pass {
  final StringBuffer ipa = StringBuffer();
  final List<Spoken> words = [];

  /// Where in [ipa] each of [words] starts.
  final List<int> at = [];
}

/// A text as Kokoro reads it: [passes] of phonemes, every word said, and the
/// phoneme each word starts at, counted over all passes in a row.
final class VoiceReading {
  const new _({
    required this.passes,
    required this.words,
    required this.starts,
    required this.cut,
  });

  final List<String> passes;
  final List<Spoken> words;

  /// One per word of [words]: the index of its first phoneme in the passes'
  /// phonemes one after another.
  final List<int> starts;

  /// The first word of the "and so on" that ends a text cut short, or null for
  /// a text said whole.
  final int? cut;

  List<List<int>> get codepoints => [
    for (final pass in passes) pass.runes.toList(),
  ];
}
