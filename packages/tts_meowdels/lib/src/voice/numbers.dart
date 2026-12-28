/// Numbers as the words a person says.
library;

const _ones = [
  'zero', 'one', 'two', 'three', 'four', 'five', 'six', 'seven', 'eight', //
  'nine', 'ten', 'eleven', 'twelve', 'thirteen', 'fourteen', 'fifteen',
  'sixteen', 'seventeen', 'eighteen', 'nineteen',
];
const _tens = [
  '', '', 'twenty', 'thirty', 'forty', 'fifty', 'sixty', 'seventy', //
  'eighty', 'ninety',
];
const _scales = ['', 'thousand', 'million', 'billion', 'trillion'];

final Set<String> _numberWords = {..._ones, ..._tens, ..._scales, 'hundred'}
  ..remove('');

bool isNumberWord(String word) => _numberWords.contains(word);

List<String> digitByDigit(String digits) => [
  for (final unit in digits.codeUnits) _ones[unit - 0x30],
];

List<String> _under1000(int n) => [
  if (n >= 100) ...[_ones[n ~/ 100], 'hundred'],
  if (n % 100 >= 20) ...[
    _tens[n % 100 ~/ 10],
    if (n % 10 > 0) _ones[n % 10],
  ] else if (n % 100 > 0)
    _ones[n % 100],
];

/// "148" is one hundred forty eight. A leading zero or more than fifteen
/// digits reads digit by digit.
List<String> cardinal(String digits) {
  if (digits.length > 15 || (digits.length > 1 && digits.startsWith('0'))) {
    return digitByDigit(digits);
  }
  var rest = int.parse(digits);
  if (rest == 0) return ['zero'];
  final groups = <List<String>>[];
  for (var scale = 0; rest > 0; scale++, rest ~/= 1000) {
    if (rest % 1000 > 0) {
      groups.add([..._under1000(rest % 1000), if (scale > 0) _scales[scale]]);
    }
  }
  return [for (final group in groups.reversed) ...group];
}

/// Two digits at a time, as in a port, a status code or x86_64: 7777, 8080,
/// 404, 256.
List<String> pairs(String digits) {
  if (digits.length <= 2) return cardinal(digits);
  if (digits.length > 4 || digits.startsWith('0')) return digitByDigit(digits);
  if (digits.endsWith('000')) return cardinal(digits);
  final cut = digits.length - 2;
  final low = digits.substring(cut);
  return [
    ...cardinal(digits.substring(0, cut)),
    if (low == '00')
      'hundred'
    else if (low.startsWith('0')) ...[
      'oh',
      ...cardinal(low.substring(1)),
    ] else
      ...cardinal(low),
  ];
}

List<String> year(String digits) =>
    digits.startsWith('200') ? cardinal(digits) : pairs(digits);

/// "1980s" as [tens], its first three digits: nineteen eighties, two thousands.
List<String> decade(String tens) {
  final words = year('${tens}0');
  final last = words.removeLast();
  return [
    ...words,
    if (last.endsWith('y'))
      '${last.substring(0, last.length - 1)}ies'
    else
      '${last}s',
  ];
}

const _ordinals = {
  'one': 'first', 'two': 'second', 'three': 'third', 'five': 'fifth', //
  'eight': 'eighth', 'nine': 'ninth', 'twelve': 'twelfth',
};

List<String> ordinal(String digits) {
  final words = cardinal(digits);
  final last = words.removeLast();
  return [
    ...words,
    _ordinals[last] ??
        (last.endsWith('y')
            ? '${last.substring(0, last.length - 1)}ieth'
            : '${last}th'),
  ];
}
