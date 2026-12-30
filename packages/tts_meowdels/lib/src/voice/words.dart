import 'dart:math';

import 'package:tts_meowdels/src/voice/g2p.dart';
import 'package:tts_meowdels/src/voice/homographs.dart';
import 'package:tts_meowdels/src/voice/lexicon.dart';
import 'package:tts_meowdels/src/voice/phones.dart';
import 'package:tts_meowdels/src/voice/word_set.dart';

/// Where a reading came from, for tests and measurements.
enum Source { names, lexicon, affix, compound, spelled, model }

typedef Reading = ({List<String> phones, Source source});

/// One written word to its phones: the names list, the lexicon, known words'
/// endings, prefixes and compounds, then the letter-to-sound model, or the
/// letters' names for what nobody could say. Never an empty reading for a word
/// that holds a letter.
final class Pronouncer {
  /// [names] is `names.tsv`, [shapes] `shapes.txt`.
  new({
    required this._lexicon,
    required this._model,
    required String names,
    required String shapes,
  }) {
    final [opens, closes, ...] = shapes.split('\n');
    _opens.addAll(opens.split(' '));
    _closes.addAll(closes.split(' '));
    final lineOf = <String, int>{};
    for (final (i, line) in names.split('\n').indexed) {
      if (line.isEmpty || line.startsWith('#')) continue;
      final number = i + 1;
      final cells = line.split('\t');
      if (cells.length != 2 || !_nameWord.hasMatch(cells[0])) {
        throw FormatException(
          'names.tsv line $number: expected a word, a tab and a reading',
        );
      }
      final word = cells[0];
      final reading = cells[1].trim();
      if (reading == '*') {
        _names[word] = reading;
        lineOf[word] = number;
        continue;
      }
      if (reading.startsWith('=')) {
        final words = reading.substring(1).trim().split(' ');
        if (!reading.startsWith('= ') || words.any((w) => w.isEmpty)) {
          throw FormatException(
            'names.tsv line $number: expected words after "= "',
          );
        }
      } else {
        if (reading.isEmpty ||
            reading.split(' ').any((p) => p != 'ˈ' && !phones.contains(p))) {
          throw FormatException(
            'names.tsv line $number: unknown sound in the reading',
          );
        }
      }
      _names[word] = reading;
      lineOf[word] = number;
    }
    for (final MapEntry(key: word, value: reading) in _names.entries) {
      if (reading.startsWith('= ') && _readsAsItself(word)) {
        throw FormatException(
          'names.tsv line ${lineOf[word]}: '
          'the reading leads back to the word itself',
        );
      }
    }
  }

  static final _nameWord = RegExp(
    r"^[A-Za-z0-9](?:[A-Za-z0-9._'-]*[A-Za-z0-9])?$",
  );
  static final _signed = RegExp("[-_.']");

  bool _readsAsItself(String word) {
    final met = <String>{};
    final next = [word];
    while (next.isNotEmpty) {
      final reading = _names[next.removeLast()];
      if (reading == null || !reading.startsWith('= ')) continue;
      for (final other in reading.substring(2).split(' ')) {
        final name = _nameKey(other);
        if (name == null) continue;
        if (name == word) return true;
        if (met.add(name)) next.add(name);
      }
    }
    return false;
  }

  /// The _names entry [read] says [word] as: as written, in another case, the
  /// plural of capitals, or the signed name its "'s" belongs to.
  String? _nameKey(String word) {
    if (_names.containsKey(word)) return word;
    final key = word.toLowerCase();
    final plural = _pluralCapitals.firstMatch(word);
    if (plural != null && !_isEveryday(key)) return _nameKey(plural[1]!);
    if (_names.containsKey(key)) return key;
    final base = _signedBase(word);
    return base == null ? null : _nameKey(base);
  }

  final Lexicon _lexicon;
  final G2p _model;

  /// Keyed as written: a word in capitals matches capitals only.
  final Map<String, String> _names = {};

  /// The consonants CMUDict's words open and close with.
  final Set<String> _opens = {''};
  final Set<String> _closes = {''};

  /// The model is the slow step and a text repeats its names: keep its answers.
  final Map<String, List<String>> _modelled = {};

  /// One word's own stems, so no piece of it is worked out twice.
  final Map<(String, int), List<String>?> _stems = {};

  /// The level up to which a word is everyday, not rare or a surname.
  static const _everyday = 3;
  static const _common = 4;

  bool hasName(String word) =>
      _names.containsKey(word) ||
      _names.containsKey(word.toLowerCase()) ||
      _signedBase(word) != null;

