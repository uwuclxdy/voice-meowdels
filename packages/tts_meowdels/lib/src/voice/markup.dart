/// Markdown and HTML, taken out of a text so that what it marks is left.
library;

/// [text] with a link as its words and its fences, tags and comments gone.
/// Only what is surely markup goes: `handlers[name](event)` is code, not a
/// link, and `<summary of the change>` is words, not a tag.
String withoutMarkup(String text) => _withoutTags(
  _withoutFences(text)
      .replaceAllMapped(_comment, (m) => ' ${m[1]} ')
      .replaceAllMapped(_image, (m) => m[1]!)
      .replaceAllMapped(_link, _linkText),
);

final _comment = RegExp('<!--(.*?)-->', dotAll: true);

final _fenceLine = RegExp(r'^\s*(?:`{3,}|~{3,})\s*([\w+#.-]*)\s*$');
final _fenceMark = RegExp('`{3,}|~{3,}');

/// A fence's line goes with the language it names. The word beside a fence that
/// opens or closes within a line is part of the text.
String _withoutFences(String text) {
  if (!_fenceMark.hasMatch(text)) return text;
  final lines = text.split('\n');
  final out = <String>[];
  var open = false;
  for (final (i, line) in lines.indexed) {
    final word = _fenceLine.firstMatch(line)?[1];
    if (_fenceMark.allMatches(line).length.isOdd) open = !open;
    final isLanguage = word != null && open && i + 1 < lines.length;
    out.add(isLanguage ? '' : word ?? line.replaceAll(_fenceMark, ''));
  }
  return out.join('\n');
}

const _target = r'\(([^()\s]*(?:\([^()\s]*\)[^()\s]*)*)\)';
final _image = RegExp(r'!\[([^\[\]]*)\]' + _target);
final _link = RegExp(r'(?<=([\w)\]])?)\[([^\[\]]+)\]' + _target);

/// Where a link leads, if it stands right after a name too.
final _address = RegExp(
  r'^(?:[a-z][a-z0-9+.-]*://|mailto:|tel:|www\.|/|\.{1,2}/|#)',
);

/// Where else one leads: "docs/setup.md", "setup.md#start".
final _relative = RegExp(r'^[\w%.-]*[A-Za-z][\w%.-]*(?:[/#]|\.[a-z]\w*$)');

String _linkText(Match m) {
  final isLink =
      _address.hasMatch(m[3]!) || (m[1] == null && _relative.hasMatch(m[3]!));
  return isLink ? m[2]! : m[0]!;
}

const _blocks =
    'address|article|blockquote|details|div|dl|dt|dd|figure|footer|form|'
    'h[1-6]|head|header|html|body|li|main|nav|ol|p|pre|section|summary|table|'
    'tbody|td|tfoot|th|thead|tr|ul';
const _inlines =
    'a|abbr|b|button|canvas|cite|code|del|em|font|i|iframe|img|input|ins|kbd|'
    'label|link|mark|meta|picture|q|s|samp|script|select|small|source|span|'
    'strong|style|svg|u|var|video|br|hr';
const _attribute =
    r'''\s+[A-Za-z_:@][\w:.@-]*\s*=\s*(?:"[^"]*"|'[^']*'|[^\s"'<>=`]+)'''
    r'|\s+(?:open|checked|disabled|hidden)(?=[\s/>])';

/// A tag in code quotes is talked about, not used.
final _pair = RegExp(
  '(?<!`)<($_blocks|$_inlines)((?:$_attribute)*)\\s*>(.*?)</\\1\\s*>',
  caseSensitive: false,
  dotAll: true,
);
final _attributed = RegExp(
  '<(?:$_blocks|$_inlines)(?:$_attribute)+\\s*/?>',
  caseSensitive: false,
);

/// A break that joins two lines: "The <br> tag" talks about one.
final _break = RegExp(
  r'(?<=[\w.,:;!?)])<[bh]r\s*/?>|<[bh]r\s*/?>(?=\w)|^\s*<[bh]r\s*/?>\s*$',
  caseSensitive: false,
  multiLine: true,
);
final _isBlock = RegExp('^(?:$_blocks)\$', caseSensitive: false);

/// A bare `<summary>` without its end may be a placeholder, so it is said.
String _withoutTags(String text) {
  if (!text.contains('<')) return text;
  var inner = text.replaceAll(_break, '\n');
  for (var before = ''; before != inner;) {
    before = inner;
    inner = inner.replaceAllMapped(_pair, (m) {
      final around = _isBlock.hasMatch(m[1]!) ? '\n' : ' ';
      return '$around${m[3]}$around';
    });
  }
  return inner
      .replaceAll(_attributed, ' ')
      .replaceAllMapped(_ending, (m) => ' ${m[1]} ');
}

/// The end of a tag this list does not know, or of one that never began.
final _ending = RegExp(r'</([A-Za-z][\w.:-]*)\s*>');

/// [text] with the brackets of its placeholders and types gone, which say
/// nothing but part a name from its neighbours: `projects/<id>/log`,
/// `List<String>`, `<summary of the change>`. A "<" that compares stays.
String withoutBrackets(String text) {
  var inner = text;
  for (var before = ''; before != inner;) {
    before = inner;
    inner = inner
        .replaceAllMapped(_type, (m) => '_${m[1]}${_gap(m)}')
        .replaceAllMapped(_placeholder, (m) => '${m[1]}${_gap(m)}');
  }
  return inner;
}

String _gap(Match m) => m[2] == null ? '' : '_';

/// Right after a name, with no space inside but a comma's:
/// `Map<String, int>`. `i<a && b>c` and `x<y, z>w` compare.
final _type = RegExp(
  r'(?<=[A-Za-z_])<(?!\S*(?:&&|\|\|))'
  r'((?:(?:dyn|impl|const|mut|in|out) |[A-Za-z_&*(\[/@$.?])'
  r'''(?:[^\s<>=]|, (?![^<>]*>\w))*)(?<!-)>(?=(\w)|)''',
);
final _placeholder = RegExp(
  r'(?<![A-Za-z0-9_)\]<])<(?![^<>]*(?:&&|\|\|))'
  r'([\p{L}_/@$.#?*](?:[^<>\n]*[^<>\s=-])?)>(?=([\p{L}\p{N}_])|)',
  unicode: true,
);
