/// Characters past ASCII, brought down to the few the normalizer reads.
library;

/// Signs that stay as they are, each with the words it is said as.
const signNames = {
  '°': 'degrees', '×': 'by', '÷': 'divided by', '±': 'plus or minus', //
  '−': 'minus', '∞': 'infinity', '√': 'square root of', '∑': 'sum of',
  '¬': 'not', '≡': 'is identical to', '∈': 'in', '‰': 'per thousand',
  '§': 'section', '©': 'copyright', '↑': 'up', '↓': 'down',
  '✓': 'check', '✗': 'cross', '€': 'euros', '£': 'pounds', '¥': 'yen',
  '¢': 'cents', '₹': 'rupees', '₽': 'rubles', '₩': 'won', '₿': 'bitcoin',
  '½': 'one half', '⅓': 'one third', '⅔': 'two thirds', '¼': 'one quarter',
  '¾': 'three quarters', '⅕': 'one fifth', '⅖': 'two fifths',
  '⅗': 'three fifths', '⅘': 'four fifths', '⅙': 'one sixth',
  '⅚': 'five sixths', '⅛': 'one eighth', '⅜': 'three eighths',
  '⅝': 'five eighths', '⅞': 'seven eighths',
};

/// [text] in ASCII, the long dash and the signs of [signNames]. A letter with
/// an accent is its plain letter, a picture is a beat, and a script this voice
/// cannot read is said to be there: once for a whole run of its words.
String plainCharacters(String text) {
  final out = StringBuffer();
  final runes = text
      .replaceAllMapped(_spacedThousands, (m) => m[0]!.replaceAll(_space, ','))
      .replaceAllMapped(_micro, _microUnit)
      .runes
      .toList();
  var inForeign = false;
  for (final (i, rune) in runes.indexed) {
    final c = String.fromCharCode(rune);
    if (rune < 0x80) {
      if (_letterOrNumber.hasMatch(c)) inForeign = false;
      out.write(c);
      continue;
    }
    final previous = i == 0 ? '' : String.fromCharCode(runes[i - 1]);
    final next = i + 1 == runes.length ? '' : String.fromCharCode(runes[i + 1]);
    final plain =
        _latin(c, next) ??
        _shifted(rune) ??
        _minus(c, previous, next) ??
        _raised(c, previous) ??
        _greek(c, previous, next) ??
        _same[c] ??
        (signNames.containsKey(c) ? c : null);
    if (plain != null) {
      out.write(plain);
      if (_letterOrNumber.hasMatch(plain)) inForeign = false;
    } else if (_letterOrNumber.hasMatch(c)) {
      if (!inForeign) out.write(' foreign word ');
      inForeign = true;
    } else if (_space.hasMatch(c)) {
      out.write(' ');
    } else if (!_invisible.hasMatch(c)) {
      out.write(' , ');
    }
  }
  return out.toString();
}

final _letterOrNumber = RegExp(r'[\p{L}\p{N}]', unicode: true);
final _space = RegExp(r'\p{Z}', unicode: true);

/// Accents written as characters of their own, joiners, a byte order mark.
final _invisible = RegExp(r'[\p{M}\p{Cf}]', unicode: true);

/// "3 482" with a space that does not break the line.
final _spacedThousands = RegExp(
  '(?<![0-9.,])[0-9]{1,3}(?:[\u{a0}\u{2009}\u{202f}][0-9]{3})+(?![0-9])',
);

