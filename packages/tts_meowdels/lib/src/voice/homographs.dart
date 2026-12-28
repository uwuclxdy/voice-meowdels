/// One spelling, two words: which one the neighbours make it.
library;

import 'package:tts_meowdels/src/voice/word_set.dart';

/// The phones of the word at [i] among its neighbours, or null when it has
/// only one reading. [sentence] holds the sentence's words in lower case.
List<String>? homograph(List<String> sentence, int i) =>
    _reading(sentence, i)?.split(' ');

/// How [word] reads as a noun, or null when it is no noun with a verb's twin.
List<String>? nounReading(String word) => _pairs[word]?.noun.split(' ');

String? _reading(List<String> sentence, int i) {
  final word = sentence[i];
  String at(int k) => k >= 0 && k < sentence.length ? sentence[k] : '';
  final before = at(i - 1);
  final next = at(i + 1);

  switch (word) {
    case 'a':
      return 'AH0';
    case 'read':
      return _isPastRead(sentence, i) ? 'R EH1 D' : 'R IY1 D';
    case 'lives':
      return _isNoun(before, next) ? 'L AY1 V Z' : 'L IH1 V Z';
    case 'live':
      final stays =
          _place.contains(next) &&
          before.isNotEmpty &&
          !_toBe.contains(before) &&
          !_goes.contains(before);
      return _verbAhead.contains(before) || stays ? 'L IH1 V' : 'L AY1 V';
    case 'close':
      final near = next == 'to' || next == 'enough' || _degree.contains(before);
      return near ? 'K L OW1 S' : 'K L OW1 Z';
    case 'use' || 'uses' || 'reuse' || 'reuses':
      return [
        if (word.startsWith('re')) 'R IY0',
        if (_isNoun(before, next)) 'Y UW1 S' else 'Y UW1 Z',
        if (word.endsWith('s')) 'AH0 Z',
      ].join(' ');
    case 'used':
      final habit =
          next == 'to' && !_toBe.contains(before) && !_have.contains(before);
      return habit ? 'Y UW1 S T' : 'Y UW1 Z D';
    case 'lead':
      return 'L IY1 D';
    case 'does':
      return 'D AH1 Z';
    case 'minute':
      return 'M IH1 N AH0 T';
    case 'wind':
      return next == 'down' || next == 'up' ? 'W AY1 N D' : 'W IH1 N D';
    case 'content':
      final pleased = _toBe.contains(before) && next == 'with';
      return pleased ? 'K AH0 N T EH1 N T' : 'K AA1 N T EH2 N T';
    case 'resume':
      return 'R IH0 Z UW1 M';
    case 'excuse':
      return _isNoun(before, next) ? 'IH0 K S K Y UW1 S' : 'IH0 K S K Y UW1 Z';
  }
  final pair = _pairs[word];
  if (pair == null) return null;
  return _isVerb(before, next, opens: pair.opens) ? pair.verb : pair.noun;
}

/// "have read", "was read", and "I read" beside another verb in the past.
bool _isPastRead(List<String> sentence, int i) {
  final before = i > 0 ? sentence[i - 1] : '';
  final beforeThat = i > 1 ? sentence[i - 2] : '';
  if (_toBe.contains(before) || _have.contains(before) || before == 'already') {
    return true;
  }
  if (_have.contains(beforeThat) && !_verbAhead.contains(before)) return true;
  return _subject.contains(before) &&
      sentence.any(
        (w) => _pastMarks.contains(w) || (w.length > 4 && w.endsWith('ed')),
      );
}

bool _isNoun(String before, String next) =>
    _determiner.contains(before) ||
    _preposition.contains(before) ||
    const {'of', 'case', 'cases'}.contains(next);

/// [opens]: whether the word is a verb when it opens the sentence.
bool _isVerb(String before, String next, {required bool opens}) {
  if (_determiner.contains(before) ||
      _preposition.contains(before) ||
      _toBe.contains(before)) {
    return false;
  }
  if (_verbAhead.contains(before) || _object.contains(next)) return true;
  return opens && const {'', 'and', 'or'}.contains(before);
}

final Set<String> _toBe = wordSet(
  "is are was were be been being am isn't wasn't aren't i'm it's that's "
  "they're we're get gets got",
);
final Set<String> _have = wordSet(
  "have has had i've we've you've they've hasn't haven't hadn't having",
);
final Set<String> _subject = wordSet('i we they you he she who');
final Set<String> _verbAhead = wordSet(
  "to will would can could should must may might please don't doesn't "
  "didn't can't won't shouldn't couldn't i'll we'll you'll it'll let's do "
  "did not cannot never now then just also always i we you they i'd",
);
final Set<String> _determiner = wordSet(
  'the a an this that these those my your our its his her their no each '
  'every any some one another which what new old first last next per same '
  'whole full single two three',
);
final Set<String> _preposition = wordSet(
  'of in for with from by on under at without into as about between after '
  'before',
);
final Set<String> _pastMarks = wordSet(
  'found was were did yesterday ago said ran wrote had went saw took made '
  "got didn't wasn't",
);
final Set<String> _place = wordSet(
  'in under at on here there with alongside next inside outside beside '
  'elsewhere together where',
);
final Set<String> _goes = wordSet(
  'go goes went going gone still now stays stay it back',
);
final Set<String> _degree = wordSet('so very too pretty really how as');
final Set<String> _object = wordSet(
  'the a an this that it them your my our its every each all any one '
  'those these what how me us',
);

/// The noun's (or adjective's) reading, the verb's, and whether the word is a
/// verb when it opens a sentence.
typedef _Pair = ({String noun, String verb, bool opens});