  /// [word]'s base when it is a name with a sign in it and [word] is its
  /// possessive: "next.js's", "O'Brien's".
  String? _signedBase(String word) {
    if (!word.toLowerCase().endsWith("'s")) return null;
    final base = word.substring(0, word.length - 2);
    if (!_signed.hasMatch(base)) return null;
    final named =
        _names.containsKey(base) || _names.containsKey(base.toLowerCase());
    return named ? base : null;
  }

  bool knows(String word) =>
      hasName(word) || _lexicon.find(word.toLowerCase()) != null;

  bool _isEveryday(String word) =>
      (_lexicon.find(word)?.level ?? 9) <= _everyday;

  static final _twoSyllables = RegExp(r'^(?:[^aeiouy][aeiou]){2}$');
  static final _pluralCapitals = RegExp(r"^([A-Z]{2,})'?s$");

  /// [word] as a text writes it: a word, or a name the list holds with its
  /// signs.
  Reading read(String word) {
    final exact = _names[word];
    if (exact != null) {
      return (phones: _spoken(exact, word), source: Source.names);
    }
    final key = word.toLowerCase();
    final plural = _pluralCapitals.firstMatch(word);
    if (plural != null && !_isEveryday(key)) {
      return (phones: _plural(read(plural[1]!).phones), source: Source.spelled);
    }
    final name = _names[key];
    if (name != null) return (phones: _spoken(name, key), source: Source.names);
    final base = _signedBase(word);
    if (base != null) {
      return (phones: _plural(read(base).phones), source: Source.affix);
    }
    if (word.length == 1) return (phones: letters(key), source: Source.spelled);
    final capitals = word == word.toUpperCase();
    final held = _lexicon.find(key);
    if (held != null && (!capitals || _isShouted(key, held.level))) {
      return (phones: held.phones, source: Source.lexicon);
    }
    // Short capitals the lists lack are an abbreviation, but "FIFO" is said.
    if (key.length <= (capitals ? 4 : 2) && !_twoSyllables.hasMatch(key)) {
      return (phones: letters(key), source: Source.spelled);
    }
    _stems.clear();
    final built = _built(key);
    if (built != null) return built;
    if (!_isWordlike(key)) {
      return (
        phones: _halfSpelled(key) ?? letters(key),
        source: Source.spelled,
      );
    }
    return (phones: _modelled[key] ??= _ask(key), source: Source.model);
  }

  /// Past this many letters nobody wrote a word, and trying every cut of it
  /// takes long.
  static const _longest = 40;

  /// [word] put together from words the lists hold.
  Reading? _built(String word) {
    if (word.length > _longest) return null;
    final affixed = _affixed(word, 3);
    if (affixed != null) return (phones: affixed, source: Source.affix);
    final joined = _compound(word);
    if (joined != null) return (phones: joined, source: Source.compound);
    final prefixed = _prefixed(word, 2, compounds: true);
    if (prefixed != null) return (phones: prefixed, source: Source.affix);
    final american = _american(word);
    if (american != null) return (phones: american, source: Source.affix);
    return null;
  }

  List<String> _ask(String word) => [
    for (var i = 0; i < word.length; i += G2p.maxLetters)
      ..._model(word.substring(i, min(i + G2p.maxLetters, word.length))),
  ];

  /// The names of the letters in [word], the last one stressed.
  List<String> letters(String word) {
    final units = word.replaceAll(RegExp('[^a-z]'), '').codeUnits;
    return [
      for (final (i, unit) in units.indexed)
        ...restress(
          _letterNames[unit - 0x61].split(' '),
          i == units.length - 1 ? 1 : 2,
        ),
    ];
  }

  static const _letterNames = [
    // a to i, j to r, s to z
    'EY1', 'B IY1', 'S IY1', 'D IY1', 'IY1', 'EH1 F', 'JH IY1', 'EY1 CH', 'AY1',
    'JH EY1', 'K EY1', 'EH1 L', 'EH1 M', 'EH1 N', 'OW1', 'P IY1', 'K Y UW1',
    'AA1 R', 'EH1 S', 'T IY1', 'Y UW1', 'V IY1', 'D AH1 B AH0 L Y UW0',
    'EH1 K S', 'W AY1', 'Z IY1',
  ];

