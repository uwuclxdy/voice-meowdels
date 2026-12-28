import 'dart:math';

import 'package:tts_meowdels/src/voice/characters.dart';
import 'package:tts_meowdels/src/voice/markup.dart';
import 'package:tts_meowdels/src/voice/numbers.dart';
import 'package:tts_meowdels/src/voice/paths.dart';

/// What the normalizer hands on: a [Word] of letters and apostrophes, or a
/// [Pause] Kokoro reads as rhythm.
sealed class Token {
  const new();
}

final class Word extends Token {
  const new(this.text, {this.spell = false});

  final String text;

  /// Say its letters, whatever it looks like.
  final bool spell;
}

final class Pause extends Token {
  const new(this.mark);

  final String mark;

  bool get endsSentence => const {'.', '!', '?'}.contains(mark);
}

/// Splits text an agent writes into words and pauses. Every letter, digit and
/// sign of an amount ends up in some [Word], but for what markup hides, a file
/// path's folders and a long hash's tail.
final class Normalizer {
  /// [isName] knows the written forms that stay whole ("GitHub", "k8s",
  /// "CrashLoopBackOff"), [isWord] every word the lists hold.
  new({required this.isName, required this.isWord});

  final bool Function(String) isName;
  final bool Function(String) isWord;

  List<Token> call(String text) => _Reading(this, text).tokens;
}

/// A written shape and how it is said; false when the shape only looked right.
typedef _Rule = (RegExp, bool Function(_Reading, RegExpMatch));

/// One text on its way to tokens.
final class _Reading {
  new(this._lists, String text) {
    final bare = withoutBrackets(shortenPaths(withoutMarkup(text)));
    for (final line in _tidied(plainCharacters(bare)).split('\n')) {
      final item = line
          .trim()
          .replaceFirst(_bullet, '')
          .replaceFirstMapped(_listNumber, (m) => '${m[1]}, ');
      if (item.isEmpty) continue;
      item.split(_space).forEach(_field);
      _pause('.', weak: true);
    }
  }

  final Normalizer _lists;
  final List<Token> tokens = [];

  static final _space = RegExp(r'\s+');

  /// A list's mark or a quote's; "> 5 ms" and "+ 3 tests" hold a sign.
  static final _bullet = RegExp(r'^(?:#+|[-*]|\+(?!\s+\d)|>(?!\s*\d))\s+');
  static final _listNumber = RegExp(r'^(\d+)[.)]\s+');

  static final _tableRule = RegExp(
    r'^\s*(?:\|\s*:?-+:?\s*\||\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)+\|?)\s*$',
  );
  static final _row = RegExp(r'^\s*\|(?![|=>])');

  /// In a table's row two bars hold an empty cell, unless spaces part them.
  static final _cellBar = RegExp(
    r'\\?(?<!\|)\|(?!\|)|(?<!\s)\|\|+|\|\|+(?!\s)',
  );
  static final _bar = RegExp(r'\\?(?<![|<])\|(?![|=>])');

  /// A bar parts what stands around it, in a table, a command or a type.
  static String _withoutBars(String text) {
    if (!text.contains('|')) return text;
    final lines = text.split('\n');
    final isTable = lines.any(_tableRule.hasMatch);
    return [
      for (final line in lines)
        if (!_tableRule.hasMatch(line))
          line.replaceAll(
            isTable || _row.hasMatch(line) ? _cellBar : _bar,
            ' , ',
          ),
    ].join('\n');
  }

  static final _power = RegExp(r'(?<=[A-Za-z0-9)])\*\*(?=[-+]?\d)');

  /// "5 - 3 = 2" and "945-837=108"; "columns 1-3 = samples" holds a range.
  static final _subtraction = RegExp(
    r'(?<=\d) - (?=[\d.,]+ ?=)'
    r'|(?<=(?:^|[^\w.,-])[\d.,]*\d)-(?=[\d.,]+=\d)',
  );

  /// "45-20 = 25" is a sum where "pages 11-17 = 16" holds a range: only the
  /// result tells.
  static final _sum = RegExp(
    r'(?<![\w.,-])(\d[\d.,]*(?:-\d[\d.,]*)+)(?= ?={1,2} ?(-?\d[\d.,]*))',
  );

  static String _withMinuses(Match m) {
    final written = m[2]!.replaceAll(',', '').replaceFirst(RegExp(r'\.$'), '');
    final result = double.tryParse(written);
    final parts = [
      for (final part in m[1]!.split('-'))
        double.tryParse(part.replaceAll(',', '')),
    ];
    if (result == null || parts.contains(null)) return m[0]!;
    final difference = parts.nonNulls.reduce((a, b) => a - b);
    final decimals = written.contains('.') ? written.split('.').last.length : 0;
    // The last digit of the result may be rounded.
    final isSum = (difference - result).abs() < 0.6 * pow(10, -decimals);
    return isSum ? m[1]!.replaceAll('-', ' − ') : m[0]!;
  }