/// Letters and what they are without their accents, as Unicode's own canonical
/// decomposition has them; those it does not take apart ("ł", "ø") by hand.
const _accented = {
  'àáâãäåāăąǎǟǡǻȁȃȧḁẚạảấầẩẫậắằẳẵặªⱥ': 'a', 'æǣǽ': 'ae', 'ƀḃḅḇɓ': 'b', //
  'çćĉċčƈȼḉ': 'c', 'ďđðȡḋḍḏḑḓɗ': 'd', 'ȸ': 'db', 'ǆǳ': 'dz',
  'èéêëēĕėęěǝȅȇȩɇḕḗḙḛḝẹẻẽếềểễệəɛ': 'e', 'ƒḟ': 'f', 'ĝğġģǥǧǵḡɠ': 'g',
  'ĥħȟḣḥḧḩḫẖ': 'h', 'ìíîïĩīĭįıǐȉȋḭḯỉịɨ': 'i', 'ĳ': 'ij', 'ĵǰȷɉ': 'j',
  'ķĸƙǩḱḳḵ': 'k', 'ĺļľŀłƚȴḷḹḻḽ': 'l', 'ǉ': 'lj', 'ḿṁṃ': 'm',
  'ñńņňŉƞǹȵṅṇṉṋɲ': 'n', 'ŋ': 'ng', 'ǌ': 'nj',
  'òóôõöøōŏőơǒǫǭǿȍȏȫȭȯȱṍṏṑṓọỏốồổỗộớờởỡợºɔ': 'o', 'œ': 'oe', 'ƥṕṗ': 'p',
  'ɋ': 'q', 'ȹ': 'qp', 'ŕŗřȑȓɍṙṛṝṟ': 'r', 'śŝşšſșȿṡṣṥṧṩẛẜẝ': 's', 'ß': 'ss',
  'ţťŧƭțȶṫṭṯṱẗ': 't', 'þ': 'th', 'ùúûüũūŭůűųưǔǖǘǚǜȕȗṳṵṷṹṻụủứừửữựʉ': 'u',
  'ṽṿʋ': 'v', 'ŵẁẃẅẇẉẘ': 'w', 'ẋẍ': 'x', 'ýÿŷƴȳɏẏẙỳỵỷỹ': 'y',
  'źżžƶȥɀẑẓẕ': 'z', 'ﬀ': 'ff', 'ﬁ': 'fi', 'ﬂ': 'fl', 'ﬃ': 'ffi', 'ﬄ': 'ffl',
  'ﬅﬆ': 'st',
};
final Map<String, String> _letters = {
  for (final MapEntry(key: letters, value: plain) in _accented.entries)
    for (final letter in letters.split('')) letter: plain,
};

/// The plain letters of [c]. A capital that stands for two ("Æ") has a small
/// second one before a small letter: "Æther" is one word.
String? _latin(String c, String next) {
  final small = _letters[c];
  if (small != null) return small;
  if (c == 'İ') return 'I';
  final plain = _letters[c.toLowerCase()];
  if (plain == null) return null;
  return next == next.toUpperCase()
      ? plain.toUpperCase()
      : plain[0].toUpperCase() + plain.substring(1);
}

/// Alphabets Unicode holds again elsewhere: full width, bold and the like for
/// mathematics, and numbers in a circle.
String? _shifted(int rune) => switch (rune) {
  >= 0xff01 && <= 0xff5e => String.fromCharCode(rune - 0xfee0),
  >= 0x1d400 && <= 0x1d6a3 => String.fromCharCode(
    (rune - 0x1d400) % 52 + ((rune - 0x1d400) % 52 < 26 ? 0x41 : 0x47),
  ),
  >= 0x1d7ce && <= 0x1d7ff => '${(rune - 0x1d7ce) % 10}',
  >= 0x2460 && <= 0x2473 => ' ${rune - 0x245f} ',
  >= 0x2080 && <= 0x2089 => '${rune - 0x2080}',
  _ => null,
};

const _powers = '⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻ⁿ';

/// "10²" is "10^2".
String? _raised(String c, String previous) {
  final at = _powers.indexOf(c);
  if (at < 0) return null;
  final opens = !_isRaised(previous);
  return '${opens ? '^' : ''}${'0123456789+-n'[at]}';
}

bool _isRaised(String c) => c.isNotEmpty && _powers.contains(c);

const _minuses = '−﹣₋➖⁻';
final _joinsMinus = RegExp(r'[\p{L}\p{N})\]]', unicode: true);
final _opensAmount = RegExp(r'[0-9.$€£¥]');

/// A minus sign in its own character is never a dash: the hyphen an amount
/// opens with, else the sign itself.
String? _minus(String c, String previous, String next) {
  if (!_minuses.contains(c) || _isRaised(next)) return null;
  return _opensAmount.hasMatch(next) && !_joinsMinus.hasMatch(previous)
      ? '-'
      : '−';
}