  /// A names-list reading: phones, "= words" to read as those, or "*" for the
  /// letters of [word].
  List<String> _spoken(String reading, String word) {
    if (reading == '*') return letters(word.toLowerCase());
    if (!reading.startsWith('=')) return reading.split(' ');
    final words = reading.substring(1).trim().split(' ');
    return [
      for (final (i, w) in words.indexed)
        ...restress(read(w).phones, i == words.length - 1 ? 1 : 2),
    ];
  }

  /// Whether a word in capitals is the word, not an abbreviation: "README",
  /// "FAILED" and "NOT" are, "ALA" and "CIA" are not.
  bool _isShouted(String word, int level) => switch (word.length) {
    <= 3 => level <= 1,
    4 => level <= _everyday,
    _ => true,
  };

  /// The [_stem] depth that takes no endings off and knows no rare word.
  static const _commonStems = -1;

  /// [word] as a stem, its own endings taken off [depth] times at most. An
  /// abbreviation ("res", "str") is no stem.
  List<String>? _stem(String word, int depth) =>
      _stems.putIfAbsent((word, depth), () => _findStem(word, depth));

  List<String>? _findStem(String word, int depth) {
    final name = _names[word];
    if (name != null &&
        name != '*' &&
        (word.length > 3 || _shortStems.contains(word))) {
      return _spoken(name, word);
    }
    if (word == 'read') return const ['R', 'IY1', 'D'];
    final held = _lexicon.find(word);
    final rareToo = depth > _commonStems && word.length >= 5;
    if (held != null && (held.level <= _common || rareToo)) {
      return held.phones;
    }
    if (depth <= 0) return null;
    return _affixed(word, depth - 1) ?? _compound(word);
  }

  static const _shortStems = {
    'bun', 'git', 'gif', 'pip', 'ref', 'vim', 'sed', 'awk', //
  };

  /// "mtime", "launchd", "SIGTSTP": letters glued to a word. The word is read,
  /// the letters are named.
  List<String>? _halfSpelled(String word) {
    for (var glued = 1; glued <= 4 && word.length - glued >= 3; glued++) {
      final tail = _part(word.substring(glued));
      if (tail != null) {
        return [
          ...restress(letters(word.substring(0, glued)), 2),
          ...tail.phones,
        ];
      }
      final cut = word.length - glued;
      final head = _part(word.substring(0, cut));
      if (head != null) {
        return [...head.phones, ...restress(letters(word.substring(cut)), 2)];
      }
    }
    return null;
  }

  static const _voiceless = {'P', 'T', 'K', 'F', 'TH'};
  static const _hisses = {'S', 'Z', 'SH', 'ZH', 'CH', 'JH'};

  List<String> _plural(List<String> one) => [
    ...one,
    ...switch (one.last) {
      final last when _hisses.contains(last) => const ['AH0', 'Z'],
      final last when _voiceless.contains(last) => const ['S'],
      _ => const ['Z'],
    },
  ];

  List<String> _past(List<String> verb) => [
    ...verb,
    ...switch (verb.last) {
      'T' || 'D' => const ['IH0', 'D'],
      'S' || 'SH' || 'CH' => const ['T'],
      final last when _voiceless.contains(last) => const ['T'],
      _ => const ['D'],
    },
  ];

  /// An ending's phones, the longer endings first. "s" and "ed" change with
  /// the stem's last sound: [_plural] and [_past] hold them.
  static const _endings = {
    'ability': 'AH0 B IH2 L AH0 T IY0',
    'ably': 'AH0 B L IY0',
    'able': 'AH0 B AH0 L',
    'ible': 'AH0 B AH0 L',
    'izations': 'AH0 Z EY2 SH AH0 N Z',
    'ization': 'AH0 Z EY2 SH AH0 N',
    'izers': 'AY2 Z ER0 Z',
    'izer': 'AY2 Z ER0',
    'izing': 'AY2 Z IH0 NG',
    'izes': 'AY2 Z AH0 Z',
    'ized': 'AY2 Z D',
    'ize': 'AY2 Z',
    'ingly': 'IH0 NG L IY0',
    'ings': 'IH0 NG Z',
    'ing': 'IH0 NG',
    'est': 'AH0 S T',
    'ers': 'ER0 Z',
    'er': 'ER0',
    'ors': 'ER0 Z',
    'or': 'ER0',
    'ness': 'N AH0 S',
    'less': 'L AH0 S',
    'ful': 'F AH0 L',
    'fully': 'F AH0 L IY0',
    'ments': 'M AH0 N T S',
    'ment': 'M AH0 N T',
    'ship': 'SH IH2 P',
    'wise': 'W AY2 Z',
    'like': 'L AY2 K',
    'age': 'IH0 JH',
    'ism': 'IH2 Z AH0 M',
    'ists': 'AH0 S T S',
    'ist': 'AH0 S T',
    'ish': 'IH0 SH',
    'ly': 'L IY0',
  };