  static final _about = RegExp(r'[~≈]\s+(?=[\d$])|≈(?=\S)');
  static final _bothWays = RegExp('<[-=]+>');
  static final _arrow = RegExp('(?:[-=]+> *)+');
  static final _arrowBack = RegExp(r'(?:<-+(?=[\sA-Za-z]) *)+');
  static final _emphasis = RegExp(r'`+|\*\*+|\(\)');

  /// Bars, arrows and what is written in two characters made plain, marks that
  /// only show gone.
  static String _tidied(String text) =>
      _withoutBars(text)
          .replaceAll(_power, '^')
          .replaceAllMapped(_sum, _withMinuses)
          .replaceAll(_subtraction, ' − ')
          .replaceAll(_about, '~')
          .replaceAll(_bothWays, ' to ')
          .replaceAll(_arrow, ' to ')
          .replaceAll(_arrowBack, ' from ')
          .replaceAll(_emphasis, '');

  /// No text needs more signs between two words, and one of signs alone would
  /// go on for minutes.
  static const _mostSigns = 20;
  int _signsInRow = 0;

  void _add(Word word) {
    _signsInRow = 0;
    tokens.add(word);
  }

  void _say(String word) => _add(Word(word));
  void _sayAll(Iterable<String> words) => words.forEach(_say);
  void _spell(String letters) => _add(Word(letters, spell: true));

  /// A sign, by its name.
  void _sign(String name) {
    if (++_signsInRow > _mostSigns) return;
    tokens.addAll(name.split(' ').map(Word.new));
  }

  /// A pause after a word. Of two in a row the sentence's end stays; [weak] is
  /// one the layout implies, which takes the place of a comma's kind.
  void _pause(String mark, {bool weak = false}) {
    if (tokens.isEmpty) return;
    final pause = Pause(mark);
    final last = tokens.last;
    if (last is! Pause) {
      tokens.add(pause);
    } else if (!last.endsSentence && (weak || pause.endsSentence)) {
      tokens.last = pause;
    }
  }

  static final _operators = RegExp(r'^[<>=!&|+~]+$');

  /// What stands before a field, the field, and the marks after it.
  static final _wrapped = RegExp(r'''^(["'(\[{]*)(.*?)([)\]}"'.,:;!?]*)$''');
  static const _dashes = {'—', '-', '--'};

  /// Abbreviations whose last stop is their own.
  static const _dotted = {'e.g', 'i.e', 'a.m', 'p.m', 'vs', 'etc'};

  /// One run of characters between two spaces.
  void _field(String field) {
    if (_operators.hasMatch(field)) return _token(field);
    final m = _wrapped.firstMatch(field)!;
    final lead = m[1]!;
    var core = m[2]!;
    var trail = m[3]!;
    if (lead.contains(RegExp(r'[(\[{]'))) _pause(',', weak: true);
    // "^^" is a face, "/>" the rest of a tag.
    if (const {'', '^^', '/>'}.contains(core)) return _marks(lead + trail);
    if (_dashes.contains(core)) return _pause('—');
    if (core == '/') return _loneSlash(trail);
    if (trail.startsWith('.') && _dotted.contains(core.toLowerCase())) {
      core = core.replaceAll('.', '');
      trail = trail.substring(1);
    }
    if (core.toLowerCase() == 'etc') {
      _sayAll(['et', 'cetera']);
    } else {
      _token(core);
    }
    _marks(trail);
  }

  static const _beforePlace = {
    'on', 'in', 'at', 'to', 'of', 'from', 'under', 'into', 'as', 'is', //
    'mount', 'remount',
  };

  /// "/ is full" and "at /" are the root folder, "10 / 2" holds a sign,
  /// "Linux / macOS" is a list.
  void _loneSlash(String trail) {
    final last = _lastWord;
    final said =
        last == null || _beforePlace.contains(last) || isNumberWord(last);
    said ? _sign('slash') : _pause(',', weak: true);
    _marks(trail);
  }

  /// The pause the marks after a field ask for, the strongest alone.
  void _marks(String marks) {
    for (final mark in const ['?', '!', '.', ':', ';']) {
      if (marks.contains(mark)) return _pause(mark);
    }
    if (marks.contains(RegExp(r'[,)\]}]'))) _pause(',');
  }

  void _token(String s) {
    if (_afterNumber(s)) return;
    if (_lists.isName(s)) return _say(s);
    for (final (shape, say) in _rules) {
      final m = shape.firstMatch(s);
      if (m != null && say(this, m)) return;
    }
    _identifier(s);
  }

  /// "5 MB", "120 ms", "5 pm": a unit on its own, after its number. A lone
  /// letter stays a letter, and "us" the word.
  bool _afterNumber(String s) {
    final before = _lastWord;
    if (before == null || !isNumberWord(before)) return false;
    final lower = s.toLowerCase();
    if (lower == 'am' || lower == 'pm') {
      _spell(lower);
      return true;
    }
    if (s.length < 2 || s == 'us') return false;
    final unit = _unit(s);
    if (unit == null) return false;
    _sayAll((_endsInOne ? _singular(unit) : unit).split(' '));
    return true;
  }

