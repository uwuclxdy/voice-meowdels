import 'dart:math';

/// Where each word the voice says stands in the text the screen shows: the
/// stretch of that text lit while the word is said, as `start` to `end` in
/// UTF-16 units.
///
/// The voice says many things otherwise than they are written ("/etc/nginx/
/// nginx.conf" is "nginx dot conf", "148" is "one hundred forty eight"). So a
/// stretch is one or more whole runs of the shown text between spaces, and the
/// words a written run is said as share its stretch.
typedef Stretch = ({int start, int end});

/// One stretch per word of [said], in order, never going back. [said] holds
/// the words the voice says for [shown], as far as it says them, and
/// [wordsOf] the words it says for any text, as it spells them in [said].
///
/// The voice tells which words a run is said as: where the words it says for
/// the text up to the end of a run are the first words of [said], every word
/// before them belongs to that run or one before it. Each such end is a
/// boundary, and the words between two boundaries light the runs between them
/// as one stretch: one run, unless the voice reads a run otherwise with what
/// comes after it ("5 - 3 = 2" is "five minus three equals two"). A run no word
/// belongs to is one the voice leaves out.
List<Stretch> spokenStretches(
  String shown,
  List<String> said,
  List<String> Function(String text) wordsOf,
) {
  final runs = [for (final m in _run.allMatches(shown)) (m.start, m.end)];
  if (runs.isEmpty || said.isEmpty) {
    return [for (final _ in said) (start: 0, end: shown.length)];
  }
  // Each boundary: a run, and how many words of [said] its end has said.
  final ends = <(int, int)>[(-1, 0)];
  for (var run = 0; run < runs.length && ends.last.$2 < said.length; run++) {
    final (last, before) = ends.last;
    // The runs since the last boundary, read on their own, as a first try:
    // the voice reads most runs the same with or without what is before.
    if (_begins(
          said,
          before,
          wordsOf(shown.substring(runs[last + 1].$1, runs[run].$2)),
        )
        case final words?) {
      ends.add((run, before + words));
      continue;
    }
    if (_begins(said, 0, wordsOf(shown.substring(0, runs[run].$2)))
        case final words? when words >= before) {
      ends.add((run, words));
    }
  }
  // Words of [said] no run's end accounts for go to the runs after the last
  // boundary.
  if (ends.last.$2 < said.length) {
    if (ends.last.$1 == runs.length - 1) ends.removeLast();
    ends.add((runs.length - 1, said.length));
  }

  final out = <Stretch>[];
  for (var i = 1; i < ends.length; i++) {
    var (first, from) = ends[i - 1];
    var (last, to) = ends[i];
    first++;
    // A run at either end that the rest says every word without, as a fence's
    // "```bash" before its first line, is one the voice leaves out.
    bool sayAll(int a, int z) =>
        _says(said, from, to, wordsOf(shown.substring(runs[a].$1, runs[z].$2)));
    while (from < to && first < last && sayAll(first + 1, last)) {
      first++;
    }
    while (from < to && first < last && sayAll(first, last - 1)) {
      last--;
    }
    final stretch = (start: runs[first].$1, end: runs[last].$2);
    for (var word = from; word < to; word++) {
      out.add(stretch);
    }
  }
  return out;
}

/// Whether [words] are the words of [said] from [from] to [to].
bool _says(List<String> said, int from, int to, List<String> words) {
  if (words.length != to - from) return false;
  for (var i = 0; i < words.length; i++) {
    if (words[i] != said[from + i]) return false;
  }
  return true;
}

/// How many words of [said] from [at] on [words] are, the words past its end
/// left out; null when they are not those words.
int? _begins(List<String> said, int at, List<String> words) {
  final count = min(words.length, said.length - at);
  for (var i = 0; i < count; i++) {
    if (words[i] != said[at + i]) return null;
  }
  return count;
}

/// The runs of [shown] that [start] to [end] touches, as one stretch: what the
/// system voice reports it says is a stretch of the text it was given.
Stretch stretchAround(String shown, int start, int end) {
  var from = start.clamp(0, shown.length);
  var to = max(from, end.clamp(0, shown.length));
  while (from > 0 && !_space.hasMatch(shown[from - 1])) {
    from--;
  }
  while (to < shown.length && !_space.hasMatch(shown[to])) {
    to++;
  }
  return (start: from, end: to);
}

final _run = RegExp(r'\S+');
final _space = RegExp(r'\s');