  /// The endings only a noun takes: "recordless" has no recording in it.
  static const _nounEndings = {'less', 'ful', 'like', 'ship', 'wise'};

  static const _prefixes = {
    'counter': 'K AW2 N T ER0',
    'inter': 'IH2 N T ER0',
    'hyper': 'HH AY2 P ER0',
    'super': 'S UW2 P ER0',
    'under': 'AH2 N D ER0',
    'multi': 'M AH2 L T IY0',
    'micro': 'M AY2 K R OW0',
    'macro': 'M AE2 K R OW0',
    'trans': 'T R AE2 N Z',
    'over': 'OW2 V ER0',
    'auto': 'AO2 T OW0',
    'semi': 'S EH2 M IY0',
    'mini': 'M IH2 N IY0',
    'meta': 'M EH2 T AH0',
    'anti': 'AE2 N T IY0',
    'fore': 'F AO2 R',
    'mis': 'M IH2 S',
    'non': 'N AA2 N',
    'sub': 'S AH2 B',
    'pre': 'P R IY2',
    'pro': 'P R OW2',
    'dis': 'D IH2 S',
    'out': 'AW2 T',
    'un': 'AH2 N',
    're': 'R IY2',
    'de': 'D IY2',
    'co': 'K OW2',
  };

  static final _doubled = RegExp(r'([a-z])\1$');
  static final _hissing = RegExp(r'(?:[sxz]|[cs]h)$');

  /// Letters after which a word drops an e before its ending: "cache", "merge",
  /// "store", "handle".
  static final _dropsE = RegExp(
    r'([^aeiouy][aeiouy]|[cgvsz]|[aeiou]r|[^aeiou]l|ang)[^aeiouwxy]?$',
  );

  /// The word that wrote [stem] before an ending that starts with a vowel:
  /// [stem] whole, with its dropped e, with its doubled letter undone, or with
  /// i back to y.
  List<String>? _stemBeforeVowel(String stem, int depth) {
    if (stem.length < 3) return null;
    final shorter = stem.substring(0, stem.length - 1);
    final doubled = _doubled.hasMatch(stem);
    if (doubled && !stem.endsWith('l') && !stem.endsWith('s')) {
      final one = _stem(shorter, depth);
      if (one != null) return one;
    }
    if (stem.endsWith('i')) return _stem('${shorter}y', depth);
    final withE = _stem('${stem}e', min(depth, 0));
    final whole = _stem(stem, min(depth, 0));
    if (whole != null && (withE == null || !_dropsE.hasMatch(stem))) {
      return whole;
    }
    if (withE != null) return withE;
    if (doubled && stem.length > 3) {
      final one = _stem(shorter, depth);
      if (one != null) return one;
    }
    return _stem(stem, depth) ?? _stem('${stem}e', depth);
  }

  /// [word] as a known word with endings or a prefix on it.
  List<String>? _affixed(String word, int depth) {
    if (depth < 0 || word.length < 4) return null;
    if (word.contains("'")) return _contracted(word);
    // "resolver" is resolve + er before it is re + solver.
    return _inflected(word, _commonStems) ??
        _derived(word, _commonStems) ??
        _prefixedWhole(word) ??
        _inflected(word, depth) ??
        _derived(word, depth) ??
        _prefixed(word, depth, compounds: false);
  }

  List<String>? _contracted(String word) {
    final cut = word.substring(0, word.length - 2);
    if (word.endsWith("'s")) return _plural(read(cut).phones);
    if (word.endsWith("s'")) return read('${cut}s').phones;
    final bare = word.replaceAll("'", '');
    return bare.isEmpty ? null : _stem(bare, 0);
  }

  /// "unrecoverable" is un + a whole word before it is any stem + able.
  List<String>? _prefixedWhole(String word) {
    for (final MapEntry(key: prefix, value: sound) in _prefixes.entries) {
      if (prefix.length > 3 || prefix == 'sub') continue;
      if (!word.startsWith(prefix) || word.length - prefix.length < 5) continue;
      final held = _lexicon.find(word.substring(prefix.length));
      if (held != null && held.level <= _common) {
        return [...sound.split(' '), ...held.phones];
      }
    }
    return null;
  }