  /// Whether the number just said is one, not "twenty one" or "one point one".
  bool get _endsInOne {
    if (_lastWord != 'one') return false;
    if (tokens.length < 2) return true;
    final before = tokens[tokens.length - 2];
    return before is! Word ||
        (before.text != 'point' && !isNumberWord(before.text));
  }

  static const _units = {
    'ms': 'milliseconds', 's': 'seconds', 'sec': 'seconds', 'm': 'minutes', //
    'min': 'minutes', 'h': 'hours', 'hr': 'hours', 'd': 'days',
    'us': 'microseconds', 'ns': 'nanoseconds', 'b': 'bytes', 'kb': 'kilobytes',
    'mb': 'megabytes', 'gb': 'gigabytes', 'tb': 'terabytes', 'kib': 'kibibytes',
    'mib': 'mebibytes', 'gib': 'gibibytes', 'hz': 'hertz', 'khz': 'kilohertz',
    'mhz': 'megahertz', 'ghz': 'gigahertz', 'k': 'thousand', 'M': 'million',
    'x': 'x', 'px': 'pixels', 'fps': 'frames per second', 'mm': 'millimeters',
    'cm': 'centimeters', 'km': 'kilometers', 'kg': 'kilograms', 'w': 'watts',
  };

  /// A micro unit arrives as its word; nobody writes days, seconds or hours as
  /// one capital: "3D", "5S".
  static final _unitWord = RegExp(r'^micro\w+s$');
  static const _noUnit = {'D', 'S', 'H'};

  static String? _unit(String s) {
    if (_unitWord.hasMatch(s)) return s;
    return _units[s] ?? (_noUnit.contains(s) ? null : _units[s.toLowerCase()]);
  }

  static String _singular(String units) => switch (units) {
    'frames per second' => 'frame per second',
    _ when units.endsWith('henries') => units.replaceFirst('ies', 'y'),
    _ when units.endsWith('s') => units.substring(0, units.length - 1),
    _ => units,
  };

  /// A number as written: digits with or without their commas, its decimals,
  /// its sign.
  static const _digits = r'(?:\d{1,3}(?:,\d{3})+|\d+)';
  static const _unsigned = '(?:$_digits(?:\\.\\d+)?|\\.\\d+)';
  static const _decimal = '[-+]?$_unsigned';
  static const _coin = r'[$€£¥₹₩₽]';

  /// A number with a currency before it or a short unit after it.
  static const _amount =
      '[-+]?$_coin?[-+]?$_unsigned'
      '(?:%|[A-Za-z]{1,3})?';

  static const _time = r'(?:[01]?\d|2[0-3]|24(?=:00)):[0-5]\d';
  static const _zone = r'Z|[+-]\d\d:?\d\d';

  /// Tried in order, the first that says the token wins.
  static final List<_Rule> _rules = [
    (RegExp(r'^(?:[A-Z]\.)+[A-Z]?$'), _initials),
    (RegExp(r'^w/(o)?$'), _with),
    (RegExp(r'^[A-Za-z]/[A-Za-z]$'), _slashedLetters),
    (RegExp(r'^24/7$'), _allDay),
    (RegExp(r'^[a-z][a-z0-9+.-]*://(?:www\.)?(.+?)/?$'), _url),
    (RegExp(r'^([\w.+-]+)@([\w-]+(?:\.[\w-]+)+)$'), _email),
    (
      RegExp(
        r'^((?:19|20)\d\d)([-/])(\d\d)\2(\d\d)'
        '(?:[T_]($_time(?::[0-5]\\d(?:\\.\\d+)?)?(?:$_zone)?))?'
        r'(?![A-Za-z0-9])(.*)$',
      ),
      _date,
    ),
    (RegExp(r'^((?:19|20)\d\d)-(0[1-9]|1[0-2])$'), _month),
    (RegExp('^($_time(?:[ap]m)?)-($_time(?:[ap]m)?)\$'), _hours),
    (
      RegExp(
        '^($_time)(?::([0-5]\\d)(?:\\.(\\d+))?)?($_zone)?([ap]m)?\$',
        caseSensitive: false,
      ),
      _clock,
    ),
    (_line, _fileLine),
    (
      RegExp(
        r'^((?=[\w.@/-]*[A-Za-z])[\w.@/-]*[A-Za-z0-9]|\d{1,3}(?:\.\d{1,3}){3}'
        r'|\*|\[[\da-f:]*\]):(\d{2,5})(/.*)?$',
      ),
      _port,
    ),
    (_hash, (r, m) => r._hashed(m[0]!)),
    (RegExp(r'^v(\d+(?:\.\d+)*)-?(.*)$'), _tagged),
    (RegExp(r'^(\d\d?)/(\d\d?)/((?:19|20)\d\d)$'), _slashedDate),
    (RegExp(r'^(\d+(?:\.\d+){2,})-?(.*)$'), _versioned),
    (RegExp(r'^#(\d+)$'), _numbered),
    (RegExp(r'^([~<>=+!&|]+)([^~<>=+!&|].*)?$'), _signed),
    (
      RegExp(
        '^([-+]?)($_coin)([-+]?)(?=[\\d.])($_digits)?(?:\\.(\\d+))?'
        r'(k|K|M|B|T|bn|m)?$',
      ),
      _money,
    ),
    (RegExp('^($_decimal)($_coin|¢)\$'), _moneyAfter),
    (RegExp('^($_coin[^/]+)/($_coin.+)\$'), _twoPrices),
    (
      RegExp(
        '^($_amount(?:-$_amount)?)'
        r'((?:/(?:[A-Za-z]+|\d+[kKM]))+)$',
      ),
      _rate,
    ),
    (RegExp('^($_decimal)%\$'), _percent),
    (RegExp(r'^(\d+)(?:st|nd|rd|th)$'), _ordinal),
    (RegExp('^($_amount)(?:-|\\.\\.\\.?)($_amount)\$'), _range),
    (RegExp('^($_digits)/($_digits)\$'), _of),
    (RegExp(r'^\d{1,3}(?:_\d{3})+$'), _underscored),
    (RegExp('^$_decimal\$'), _plainNumber),
    (RegExp(r'^((?:19|20)\d)0s$'), _decade),
    (RegExp('^($_decimal)-?([A-Za-z]+)\$'), _quantity),
    (RegExp(r'^(\d\d?)([ap]m)$', caseSensitive: false), _hour),
    (RegExp(r'^(--?)([A-Za-z].*)$'), _flag),
  ];

