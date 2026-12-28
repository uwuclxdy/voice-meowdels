/// The ARPAbet phones the lexicon, the names list and the model share, and
/// their spelling in the IPA that Kokoro v0.19 was trained to read.
library;

const _vowelBases = [
  'AA', 'AE', 'AH', 'AO', 'AW', 'AY', 'EH', 'ER', 'EY', 'IH', 'IY', 'OW', //
  'OY', 'UH', 'UW',
];

/// Every phone, in the order the lexicon file and the model number them.
final List<String> phones = [
  'B', 'CH', 'D', 'DH', 'F', 'G', 'HH', 'JH', 'K', 'L', 'M', 'N', 'NG', 'P', //
  'R', 'S', 'SH', 'T', 'TH', 'V', 'W', 'Y', 'Z', 'ZH',
  for (final vowel in _vowelBases)
    for (final stress in ['0', '1', '2']) '$vowel$stress',
];

/// Every symbol the package sends to Kokoro: what [toIpa] writes, the space
/// between words, and the marks a pause holds.
const String speechSymbols =
    ' !,.:;?abdefhijklmnopstuvwzæðŋɑɔəɚɛɜɡɪɹɾʃʊʌʒʔˈˌː̩θᵻ—';

/// A vowel carries its stress as a third letter; no consonant has three.
bool isVowel(String phone) => phone.length == 3;
int stressOf(String phone) => isVowel(phone) ? phone.codeUnitAt(2) - 0x30 : 0;
String baseOf(String phone) => isVowel(phone) ? phone.substring(0, 2) : phone;

/// [reading] with every primary stress made [to]: 2 for a compound's second
/// part, 0 for an unstressed little word.
List<String> restress(List<String> reading, int to) => [
  for (final p in reading)
    if (stressOf(p) == 1) '${baseOf(p)}$to' else p,
];

List<String> unstressed(List<String> reading) => [
  for (final p in reading)
    if (isVowel(p)) '${baseOf(p)}0' else p,
];

const _consonantIpa = {
  'B': 'b', 'CH': 'tʃ', 'D': 'd', 'DH': 'ð', 'F': 'f', 'G': 'ɡ', 'HH': 'h', //
  'JH': 'dʒ', 'K': 'k', 'L': 'l', 'M': 'm', 'N': 'n', 'NG': 'ŋ', 'P': 'p',
  'R': 'ɹ', 'S': 's', 'SH': 'ʃ', 'T': 't', 'TH': 'θ', 'V': 'v', 'W': 'w',
  'Y': 'j', 'Z': 'z', 'ZH': 'ʒ',
  // The beat of a word with no vowel, as the names list marks it.
  'ˈ': 'ˈ',
};
const _vowelIpa = {
  'AA': 'ɑː', 'AE': 'æ', 'AH': 'ʌ', 'AO': 'ɔː', 'AW': 'aʊ', 'AY': 'aɪ', //
  'EH': 'ɛ', 'ER': 'ɜː', 'EY': 'eɪ', 'IH': 'ɪ', 'IY': 'iː', 'OW': 'oʊ',
  'OY': 'ɔɪ', 'UH': 'ʊ', 'UW': 'uː',
};

final Set<String> _known = {...phones, 'ˈ'};

/// One word's phones as IPA. [linkR]: the next word starts with a vowel, so a
/// final ER keeps its R.
String toIpa(List<String> reading, {bool linkR = false}) {
  // A phone nobody knows would put "null" into the speech.
  for (final phone in reading) {
    if (!_known.contains(phone)) {
      throw ArgumentError.value(phone, 'reading', 'holds an unknown phone');
    }
  }
  final out = StringBuffer();
  String at(int i) => i >= 0 && i < reading.length ? reading[i] : '';
  for (var i = 0; i < reading.length; i++) {
    final phone = reading[i];
    final next = at(i + 1);
    if (isVowel(phone)) {
      out.write(
        _vowel(
          phone,
          previous: at(i - 1),
          next: next,
          last: i + 2 >= reading.length,
          linkR: linkR,
        ),
      );
      continue;
    }
    final previous = at(i - 1);
    final flaps =
        phone == 'T' &&
        isVowel(next) &&
        stressOf(next) == 0 &&
        (isVowel(previous) || previous == 'R');
    if (!flaps) {
      out.write(_consonantIpa[phone]);
    } else if (next != 'AH0' || at(i + 2) != 'N') {
      out.write('ɾ'); // "water", "city": the American tap
    } else if (stressOf(previous) > 0) {
      // "button": the T closes the throat and the N carries the syllable.
      out.write('ʔn̩');
      i += 2;
    } else {
      out.write('t');
    }
  }
  return out.toString();
}

String _vowel(
  String phone, {
  required String previous,
  required String next,
  required bool last,
  required bool linkR,
}) {
  final stress = stressOf(phone);
  final base = baseOf(phone);
  final mark = switch (stress) {
    1 => 'ˈ',
    2 => 'ˌ',
    _ => '',
  };
  if (base == 'ER') {
    final link = next.isEmpty ? linkR : isVowel(next);
    return '$mark${stress == 0 ? 'ɚ' : 'ɜː'}${link ? 'ɹ' : ''}';
  }
  final beforeR = switch (base) {
    _ when next != 'R' => null,
    'AO' || 'OW' => 'oː',
    'IH' || 'IY' => 'ɪ',
    'EH' || 'AE' || 'EY' => 'ɛ',
    'UH' || 'UW' => 'ʊ',
    _ => null,
  };
  // "needed", "boxes": the ending's vowel is neither a schwa nor an IH.
  final ending = last && (next == 'D' || next == 'Z') && previous.isNotEmpty;
  final sound =
      beforeR ??
      switch (base) {
        'AH' when stress == 0 => 'ə',
        'AO' when const {'F', 'S', 'TH', 'NG'}.contains(next) => 'ɔ',
        'IY' when stress == 0 => 'i',
        'IH' when stress == 0 && ending => 'ᵻ',
        _ => _vowelIpa[base]!,
      };
  return '$mark$sound';
}