  /// A plural, a verb's "s" or its past.
  List<String>? _inflected(String word, int depth) {
    final cut1 = word.substring(0, word.length - 1);
    final cut2 = word.substring(0, word.length - 2);
    if (word.endsWith('ies')) {
      final one = _stem('${word.substring(0, word.length - 3)}y', depth);
      if (one != null) return _plural(one);
    }
    if (word.endsWith('s') && !RegExp(r'[sui]s$').hasMatch(word)) {
      final name = _names[cut1];
      final es = word.endsWith('es');
      final one =
          (name == null ? null : _spoken(name, cut1)) ??
          (es && _hissing.hasMatch(cut2) ? _stem(cut2, min(depth, 0)) : null) ??
          _stem(cut1, min(depth, 0)) ??
          _stem(cut1, depth) ??
          (es ? _stem(cut2, depth) : null);
      if (one != null) return _plural(one);
    }
    if (word.endsWith('ed') && !word.endsWith('eed')) {
      final verb = _stemBeforeVowel(cut2, depth);
      if (verb != null) return _past(verb);
    }
    return null;
  }

  List<String>? _derived(String word, int depth) {
    for (final MapEntry(key: ending, value: sound) in _endings.entries) {
      if (!word.endsWith(ending) || word.length - ending.length < 3) continue;
      final rest = word.substring(0, word.length - ending.length);
      // "unittest" is a test, "curtest" the most curt.
      if (ending == 'est' &&
          rest.length > 4 &&
          rest.endsWith('t') &&
          _part(rest.substring(0, rest.length - 1)) != null) {
        continue;
      }
      final cut = rest.substring(0, rest.length - 1);
      final stem = 'aeio'.contains(ending[0])
          ? _stemBeforeVowel(rest, depth)
          : (_nounEndings.contains(ending) ? nounReading(rest) : null) ??
                _stem(rest, depth) ??
                (rest.endsWith('i') ? _stem('${cut}y', depth) : null) ??
                (ending == 'ly' && rest.endsWith('b')
                    ? _stem('${rest}le', depth)
                    : null);
      if (stem == null) continue;
      return ending == 'ly'
          ? _adverb(rest, stem)
          : [...stem, ...sound.split(' ')];
    }
    // "idiomatically": the "al" is written, not said.
    if (word.endsWith('ically')) {
      final stem = _stem(word.substring(0, word.length - 4), depth);
      if (stem != null) return [...stem, 'L', 'IY0'];
    }
    return null;
  }

  /// [stem], written [rest], with "ly": the two run together where they meet.
  List<String> _adverb(String rest, List<String> stem) {
    final cut = switch (stem.last) {
      'IY0' when rest.endsWith('i') => 1, // "merrily"
      // "optional" keeps one L, "durable" gives up its last syllable.
      'L' => rest.endsWith('b') || rest.endsWith('ical') ? 2 : 1,
      _ => 0,
    };
    return [
      ...stem.sublist(0, stem.length - cut),
      if (stem.last == 'IY0' && cut == 1) 'AH0',
      'L',
      'IY0',
    ];
  }

  /// Prefixes that open many words by accident.
  static const _waryPrefixes = {'de', 'co', 'pro', 'dis', 'out', 'trans'};

  /// A prefix on a known word, or with [compounds] on two words run together.
  List<String>? _prefixed(String word, int depth, {required bool compounds}) {
    for (final MapEntry(key: prefix, value: sound) in _prefixes.entries) {
      if (!word.startsWith(prefix)) continue;
      final rest = word.substring(prefix.length);
      if (rest.length < (_waryPrefixes.contains(prefix) ? 4 : 3)) continue;
      final surname = _lexicon.find(rest)?.level == 5 && !hasName(rest);
      if (surname) continue;
      final phones = compounds
          ? _compound(rest)
          : _stem(rest, 0) ?? (depth > 0 ? _affixed(rest, depth - 1) : null);
      if (phones == null) continue;
      // "subnet", "subcommand" lean on the first part, "unset" on the second.
      return prefix == 'sub'
          ? ['S', 'AH1', 'B', ...restress(phones, 2)]
          : [...sound.split(' '), ...phones];
    }
    return null;
  }