  static bool _initials(_Reading r, RegExpMatch m) {
    r._spell(m[0]!.replaceAll('.', '').toLowerCase());
    return true;
  }

  static bool _with(_Reading r, RegExpMatch m) {
    r._say(m[1] == null ? 'with' : 'without');
    return true;
  }

  /// "I/O", "n/a", "A/B".
  static bool _slashedLetters(_Reading r, RegExpMatch m) {
    r._spell(m[0]!.replaceAll('/', '').toLowerCase());
    return true;
  }

  static bool _allDay(_Reading r, RegExpMatch m) {
    r._sayAll(['twenty', 'four', 'seven']);
    return true;
  }

  static bool _url(_Reading r, RegExpMatch m) {
    final port = RegExp(r'^([^/]+):(\d{2,5})(/.*)?$').firstMatch(m[1]!);
    port == null
        ? r._identifier(m[1]!)
        : r._hostPort(port[1]!, port[2]!, port[3] ?? '');
    return true;
  }

  static bool _email(_Reading r, RegExpMatch m) {
    r
      .._identifier(m[1]!)
      .._say('at')
      .._identifier(m[2]!);
    return true;
  }

  static const _months = [
    'January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', //
    'September', 'October', 'November', 'December',
  ];

  static final _untilDate = RegExp(r'^(?:\.\.\.?|/|-|_to_)(?=\d{4}-\d\d-\d\d)');
  static final _joint = RegExp('^[-_]+');

  /// A date, with its time, and whatever name goes on after it.
  static bool _date(_Reading r, RegExpMatch m) {
    final month = int.parse(m[3]!);
    final day = int.parse(m[4]!);
    if (month < 1 || month > 12 || day < 1 || day > 31) return false;
    r
      .._say(_months[month - 1])
      .._sayAll(ordinal('$day'))
      .._pause(',')
      .._sayAll(year(m[1]!));
    final time = m[5];
    if (time != null) {
      r
        .._say('at')
        .._token(time);
    }
    final rest = m[6]!;
    final until = _untilDate.firstMatch(rest);
    if (until != null) {
      r
        .._say('to')
        .._token(rest.substring(until.end));
    } else if (rest.isNotEmpty) {
      r._token(rest.replaceFirst(_joint, ''));
    }
    return true;
  }

  static bool _month(_Reading r, RegExpMatch m) {
    r
      .._say(_months[int.parse(m[2]!) - 1])
      .._sayAll(year(m[1]!));
    return true;
  }

  static bool _hours(_Reading r, RegExpMatch m) {
    r
      .._token(m[1]!)
      .._say('to')
      .._token(m[2]!);
    return true;
  }