final Map<String, _Pair> _pairs = {
  for (final [word, noun, verb, ...opens]
      in _pairTable.trim().split('\n').map((row) => row.split(' | ')))
    word: (noun: noun, verb: verb, opens: opens.isNotEmpty),
};

// word | noun | verb, then "opens" when it opens a sentence as a verb.
const _pairTable = '''
record | R EH1 K ER0 D | R IH0 K AO1 R D
records | R EH1 K ER0 D Z | R IH0 K AO1 R D Z
project | P R AA1 JH EH0 K T | P R AH0 JH EH1 K T
projects | P R AA1 JH EH0 K T S | P R AH0 JH EH1 K T S
object | AA1 B JH EH0 K T | AH0 B JH EH1 K T
objects | AA1 B JH EH0 K T S | AH0 B JH EH1 K T S
present | P R EH1 Z AH0 N T | P R IH0 Z EH1 N T
presents | P R EH1 Z AH0 N T S | P R IH0 Z EH1 N T S | opens
contract | K AA1 N T R AE2 K T | K AH0 N T R AE1 K T
conflict | K AA1 N F L IH0 K T | K AH0 N F L IH1 K T
conflicts | K AA1 N F L IH0 K T S | K AH0 N F L IH1 K T S
permit | P ER1 M IH2 T | P ER0 M IH1 T | opens
reject | R IY1 JH EH0 K T | R IH0 JH EH1 K T | opens
progress | P R AA1 G R EH2 S | P R AH0 G R EH1 S
separate | S EH1 P ER0 AH0 T | S EH1 P ER0 EY2 T
duplicate | D UW1 P L AH0 K AH0 T | D UW1 P L AH0 K EY2 T
duplicates | D UW1 P L AH0 K AH0 T S | D UW1 P L AH0 K EY2 T S
estimate | EH1 S T AH0 M AH0 T | EH1 S T AH0 M EY2 T
estimates | EH1 S T AH0 M AH0 T S | EH1 S T AH0 M EY2 T S
alternate | AO1 L T ER0 N AH0 T | AO1 L T ER0 N EY2 T
delegate | D EH1 L AH0 G AH0 T | D EH1 L AH0 G EY2 T | opens
delegates | D EH1 L AH0 G AH0 T S | D EH1 L AH0 G EY2 T S | opens
associate | AH0 S OW1 SH IY0 AH0 T | AH0 S OW1 SH IY0 EY2 T | opens
approximate | AH0 P R AA1 K S AH0 M AH0 T | AH0 P R AA1 K S AH0 M EY2 T
aggregate | AE1 G R AH0 G AH0 T | AE1 G R AH0 G EY2 T
coordinate | K OW0 AO1 R D AH0 N AH0 T | K OW0 AO1 R D AH0 N EY2 T | opens
deliberate | D IH0 L IH1 B ER0 AH0 T | D IH0 L IH1 B ER0 EY2 T
moderate | M AA1 D ER0 AH0 T | M AA1 D ER0 EY2 T
appropriate | AH0 P R OW1 P R IY0 AH0 T | AH0 P R OW1 P R IY0 EY2 T
import | IH1 M P AO2 R T | IH0 M P AO1 R T | opens
imports | IH1 M P AO2 R T S | IH0 M P AO1 R T S
export | EH1 K S P AO2 R T | EH0 K S P AO1 R T | opens
exports | EH1 K S P AO2 R T S | EH0 K S P AO1 R T S
insert | IH1 N S ER2 T | IH0 N S ER1 T | opens
increase | IH1 N K R IY2 S | IH0 N K R IY1 S | opens
decrease | D IY1 K R IY2 S | D IH0 K R IY1 S | opens
attribute | AE1 T R IH0 B Y UW2 T | AH0 T R IH1 B Y UW2 T
attributes | AE1 T R IH0 B Y UW2 T S | AH0 T R IH1 B Y UW2 T S
convert | K AA1 N V ER2 T | K AH0 N V ER1 T | opens
extract | EH1 K S T R AE2 K T | IH0 K S T R AE1 K T | opens
compact | K AA1 M P AE2 K T | K AH0 M P AE1 K T | opens
compress | K AA1 M P R EH2 S | K AH0 M P R EH1 S | opens
contrast | K AA1 N T R AE2 S T | K AH0 N T R AE1 S T
perfect | P ER1 F IH0 K T | P ER0 F EH1 K T
subject | S AH1 B JH IH0 K T | S AH0 B JH EH1 K T
suspect | S AH1 S P EH2 K T | S AH0 S P EH1 K T | opens
update | AH1 P D EY2 T | AH0 P D EY1 T | opens
updates | AH1 P D EY2 T S | AH0 P D EY1 T S
upgrade | AH1 P G R EY2 D | AH0 P G R EY1 D | opens
house | HH AW1 S | HH AW1 Z
abuse | AH0 B Y UW1 S | AH0 B Y UW1 Z
tear | T IH1 R | T EH1 R | opens
address | AE1 D R EH2 S | AH0 D R EH1 S | opens
transfer | T R AE1 N S F ER0 | T R AE0 N S F ER1 | opens
overlap | OW1 V ER0 L AE2 P | OW2 V ER0 L AE1 P
rewrite | R IY1 R AY2 T | R IY0 R AY1 T | opens
replay | R IY1 P L EY2 | R IY0 P L EY1 | opens
reset | R IY1 S EH2 T | R IY0 S EH1 T | opens
redirect | R IY1 D ER0 EH2 K T | R IY2 D ER0 EH1 K T | opens
''';