  /// Two or three everyday words run together: "keystore", "readonlyfile".
  List<String>? _compound(String word) {
    final parts = _split(word, 2)?.parts;
    if (parts == null) return null;
    // "gal" + "in" + "sky" is a name; "tap" + "pen" is "tapped" in another
    // coat.
    if (parts.length > 2 && parts.where((p) => p.length < 4).length > 1) {
      return null;
    }
    bool thin(String part) => part.length < 4 && !_names.containsKey(part);
    for (var i = 1; i < parts.length; i++) {
      final (a, b) = (parts[i - 1], parts[i]);
      if (a[a.length - 1] == b[0] && (thin(a) || thin(b))) return null;
    }
    return [
      for (final (i, part) in parts.indexed)
        ...i == 0 ? _part(part)!.phones : restress(_part(part)!.phones, 2),
    ];
  }

  static const _shortParts = {
    'id', 'up', 'by', 'in', 'on', 'no', 'go', 'to', 'of', 'at', 'do', 'ui', //
    'db', 'my', 'mk',
  };

  /// Words that turn up inside others by accident.
  static final Set<String> _accidentalParts = wordSet(
    'ie eg vs str int res req idx sis woo nan nil char err sha ally ant ants '
    'ate age ion ions ace ice con ser per ton ran his her the mono '
    'tonic iron ere ore ins ala est ess rat cat tor tic tics ted den '
    'ten men man led ism ent',
  );

  /// Words that are an ending more often than a part: "red" + "action".
  static final Set<String> _endingParts = wordSet(
    'ring rings king action actions nation ration rations station mission '
    'city currency able less ling ting ping ding',
  );

  /// [word] as one part of a compound; its level is how unlikely it is there.
  Entry? _part(String word) {
    if (_accidentalParts.contains(word)) return null;
    switch (word) {
      case 'read':
        return (phones: const ['R', 'IY1', 'D'], level: 1);
      case 'wind':
        return (phones: const ['W', 'IH1', 'N', 'D'], level: 1);
      case 'mk':
        return (phones: const ['M', 'EY1', 'K'], level: 2);
    }
    if (word.length < 3 && !_shortParts.contains(word)) return null;
    final name = _names[word];
    if (name == '*' && word.length > 3) return null;
    if (name != null) {
      return (phones: _spoken(name, word), level: name == '*' ? 3 : 2);
    }
    final held = _lexicon.find(word);
    if (held == null || held.level > (word.length == 3 ? 2 : _everyday)) {
      return null;
    }
    return held;
  }

  /// The likeliest cut of [word] into at most [cuts] + 1 parts.
  ({List<String> parts, double cost})? _split(String word, int cuts) {
    if (word.length < 5) return null;
    ({List<String> parts, double cost})? best;
    for (var i = 2; i <= word.length - 2; i++) {
      final head = _part(word.substring(0, i));
      if (head == null) continue;
      final rest = word.substring(i);
      final last = _endingParts.contains(rest) ? null : _part(rest);
      List<String> tail;
      double cost;
      if (last != null) {
        tail = [rest];
        cost = (head.level + last.level).toDouble();
      } else {
        // The last part carries an ending: "swiftshaders", "allowlisted".
        if (rest.length > 4 && _affixed(rest, 0) != null) return null;
        final more = cuts > 1 ? _split(rest, cuts - 1) : null;
        if (more == null) continue;
        tail = more.parts;
        cost = head.level + 4;
      }
      // A two-letter part is the likelier accident.
      if (i == 2 || rest.length == 2) cost += 2;
      if (best == null || cost < best.cost) {
        best = (parts: [word.substring(0, i), ...tail], cost: cost);
      }
    }
    return best;
  }

  /// A British spelling whose American one the lexicon holds.
  List<String>? _american(String word) {
    for (final MapEntry(key: british, value: american) in const {
      'our': 'or',
      'isation': 'ization',
      'ise': 'ize',
      'ising': 'izing',
      'yse': 'yze',
      'ogue': 'og',
      'tre': 'ter',
      'll': 'l',
    }.entries) {
      final at = word.lastIndexOf(british);
      if (at < 2) continue;
      final phones = _stem(
        word.replaceRange(at, at + british.length, american),
        2,
      );
      if (phones != null) return phones;
    }
    return null;
  }

  static final _opening = RegExp("^([^aeiouy']*)[aeiouy]");
  static final _closing = RegExp(r"[aeiouy]([^aeiouy']*)$");
  static final _consonantRun = RegExp('[^aeiouy]{6}');

  /// Whether [word] opens and closes as English words do; "incl" and "pgup" do
  /// not.
  bool _isWordlike(String word) =>
      _opens.contains(_opening.firstMatch(word)?[1]) &&
      _closes.contains(_closing.firstMatch(word)?[1]) &&
      !_consonantRun.hasMatch(word);
}