  static bool _clock(_Reading r, RegExpMatch m) {
    final [hour, minute] = m[1]!.split(':');
    final second = m[2];
    final zone = m[4];
    final half = m[5]?.toLowerCase();
    r._sayAll(cardinal('${int.parse(hour)}'));
    if (minute != '00') {
      r._sayAll([
        if (minute.startsWith('0')) 'oh',
        ...cardinal('${int.parse(minute)}'),
      ]);
    } else if (half == null && second == null) {
      final military = int.parse(hour) > 12 || hour.startsWith('0');
      r._say(military ? 'hundred' : "o'clock");
    }
    if (second != null) {
      r._sayAll([
        'and',
        ...cardinal('${int.parse(second)}'),
        if (m[3] case final fraction?) ...['point', ...digitByDigit(fraction)],
        'seconds',
      ]);
    }
    if (zone != null) r._universal(zone);
    if (half != null) r._spell(half);
    return true;
  }

  /// "Z" is universal time, "+02:00" two hours past it.
  void _universal(String zone) {
    _spell('utc');
    if (zone.length == 1) return;
    final digits = zone.replaceAll(RegExp('[^0-9]'), '');
    final minutes = int.parse(digits.substring(2));
    _sayAll([
      if (zone.startsWith('-')) 'minus' else 'plus',
      ...cardinal('${int.parse(digits.substring(0, 2))}'),
      if (minutes > 0) ...cardinal('$minutes'),
    ]);
  }

  /// A place in a file: "main.dart:42", "lib.rs:10:4", "a.ts:5-9". A name that
  /// ends as a host does is one only with an extension code uses.
  static final _line = RegExp(
    r'^(.+\.(?:dart|kts?|tsx?|m?js|jsx|rs|py|sh|md|json|ya?ml|toml|java|go|cc?|h|cpp|html|css|sql|xml|txt|log|rb|php|swift|vue|svelte|gradle|conf|cfg|ini|lock|lua|zig)|.*(?:Makefile|Dockerfile)):(\d+)(?:([:-])(\d+))?$',
  );

  static bool _fileLine(_Reading r, RegExpMatch m) {
    r
      .._identifier(m[1]!)
      .._say('line')
      .._sayAll(cardinal(m[2]!));
    final end = m[4];
    if (end != null) {
      if (m[3] == '-') r._say('to');
      r._sayAll(cardinal(end));
    }
    return true;
  }

  /// A host that has a short port: "localhost", "10.0.0.1", "box.lan".
  static final _host = RegExp(r'^localhost$|\.|@');

  /// "nas:8080" is a port, "error:42" a number and "24:61" neither.
  static bool _port(_Reading r, RegExpMatch m) {
    if (m[2]!.length < 4 && !_host.hasMatch(m[1]!)) return false;
    r._hostPort(m[1]!, m[2]!, m[3] ?? '');
    return true;
  }

  void _hostPort(String host, String port, String path) {
    _identifier(host);
    _say('port');
    _sayAll(pairs(port));
    if (path.length > 1) _identifier(path.substring(1));
  }

  static final _hash = RegExp(r'^(?=.*\d)(?=.*[a-f])[0-9a-f]{6,64}$');

  /// Seven characters name a commit; nobody follows forty.
  bool _hashed(String hash) {
    final long = hash.length > 12;
    for (final c in (long ? hash.substring(0, 7) : hash).split('')) {
      int.tryParse(c) == null ? _spell(c) : _sayAll(cardinal(c));
    }
    if (long) _sayAll(['and', 'so', 'on']);
    return true;
  }

  void _version(String version) {
    for (final (i, part) in version.split('.').indexed) {
      if (i > 0) _say('point');
      _sayAll(cardinal(part));
    }
  }

  static bool _tagged(_Reading r, RegExpMatch m) {
    r._spell('v');
    return _versioned(r, m);
  }

  static bool _versioned(_Reading r, RegExpMatch m) {
    if (_address.hasMatch(m[0]!)) return false;
    r._version(m[1]!);
    if (m[2]!.isNotEmpty) r._token(m[2]!);
    return true;
  }

  static bool _slashedDate(_Reading r, RegExpMatch m) {
    r
      .._sayAll(cardinal('${int.parse(m[1]!)}'))
      .._sayAll(cardinal('${int.parse(m[2]!)}'))
      .._pause(',')
      .._sayAll(year(m[3]!));
    return true;
  }

  static const _countedThings = {
    'pr', 'issue', 'number', 'pull', 'mr', 'ticket', 'bug', //
  };

  static bool _numbered(_Reading r, RegExpMatch m) {
    if (!_countedThings.contains(r._lastWord)) r._say('number');
    r._sayAll(cardinal(m[1]!));
    return true;
  }

  String? get _lastWord => switch (tokens.lastOrNull) {
    Word(:final text) => text.toLowerCase(),
    _ => null,
  };

  static const _operatorNames = {
    '~': 'about', '<': 'under', '>': 'over', '>=': 'at least', //
    '<=': 'at most', '=': 'equals', '==': 'equals', '===': 'equals',
    '!=': 'is not', '!==': 'is not', '+': 'plus', '&': 'and', '&&': 'and',
    '|': 'or', '||': 'or', '!': 'not',
  };
  static final _operator = RegExp(r'(.)\1{2,}|!==|[!=<>]=|&&|\|\||.');

