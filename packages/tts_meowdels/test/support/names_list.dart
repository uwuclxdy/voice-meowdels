import 'package:tts_meowdels/src/voice/phones.dart';

/// The entries of a `names.tsv`: each word and its reading.
Map<String, String> names(String list) => {
  for (final line in _entries(list))
    line.split('\t').first: line.split('\t').last,
};

Iterable<String> _entries(String list) =>
    list.split('\n').where((line) => line.isNotEmpty && !line.startsWith('#'));

final _word = RegExp(r"^[A-Za-z0-9](?:[A-Za-z0-9._'-]*[A-Za-z0-9])?$");

/// What is wrong in [list], a `names.tsv`, one line per entry.
List<String> nameProblems(String list) {
  final readings = names(list);
  final seen = <String>{};
  return [
    for (final line in _entries(list))
      if (_problem(line, readings, seen) case final problem?) '$line: $problem',
  ];
}

String? _problem(String line, Map<String, String> readings, Set<String> seen) {
  final cells = line.split('\t');
  if (cells.length == 1) return 'no tab';
  if (cells.length > 2) return 'two tabs';
  final [word, reading] = cells;
  if (!_word.hasMatch(word)) return 'not one word';
  if (!seen.add(word)) return 'twice';
  if (reading == '*') return null;
  if (reading.isEmpty || reading == '=') return 'no reading';
  if (reading.startsWith('= ')) {
    return _reachesItself(word, readings) ? 'reads as itself' : null;
  }
  for (final phone in reading.split(' ')) {
    if (phone != 'ˈ' && !phones.contains(phone)) return 'unknown phone $phone';
  }
  return null;
}

/// Whether reading [word] as other words comes back to it, however far.
bool _reachesItself(String word, Map<String, String> readings) {
  final met = <String>{};
  final next = [word];
  while (next.isNotEmpty) {
    final reading = readings[next.removeLast()] ?? '';
    if (!reading.startsWith('= ')) continue;
    for (final other in reading.substring(2).split(' ')) {
      if (other == word) return true;
      if (met.add(other)) next.add(other);
    }
  }
  return false;
}
