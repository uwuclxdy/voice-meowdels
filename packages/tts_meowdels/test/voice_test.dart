import 'dart:convert';
import 'dart:io';
import 'dart:math';
import 'dart:typed_data';

import 'package:test/test.dart';
import 'package:tts_meowdels/src/voice/lexicon.dart';
import 'package:tts_meowdels/src/voice/paths.dart';
import 'package:tts_meowdels/src/voice/phones.dart';
import 'package:tts_meowdels/src/voice/voice.dart'
    show g2pBytes, lexiconBytes, namesEnd, shapesBytes;
import 'package:tts_meowdels/tts_meowdels.dart';

import '../tool/host.dart';
import '../tool/trial.dart';
import 'support/names_list.dart';

/// How a text becomes the phonemes Kokoro reads, with the voice's files.
void main() {
  late Voice voice;
  final model = findModel();
  final noModel = model == null
      ? 'no model at $modelPath (set TTS_MEOWDELS_MODEL)'
      : null;
  setUpAll(() => voice = Voice.load(voiceFiles));

  /// The words [text] is said as.
  String said(String text) =>
      [for (final w in voice.read(text).words) w.word].join(' ');

  /// The phones of [word], read on its own.
  String phones(String word) => voice.words.read(word).phones.join(' ');

  /// The phones [word] gets inside [text].
  String within(String text, String word) =>
      voice.read(text).words.firstWhere((w) => w.word == word).phones.join(' ');

  /// The symbols Kokoro's own table holds.
  Set<String> kokoroSymbols() => {
    for (final line in File('${model!}/tokens.txt').readAsLinesSync())
      if (line.isNotEmpty) line.substring(0, line.lastIndexOf(' ')),
  };

  void expectReadable(String text, Set<String> symbols) {
    final (:passes, :words) = voice.read(text);
    expect(
      [
        for (final w in words)
          if (w.phones.isEmpty) w.word,
      ],
      isEmpty,
      reason: 'words without a sound in "$text"',
    );
    for (final pass in passes) {
      // Kokoro's own limit for one pass.
      expect(pass.length, lessThanOrEqualTo(510), reason: text);
      expect(
        {for (final r in pass.runes) String.fromCharCode(r)}
            .difference(symbols),
        isEmpty,
        reason: 'symbols Kokoro skips in "$text"',
      );
    }
  }

  group('no word is dropped', () {
    final texts = File('tool/call_texts.txt').readAsLinesSync();

    test('in the sample calls: every written word is said', () {
      final symbols = kokoroSymbols();
      expect(texts, hasLength(20));
      for (final text in texts) {
        expectReadable(text, symbols);
        final sounds = said(text).toLowerCase().replaceAll(RegExp("[ ']"), '');
        final written = text.split(' ').map(shortenPaths).join(' ');
        for (final m in RegExp(
          '[a-z]+',
        ).allMatches(written.toLowerCase().replaceAll("'", ''))) {
          expect(sounds, contains(m[0]), reason: text);
        }
      }
    }, skip: noModel);

    test('among the words agents write', () {
      final words = [
        for (final line in File('tool/agent_words.txt').readAsLinesSync())
          if (!line.startsWith('#')) line.split(' | ').first,
      ];
      final symbols = kokoroSymbols();
      expect(words, hasLength(319));
      for (final word in words) {
        expect(voice.read(word).words, isNotEmpty, reason: word);
        expectReadable(word, symbols);
      }
    }, skip: noModel);

    test('when it is nothing like a word', () {
      expect(
        said('Zzyzx qqq x_y_Z9 čš 日本 blorfingtang a.b.c 0x1F \u{1F600} ok'),
        'Zzyzx qqq x y Z nine cs foreign word blorfingtang a dot b dot c '
        'zero x one F ok',
      );
    });

    test('whatever the text holds', () {
      const alphabet =
          "abcxyzABCXYZ019 .,:;!?'\"`/\\-_=+*#@&|~^%\$<>()[]{}\n\té日😀\u0301—…";
      final symbols = kokoroSymbols();
      final random = Random(1);
      final runes = alphabet.runes.toList();
      for (var i = 0; i < 400; i++) {
        final text = String.fromCharCodes([
          for (var n = random.nextInt(60); n > 0; n--)
            runes[random.nextInt(runes.length)],
        ]);
        expectReadable(text, symbols);
      }
    }, skip: noModel);

    test('from a run of letters longer than the model reads at once', () {
      final word = 'blorfing' * 12;
      final got = voice.words.read(word);
      expect(got.source, Source.model);
      expect(
        got.phones.where((p) => p == 'F').length,
        greaterThanOrEqualTo(10),
        reason: 'every piece is read: ${got.phones}',
      );
      expectReadable('x' * 2000, kokoroSymbols());
      // Every X is said, though one pass holds about a hundred.
      final passes = voice.read('x' * 300).passes;
      expect('k'.allMatches(passes.join()), hasLength(300));
    }, skip: noModel);

    test('whatever words a slash joins, and however many', () {
      // Names of folders too: a list may hold any of them.
      const words = [
        'build', 'test', 'tests', 'lint', 'docs', 'server', 'client', 'db', //
        'src', 'lib', 'bin', 'tmp', 'home', 'app', 'cmd', 'changelog', 'ios',
        'android', 'config', 'tools', 'wiki', 'deploy', 'hooks', 'main',
      ];
      final random = Random(2);
      for (var i = 0; i < 200; i++) {
        final list = [
          for (var n = 2 + random.nextInt(4); n > 0; n--)
            words[random.nextInt(words.length)],
        ];
        if (list.join('/') == 'client/server') continue;
        expect(
          said('The ${list.join('/')} part.'),
          'The ${list.join(' slash ')} part',
        );
      }
    });
  });

  test('the longest text costs no more than its words', () {
    final symbols = kokoroSymbols();
    int length(String text) =>
        voice.read(text).passes.fold(0, (sum, pass) => sum + pass.length);

    // Signs alone: a few seconds, whichever they are and however they stand.
    for (final text in [
      '°' * 1000,
      '€' * 1000,
      '° ' * 500,
      r'$%^&*' * 200,
      '. € ' * 250,
      '✓ ' * 500,
      r'\ /' * 333,
    ]) {
      expectReadable(text, symbols);
      expect(length(text), inInclusiveRange(1, 250), reason: text);
    }
    expect(said('°°°°'), 'degrees');

    // Anything else ends before three minutes, and says that it does.
    for (final text in ['1234567890' * 100, 'a°' * 500, 'x' * 1200]) {
      expectReadable(text, symbols);
      expect(length(text), lessThan(4550));
      expect(said(text), endsWith(' and so on'));
    }

    // No ordinary text of 1000 characters comes near that: 25 prices,
    // versions and times with a name each are all said.
    final dense = List.filled(
      25,
      r'api 1.27.4 cost $1,348.95 at 14:32:07.',
    ).join(' ');
    expect(dense.length, inInclusiveRange(950, 1000));
    expect(
      'api one point twenty seven point four cost one thousand three '
              'hundred forty eight dollars ninety five at fourteen thirty '
              'two and seven seconds'
          .allMatches(said(dense)),
      hasLength(25),
    );
  }, skip: noModel);

  test('a text with nothing to say holds no phonemes', () {
    for (final text in [
      '',
      ' \n',
      '...',
      '\u{1F389}\u{1F389}',
      '—',
      '()',
      "'",
    ]) {
      expect(voice.codepoints(text), isEmpty, reason: '"$text"');
    }
  });

  test('a file path is said as its last part', () {
    const paths = {
      '/etc/nginx/nginx.conf': 'nginx dot conf',
      '/usr/local/bin': 'bin',
      'lib/main.dart': 'main dot dart',
      'app/lib/features/': 'features',
      'docs/research/polish/notes.md': 'notes dot md',
      './gradlew': 'gradlew',
      '../server/src': 'src',
      '~/repos/acme-cli': 'acme cli',
      '~/.config/fish/config.fish': 'config dot fish',
      r'$HOME/notes.txt': 'notes dot txt',
      '.github/workflows/ci.yml': 'ci dot yml',
      'docs/': 'docs',
      '/var/log/nginx/': 'nginx',
      'app/.gitignore': 'dot gitignore',
      'lib/**/*.dart': 'star dot dart',
      'file:///etc/hosts': 'hosts',
      r'C:\Users\me\notes.txt': 'notes dot txt',
      // Beside something else in one written word.
      '(see /var/log/syslog).': 'see syslog',
      'src/main.rs:42': 'main dot rs line forty two',
      'lib/a.dart,lib/b.dart': 'a dot dart b dot dart',
      '--config=/etc/foo.conf': 'dash dash config equals foo dot conf',
      'PATH=/usr/bin:/bin': 'PATH equals bin bin',
      'box:/etc/hosts': 'box hosts',
      '/proc/<pid>/stat': 'stat',
      'app/[id]/page.tsx': 'page dot tsx',
      'src/main.rs#L42-L50': 'main dot rs number L forty two L fifty',
      'docker/Dockerfile': 'Dockerfile',
      'app/.env': 'dot env',
      '~/repos/discord.js/src/index.js': 'index dot js',
      '**src/app.ts**': 'app dot ts',
      '/var/log/*': 'log slash star',
      // With spaces in it.
      '"/home/me/My Documents/report final.pdf"': 'report final dot pdf',
      "'/home/me/my docs/report.pdf'": 'report dot pdf',
      '“~/My Files/a.txt”': 'a dot txt',
      '`~/My Documents/report final.pdf`': 'report final dot pdf',
      r'/home/me/My\ Documents/report\ final.pdf': 'report final dot pdf',
      // Windows: from a drive, from here, from another computer.
      'C:/Users/me/notes.txt': 'notes dot txt',
      r'C:\Users\me\': 'me',
      r'C:\Program Files\nodejs\node.exe': 'node dot exe',
      r'"C:\Users\me\My Documents\a b.docx"': 'a b dot docx',
      r'src\main.rs': 'main dot rs',
      r'src\components\Button.tsx': 'Button dot tsx',
      r'.\gradlew.bat': 'gradlew dot bat',
      r'..\tools\': 'tools',
      r'\\server\share\f.txt': 'f dot txt',
      r'\\server\share': 'share',
      r'%APPDATA%\acme\log.txt': 'log dot txt',
    };
    expect({for (final path in paths.keys) path: said(path)}, paths);
  });

  test('a folder is said whole until a slash, a root or a file shows that it '
      'is a path', () {
    const written = {
      'docs/research/polish': 'docs slash research slash polish',
      'See docs/research/polish.': 'See docs slash research slash polish',
      'See `docs/research/polish`.': 'See docs slash research slash polish',
      r'docs\research\polish': 'docs backslash research backslash polish',
      'docs/research/polish/': 'polish',
      'See docs/research/polish/.': 'See polish',
      'See `docs/research/polish/`.': 'See polish',
      r'docs\research\polish\': 'polish',
      '/docs/research/polish': 'polish',
      '~/docs/research/polish': 'polish',
      './docs/research/polish': 'polish',
      r'C:\docs\research\polish': 'polish',
      'docs/research/polish/spec.md': 'spec dot md',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  test('a command or a sentence in quotes is no path with spaces', () {
    const written = {
      'Run "./gradlew app/build" now.': 'Run gradlew app slash build now',
      '`/usr/bin/node src/a.js --x /etc/y`': 'node a dot js dash dash x y',
      'It says "/etc/hosts and /etc/passwd".': 'It says hosts and passwd',
      r'The "$20/Month Pro/Team" plan.':
          'The twenty dollars per month Pro slash Team plan',
      'Type `/ship the docs/wiki part`.': 'Type ship the docs slash wiki part',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  test('a slash that is no path stays', () {
    const written = {
      // Lists, of words that are folders' names too, and of files.
      'The build/test/lint steps passed.':
          'The build slash test slash lint steps passed',
      'docs/tests/changelog': 'docs slash tests slash changelog',
      'client/server/db': 'client slash server slash db',
      'cmd/ctrl+k': 'cmd slash ctrl plus k',
      'var/let/const': 'var slash let slash const',
      'src/test': 'src slash test',
      'app/lib/features': 'app slash lib slash features',
      'design.md/server.md': 'design dot md slash server dot md',
      'mcp.ts/http.ts/ws.ts': 'mcp dot ts slash http dot ts slash ws dot ts',
      'Cargo.toml/lock': 'Cargo dot toml slash lock',
      'README/CHANGELOG.md': 'README slash CHANGELOG dot md',
      'docs/README': 'docs slash README',
      r'\\r\\n': 'backslash backslash r backslash backslash n',
      r'\\d+\\.': 'backslash backslash d plus backslash backslash',
      'the .js/.ts files': 'the dot js slash dot ts files',
      './a.sh/b.sh': 'dot slash a dot sh slash b dot sh',
      '`strings`/objdump': 'strings slash objdump',
      'next/prev/`add`': 'next slash prev slash add',
      '<dir>/<file>': 'dir slash file',
      'user/profile.update': 'user slash profile dot update',
      'Python/Plotly.js': 'Python slash Plotly dot js',
      's/old/new/': 's slash old slash new',
      // A server's routes.
      'GET /users/me fails.': 'GET slash users slash me fails',
      'the /users/me endpoint': 'the slash users slash me endpoint',
      '/api/users': 'slash api slash users',
      // Amounts and their units.
      r'It costs $20/month.': 'It costs twenty dollars per month',
      r'$20/user/month': 'twenty dollars per user per month',
      r'$0.15/1M tokens': 'fifteen cents per one million tokens',
      r'$3/$15': 'three dollars slash fifteen dollars',
      '5/day, 10MB/s': 'five per day ten megabytes per second',
      '~5/10 done': 'about five of ten done',
      '+5/-3 lines': 'plus five slash minus three lines',
      '10 / 2': 'ten slash two',
      'and/or': 'and or',
      '24/7': 'twenty four seven',
      '3/4': 'three of four',
      '148/150': 'one hundred forty eight of one hundred fifty',
      '12/11/2026': 'twelve eleven twenty twenty six',
      '2026/12/11': 'December eleventh twenty twenty six',
      'iOS/Android': 'iOS slash Android',
      'yes/no/maybe': 'yes slash no slash maybe',
      'Deno/Node.js': 'Deno slash Node dot js',
      'application/json': 'application slash json',
      'origin/main': 'origin slash main',
      'N/A': 'na',
      'w/o': 'without',
      'https://github.com/uwuclxdy/voice-meowdels/pull/12':
          'github dot com slash uwuclxdy slash voice meowdels slash pull slash '
          'twelve',
      'github.com/uwuclxdy/voice-meowdels.git':
          'github dot com slash uwuclxdy slash voice meowdels dot git',
      'http://localhost:8080/api/health.json':
          'localhost port eighty eighty api slash health dot json',
      'usage on / is 97%': 'usage on slash is ninety seven percent',
      'Linux / macOS': 'Linux macOS',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  test('what a dash, an arrow or a plus joins to a path is said', () {
    const written = {
      'That is false—repos/notes.md reads it.':
          'That is false notes dot md reads it',
      'Two tests fail—test/a.dart, test/b.dart.':
          'Two tests fail a dot dart b dot dart',
      'git mv main.rs→src/main.rs': 'git mv main dot rs to main dot rs',
      '/srv/app→/opt/app': 'app to app',
      'docs/a/→docs/b/': 'a to b',
      'not–src/b.ts': 'not b dot ts',
      'failed❌src/a.ts': 'failed cross a dot ts',
      'It broke--lib/main.dart is red.': 'It broke main dot dart is red',
      'src/a.ts+src/b.ts': 'a dot ts plus b dot ts',
      'src/a.ts—done': 'a dot ts done',
      'docs/a.md&docs/b.md': 'a dot md and b dot md',
      // A list that goes on.
      'Run add/list/remove/… first.': 'Run add slash list slash remove first',
      'JSON/YAML/TOML/....': 'JSON slash YAML slash TOML',
      '/var/log/…': 'log',
      // Options and signs that are items of a list.
      '-h/--help/--version/-n': 'dash h slash help slash version slash n',
      'build/test/--fix': 'build slash test slash fix',
      '/srv/app--copy/0f3a-11/b1.output': 'b one dot output',
      'home/end/↑/↓': 'home slash end slash up slash down',
      '↑/↓/home/end': 'up slash down slash home slash end',
      'now/next/×': 'now slash next slash by',
      'esc/q/⌃c': 'esc slash q c',
      'Left/Right/⌥digit': 'Left slash Right digit',
      'a/x/tab/⇧tab/←': 'a slash x slash tab tab from',
      'esc/q/←-ascend': 'esc slash q from dash ascend',
      '3×/100k/depth-3': 'three by slash one hundred k slash depth three',
      'Rulings/defaults/§Tasks': 'Rulings slash defaults slash section Tasks',
      'A/B′/C': 'A slash B slash C',
      'report：/srv/reports/app.md': 'report app dot md',
      '60-69/70-79/≥80':
          'sixty sixty nine slash seventy seventy nine slash at least eighty',
      '50/–0.2/0.1': 'fifty slash minus zero point two slash zero point one',
      'in …/skills/writer': 'in dot slash skills slash writer',
      'Read …/voice/a.ts.': 'Read a dot ts',
      'out/logs/...jsonl': 'out slash logs slash dot jsonl',
      // Quotes that open inside a written word.
      'HOME=`/mnt/data/home`': 'HOME equals home',
      'open("/etc/hosts")': 'open hosts',
      '{"path":"/etc/hosts"}': 'path hosts',
      'fetch("/api/x/y.json")': 'fetch slash api slash x slash y dot json',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  test('numbers, versions, hashes and times become words', () {
    const written = {
      '148 of 3,482':
          'one hundred forty eight of three thousand four hundred eighty two',
      'v0.6.8': 'v zero point six point eight',
      '5.4.0': 'five point four point zero',
      'at 3114fda': 'at three one one four f d a',
      '8fcf63191d4a406ba6b9a3f21d26e753': 'eight f c f six three one and so on',
      '14:32, 9:05': 'fourteen thirty two nine oh five',
      '2026-12-11': 'December eleventh twenty twenty six',
      'code 1006': 'code one thousand six',
      'a 502 on port 8080': 'a five oh two on port eighty eighty',
      '50%': 'fifty percent',
      r'$1.50': 'one dollar fifty',
      '5 MB and 120ms': 'five megabytes and one hundred twenty milliseconds',
      '5pm': 'five pm',
      '1,2,3': 'one two three',
      '10-20': 'ten to twenty',
      '192.168.1.1': 'one ninety two dot one sixty eight dot one dot one',
      'PR #148': 'PR one hundred forty eight',
      "3.47's": "three point forty seven's",
      'setUserId() in R5': 'set User Id in R five',
      'error:42': 'error forty two',
      'me@mail.example.org': 'me at mail dot example dot org',
      '1.2.0-beta.3': 'one point two point zero beta dot three',
      'lib.rs:10-42': 'lib dot rs line ten to forty two',
      'lib.rs:10:4': 'lib dot rs line ten four',
      '0.25, .5': 'zero point two five point five',
      '1_000_000': 'one million',
      '10.0.0.1:22 nas:8080':
          'ten dot zero dot zero dot one port twenty two nas port eighty '
          'eighty',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  test('an amount keeps its currency, its size and its unit', () {
    const written = {
      r'$0.05': 'five cents',
      r'$0.0025': 'zero point zero zero two five dollars',
      r'$1.05': 'one dollar oh five',
      r'$1.5M': 'one point five million dollars',
      r'$1,200': 'one thousand two hundred dollars',
      r'$5-10': 'five dollars to ten dollars',
      '€20, 20€': 'twenty euros twenty euros',
      '£3.99': 'three pounds ninety nine',
      '¥500': 'five hundred yen',
      '50¢': 'fifty cents',
      r'$HOME': 'dollar HOME',
      r'US$20': 'US dollar twenty',
      '1 GB, 21 GB, 1.1 GB':
          'one gigabyte twenty one gigabytes one point one '
          'gigabytes',
      '1 fps': 'one frame per second',
      '10ms-20ms': 'ten milliseconds to twenty milliseconds',
      // No unit: a decade, a dimension, a shoe.
      'the 1980s': 'the nineteen eighties',
      '2000s': 'two thousands',
      'a 3D view': 'a three D view',
      '90s': 'ninety seconds',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  test('a sign is said, whichever character writes it', () {
    for (final minus in ['-', '−', '﹣', '－', '₋', '⁻', '➖']) {
      expect(
        said('The delta is ${minus}73 ms.'),
        'The delta is minus seventy three milliseconds',
        reason: minus,
      );
    }
    for (final micro in ['\u{b5}', '\u{3bc}', '\u{1d6cd}', '\u{1d707}']) {
      expect(said('8 ${micro}s'), 'eight microseconds', reason: micro);
      expect(said('8${micro}s'), 'eight microseconds', reason: micro);
    }
    const written = {
      '1 µs, 5 µm': 'one microsecond five micrometers',
      '8 ㎲': 'eight microseconds',
      'a µservice': 'a microservice',
      r'-$5, $-5, −$5':
          'minus five dollars minus five dollars minus five dollars',
      '(-3), x=-5': 'minus three x equals minus five',
      '-5.5%': 'minus five point five percent',
      '-5..5': 'minus five to five',
      '+5': 'plus five',
      '> 90% failed': 'over ninety percent failed',
      'n-1, n−1': 'n minus one n minus one',
      '5 - 3 = 2': 'five minus three equals two',
      '945-837=108':
          'nine hundred forty five minus eight hundred thirty seven equals '
          'one hundred eight',
      'columns 1-3 = samples': 'columns one to three equals samples',
      '45-20 = 25': 'forty five minus twenty equals twenty five',
      '5-8=-3': 'five minus eight equals minus three',
      '10-3-2=5': 'ten minus three minus two equals five',
      'pages 11-17 = 16': 'pages eleven to seventeen equals sixteen',
      '5 − 3, 5−3': 'five minus three five minus three',
      '1e-5': 'one e minus five',
      '10⁻³': 'ten to the power of minus three',
      '2**10, 2^10': 'two to the power of ten two to the power of ten',
      '10², m³': 'ten squared m cubed',
      'a ≠ b': 'a is not b',
      'x!=5': 'x is not five',
      'a>=5, a ≤ 5': 'a at least five a at most five',
      '!ready && a||b': 'not ready and a or b',
      '¼, 2½': 'one quarter two and one half',
      '20.5°C': 'twenty point five degrees C',
      '5×3 ± 2, 6÷2': 'five by three plus or minus two six divided by two',
      '↑5% ↓3%': 'up five percent down three percent',
      'a -> b, a → b, a <- b': 'a to b a to b a from b',
      'a <-> b': 'a to b',
      '§5, λ, 5Ω': 'section five lambda five ohms',
      // These hyphens only join.
      'gpt-4, utf-8, a - b': 'gpt four utf eight a b',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  test('markup is silent and what it marks is said', () {
    const written = {
      // Fences and code.
      'Run ```npm install``` now.': 'Run npm install now',
      '```js``` or ```npm ci```': 'js or npm ci',
      'Run:\n```sh\nnpm install\n```\nthen stop': 'Run npm install then stop',
      '~~~sh\nls\n~~~': 'ls',
      // A fence that closes has no language.
      '```\nls\n```done': 'ls done',
      '```\nls\n```done\nnext': 'ls done next',
      // Links, and code that looks like one.
      'See [the docs](https://a.b/c) now.': 'See the docs now',
      '[setup](docs/setup.md#start)': 'setup',
      '![a cat](cat.png)': 'a cat',
      'It calls handlers[name](event).': 'It calls handlers name event',
      'handlers[name](event.id)': 'handlers name event dot id',
      '[ok](0.93)': 'ok zero point nine three',
      // Angle brackets.
      '<summary of the change>': 'summary of the change',
      'Send <details of the failure> now.': 'Send details of the failure now',
      'Replace <name> in projects/<id>.': 'Replace name in projects slash id',
      'if i<a && b>c': 'if i under a and b over c',
      'x<5,y>3': 'x under five y over three',
      'List<String>, Map<String, int>': 'List String Map String int',
      'The `<b>` tag, the <br> tag': 'The b tag the br tag',
      '<b>bold</b> and <a href="/x">link</a>': 'bold and link',
      '<p class="x">one<br>two</p>': 'one two',
      '<details><summary>More</summary>text</details>': 'More text',
      '<https://a.b/c>': 'a dot b slash c',
      '2>/dev/null': 'two over null',
      // Bars.
      '| task | state |\n|------|:----:|\n| V1 | done |':
          'task state V one done',
      'task | state\n--- | ---\nV1 | done': 'task state V one done',
      'ps aux | grep foo': 'ps aux grep foo',
      'string | null': 'string null',
      'a || b': 'a or b',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
    // The bars of a table are pauses.
    expect(voice.read('| task | state |').passes, ['tˈæsk, stˈeɪt.']);
  });

  test('a date and a time say what stands around them', () {
    const written = {
      '2026-12-11_14:30_backup_failed.tar':
          'December eleventh twenty twenty six at fourteen thirty backup '
          'failed dot tar',
      '2026-12-11-release-notes.md':
          'December eleventh twenty twenty six release notes dot md',
      '2026-12-11.log': 'December eleventh twenty twenty six dot log',
      '2026-12-11T14:30':
          'December eleventh twenty twenty six at fourteen '
          'thirty',
      '2026-12-11T14:30:45Z':
          'December eleventh twenty twenty six at fourteen thirty and forty '
          'five seconds utc',
      '2026-12-11T14:30:45.5+02:00':
          'December eleventh twenty twenty six at fourteen thirty and forty '
          'five point five seconds utc plus two',
      '2026-12-01..2026-12-11':
          'December first twenty twenty six to December eleventh twenty '
          'twenty six',
      'backup-2026-12-11.tar':
          'backup two thousand twenty six twelve eleven dot tar',
      '2026-13-45': 'two thousand twenty six thirteen forty five',
      '24:00': 'twenty four hundred',
      '25:61': 'twenty five sixty one',
      '14:30-15:00': 'fourteen thirty to fifteen hundred',
      '9:05 PM': 'nine oh five pm',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  test('a letter with an accent is its plain letter', () {
    expect(
      said('Gołąbek Straße STRAẞE Æther'),
      'Golabek Strasse STRASSE Aether',
    );
    expect(said('ﬁle 𝗕𝗼𝗹𝗱 ＡＢＣ'), 'file Bold ABC');
    // Unicode's own list of them, in the middle of a word.
    const script = '''
import unicodedata as u
for c in map(chr, [*range(0xC0, 0x250), *range(0x1E00, 0x1F00)]):
  plain = "".join(x for x in u.normalize("NFD", c) if not u.combining(x))
  if plain.isascii() and plain.isalpha(): print(ord(c), plain)
''';
    final listed = Process.runSync('python3', ['-c', script]);
    expect(listed.exitCode, 0, reason: '${listed.stderr}');
    final letters = const LineSplitter().convert('${listed.stdout}');
    expect(letters.length, greaterThan(400));
    for (final line in letters) {
      final [code, plain] = line.split(' ');
      final letter = String.fromCharCode(int.parse(code));
      final capital = plain == plain.toUpperCase();
      expect(
        said(capital ? 'B${letter}B' : 'b${letter}b'),
        capital ? 'B${plain}B' : 'b${plain}b',
        reason: letter,
      );
    }
  });

  test('a run of words in another alphabet is announced once', () {
    const written = {
      'Привет, мир. Как дела?': 'foreign word',
      'She wrote привет мир and left.': 'She wrote foreign word and left',
      'мир 5 мир': 'foreign word five foreign word',
      'λόγος': 'foreign word',
    };
    expect({for (final text in written.keys) text: said(text)}, written);
  });

  group('the names list', () {
    group('signed names', () {
      const signedNames = {
        'build_runner': 'B IH1 L D R AH1 N ER0',
        'claude-code': 'K L AO1 D K OW2 D',
        'next.js': 'N EH1 K S T JH EY2 S',
        "o'brien": 'OW0 B R AY1 AH0 N',
      };
      late Voice signed;
      setUpAll(() {
        final added = [
          for (final MapEntry(key: word, value: reading) in signedNames.entries)
            '$word\t$reading',
        ].join('\n');
        signed = Voice.from(
          lexicon: File('$voiceFiles/lexicon.bin').readAsBytesSync(),
          model: File('$voiceFiles/g2p.bin').readAsBytesSync(),
          names: '${File('$voiceFiles/names.tsv').readAsStringSync()}$added\n',
          shapes: File('$voiceFiles/shapes.txt').readAsStringSync(),
        );
      });

      /// [text]'s words, and the phones and source of its word [name].
      (List<String>, List<String>, Source) named(
        Voice voice,
        String text,
        String name,
      ) {
        final reading = voice.read(text);
        final found = reading.words.where((w) => w.word == name).toList();
        expect(found, hasLength(1), reason: '$text: $name');
        return (
          [for (final w in reading.words) w.word],
          found.single.phones,
          found.single.source,
        );
      }

      test(
        'a name with a sign is said by its reading in every place it stands',
        () {
          // [text], its words, the name token in it, and the name's spelling in
          // the file.
          const cases = [
            ('build_runner', 'build_runner', 'build_runner', 'build_runner'),
            // At the start of a sentence, with a capital the file lacks.
            (
              'Build_runner passed.',
              'Build_runner passed',
              'Build_runner',
              'build_runner',
            ),
            ('Next.js is fast.', 'Next.js is fast', 'Next.js', 'next.js'),
            // At the end of a sentence, before a comma and a period.
            ('Use next.js.', 'Use next.js', 'next.js', 'next.js'),
            (
              'claude-code, build_runner.',
              'claude-code build_runner',
              'claude-code',
              'claude-code',
            ),
            (
              'claude-code, build_runner.',
              'claude-code build_runner',
              'build_runner',
              'build_runner',
            ),
            // In quotation marks and brackets.
            ('"next.js"', 'next.js', 'next.js', 'next.js'),
            ("'claude-code'", 'claude-code', 'claude-code', 'claude-code'),
            ('(build_runner)', 'build_runner', 'build_runner', 'build_runner'),
            ("[O'Brien]", "O'Brien", "O'Brien", "o'brien"),
            ('{next.js}', 'next.js', 'next.js', 'next.js'),
          ];
          for (final (text, spoken, name, key) in cases) {
            final (words, phones, source) = named(signed, text, name);
            expect(words, spoken.split(' '), reason: text);
            expect(phones, signedNames[key]!.split(' '), reason: text);
            expect(source, Source.names, reason: text);
          }
        },
      );

      test(
        "a name with a sign takes 's after it and is read from the name",
        () {
          // [text], its words, the name token, the name's spelling in the file,
          // and the plural ending the reading gives it.
          const cases = [
            ("next.js's", "next.js's", "next.js's", 'next.js', 'AH0 Z'),
            ("Next.js's", "Next.js's", "Next.js's", 'next.js', 'AH0 Z'),
            (
              "Use next.js's.",
              "Use next.js's",
              "next.js's",
              'next.js',
              'AH0 Z',
            ),
            (
              "build_runner's",
              "build_runner's",
              "build_runner's",
              'build_runner',
              'Z',
            ),
            (
              "claude-code's",
              "claude-code's",
              "claude-code's",
              'claude-code',
              'Z',
            ),
            ("O'Brien's", "O'Brien's", "O'Brien's", "o'brien", 'Z'),
            (
              "Claude-code's",
              "Claude-code's",
              "Claude-code's",
              'claude-code',
              'Z',
            ),
            (
              "BUILD_RUNNER'S",
              "BUILD_RUNNER'S",
              "BUILD_RUNNER'S",
              'build_runner',
              'Z',
            ),
            ("NEXT.JS'S", "NEXT.JS'S", "NEXT.JS'S", 'next.js', 'AH0 Z'),
            ("O'BRIEN'S", "O'BRIEN'S", "O'BRIEN'S", "o'brien", 'Z'),
          ];
          for (final (text, spoken, name, key, ending) in cases) {
            final (words, phones, source) = named(signed, text, name);
            expect(words, spoken.split(' '), reason: text);
            expect(
              phones,
              '${signedNames[key]} $ending'.split(' '),
              reason: text,
            );
            expect(source, Source.affix, reason: text);
          }
        },
      );

      test('a signed name leaves what merely holds it as it was', () {
        String saidBy(Voice voice, String text) =>
            [for (final w in voice.read(text).words) w.word].join(' ');
        const written = {
          'next.json': 'next dot json',
          'src/next.js/x': 'src slash next dot js slash x',
          'www.next.js.org': 'www dot next dot js dot org',
          'claude-codex': 'claude codex',
          'build_runner_test': 'build runner test',
        };
        expect({
          for (final text in written.keys) text: saidBy(signed, text),
        }, written);
        for (final text in written.keys) {
          expect(
            signed.read(text).passes,
            voice.read(text).passes,
            reason: text,
          );
          expect(
            [
              for (final w in signed.read(text).words)
                '${w.word} ${w.phones.join(' ')} ${w.source.name}',
            ],
            [
              for (final w in voice.read(text).words)
                '${w.word} ${w.phones.join(' ')} ${w.source.name}',
            ],
            reason: text,
          );
        }
      });
    });

    test('a bad names.tsv line names its line and never its text', () {
      final data = Directory(voiceFiles).absolute.path;
      final folder = Directory.systemTemp.createTempSync('tts-meowdels-names-');
      addTearDown(() => folder.deleteSync(recursive: true));
      for (final file in ['lexicon.bin', 'g2p.bin', 'shapes.txt']) {
        File('$data/$file').copySync('${folder.path}/$file');
      }
      final names = File('${folder.path}/names.tsv');
      // The bad line is the third: a comment and a blank line come first.
      const before = '# a list\n\n';
      const cases = {
        'private.name-\t*': 'expected a word, a tab and a reading',
        'private_name\t= ': 'expected words after "= "',
        'private-code\tZ ZZ': 'unknown sound in the reading',
        'private.js\t= private.js': 'the reading leads back to the word itself',
        "o'brien\t= O'Brien": 'the reading leads back to the word itself',
        "next.js\t= next.js's": 'the reading leads back to the word itself',
        "foo\t= claude-code's\nclaude-code\t= foo":
            'the reading leads back to the word itself',
        '.private\t*': 'expected a word, a tab and a reading',
        "'private\t*": 'expected a word, a tab and a reading',
      };
      for (final MapEntry(key: bad, value: reason) in cases.entries) {
        names.writeAsStringSync('$before$bad\n$namesEnd\n');
        try {
          Voice.load(folder.path);
          fail('loaded: $bad');
        } on FormatException catch (e) {
          expect(e.message, contains('line 3'), reason: bad);
          expect(e.message, endsWith(reason), reason: bad);
          expect(e.message, isNot(contains('private')), reason: bad);
          expect(e.source, isNull, reason: bad);
        }
      }
    });

    test('holds no typo: every entry reads as known phones', () {
      expect(
        nameProblems(File('$voiceFiles/names.tsv').readAsStringSync()),
        isEmpty,
      );
      for (final name in names(
        File('$voiceFiles/names.tsv').readAsStringSync(),
      ).keys) {
        final (:phones, :source) = voice.words.read(name);
        expect(source, Source.names, reason: name);
        expect(phones, isNotEmpty, reason: name);
        expect(() => toIpa(phones), returnsNormally, reason: name);
      }
    });

    test('is refused with each typo it can hold', () {
      const typos = {
        'foo Z AO1 R': 'no tab',
        'foo\tZ\tAO1': 'two tabs',
        'foo\t': 'no reading',
        'foo\tZ AO R B': 'unknown phone AO',
        'foo\tZ  AO1': 'unknown phone ',
        'foo\tAX0': 'unknown phone AX0',
        'foo\t= foo': 'reads as itself',
        'foo\t= bar\nbar\t= foo': 'reads as itself',
        'foo\t=': 'no reading',
        'foo\t*\nfoo\t*': 'twice',
        'fo o\t*': 'not one word',
        '.foo\t*': 'not one word',
        'foo.\t*': 'not one word',
        "'foo\t*": 'not one word',
      };
      for (final MapEntry(key: lines, value: problem) in typos.entries) {
        expect(
          nameProblems('# a list\n$lines\n').first,
          endsWith(': $problem'),
          reason: lines,
        );
      }
      expect(
        nameProblems("foo\t= a i\nk8s\t*\nbar\tˈ S\nnext.js\t*\no'brien\t*\n"),
        isEmpty,
      );
    });
  });

  test('a phone nobody knows fails instead of being read out', () {
    expect(() => toIpa(['Z', 'AO', 'R']), throwsArgumentError);
    expect(() => toIpa(['']), throwsArgumentError);
  });

  test('the tool that shows a reading refuses what is not one word', () {
    expect(reading(voice, "isn't"), startsWith("isn't\t"));
    expect(reading(voice, 'k8s'), startsWith('k8s\tnames\t'));
    for (final text in ['R5', 'wi-fi', 'two words', '']) {
      expect(() => reading(voice, text), throwsFormatException, reason: text);
    }
  });

  test('names keep the readings they were given', () {
    const names = {
      'sicnorp': 'S IH1 K N AO2 R P',
      'paclonk': 'P AE1 K L AO2 NG K',
      'kubectl': 'K Y UW1 B K AH0 N T R OW2 L',
      'nginx': 'EH1 N JH AH0 N EH2 K S',
      'kokoro': 'K OW1 K AO0 R OW2',
    };
    expect({for (final name in names.keys) name: phones(name)}, names);
    expect(voice.read('kokoro').passes, ['kˈoʊkoːɹˌoʊ.']);
  });

  test('words built from others take the reading a developer gives them', () {
    const words = {
      'recents': 'R IY1 S AH0 N T S',
      'overage': 'OW1 V ER0 IH0 JH',
      'modelled': 'M AA1 D AH0 L D',
      'recordless': 'R EH1 K ER0 D L AH0 S',
      'resolver': 'R IY0 Z AA1 L V ER0',
      'delimiter': 'D IH0 L IH1 M IH0 T ER0',
      'FIFO': 'F IY1 F OW0',
      'addr': 'AE1 D R EH2 S',
      'incl': 'IH2 N K L UW1 D IH0 NG',
      'errln': 'EH2 R ER0 L AY1 N',
      'pgup': 'P EY2 JH AH1 P',
      'webui': 'W EH1 B Y UW2 AY2',
      'junit': 'JH EY2 Y UW1 N AH0 T',
      'openssl': 'OW1 P AH0 N EH2 S EH2 S EH2 L',
      // The rules' other side: a prefix before a whole word.
      'resends': 'R IY0 S EH1 N D Z',
      'restamped': 'R IY2 S T AE1 M P T',
      'unrecoverable': 'AH2 N R IH0 K AH1 V ER0 AH0 B AH0 L',
      'newlines': 'N UW1 L AY2 N Z',
      'HTTP': 'EY2 CH T IY2 T IY2 P IY1',
    };
    expect({for (final word in words.keys) word: phones(word)}, words);
  });

  test('one spelling, two words: the neighbours decide', () {
    expect(within('I will read the log.', 'read'), 'R IY1 D');
    expect(within('I have read the log.', 'read'), 'R EH1 D');
    expect(within('It is live now.', 'live'), 'L AY1 V');
    expect(within('The tests live in here.', 'live'), 'L IH1 V');
    expect(within('Record the call.', 'Record'), 'R IH0 K AO1 R D');
    expect(within('A new record.', 'record'), 'R EH1 K ER0 D');
    expect(within('It is close to done.', 'close'), 'K L OW1 S');
    expect(within('Close the PR.', 'Close'), 'K L OW1 Z');
    expect(within('The job uses a token.', 'uses'), 'Y UW1 Z AH0 Z');
    expect(within('It has many uses of the token.', 'uses'), 'Y UW1 S AH0 Z');
    expect(within('I can reuse the token.', 'reuse'), 'R IY0 Y UW1 Z');
  });

  test('a sentence gets a pass of its own, a tiny one joins the next', () {
    expect(voice.read('The build passed. The deploy failed!').passes, [
      'ðə bˈɪld pˈæst.',
      'ðə dɪplˈɔɪ fˈeɪld!',
    ]);
    expect(voice.read('Done. The build passed.').passes, [
      'dˈʌn. ðə bˈɪld pˈæst.',
    ]);
  });

  test('a long sentence splits below the limit and keeps every word', () {
    final text = List.filled(
      60,
      'the build passed, then the deploy failed',
    ).join(' ');
    final (:passes, :words) = voice.read(text);
    expect(words, hasLength(420));
    expect(passes.length, greaterThan(1));
    expect(passes.map((p) => p.length).reduce(max), lessThanOrEqualTo(510));
    expect(passes.join(' ').split(' '), hasLength(420));
  });

  test('the shipped word files have the sizes Voice.load checks', () {
    expect(File('$voiceFiles/lexicon.bin').lengthSync(), lexiconBytes);
    expect(File('$voiceFiles/g2p.bin').lengthSync(), g2pBytes);
    expect(File('$voiceFiles/shapes.txt').lengthSync(), shapesBytes);
  });

  test('a lexicon cut anywhere still answers', () {
    final bytes = ascii.encode('apple\t1!?\nzebra\t2&L,\n');
    for (var cut = 0; cut <= bytes.length; cut++) {
      final lexicon = Lexicon(Uint8List.sublistView(bytes, 0, cut));
      for (final word in ['', 'apple', 'zebra', 'zywicki']) {
        expect(
          () => lexicon.find(word),
          returnsNormally,
          reason: 'cut $cut, word "$word"',
        );
      }
    }
  });

  test('names.tsv must be a list of comments and word readings', () {
    final data = Directory(voiceFiles).absolute.path;
    final folder = Directory.systemTemp.createTempSync('tts-meowdels-names-');
    addTearDown(() => folder.deleteSync(recursive: true));
    for (final file in ['lexicon.bin', 'g2p.bin', 'shapes.txt']) {
      File('$data/$file').copySync('${folder.path}/$file');
    }
    final names = File('${folder.path}/names.tsv');
    for (final bad in [
      'foo Z AO1',
      'foo\t',
      'foo\tZ\tAO1',
      'foo\tZ ZZ',
      'foo\t= foo',
      'foo\t= bar\nbar\t= foo',
      'fo o\t*',
    ]) {
      names.writeAsStringSync('$bad\n$namesEnd\n');
      expect(() => Voice.load(folder.path), throwsFormatException, reason: bad);
    }
    names.writeAsStringSync(
      'foo\t= a i\n$namesEnd\nk8s\t*\nbar\tˈ S\n'
      "next.js\t*\nclaude-code\t*\nbuild_runner\t*\no'brien\t*\n",
    );
    expect(() => Voice.load(folder.path), returnsNormally);

    final shipped = File('$data/names.tsv').readAsBytesSync();
    for (final cut in [0, shipped.length ~/ 10, shipped.length - 2]) {
      names.writeAsBytesSync(shipped.sublist(0, cut));
      expect(
        () => Voice.load(folder.path),
        throwsFormatException,
        reason: '$cut',
      );
    }
    names.writeAsBytesSync(shipped);
    // Space reserved for a download that never came: the right length, zeros.
    File('${folder.path}/lexicon.bin')
        .writeAsBytesSync(Uint8List(lexiconBytes));
    expect(() => Voice.load(folder.path), throwsFormatException);
  });
}
