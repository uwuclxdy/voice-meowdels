/// File paths, said as their last part alone: the whole path is on the screen.
library;

/// [text] with every file path in it cut to its last part: "/etc/nginx.conf" to
/// "nginx.conf", "docs/" to "docs", "src/main.rs:42" to "main.rs:42".
///
/// Only what cannot be anything else is a path, because a cut word is lost and
/// one too many is not: it starts at a root, ends at a folder's slash or ends
/// in a file's name. "fmt/clippy/test", "src/test" and "$20/month" stay whole.
String shortenPaths(String text) {
  if (!text.contains(_slash)) return text;
  final joined = text
      .replaceAllMapped(_quoted, (m) {
        final path = m[2]!;
        return _isSpacedPath(path, inCode: m[1] == '`')
            ? '${m[1]}${_lastPart(path)}'
            : m[0]!;
      })
      .replaceAllMapped(_spacedWindows, (m) => _lastPart(m[0]!))
      .replaceAllMapped(_escaped, (m) {
        final path = m[0]!.replaceAll(r'\ ', ' ');
        return path.contains('/') && _isPath(path) ? _lastPart(path) : m[0]!;
      });
  final fields = _field.allMatches(joined).toList();
  final out = StringBuffer();
  var copied = 0;
  for (final (i, field) in fields.indexed) {
    out.write(joined.substring(copied, field.start));
    copied = field.end;
    final isRoute =
        (i > 0 && _method.hasMatch(fields[i - 1][0]!)) ||
        (i + 1 < fields.length && _routeNoun.hasMatch(fields[i + 1][0]!));
    out.write(_shortenField(field[0]!, isRoute: isRoute));
  }
  out.write(joined.substring(copied));
  return out.toString();
}

final _slash = RegExp(r'[/\\]');
final _field = RegExp(r'\S+');

/// "GET /api/users" and "the /users/me endpoint" name a server's routes.
final _method = RegExp(
  r'^\W*(?:GET|POST|PUT|PATCH|DELETE|HEAD|OPTIONS|CONNECT)\W*$',
);
final _routeNoun = RegExp(r'^(?:end ?points?|routes?|requests?)\b');

/// The marks around a field that are none of its own.
final _wrapped = RegExp(
  r'''^((?:["'`“”‘’(\[{<]|\*\*(?!/)|_(?=[\w/~.]))*)(.*?)((?:["'`“”‘’)\]}>.,:;!?…]|\*\*)*)$''',
);

/// [field] between its marks. A bracket whose other half stands in the middle
/// belongs there: `<dir>/a.txt`, `projects/<id>`.
(String, String, String) _unwrapped(String field) {
  final m = _wrapped.firstMatch(field)!;
  var (before, core, after) = (m[1]!, m[2]!, m[3]!);
  for (final (open, close) in const [('<', '>'), ('[', ']'), ('(', ')')]) {
    int halves(String half) => half.allMatches(core).length;
    if (before.endsWith(open) && halves(close) > halves(open)) {
      before = before.substring(0, before.length - 1);
      core = '$open$core';
    }
    if (after.startsWith(close) && halves(open) > halves(close)) {
      after = after.substring(1);
      core = '$core$close';
    }
  }
  return (before, core, after);
}

String _shortenField(String field, {required bool isRoute}) {
  if (!field.contains(_slash)) return field;
  final (before, core, after) = _unwrapped(field);
  if (core.startsWith('file://')) {
    final path = core.substring(7).replaceFirst(RegExp('^/(?=[A-Za-z]:)'), '');
    return '$before${_shortenField(path, isRoute: false)}$after';
  }
  if (_url.hasMatch(core) || (isRoute && core.startsWith('/'))) return field;
  if (_goesOn.hasMatch(after) && !_rooted.hasMatch(core)) return field;
  final cut = core.replaceAllMapped(_piece, _shortenPiece);
  return '$before$cut$after';
}

/// "add/list/remove/…" is a list that goes on, not a folder.
final _goesOn = RegExp(r'^(?:…|\.{3})');

/// What ends in a word or its closing mark. `fetch("` opens one.
final _closing = RegExp(r'''(?:[\w”’)\]}]|[^\s(\[{=,:]["'`])$''');
final _quote = RegExp('["\'`“‘]');