  static bool _signed(_Reading r, RegExpMatch m) {
    final rest = m[2];
    if (m[1] == '~' && (rest == null || rest.startsWith('/'))) {
      r._say('home');
      if (rest != null && rest != '/') r._token(rest);
      return true;
    }
    for (final operator in _operator.allMatches(m[1]!)) {
      r._sign(_operatorNames[operator[1] ?? operator[0]!]!);
    }
    if (rest != null) r._token(rest);
    return true;
  }

  static const _scales = {
    'k': 'thousand', 'K': 'thousand', 'm': 'million', 'M': 'million', //
    'B': 'billion', 'bn': 'billion', 'T': 'trillion',
  };

  /// One, many, and the hundredths of one, if it has any.
  static const Map<String, (String, String, String?)> _coins = {
    r'$': ('dollar', 'dollars', 'cents'), '€': ('euro', 'euros', 'cents'), //
    '£': ('pound', 'pounds', 'pence'), '¥': ('yen', 'yen', null),
    '₹': ('rupee', 'rupees', null), '₩': ('won', 'won', null),
    '₽': ('ruble', 'rubles', null),
  };

  /// "$20" is twenty dollars, "$1.50" one dollar fifty, "$0.05" five cents and
  /// "$0.0025" a decimal number of them.
  static bool _money(_Reading r, RegExpMatch m) {
    final sign = '${m[1]}${m[3]}';
    final (one, many, hundredths) = _coins[m[2]]!;
    final whole = m[4] ?? '0';
    final decimals = m[5] ?? '';
    final scale = _scales[m[6]];
    if (sign.isNotEmpty) r._sign(sign.startsWith('-') ? 'minus' : 'plus');
    final inHundredths =
        hundredths != null && scale == null && decimals.length == 2;
    if (decimals.isNotEmpty && !inHundredths) {
      r
        .._number('$whole.$decimals')
        .._sayAll([?scale, many]);
      return true;
    }
    final cents = int.parse(decimals.isEmpty ? '0' : decimals);
    if (whole == '0' && cents > 0) {
      r._sayAll([...cardinal('$cents'), hundredths!]);
      return true;
    }
    r
      .._number(whole, isYear: false)
      .._sayAll([
        ?scale,
        if (whole == '1' && scale == null) one else many,
        if (cents > 0 && cents < 10) 'oh',
        if (cents > 0) ...cardinal('$cents'),
      ]);
    return true;
  }

  /// "20€", "50¢".
  static bool _moneyAfter(_Reading r, RegExpMatch m) {
    final coin = m[2]!;
    if (coin != '¢') return r._again('$coin${m[1]}');
    r
      .._number(m[1]!, isYear: false)
      .._say(m[1] == '1' ? 'cent' : 'cents');
    return true;
  }

  bool _again(String s) {
    _token(s);
    return true;
  }

  /// "$3/$15".
  static bool _twoPrices(_Reading r, RegExpMatch m) {
    r
      .._token(m[1]!)
      .._sign('slash')
      .._token(m[2]!);
    return true;
  }

  /// What an amount is counted by, in the short forms people write.
  static const _per = {
    's': 'second', 'sec': 'second', 'second': 'second', 'm': 'minute', //
    'min': 'minute', 'minute': 'minute', 'h': 'hour', 'hr': 'hour',
    'hour': 'hour', 'd': 'day', 'day': 'day', 'w': 'week', 'wk': 'week',
    'week': 'week', 'mo': 'month', 'month': 'month', 'y': 'year',
    'yr': 'year', 'year': 'year', 'user': 'user', 'req': 'request',
    'request': 'request', 'call': 'call', 'run': 'run', 'token': 'token',
  };

  /// "$20/month", "10MB/s", "5/day". "2/build" is no rate.
  static bool _rate(_Reading r, RegExpMatch m) {
    final units = m[2]!.substring(1).split('/');
    final isPrice = m[1]!.contains(RegExp(_coin));
    if (!isPrice && !_per.containsKey(units.first.toLowerCase())) return false;
    r._token(m[1]!);
    for (final unit in units) {
      r._say('per');
      final name = _per[unit.toLowerCase()] ?? _unit(unit);
      name == null ? r._token(unit) : r._sayAll(_singular(name).split(' '));
    }
    return true;
  }

  static bool _percent(_Reading r, RegExpMatch m) {
    r
      .._number(m[1]!)
      .._say('percent');
    return true;
  }

  static bool _ordinal(_Reading r, RegExpMatch m) {
    r._sayAll(ordinal(m[1]!));
    return true;
  }

  static final _unitAfter = RegExp(r'[A-Za-z]+$');
  static final _itsCoin = RegExp('^[-+]?($_coin)');