const _isGreek = '\u{370}-\u{3ff}\u{1f00}-\u{1fff}';
final _greekLetter = RegExp('[$_isGreek]');
final _beforeOhm = RegExp('[0-9kM]');
const _greekNames = {
  'α': 'alpha', 'β': 'beta', 'γ': 'gamma', 'δ': 'delta', 'ε': 'epsilon', //
  'ζ': 'zeta', 'η': 'eta', 'θ': 'theta', 'ι': 'iota', 'κ': 'kappa',
  'λ': 'lambda', 'ν': 'nu', 'ξ': 'xi', 'ο': 'omicron', 'π': 'pi', 'ρ': 'rho',
  'σ': 'sigma', 'τ': 'tau', 'υ': 'upsilon', 'φ': 'phi', 'χ': 'chi',
  'ψ': 'psi', 'ω': 'omega',
};

/// A Greek letter on its own is a symbol with a name; a word of them is
/// foreign.
String? _greek(String c, String previous, String next) {
  if (_greekLetter.hasMatch(previous) || _greekLetter.hasMatch(next)) {
    return null;
  }
  final isOhm = c == '\u{2126}' || (c == 'Ω' && _beforeOhm.hasMatch(previous));
  if (isOhm) return ' ohms ';
  final name = _greekNames[c.toLowerCase()];
  return name == null ? null : ' $name ';
}

/// The micro sign, the Greek letter it looks like and the mathematical ones.
final _micro = RegExp(
  '(?<![$_isGreek])[\u{b5}\u{3bc}\u{1d6cd}\u{1d707}\u{1d741}\u{1d77b}\u{1d7b5}]'
  '(?![$_isGreek])([A-Za-z]*)',
  unicode: true,
);
const _microUnits = {
  's': 'seconds', 'sec': 'seconds', 'm': 'meters', 'g': 'grams', //
  'l': 'liters', 'L': 'liters', 'A': 'amps', 'V': 'volts', 'W': 'watts',
  'F': 'farads', 'H': 'henries',
};

/// "8 µs" is "8 microseconds", "µservice" "microservice".
String _microUnit(Match m) {
  final letters = m[1]!;
  if (letters.isEmpty) return m[0]!.startsWith('\u{b5}') ? 'micro' : 'mu';
  return 'micro${_microUnits[letters] ?? letters}';
}

/// Other ways to write what ASCII, or a sign of [signNames], already says.
const _same = {
  '’': "'", '‘': "'", '‛': "'", '´': "'", '′': "'", '‹': "'", '›': "'", //
  '“': '"', '”': '"', '„': '"', '‟': '"', '″': '"', '«': '"', '»': '"',
  '‐': '-', '‑': '-', '‒': '-', '–': '-', '—': ' — ', '―': ' — ',
  '…': '...', '⋯': '...', '→': ' -> ', '⇒': ' -> ', '➜': ' -> ', '➡': ' -> ',
  '⟶': ' -> ', '←': ' <- ', '⇐': ' <- ', '↔': ' <-> ', '⇔': ' <-> ',
  '⬆': '↑', '⬇': '↓', '≥': '>=', '≤': '<=', '≠': '!=', '≈': '~', '∼': '~',
  '✔': '✓', '✅': '✓', '☑': '✓', '✘': '✗', '❌': '✗', '✖': '✗', '✕': '✗',
  '∙': ' , ', '·': ' , ', '•': ' , ', 'ℹ': ' , ', '│': ' | ', '┃': ' | ',
  '™': '', '®': '', '№': 'number ', '℃': '°C', '℉': '°F', '\u{212a}': 'K',
  '\u{85}': '\n', '\u{2028}': '\n', '\u{2029}': '\n', //
  '㎜': 'mm', '㎝': 'cm', '㎞': 'km', '㎏': 'kg', '㎎': 'mg', '㎳': 'ms',
  '㎱': 'ns', '㎲': 'microseconds', '㎛': 'micrometers', '㎍': 'micrograms',
  '㎕': 'microliters', '㎂': 'microamps', '㎶': 'microvolts',
  '㎼': 'microwatts', '㎌': 'microfarads', '㎐': 'Hz', '㎑': 'kHz',
  '㎒': 'MHz', '㎓': 'GHz', '㎅': 'KB', '㎆': 'MB', '㎇': 'GB',
};