/// A sign that is an item of its own in a list, or opens an amount that is one:
/// "home/end/←/→", "✅/❌/done", "60-69/70-79/≥80".
const _sign = r'[^\x00-\x7f\p{L}\p{N}\p{M}…]';
final _signNext = RegExp('^$_sign+(?:[-/\\d]|\$)', unicode: true);
final _signBefore = RegExp('(?:^|/)$_sign+\$', unicode: true);

/// A slash right after a word's closing mark, or before an opening one, joins
/// two things: "`strings`/objdump", "next/prev/`add`".
String _shortenPiece(Match m) {
  final piece = m[0]!;
  final before = m.input.substring(0, m.start);
  final goesOn =
      piece.startsWith('/') &&
      (_closing.hasMatch(before) || _signBefore.hasMatch(before));
  final own = goesOn ? piece.substring(1) : piece;
  final joins =
      own.endsWith('/') &&
      (_quote.hasMatch(_at(m, m.end)) ||
          _signNext.hasMatch(m.input.substring(m.end)));
  if (joins || !_isPath(own)) return piece;
  return '${goesOn ? '/' : ''}${_lastPart(own)}';
}

/// The character [i] of what [m] was found in, if it has one.
String _at(Match m, int i) => i < 0 || i >= m.input.length ? '' : m.input[i];

/// Endings a first part has only as a host's name. Some are also a file's, but
/// a file holds nothing: "docs.rs/serde" is no path.
const _topLevel =
    'com|org|net|edu|gov|io|dev|ai|app|co|sh|rs|me|us|uk|eu|de|fr|nl|ch|at|it|'
    'es|pl|si|ca|au|jp|cn|in|info|xyz|site|cloud|tech|page|so|gg|tv|to|ly|fm';

/// A scheme, a host with a path, a host's port, or a repository over ssh.
final _url = RegExp(
  '://|^(?:(?:[\\w-]+\\.)+(?:$_topLevel)(?::\\d+)?/'
  r'|localhost/|\d{1,3}(?:\.\d{1,3}){3}/'
  r'|[\w.-]+:\d{2,5}/'
  r'|[\w.-]+@[\w.-]+:[^/])',
);

/// An emoji that shows as a picture. `valid_regexps` refuses a pattern with an
/// emoji property written out in it on a machine with no earlier analysis,
/// though Dart compiles it.
const _emoji = r'\p{Emoji_Presentation}';

/// One of the paths a field may hold: "PATH=/usr/bin:/bin", "box:/etc/hosts".
/// A drive keeps its colon, and a folder its brackets: `/proc/<pid>/stat`. A
/// dash, an arrow or a plus joins a path to a word or a path of its own:
/// "it passed—lib/a.dart", "a.ts→src/a.ts". So do an emoji and the stops and
/// colons of Chinese text, and no other sign, a key least of all: "esc/q/⌃c",
/// "⇧tab", "3×/100k". Two hyphens in a folder's name are part of it:
/// "/srv/app--copy/a.ts".
final _piece = RegExp(
  r'''(?:(?<!\w)[A-Za-z]:(?=[\\/]))?'''
  r'''(?:(?!(?<=\w)(?:--(?<!^(?:~|\.{1,2}|\$\w+)?/(?:[^/]*/)*[^/.]*--)|\.{3}|…|[+&])\w|'''
  '[‐-―←-⇣➔-➿⟰-⟿、。，：；$_emoji])'
  r'''[^,;:|=()\[\]{}<>"'`]'''
  r'''|(?<=/)(?:\[[^\s\]/]*\]|\([^\s)/]*\)|<[^>/]*>)|<[\w -]+>(?=/))+''',
  unicode: true,
);

/// A path that starts where paths start: the root, a drive, another computer,
/// home, a variable, here or the folder above. "\\d+\\." is a pattern in code.
final _rooted = RegExp(
  r'^(?:/|[A-Za-z]:[\\/]|\\\\[\w.?-]+\\[^\\]|~[\\/]|\$[A-Za-z_]\w*[\\/]'
  r'|%\w+%[\\/]|\.{1,3}[\\/])',
);

/// A folder nobody sees, unless it is a file itself: ".github/workflows".
final _hiddenFolder = RegExp(r'^\.[a-z][\w-]*[\\/]');