  /// "10-20", "10-20MB", "$5-$10", "-5..5"; "5a-3" is a name.
  static bool _range(_Reading r, RegExpMatch m) {
    final unit = _unitAfter.stringMatch(m[1]!);
    final counted =
        unit == null || _unit(unit) != null || _scales.containsKey(unit);
    if (!counted) return false;
    // "$5-10": the currency holds for both.
    final coin = _itsCoin.firstMatch(m[1]!)?[1];
    final bare = coin != null && !_itsCoin.hasMatch(m[2]!);
    r
      .._token(m[1]!)
      .._say('to')
      .._token(bare ? '$coin${m[2]}' : m[2]!);
    return true;
  }

  /// "148/150" tests, step "2/5".
  static bool _of(_Reading r, RegExpMatch m) {
    r
      .._number(m[1]!)
      .._say('of')
      .._number(m[2]!);
    return true;
  }

  static bool _underscored(_Reading r, RegExpMatch m) {
    r._number(m[0]!.replaceAll('_', ''), isYear: false);
    return true;
  }

  static final _status = RegExp(r'^[45]0\d$');
  static const _beforeStatus = {
    'a', 'an', 'the', 'http', 'status', 'code', 'returns', 'returned', 'got', //
    'gets',
  };

  static bool _plainNumber(_Reading r, RegExpMatch m) {
    final s = m[0]!;
    final inPairs =
        r._lastWord == 'port' ||
        (_status.hasMatch(s) && _beforeStatus.contains(r._lastWord));
    inPairs ? r._sayAll(pairs(s)) : r._number(s);
    return true;
  }

  static bool _decade(_Reading r, RegExpMatch m) {
    r._sayAll(decade(m[1]!));
    return true;
  }

  static bool _quantity(_Reading r, RegExpMatch m) {
    final unit = _unit(m[2]!);
    if (unit == null) return false;
    final one = RegExp(r'^[-+]?1$').hasMatch(m[1]!);
    r
      .._number(m[1]!)
      .._sayAll((one ? _singular(unit) : unit).split(' '));
    return true;
  }

  static bool _hour(_Reading r, RegExpMatch m) {
    r
      .._sayAll(cardinal(m[1]!))
      .._spell(m[2]!.toLowerCase());
    return true;
  }

  static bool _flag(_Reading r, RegExpMatch m) {
    r
      .._sayAll([for (final _ in m[1]!.split('')) 'dash'])
      .._token(m[2]!);
    return true;
  }

  static final _itsSign = RegExp('^[-+]');

  /// A number with its sign and its decimals; four digits may be a year.
  void _number(String written, {bool isYear = true}) {
    if (written.startsWith('-')) _say('minus');
    if (written.startsWith('+')) _say('plus');
    final [whole, ...decimals] = written
        .replaceFirst(_itsSign, '')
        .replaceAll(',', '')
        .split('.');
    final inYears =
        isYear &&
        whole.length == 4 &&
        decimals.isEmpty &&
        !written.contains(',') &&
        int.parse(whole) >= 1980 &&
        int.parse(whole) < 2040;
    if (inYears) return _sayAll(year(whole));
    if (whole.isNotEmpty) _sayAll(cardinal(whole));
    for (final digits in decimals) {
      _say('point');
      _sayAll(digitByDigit(digits));
    }
  }

  static final _address = RegExp(r'^\d{1,3}(?:\.\d{1,3}){3}(?!\.?\d)');
  static final _versionPart = RegExp(r'^\d+\.\d');

  /// "1,234" and "0.25" are amounts where "3.12" may be a version.
  static final _amountPart = RegExp(r'^(?:\d{1,3},\d|0\.\d+$)');

  /// Written with a slash, said without one.
  static const _alternatives = {
    'and/or', 'he/she', 'read/write', 'input/output', 'yes/no', 'on/off', //
    'client/server', 'start/stop',
  };

  /// Numbers whole, words, operators, a power, and any other character; three
  /// or more of one are one.
  static final _pieces = RegExp(
    r'(?<![A-Za-z0-9])(?:\d{1,3}(?:,\d{3})+(?:\.\d+)?|\d+(?:\.\d+)+)'
    r"(?![A-Za-z0-9])|[A-Za-z0-9']+|([^A-Za-z0-9'])\1{2,}"
    r'|!==|[!=<>]=|&&|\|\||\^([-+]?)([A-Za-z0-9]+)|.',
  );
  static final Map<String, String> _separators = {
    ..._operatorNames, ...signNames, //
    '/': 'slash', '.': 'dot', r'\': 'backslash', '@': 'at', '%': 'percent',
    '~': 'tilde', '*': 'star', '#': 'number', r'$': 'dollar', '^': 'caret',
  };
  static final _wordPiece = RegExp("^[A-Za-z0-9']");
  static final _fraction = RegExp('[½⅓⅔¼¾⅕-⅞]');