/// A slash at the end, after a name. "s/old/new/" replaces words in an editor.
final _endsAsFolder = RegExp(r'^(?!s/).*[^\\/\s$][\\/]$');

/// "/word/i" is a pattern and "/api/users" a server's route: both stay whole.
final _rootedWords = RegExp(r'^/(?:[^/]+/(?:g|i|m|gi|gm|ig)|(?:api|v\d+)/.*)$');

bool _isPath(String piece) {
  if (!piece.contains(_slash) || piece == 'w/') return false;
  final parts = piece.split(_slash);
  final files = [for (final part in parts) _isFile(part)];
  if (_rooted.hasMatch(piece)) {
    // "./a.sh/b.sh" names two files.
    final twoFiles =
        files.length > 1 &&
        files.last &&
        files[files.length - 2] &&
        !_product.hasMatch(parts[parts.length - 2]);
    return !twoFiles && !_rootedWords.hasMatch(piece);
  }
  // A file holds nothing, so what follows one is the next thing of a list:
  // "design.md/server.md", "Cargo.toml/lock".
  if (files.sublist(0, files.length - 1).contains(true)) return false;
  if (parts.first.isEmpty || _amount.hasMatch(parts.first)) return false;
  if (_endsAsFolder.hasMatch(piece)) return true;
  if (_hiddenFolder.hasMatch(piece)) {
    return !parts.skip(1).any((part) => part.startsWith('.'));
  }
  final last = parts.last;
  return files.last &&
      (_bare.hasMatch(last) || !_ending.hasMatch(last)) &&
      !_listed.contains(last) &&
      !_isProduct(parts);
}

final _amount = RegExp(r'^[-+~]?[$€£¥]\d');

/// "Deno/Node.js" names two things, not a file.
final _product = RegExp(
  '^(?:node|next|nuxt|vue|react|express|three|d3|bun|deno|electron|discord|'
  r'chart|moment|ember|alpine|backbone|socket)\.js$',
  caseSensitive: false,
);
final _capitalized = RegExp('^[A-Z]');

/// "Python/Plotly.js" is one more product, "components/Button.js" a file.
bool _isProduct(List<String> parts) =>
    _product.hasMatch(parts.last) ||
    (parts.last.endsWith('.js') &&
        _capitalized.hasMatch(parts.last) &&
        _capitalized.hasMatch(parts[parts.length - 2]));

/// The endings files have. An unknown one leaves a path whole: it may be a
/// method ("user/profile.update") or a space forgotten after a full stop.
const _endings =
    'astro|avif|awk|bak|bash|bat|bats|bin|bmp|bz2|c|cc|cert|cfg|cjs|class|'
    'cmake|cmd|conf|config|cpp|crate|crt|cs|csproj|css|csv|cts|dart|db|deb|'
    'diff|dll|doc|docx|dta|dylib|efi|ejs|env|erb|err|example|exe|fish|frag|'
    'fs|gif|glsl|go|gradle|graphql|groovy|gz|h|hbs|hcl|heic|hpp|hs|htm|html|'
    'ico|ics|img|ini|ipynb|iso|jar|java|jpeg|jpg|js|json|json5|jsonc|jsonl|'
    'jsx|key|kt|kts|less|lock|log|lua|mdx?|mjs|mkv|mov|mp3|mp4|mts|ndjson|nim|'
    'nix|nu|onnx|orig|otf|out|parquet|patch|pdf|pem|php|pid|pkl|plist|png|'
    'ppt|pptx|prisma|properties|proto|ps1|psd|pt|pub|py|pyc|pyi|pyx|qcow2|r|'
    'rar|rb|res|rpm|rs|rst|sass|scala|scss|service|sh|sha256|slice|so|sock|'
    'sol|sql|sqlite|sqlite3|srt|svelte|svg|swift|sys|tar|tcl|tex|tf|timer|tmp|'
    'toml|ts|tsv|tsx|ttf|txt|vbs|vert|vim|vue|wasm|wav|webm|webmanifest|webp|'
    'whl|woff|woff2|xaml|xcf|xls|xlsx|xml|xz|ya?ml|zig|zip|zsh|zst';