  /// A dotted name, a URL or an identifier: its separators said where a
  /// listener needs them, then each part as words.
  void _identifier(String s) {
    if (_alternatives.contains(s.toLowerCase())) return _sayAll(s.split('/'));
    final joined = s.replaceAll('-', '');
    final known =
        _lists.isName(joined) || (s.indexOf('-') == 1 && _lists.isWord(joined));
    if (joined != s && joined.length > 3 && known) {
      return _say(joined); // "Wi-Fi", "e-mail"
    }
    for (final m in _pieces.allMatches(s)) {
      final piece = m[1] ?? m[0]!;
      if (_address.hasMatch(piece)) {
        for (final (i, part) in piece.split('.').indexed) {
          if (i > 0) _say('dot');
          _sayAll(pairs(part));
        }
      } else if (_amountPart.hasMatch(piece)) {
        _number(piece);
      } else if (_versionPart.hasMatch(piece)) {
        _version(piece);
      } else if (_wordPiece.hasMatch(piece)) {
        _run(piece);
      } else if (m[3] case final exponent?) {
        _raise(m[2]!, exponent, isPower: m.start > 0);
      } else if (',;:()|[]{}'.contains(piece)) {
        _pause(',');
      } else if ('/.'.contains(piece) && m.end == s.length && s.length > 1) {
        // It closes the token and says nothing.
      } else if (piece == '-') {
        if (_isMinus(s, m.start)) _sign('minus');
      } else if (piece == '!') {
        if (_isNot(s, m.start)) _sign('not');
      } else if (_separators[piece] case final name?) {
        final added = _fraction.hasMatch(piece) && _afterDigit(s, m.start);
        _sign(added ? 'and $name' : name);
      } // else "_", "?", a quote: a word boundary and nothing more
    }
  }

  static bool _afterDigit(String s, int at) =>
      at > 0 && int.tryParse(s[at - 1]) != null;

  static final _amountAfter = RegExp(r'[$€£¥]?\.?\d');

  /// Where a hyphen before a number takes it away: at the start, after another
  /// sign, in "1e-5" and in "n-1". In "gpt-4" it only joins.
  static final _beforeMinus = RegExp(
    r'(?:^|[^A-Za-z0-9)\]-]|\d[eE]|(?:^|[^A-Za-z0-9])[ijknxyzNK])$',
  );

  static bool _isMinus(String s, int at) =>
      _amountAfter.matchAsPrefix(s, at + 1) != null &&
      _beforeMinus.hasMatch(s.substring(0, at));

  static final _beforeNot = RegExp(r'(?:^|[^A-Za-z0-9)\]!?])$');

  static bool _isNot(String s, int at) =>
      at + 1 < s.length &&
      _beforeNot.hasMatch(s.substring(0, at)) &&
      RegExp('[A-Za-z(]').hasMatch(s[at + 1]);

  /// "10^2" is ten squared, "2^-3" two to the power of minus three, and "^1.2"
  /// begins with a caret.
  void _raise(String sign, String exponent, {required bool isPower}) {
    if (isPower && sign.isEmpty && exponent == '2') return _say('squared');
    if (isPower && sign.isEmpty && exponent == '3') return _say('cubed');
    _sign(isPower ? 'to the power of' : 'caret');
    if (sign.isNotEmpty) _sign(sign == '-' ? 'minus' : 'plus');
    _run(exponent);
  }

  static final _onlyLetters = RegExp(r"^[A-Za-z']+$");

  /// Lower case, capitals, a capitalized word, or an abbreviation's plural.
  static final _oneWord = RegExp(
    r"^(?:[a-z']+|[A-Z']+|[A-Z][a-z']+|[A-Z]{2,}'?s)$",
  );
  static final _startsCapital = RegExp('^[A-Z]');
  static final _runParts = RegExp(r"\d+|[A-Z]+(?![a-z])|[A-Z]?[a-z']+|[A-Z]");

  /// Letters and digits with no separator: "setIfCold", "R5", "x86", "PRs".
  void _run(String s) {
    if (_lists.isName(s)) return _say(s);
    if (_onlyLetters.hasMatch(s)) {
      final whole =
          _oneWord.hasMatch(s) ||
          (_startsCapital.hasMatch(s) && _lists.isWord(s));
      if (whole) return _sayLetters(s);
    } else if (_hash.hasMatch(s)) {
      _hashed(s);
      return;
    }
    final parts = [for (final m in _runParts.allMatches(s)) m[0]!];
    for (final part in parts) {
      if (int.tryParse(part[0]) == null) {
        _sayLetters(part);
      } else {
        _sayAll(parts.length == 1 ? cardinal(part) : pairs(part));
      }
    }
  }

  static final _outerQuotes = RegExp(r"^'+|'+$");

  void _sayLetters(String word) {
    final last = tokens.lastOrNull;
    if (word == "'s" && last is Word && !last.spell) {
      tokens.last = Word("${last.text}'s"); // "3.47's"
      return;
    }
    final bare = _lists.isWord(word) ? word : word.replaceAll(_outerQuotes, '');
    if (bare.isNotEmpty) _say(bare);
  }
}