/// A file's name: one before its ending, two letters before a one-letter one
/// ("e.g/i.e" holds no file), and what may follow it ("main.rs#L42").
final _named = RegExp(
  r'''^(?:.*[^\s.]\.(?!(?:c|h|r)(?:$|\W))|.*[^\s.]{2}\.)'''
  '(?:$_endings|${_endings.toUpperCase()})'
  r'''(?:#L?\d+(?:-L?\d+)?)?(?:['’]s)?$''',
);

/// ".ts" alone, as in "the .js/.ts files".
final _ending = RegExp('^\\.(?:$_endings)\$');

/// Files that need no ending. ".env" is both a file and an ending.
final _bare = RegExp(
  r'^(?:[A-Z][a-z]+file|PKGBUILD|\.env(?:\.\w+)?|\.\w+(?:rc|ignore|profile|config|attributes|history))$',
);

/// Documents named without their ending: "README/CHANGELOG.md" names two, and
/// "docs/README" may as well.
const _listed = {
  'README', 'CHANGELOG', 'LICENSE', 'NOTICE', 'TODO', 'CONTRIBUTING', //
};

bool _isFile(String part) =>
    _named.hasMatch(part) ||
    _ending.hasMatch(part) ||
    _bare.hasMatch(part) ||
    _listed.contains(part);

/// A path in quotes, which may hold spaces: "/home/me/My Documents/a b.pdf".
final _quoted = RegExp(
  r'''(?<!\w)(["'`“‘])((?:/|~/|\.{1,2}[\\/]|\$[A-Za-z_]\w*/|[A-Za-z]:[\\/]|\\\\)'''
  r'''[^"'`“”‘’\n]+)(?=["'`”’](?!\w))''',
);

/// The same without quotes on Windows, where the next backslash shows that the
/// path goes on: C:\Program Files\nodejs\node.exe.
final _spacedWindows = RegExp(
  r'''(?<!\w)(?:[A-Za-z]:\\|\\\\(?=[\w.?-]+(?: [A-Z(][\w.-]*)*\\[^\\]))'''
  r'''(?:[^\s\\:*?"'`<>|]+(?: [A-Z(][^\s\\:*?"'`<>|]*)*\\)+[^\s\\:*?"'`<>|]*''',
);

/// A path whose spaces the shell is told to keep: /home/me/My\ Documents.
final _escaped = RegExp(r'(?:\\ |[^\s\\]|\\(?! ))*\\ (?:\\ |\S)+');

final _titled = RegExp('^[A-Z0-9(&]');
final _folderOfPrograms = RegExp(r'^(?:s?bin|init\.d|\.{1,2}|~|)$');
const _betweenPaths = {
  'a', 'an', 'and', 'as', 'at', 'by', 'for', 'from', 'in', 'into', 'is', //
  'of', 'on', 'or', 'the', 'then', 'to', 'vs', 'with',
};

/// Whether [quoted] is one path with spaces in it, not a command with paths
/// ("./gradlew app/build") or a sentence. [inCode]: code quotes hold commands.
bool _isSpacedPath(String quoted, {required bool inCode}) {
  final parts = quoted.split(_slash);
  final folders = parts.sublist(0, parts.length - 1);
  if (!folders.any((part) => part.contains(' '))) return false;
  for (final (i, folder) in folders.indexed) {
    final words = folder.split(' ');
    if (words.length == 1) continue;
    if (words.any((w) => w.isEmpty || w.startsWith('-'))) return false;
    if (words.any(_isFile) || words.any(_betweenPaths.contains)) return false;
    if (words.every(_titled.hasMatch)) continue;
    final mayBeCommand =
        inCode || i == 0 || _folderOfPrograms.hasMatch(folders[i - 1]);
    if (mayBeCommand || !_isFile(parts.last.split(' ').last)) return false;
  }
  return true;
}

final _letterOrDigit = RegExp(r'[\p{L}\p{N}]', unicode: true);

/// The last part of [path] that names something, and with it the stars after
/// it ("/var/log/*"); [path] itself when none does, as in "/" or "../".
String _lastPart(String path) {
  final parts = path.split(_slash);
  final named = parts.lastIndexWhere(_letterOrDigit.hasMatch);
  if (named < 0) return path;
  return parts.sublist(named).where((part) => part.isNotEmpty).join('/');
}
