use std::fmt::Write as _;
use std::io::{Cursor, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex as StdMutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use voice_meowdels::{Cancel, Error, Heard, RemoveUh, Settings, Sound};

use crate::server::{self, Engine};
use crate::{audio, config, log};

type FormCase = (Vec<(&'static str, Vec<u8>)>, Settings);

fn wav(samples: &[i16], rate: u32, channels: u16) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec).expect("WAV writer");
        for sample in samples {
            writer.write_sample(*sample).expect("WAV sample");
        }
        writer.finalize().expect("WAV output");
    }
    cursor.into_inner()
}

fn marker_wav(id: i16) -> Vec<u8> {
    let mut samples = vec![0_i16; 1600];
    samples[0] = id;
    wav(&samples, 16_000, 1)
}

fn multipart(fields: &[(&str, &[u8])]) -> (String, Vec<u8>) {
    let boundary = "----voice-test-boundary";
    let mut body = Vec::new();
    for (name, value) in fields {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        if *name == "file" {
            body.extend_from_slice(
                b"Content-Disposition: form-data; name=\"file\"; filename=\"meeting.wav\"\r\n\
                  Content-Type: application/octet-stream\r\n\r\n",
            );
        } else {
            body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            );
        }
        body.extend_from_slice(value);
        body.extend_from_slice(b"\r\n");
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (boundary.to_owned(), body)
}

#[derive(Debug)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn text(&self) -> &str {
        std::str::from_utf8(&self.body).expect("UTF-8 reply body")
    }
}

fn parse_reply(raw: &[u8]) -> Reply {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("header end");
    let head = std::str::from_utf8(&raw[..split]).expect("ASCII response head");
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .expect("status line")
        .split(' ')
        .nth(1)
        .expect("status code")
        .parse()
        .expect("numeric status");
    let headers = lines
        .filter_map(|line| {
            line.split_once(": ")
                .map(|(key, value)| (key.to_ascii_lowercase(), value.to_owned()))
        })
        .collect();
    Reply {
        status,
        headers,
        body: raw[split + 4..].to_vec(),
    }
}

fn read_reply(stream: &mut TcpStream) -> Reply {
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("response");
    parse_reply(&raw)
}

fn exchange(port: u16, head: &str, body: &[u8]) -> Reply {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(10)))
        .expect("write timeout");
    stream.write_all(head.as_bytes()).expect("request head");
    stream.write_all(body).expect("request body");
    read_reply(&mut stream)
}

fn request(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> Reply {
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        write!(head, "{name}: {value}\r\n").expect("header line");
    }
    head.push_str("\r\n");
    exchange(port, &head, body)
}

fn form_head(boundary: &str, path: &str, length: usize) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
         Content-Type: multipart/form-data; boundary={boundary}\r\nContent-Length: {length}\r\n\r\n"
    )
}

fn form_reply(port: u16, id: i16) -> Reply {
    let wav = marker_wav(id);
    let fields: [(&str, &[u8]); 1] = [("file", wav.as_slice())];
    let (boundary, body) = multipart(&fields);
    let head = form_head(&boundary, "/inference", body.len());
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    stream.write_all(head.as_bytes()).expect("request head");
    stream.write_all(&body).expect("request body");
    read_reply(&mut stream)
}

async fn post_with(
    port: u16,
    path: &'static str,
    extra: Vec<(&'static str, &'static str)>,
    fields: Vec<(&'static str, Vec<u8>)>,
) -> Reply {
    tokio::task::spawn_blocking(move || {
        let refs: Vec<(&str, &[u8])> = fields.iter().map(|(k, v)| (*k, v.as_slice())).collect();
        let (boundary, body) = multipart(&refs);
        let mut headers: Vec<(&str, String)> =
            extra.into_iter().map(|(k, v)| (k, v.to_owned())).collect();
        headers.push((
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        ));
        let refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        request(port, "POST", path, &refs, &body)
    })
    .await
    .expect("client task")
}

async fn post(port: u16, path: &'static str, fields: Vec<(&'static str, Vec<u8>)>) -> Reply {
    post_with(port, path, Vec::new(), fields).await
}

async fn raw(
    port: u16,
    method: &'static str,
    path: &'static str,
    content_type: Option<&'static str>,
    extra: Vec<(&'static str, &'static str)>,
    body: Vec<u8>,
) -> Reply {
    tokio::task::spawn_blocking(move || {
        let mut headers: Vec<(&str, String)> =
            extra.into_iter().map(|(k, v)| (k, v.to_owned())).collect();
        if let Some(content_type) = content_type {
            headers.push(("Content-Type", content_type.to_owned()));
        }
        let refs: Vec<(&str, &str)> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
        request(port, method, path, &refs, &body)
    })
    .await
    .expect("client task")
}

fn assert_json(reply: &Reply, status: u16, expected: &str) {
    assert_eq!(reply.status, status, "body: {}", reply.text());
    assert_eq!(reply.header("content-type"), Some("application/json"));
    assert_eq!(reply.text(), expected);
}

fn assert_error(reply: &Reply, status: u16, names: &[&str]) {
    assert_eq!(reply.status, status, "body: {}", reply.text());
    assert_eq!(reply.header("content-type"), Some("application/json"));
    let message = error_message(reply.text());
    assert!(
        !message.is_empty(),
        "empty error description: {}",
        reply.text()
    );
    assert!(
        !message.contains('\n'),
        "error description is not one line: {message:?}"
    );
    for name in names {
        assert!(
            message.contains(name),
            "error {message:?} does not name {name:?}"
        );
    }
}

fn error_message(body: &str) -> String {
    let inner = body
        .strip_prefix("{\"error\":\"")
        .and_then(|rest| rest.strip_suffix("\"}"))
        .unwrap_or_else(|| panic!("expected a JSON error object, got {body:?}"));
    let mut message = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => panic!("unescaped quote in {body:?}"),
            '\\' => match chars.next().expect("escape character") {
                '"' => message.push('"'),
                '\\' => message.push('\\'),
                '/' => message.push('/'),
                'b' => message.push('\u{0008}'),
                'f' => message.push('\u{000c}'),
                'n' => message.push('\n'),
                'r' => message.push('\r'),
                't' => message.push('\t'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    assert_eq!(hex.len(), 4, "short unicode escape in {body:?}");
                    let scalar = u32::from_str_radix(&hex, 16).expect("hex unicode escape");
                    message.push(
                        char::from_u32(scalar)
                            .unwrap_or_else(|| panic!("bad unicode escape in {body:?}")),
                    );
                }
                other => panic!("unknown escape \\{other} in {body:?}"),
            },
            c if c < '\u{20}' => panic!("unescaped control character in {body:?}"),
            c => message.push(c),
        }
    }
    message
}

#[derive(Clone)]
struct Seen(Arc<StdMutex<Vec<(Settings, f32)>>>);

impl Seen {
    fn new() -> Self {
        Self(Arc::new(StdMutex::new(Vec::new())))
    }

    fn entries(&self) -> Vec<(Settings, f32)> {
        self.0.lock().expect("seen lock").clone()
    }

    fn markers(&self) -> Vec<i32> {
        self.entries()
            .iter()
            .map(|(_, sample)| (sample * 32_768.0).round() as i32)
            .collect()
    }
}

#[derive(Default)]
struct Gate {
    state: StdMutex<(bool, bool)>,
    ready: Condvar,
}

impl Gate {
    fn enter(&self) {
        let mut state = self.state.lock().expect("gate lock");
        state.0 = true;
        self.ready.notify_all();
        while !state.1 {
            state = self.ready.wait(state).expect("gate wait");
        }
    }

    fn wait_entered(&self) {
        let mut state = self.state.lock().expect("gate lock");
        while !state.0 {
            state = self.ready.wait(state).expect("gate wait");
        }
    }

    fn release(&self) {
        let mut state = self.state.lock().expect("gate lock");
        state.1 = true;
        self.ready.notify_all();
    }
}

enum Mode {
    Marker,
    Slow(u64),
    Gate(Arc<Gate>),
    Heard(Heard),
    Unusable,
    Engine,
}

struct Fake {
    languages: Vec<String>,
    seen: Seen,
    mode: Mode,
}

fn fake_engine(mode: Mode) -> (Fake, Seen) {
    let seen = Seen::new();
    (
        Fake {
            languages: vec!["en".into(), "de".into()],
            seen: seen.clone(),
            mode,
        },
        seen,
    )
}

fn marker_heard(sample: f32) -> Heard {
    let id = (sample * 32_768.0).round() as i32;
    let mut heard = Heard::default();
    heard.text = format!("clip{id}");
    heard.speech = true;
    heard
}

impl Engine for Fake {
    fn transcribe(
        &mut self,
        sound: Sound<'_>,
        settings: &Settings,
        _cancel: &Cancel,
    ) -> Result<Heard, Error> {
        let sample = sound.samples.first().copied().unwrap_or(0.0);
        if let Some(code) = &settings.language
            && !self.languages.contains(code)
        {
            return Err(Error::UnknownLanguage {
                code: code.clone(),
                known: self.languages.clone(),
            });
        }
        self.seen
            .0
            .lock()
            .expect("seen lock")
            .push((settings.clone(), sample));
        match &self.mode {
            Mode::Marker => Ok(marker_heard(sample)),
            Mode::Slow(milliseconds) => {
                thread::sleep(Duration::from_millis(*milliseconds));
                Ok(marker_heard(sample))
            }
            Mode::Gate(gate) => {
                gate.enter();
                Ok(marker_heard(sample))
            }
            Mode::Heard(heard) => Ok(heard.clone()),
            Mode::Unusable => Err(Error::UnusableSound("expected 8000 to 192000 Hz")),
            Mode::Engine => Err(Error::Engine),
        }
    }
}

struct Running {
    port: u16,
    task: tokio::task::JoinHandle<std::io::Result<()>>,
    budget: Arc<tokio::sync::Semaphore>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(fake: Fake, defaults: Settings) -> Running {
    serve_with_limit(fake, defaults, server::HELD_BODY).await
}

async fn serve_words(fake: Fake, defaults: Settings, words: config::WordLists) -> Running {
    serve_with(fake, defaults, Some(words), server::HELD_BODY).await
}

async fn serve_with_limit(fake: Fake, defaults: Settings, limit: usize) -> Running {
    serve_with(fake, defaults, None, limit).await
}

async fn serve_with(
    fake: Fake,
    defaults: Settings,
    words: Option<config::WordLists>,
    limit: usize,
) -> Running {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind test server");
    let port = listener.local_addr().expect("test address").port();
    let budget = Arc::new(tokio::sync::Semaphore::new(limit));
    let app = server::router_with_budget(fake, defaults, words, Arc::clone(&budget));
    let task = tokio::spawn(async move { axum::serve(listener, app).await });
    Running { port, task, budget }
}

/// Minimal word files, enough for `Words::open` and a list with one own word.
fn word_lists() -> (config::WordLists, PathBuf) {
    let folder = std::env::temp_dir().join(format!(
        "voice-meowdels-server-words-{}",
        std::process::id()
    ));
    drop(std::fs::remove_dir_all(&folder));
    std::fs::create_dir_all(&folder).expect("words folder");
    std::fs::write(folder.join("lexicon.bin"), b"cloud\t1\x29\x2A\x45\x23\n").expect("lexicon");
    std::fs::write(folder.join("names.tsv"), "clauth\tK L AO1 TH\n").expect("names");
    let head = br#"{"d":8,"heads":1,"ff":8,"enc":0,"dec":0}"#;
    let matrices = 4 * 28 + 28 * 8 + 4 * 48 + 48 * 8 + 4 * 72 + 72 * 8 + 4 * 48 + 48 * 8;
    let tail = 8 * 8 + 8 * 8 + (8 * 72 + 72 * 8);
    let mut g2p = u32::try_from(head.len())
        .expect("head")
        .to_le_bytes()
        .to_vec();
    g2p.extend_from_slice(head);
    g2p.resize(4 + head.len() + matrices + tail, 0);
    std::fs::write(folder.join("g2p.bin"), g2p).expect("g2p");
    std::fs::write(folder.join("shapes.txt"), "b c\nd e\n").expect("shapes");
    let words = voice_meowdels::Words::open(&folder).expect("words");
    let own = [voice_meowdels::OwnWord::new("clauth")];
    let off = words
        .list(&own, voice_meowdels::Software::Off)
        .expect("off list");
    let on = words
        .list(&own, voice_meowdels::Software::On)
        .expect("on list");
    let software_only = words
        .list(&[], voice_meowdels::Software::On)
        .expect("software list");
    (
        config::WordLists {
            off,
            on,
            software_only,
            software: false,
        },
        folder,
    )
}

#[test]
fn log_lines_keep_the_documented_shape() {
    assert_eq!(log::stamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
    assert_eq!(
        log::stamp(UNIX_EPOCH + Duration::from_secs(1_000_000_000)),
        "2001-09-09T01:46:40Z"
    );
    assert_eq!(
        log::stamp(UNIX_EPOCH + Duration::from_hours(264_384)),
        "2000-02-29T00:00:00Z"
    );
    let started = log::started(18_200);
    assert_eq!(started.len(), 20 + " listening on 127.0.0.1:18200".len());
    assert!(
        started.ends_with(" listening on 127.0.0.1:18200"),
        "{started}"
    );
    let line = log::success(Instant::now(), 3.5, true);
    let parts: Vec<&str> = line.split(' ').collect();
    assert_eq!(parts.len(), 4, "{line}");
    assert_eq!(parts[0].len(), 20);
    assert_eq!(parts[1], "audio=3.500s");
    assert!(parts[2].starts_with("took=") && parts[2].ends_with("ms"));
    let _took: u128 = parts[2][5..parts[2].len() - 2]
        .parse()
        .expect("took milliseconds");
    assert_eq!(parts[3], "speech=yes");
    let line = log::success(Instant::now(), 0.0, false);
    let parts: Vec<&str> = line.split(' ').collect();
    assert_eq!(parts.len(), 4, "{line}");
    assert_eq!(parts[1], "audio=0.000s");
    assert_eq!(parts[3], "speech=no");
    let line = log::failed("bad_request");
    let parts: Vec<&str> = line.split(' ').collect();
    assert_eq!(parts.len(), 2, "{line}");
    assert_eq!(parts[0].len(), 20);
    assert_eq!(parts[1], "failed=bad_request");
}

fn changed(settings: &Settings, change: impl FnOnce(&mut Settings)) -> Settings {
    let mut settings = settings.clone();
    change(&mut settings);
    settings
}

#[test]
fn config_defaults_and_overrides() {
    let values = config::parse("model = \"/m/nano.gguf\"\nspeech_finder = \"/m/vad.gguf\"\n")
        .expect("minimal config");
    assert_eq!(values.files.model, PathBuf::from("/m/nano.gguf"));
    assert_eq!(values.files.speech_finder, PathBuf::from("/m/vad.gguf"));
    assert_eq!(values.port, 18_200);
    assert_eq!(values.settings, Settings::default());

    let text = r#"
model = "/m/nano.gguf"
speech_finder = "/m/vad.gguf"
port = 18212
language = "en"

[settings]
punctuation = false
spoken_quotes = false
remove_uh = true
remove_stutters = true
"#;
    let values = config::parse(text).expect("full config");
    assert_eq!(values.port, 18212);
    let expected = changed(&Settings::default(), |settings| {
        settings.language = Some("en".into());
        settings.punctuation = false;
        settings.spoken_quotes = false;
        settings.remove_uh = RemoveUh::All;
        settings.remove_stutters = true;
    });
    assert_eq!(values.settings, expected);

    let values = config::parse("model = \"/m\"\nspeech_finder = \"/v\"\nlanguage = \"auto\"\n")
        .expect("auto language");
    assert_eq!(values.settings.language, None);

    let values =
        config::parse("model = \"/m\"\nspeech_finder = \"/v\"\n[settings]\nremove_uh = true\n")
            .expect("partial settings");
    let expected = changed(&Settings::default(), |settings| {
        settings.remove_uh = RemoveUh::All;
    });
    assert_eq!(values.settings, expected);

    for (value, remove_uh) in [
        ("false", RemoveUh::No),
        ("true", RemoveUh::All),
        ("\"short\"", RemoveUh::Short),
    ] {
        let lang = if remove_uh == RemoveUh::Short {
            "language = \"en\"\n"
        } else {
            ""
        };
        let values = config::parse(&format!(
            "model = \"/m\"\nspeech_finder = \"/v\"\n{lang}[settings]\nremove_uh = {value}\n"
        ))
        .expect("remove_uh value");
        assert_eq!(values.settings.remove_uh, remove_uh, "{value}");
    }

    let values = config::parse(
        "model = \"/m\"\nspeech_finder = \"/v\"\nlanguage = \"en\"\nwords = \"/w\"\n\
         [settings]\nown_words = [\"psps\", { word = \"clauth\", sounds_like = \"cloth\" }]\n\
         software_words = true\n",
    )
    .expect("words config");
    let words = values.words.expect("words");
    assert_eq!(words.folder, PathBuf::from("/w"));
    assert_eq!(
        words.own,
        [
            voice_meowdels::OwnWord::new("psps"),
            voice_meowdels::OwnWord::said_like("clauth", "cloth"),
        ]
    );
    assert!(words.software);

    let values = config::parse("model = \"/m\"\nspeech_finder = \"/v\"\nwords = \"/w\"\n")
        .expect("words alone");
    let words = values.words.expect("words");
    assert!(words.own.is_empty() && !words.software);
}

#[test]
fn word_settings_need_english() {
    let base = "model = \"/m\"\nspeech_finder = \"/v\"\nwords = \"/w\"\n";
    for (extra, key) in [
        ("[settings]\nown_words = [\"psps\"]\n", "settings.own_words"),
        (
            "[settings]\nsoftware_words = true\n",
            "settings.software_words",
        ),
        ("[settings]\nown_words = []\n", "settings.own_words"),
    ] {
        for language in ["", "language = \"auto\"\n", "language = \"de\"\n"] {
            let error = config::parse(&format!("{base}{language}{extra}"))
                .err()
                .expect("missing language");
            assert!(error.contains(key), "{language}{extra}: {error}");
            assert!(error.contains("language"), "{language}{extra}: {error}");
            assert!(!error.contains('\n'), "{error}");
        }
        assert!(
            config::parse(&format!("{base}language = \"en\"\n{extra}")).is_ok(),
            "{extra}"
        );
    }
    config::parse(&format!("{base}[settings]\nsoftware_words = false\n"))
        .expect("software_words = false needs no language");
    for language in ["", "language = \"auto\"\n", "language = \"de\"\n"] {
        let error = config::parse(&format!(
            "model = \"/m\"\nspeech_finder = \"/v\"\n{language}[settings]\nremove_uh = \"short\"\n"
        ))
        .err()
        .expect("missing language");
        assert!(error.contains("settings.remove_uh"), "{language}: {error}");
        assert!(error.contains("language"), "{language}: {error}");
        assert!(!error.contains('\n'), "{error}");
    }
    config::parse("model = \"/m\"\nspeech_finder = \"/v\"\nlanguage = \"en\"\n[settings]\nremove_uh = \"short\"\n")
        .expect("short in English");
}

#[test]
fn config_rejects_bad_values_with_one_sentence() {
    let base = "model = \"/m\"\nspeech_finder = \"/v\"\n";
    let cases = [
        (
            "model = \"/m\"\n".to_owned(),
            "missing key \"speech_finder\"",
        ),
        (
            "speech_finder = \"/v\"\n".to_owned(),
            "missing key \"model\"",
        ),
        (
            format!("{base}langauge = \"en\"\n"),
            "unknown key \"langauge\"",
        ),
        (
            "model = 1\nspeech_finder = \"/v\"\n".to_owned(),
            "key \"model\"",
        ),
        (
            "model = \"/m\"\nspeech_finder = true\n".to_owned(),
            "key \"speech_finder\"",
        ),
        (format!("{base}port = \"80\"\n"), "key \"port\""),
        (format!("{base}port = 0\n"), "key \"port\""),
        (format!("{base}port = 65536\n"), "key \"port\""),
        (format!("{base}language = 5\n"), "key \"language\""),
        (format!("{base}settings = 1\n"), "key \"settings\""),
        (
            format!("{base}[settings]\npunctation = true\n"),
            "unknown key \"settings.punctation\"",
        ),
        (
            format!("{base}[settings]\npunctuation = \"yes\"\n"),
            "key \"settings.punctuation\"",
        ),
        (
            format!("{base}[settings]\nremove_uh = \"long\"\n"),
            "key \"settings.remove_uh\"",
        ),
        (
            format!("{base}[settings]\nremove_uh = \"\"\n"),
            "key \"settings.remove_uh\"",
        ),
        (
            format!("{base}[settings]\nremove_uh = 1\n"),
            "key \"settings.remove_uh\"",
        ),
    ];
    for (text, expected) in cases {
        let error = config::parse(&text).err().expect("config error");
        assert!(error.contains(expected), "config: {text}: {error}");
        assert!(!error.contains('\n'), "{error}");
    }
    let bad_words = [
        ("words = 1\n", "key \"words\"", ""),
        (
            "[settings]\nown_words = [\"psps\"]\n",
            "key \"settings.own_words\"",
            "",
        ),
        (
            "[settings]\nsoftware_words = true\n",
            "key \"settings.software_words\"",
            "",
        ),
        (
            "[settings]\nown_words = \"psps\"\n",
            "key \"settings.own_words\"",
            "words = \"/w\"\n",
        ),
        (
            "[settings]\nown_words = [1]\n",
            "key \"settings.own_words[0]\"",
            "words = \"/w\"\n",
        ),
        (
            "[settings]\nown_words = [{}]\n",
            "key \"settings.own_words[0]\"",
            "words = \"/w\"\n",
        ),
        (
            "[settings]\nown_words = [{ word = 1 }]\n",
            "key \"settings.own_words[0].word\"",
            "words = \"/w\"\n",
        ),
        (
            "[settings]\nown_words = [{ word = \"a\", sounds_like = 1 }]\n",
            "key \"settings.own_words[0].sounds_like\"",
            "words = \"/w\"\n",
        ),
        (
            "[settings]\nown_words = [{ word = \"a\", like = \"b\" }]\n",
            "unknown key \"settings.own_words[0].like\"",
            "words = \"/w\"\n",
        ),
        (
            "[settings]\nsoftware_words = \"yes\"\n",
            "key \"settings.software_words\"",
            "words = \"/w\"\n",
        ),
    ];
    for (extra, key, before) in bad_words {
        let error = config::parse(&format!("{base}{before}{extra}"))
            .err()
            .expect("config error");
        assert!(error.contains(key), "{error}");
        assert!(!error.contains('\n'), "{error}");
    }
    let error = config::parse("model = \n").err().expect("syntax error");
    assert!(error.contains("line 1"), "{error}");
    assert!(!error.contains('\n'), "{error}");
}

#[tokio::test]
async fn form_fields_reach_settings() {
    let (fake, seen) = fake_engine(Mode::Marker);
    let defaults = changed(&Settings::default(), |settings| {
        settings.language = Some("de".into());
        settings.remove_uh = RemoveUh::All;
    });
    let app = serve(fake, defaults.clone()).await;
    let port = app.port;
    let cases: Vec<FormCase> = vec![
        (vec![("file", marker_wav(1))], defaults.clone()),
        (
            vec![("file", marker_wav(2)), ("language", b"auto".to_vec())],
            changed(&defaults, |settings| settings.language = None),
        ),
        (
            vec![("file", marker_wav(3)), ("language", b"en".to_vec())],
            changed(&defaults, |settings| settings.language = Some("en".into())),
        ),
        (
            vec![("file", marker_wav(4)), ("punctuation", b"false".to_vec())],
            changed(&defaults, |settings| settings.punctuation = false),
        ),
        (
            vec![
                ("file", marker_wav(5)),
                ("spoken_quotes", b"false".to_vec()),
            ],
            changed(&defaults, |settings| settings.spoken_quotes = false),
        ),
        (
            vec![("file", marker_wav(6)), ("remove_uh", b"true".to_vec())],
            changed(&defaults, |settings| settings.remove_uh = RemoveUh::All),
        ),
        (
            vec![
                ("file", marker_wav(7)),
                ("remove_stutters", b"true".to_vec()),
            ],
            changed(&defaults, |settings| settings.remove_stutters = true),
        ),
        (
            vec![
                ("file", marker_wav(8)),
                ("model", b"whisper-1".to_vec()),
                ("prompt", b"bias words".to_vec()),
                ("language", b"de".to_vec()),
                ("punctuation", b"true".to_vec()),
                ("spoken_quotes", b"true".to_vec()),
                ("remove_uh", b"false".to_vec()),
                ("remove_stutters", b"false".to_vec()),
            ],
            changed(&defaults, |settings| settings.remove_uh = RemoveUh::No),
        ),
        (
            vec![("file", marker_wav(9)), ("remove_uh", b"short".to_vec())],
            changed(&defaults, |settings| settings.remove_uh = RemoveUh::Short),
        ),
        (
            vec![("file", marker_wav(10)), ("remove_uh", b"false".to_vec())],
            changed(&defaults, |settings| settings.remove_uh = RemoveUh::No),
        ),
        (
            vec![
                ("file", marker_wav(11)),
                ("language", b"en".to_vec()),
                ("remove_uh", b"short".to_vec()),
            ],
            changed(&defaults, |settings| {
                settings.language = Some("en".into());
                settings.remove_uh = RemoveUh::Short;
            }),
        ),
    ];
    for (index, (fields, expected)) in cases.into_iter().enumerate() {
        let reply = post(port, "/inference", fields).await;
        assert_eq!(reply.status, 200, "case {index}: {}", reply.text());
        assert_eq!(
            reply.text(),
            format!("{{\"text\":\"clip{}\"}}", index + 1),
            "case {index}"
        );
        let entries = seen.entries();
        assert_eq!(entries.len(), index + 1);
        assert_eq!(entries[index].0, expected, "case {index}");
    }
}

#[tokio::test]
async fn software_words_field_picks_the_list_and_hides_words() {
    let (lists, folder) = word_lists();
    let (fake, seen) = fake_engine(Mode::Marker);
    let defaults = changed(&Settings::default(), |settings| {
        settings.repair = Some(lists.off.clone());
    });
    let debug = format!("{lists:?}");
    assert!(!debug.contains("clauth") && !debug.contains("cloud"));
    let app = serve_words(fake, defaults.clone(), lists.clone()).await;
    let port = app.port;
    let cases = [
        (vec![], settings_repair(&defaults, lists.off.clone())),
        (
            vec![("software_words", b"true".to_vec())],
            settings_repair(&defaults, lists.on.clone()),
        ),
        (
            vec![("software_words", b"false".to_vec())],
            settings_repair(&defaults, lists.off.clone()),
        ),
    ];
    for (index, (extra, expected)) in cases.into_iter().enumerate() {
        let mut fields = vec![(
            "file",
            marker_wav(i16::try_from(index + 1).expect("sample")),
        )];
        fields.extend(extra);
        let reply = post(port, "/inference", fields).await;
        assert_eq!(reply.status, 200, "case {index}: {}", reply.text());
        let entries = seen.entries();
        assert_eq!(entries.len(), index + 1);
        assert_eq!(entries[index].0, expected, "case {index}");
    }
    drop(std::fs::remove_dir_all(&folder));
}

#[tokio::test]
async fn own_words_field_switches_the_persons_words() {
    let (lists, folder) = word_lists();
    let with_software = config::WordLists {
        software: true,
        ..lists.clone()
    };
    let (fake, seen) = fake_engine(Mode::Marker);
    let defaults = changed(&Settings::default(), |settings| {
        settings.repair = Some(lists.on.clone());
    });
    let app = serve_words(fake, defaults.clone(), with_software).await;
    let port = app.port;
    let cases = [
        (vec![], settings_repair(&defaults, lists.on.clone())),
        (
            vec![("own_words", b"true".to_vec())],
            settings_repair(&defaults, lists.on.clone()),
        ),
        (
            vec![("own_words", b"false".to_vec())],
            settings_repair(&defaults, lists.software_only.clone()),
        ),
        (
            vec![
                ("own_words", b"false".to_vec()),
                ("software_words", b"false".to_vec()),
            ],
            changed(&defaults, |settings| settings.repair = None),
        ),
        (
            vec![
                ("software_words", b"false".to_vec()),
                ("own_words", b"false".to_vec()),
            ],
            changed(&defaults, |settings| settings.repair = None),
        ),
        (
            vec![
                ("own_words", b"true".to_vec()),
                ("software_words", b"false".to_vec()),
            ],
            settings_repair(&defaults, lists.off.clone()),
        ),
    ];
    for (index, (extra, expected)) in cases.into_iter().enumerate() {
        let mut fields = vec![(
            "file",
            marker_wav(i16::try_from(index + 1).expect("sample")),
        )];
        fields.extend(extra);
        let reply = post(port, "/inference", fields).await;
        assert_eq!(reply.status, 200, "case {index}: {}", reply.text());
        let entries = seen.entries();
        assert_eq!(entries.len(), index + 1);
        assert_eq!(entries[index].0, expected, "case {index}");
    }
    drop(std::fs::remove_dir_all(&folder));
}

fn settings_repair(base: &Settings, repair: voice_meowdels::WordList) -> Settings {
    changed(base, |settings| settings.repair = Some(repair))
}

#[tokio::test]
async fn response_format_returns_json_or_bare_text() {
    let mut heard = Heard::default();
    heard.text = "She said \"hi\"".into();
    heard.speech = true;
    let (fake, _) = fake_engine(Mode::Heard(heard));
    let app = serve(fake, Settings::default()).await;
    let port = app.port;
    let reply = post(port, "/inference", vec![("file", marker_wav(1))]).await;
    assert_json(&reply, 200, r#"{"text":"She said \"hi\""}"#);
    let reply = post(
        port,
        "/v1/audio/transcriptions",
        vec![
            ("file", marker_wav(1)),
            ("response_format", b"text".to_vec()),
        ],
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.header("content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(reply.text(), "She said \"hi\"");

    let (fake, _) = fake_engine(Mode::Heard(Heard::default()));
    let app = serve(fake, Settings::default()).await;
    let port = app.port;
    let reply = post(port, "/inference", vec![("file", marker_wav(1))]).await;
    assert_json(&reply, 200, r#"{"text":""}"#);
    let reply = post(
        port,
        "/inference",
        vec![
            ("file", marker_wav(1)),
            ("response_format", b"text".to_vec()),
        ],
    )
    .await;
    assert_eq!(reply.status, 200);
    assert_eq!(reply.text(), "");
}

#[tokio::test]
async fn every_refusal_is_one_sentence_json() {
    let (fake, _) = fake_engine(Mode::Marker);
    let app = serve(fake, Settings::default()).await;
    let port = app.port;

    let reply = post_with(
        port,
        "/inference",
        vec![("Origin", "http://example.com")],
        vec![("file", marker_wav(1))],
    )
    .await;
    assert_error(&reply, 403, &[]);
    let reply = raw(
        port,
        "GET",
        "/other",
        None,
        vec![("Origin", "http://example.com")],
        Vec::new(),
    )
    .await;
    assert_error(&reply, 403, &[]);

    let reply = raw(
        port,
        "POST",
        "/other",
        Some("application/json"),
        Vec::new(),
        b"MEOW".to_vec(),
    )
    .await;
    assert_error(&reply, 404, &["/inference", "/v1/audio/transcriptions"]);
    assert!(!reply.text().contains("MEOW"));

    let reply = raw(port, "GET", "/inference", None, Vec::new(), Vec::new()).await;
    assert_error(&reply, 405, &["/inference", "/v1/audio/transcriptions"]);
    assert_eq!(reply.header("allow"), Some("POST"));
    let reply = raw(
        port,
        "PUT",
        "/v1/audio/transcriptions",
        None,
        Vec::new(),
        Vec::new(),
    )
    .await;
    assert_error(&reply, 405, &["/inference", "/v1/audio/transcriptions"]);

    let reply = raw(
        port,
        "POST",
        "/inference",
        Some("application/json"),
        Vec::new(),
        b"{\"secret\":\"MEOW\"}".to_vec(),
    )
    .await;
    assert_error(&reply, 400, &["multipart"]);
    assert!(!reply.text().contains("MEOW"));

    let reply = raw(
        port,
        "POST",
        "/inference",
        Some("multipart/form-data; boundary=X"),
        Vec::new(),
        b"meowsecret".to_vec(),
    )
    .await;
    assert_error(&reply, 400, &["multipart"]);
    assert!(!reply.text().contains("meowsecret"));

    let reply = post(port, "/inference", vec![("model", b"whisper-1".to_vec())]).await;
    assert_error(&reply, 400, &["\"file\""]);

    let reply = post(
        port,
        "/inference",
        vec![
            ("file", marker_wav(1)),
            ("response_format", b"yaml".to_vec()),
        ],
    )
    .await;
    assert_error(&reply, 400, &["response_format"]);
    assert!(!reply.text().contains("yaml"));

    let reply = post(
        port,
        "/inference",
        vec![("file", marker_wav(1)), ("punctuation", b"yes".to_vec())],
    )
    .await;
    assert_error(&reply, 400, &["punctuation"]);
    assert!(!reply.text().contains("yes"));

    for value in [&b"long"[..], b"1", b"Short", b""] {
        let reply = post(
            port,
            "/inference",
            vec![("file", marker_wav(1)), ("remove_uh", value.to_vec())],
        )
        .await;
        assert_error(&reply, 400, &["remove_uh"]);
    }

    let reply = post(
        port,
        "/inference",
        vec![("file", marker_wav(1)), ("software_words", b"yes".to_vec())],
    )
    .await;
    assert_error(&reply, 400, &["software_words"]);
    assert!(!reply.text().contains("yes"));

    let reply = post(
        port,
        "/inference",
        vec![("file", marker_wav(1)), ("own_words", b"yes".to_vec())],
    )
    .await;
    assert_error(&reply, 400, &["own_words"]);
    assert!(!reply.text().contains("yes"));

    let reply = post(
        port,
        "/inference",
        vec![("file", marker_wav(1)), ("language", vec![0xff])],
    )
    .await;
    assert_error(&reply, 400, &["language"]);

    let reply = post(
        port,
        "/inference",
        vec![("file", marker_wav(1)), ("language", b"sl".to_vec())],
    )
    .await;
    assert_error(&reply, 400, &["language", "sl", "en", "de"]);

    let reply = post(
        port,
        "/inference",
        vec![("file", b"not a wav MEOW".to_vec())],
    )
    .await;
    assert_error(&reply, 400, &["WAV", "16"]);
    assert!(!reply.text().contains("MEOW"));

    let reply = tokio::task::spawn_blocking(move || {
        let head = "POST /inference HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
                    Content-Length: 200000001\r\n\r\n";
        exchange(port, head, &[])
    })
    .await
    .expect("client task");
    assert_error(&reply, 413, &["200"]);

    let (fake, _) = fake_engine(Mode::Unusable);
    let app = serve(fake, Settings::default()).await;
    let reply = post(app.port, "/inference", vec![("file", marker_wav(1))]).await;
    assert_error(&reply, 400, &["8000"]);

    let (fake, _) = fake_engine(Mode::Engine);
    let app = serve(fake, Settings::default()).await;
    let reply = post(app.port, "/inference", vec![("file", marker_wav(1))]).await;
    assert_error(&reply, 500, &[]);
}

#[tokio::test]
async fn bodies_are_served_in_arrival_order() {
    let (fake, seen) = fake_engine(Mode::Slow(50));
    let app = serve(fake, Settings::default()).await;
    let port = app.port;
    let decoded = seen.clone();
    let order = tokio::task::spawn_blocking(move || {
        let (done_tx, done_rx) = mpsc::channel();
        let prepare = |id: i16| {
            let wav = marker_wav(id);
            let fields: [(&str, &[u8]); 1] = [("file", wav.as_slice())];
            let (boundary, body) = multipart(&fields);
            (form_head(&boundary, "/inference", body.len()), body)
        };
        let connect = |port: u16| {
            let stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .expect("timeout");
            stream
        };
        let wait_for = |expected: &[i32]| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while decoded.markers() != expected {
                assert!(
                    Instant::now() < deadline,
                    "decoded markers {:?}, wanted {expected:?}",
                    decoded.markers()
                );
                thread::sleep(Duration::from_millis(5));
            }
        };
        let (head_a, body_a) = prepare(1);
        let mut a = connect(port);
        a.write_all(head_a.as_bytes()).expect("head A");
        a.write_all(&body_a[..16]).expect("partial body A");
        // Let the server pick up A's head before B arrives.
        thread::sleep(Duration::from_millis(150));
        // B arrives whole while A stalls mid-upload, so B is decoded first.
        let (head_b, body_b) = prepare(2);
        let mut b = connect(port);
        b.write_all(head_b.as_bytes()).expect("head B");
        b.write_all(&body_b).expect("body B");
        let b_done = done_tx.clone();
        let b_reader = thread::spawn(move || {
            let reply = read_reply(&mut b);
            b_done.send(("B", reply)).expect("B result");
        });
        wait_for(&[2]);
        // C arrives whole after B and ahead of A.
        let (head_c, body_c) = prepare(3);
        let mut c = connect(port);
        c.write_all(head_c.as_bytes()).expect("head C");
        c.write_all(&body_c).expect("body C");
        let c_done = done_tx.clone();
        let c_reader = thread::spawn(move || {
            let reply = read_reply(&mut c);
            c_done.send(("C", reply)).expect("C result");
        });
        wait_for(&[2, 3]);
        // A completes last, so it is answered last.
        a.write_all(&body_a[16..]).expect("rest of body A");
        let a_done = done_tx;
        let a_reader = thread::spawn(move || {
            let reply = read_reply(&mut a);
            a_done.send(("A", reply)).expect("A result");
        });
        let mut order = Vec::new();
        for _ in 0..3 {
            order.push(done_rx.recv().expect("reply"));
        }
        a_reader.join().expect("A thread");
        b_reader.join().expect("B thread");
        c_reader.join().expect("C thread");
        order
    })
    .await
    .expect("controller");
    assert_eq!(seen.markers(), [2, 3, 1]);
    let labels: Vec<&str> = order.iter().map(|(label, _)| *label).collect();
    assert_eq!(labels, ["B", "C", "A"]);
    let texts: Vec<&str> = order.iter().map(|(_, reply)| reply.text()).collect();
    assert_eq!(
        texts,
        [
            r#"{"text":"clip2"}"#,
            r#"{"text":"clip3"}"#,
            r#"{"text":"clip1"}"#
        ]
    );
}

async fn sleep_ms(milliseconds: u64) {
    tokio::task::spawn_blocking(move || thread::sleep(Duration::from_millis(milliseconds)))
        .await
        .expect("sleep task");
}

#[tokio::test]
async fn a_decoding_request_holds_the_queue() {
    let gate = Arc::new(Gate::default());
    let (fake, seen) = fake_engine(Mode::Gate(Arc::clone(&gate)));
    let app = serve(fake, Settings::default()).await;
    let port = app.port;
    let first = tokio::task::spawn_blocking(move || form_reply(port, 1));
    tokio::task::spawn_blocking({
        let gate = Arc::clone(&gate);
        move || gate.wait_entered()
    })
    .await
    .expect("entered");
    let second = tokio::task::spawn_blocking(move || form_reply(port, 2));
    sleep_ms(150).await;
    assert_eq!(
        seen.markers(),
        [1],
        "second request decoded before the first finished"
    );
    gate.release();
    let first_reply = first.await.expect("first client");
    assert_eq!(first_reply.text(), r#"{"text":"clip1"}"#);
    let second_reply = second.await.expect("second client");
    assert_eq!(second_reply.text(), r#"{"text":"clip2"}"#);
    assert_eq!(seen.markers(), [1, 2]);
}

#[tokio::test]
async fn a_hung_up_waiter_leaves_the_queue() {
    let gate = Arc::new(Gate::default());
    let (fake, seen) = fake_engine(Mode::Gate(Arc::clone(&gate)));
    let app = serve(fake, Settings::default()).await;
    let port = app.port;
    let controller_gate = Arc::clone(&gate);
    let result = tokio::task::spawn_blocking(move || {
        let first_gate = Arc::clone(&controller_gate);
        let first = thread::spawn(move || form_reply(port, 1).text().to_owned());
        first_gate.wait_entered();
        let wav = marker_wav(2);
        let fields: [(&str, &[u8]); 1] = [("file", wav.as_slice())];
        let (boundary, body) = multipart(&fields);
        let head = form_head(&boundary, "/inference", body.len());
        let mut waiting = TcpStream::connect(("127.0.0.1", port)).expect("connect 2");
        waiting.write_all(head.as_bytes()).expect("head 2");
        waiting.write_all(&body).expect("body 2");
        // Let the server queue this request behind the first, then hang up.
        thread::sleep(Duration::from_millis(200));
        drop(waiting);
        thread::sleep(Duration::from_millis(200));
        let third = thread::spawn(move || form_reply(port, 3).text().to_owned());
        thread::sleep(Duration::from_millis(150));
        controller_gate.release();
        let first_text = first.join().expect("first thread");
        let third_text = third.join().expect("third thread");
        (first_text, third_text)
    })
    .await
    .expect("controller");
    assert_eq!(result.0, r#"{"text":"clip1"}"#);
    assert_eq!(result.1, r#"{"text":"clip3"}"#);
    assert_eq!(seen.markers(), [1, 3]);
}

fn with_data_size(wav: &[u8], size: u32) -> Vec<u8> {
    assert_eq!(&wav[36..40], b"data");
    let mut bytes = wav.to_vec();
    bytes[40..44].copy_from_slice(&size.to_le_bytes());
    bytes
}

fn with_junk_before_data(wav: &[u8]) -> Vec<u8> {
    assert_eq!(&wav[36..40], b"data");
    let payload = b"data\xff\xff\xff\xffJUNK";
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&wav[..36]);
    bytes.extend_from_slice(b"JUNK");
    bytes.extend_from_slice(
        &u32::try_from(payload.len())
            .expect("chunk fits")
            .to_le_bytes(),
    );
    bytes.extend_from_slice(payload);
    bytes.extend_from_slice(&wav[36..]);
    let riff_size = u32::try_from(bytes.len() - 8).expect("WAV fits");
    bytes[4..8].copy_from_slice(&riff_size.to_le_bytes());
    let size_field = 36 + 8 + payload.len() + 4;
    bytes[size_field..size_field + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    bytes
}

#[tokio::test]
async fn pipe_wav_data_placeholders_read_to_end() {
    let mut samples = vec![0_i16; 1600];
    samples[0] = 7;
    samples[2] = i16::from_le_bytes(*b"da");
    samples[3] = i16::from_le_bytes(*b"ta");
    let wav = wav(&samples, 16_000, 1);
    let expected: Vec<f32> = samples
        .iter()
        .map(|sample| f32::from(*sample) / 32_768.0)
        .collect();
    let mut ffmpeg = with_data_size(&wav, u32::MAX);
    ffmpeg[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    let variants = [
        ("control", wav.clone()),
        ("ffmpeg pipe", ffmpeg),
        ("arecord", with_data_size(&wav, 0x7fff_0000)),
        ("zero while bytes follow", with_data_size(&wav, 0)),
        ("junk chunk before data", with_junk_before_data(&wav)),
    ];
    let (fake, _) = fake_engine(Mode::Marker);
    let app = serve(fake, Settings::default()).await;
    for (name, bytes) in variants {
        let decoded = audio::read(&bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
        let sound = decoded.sound();
        assert_eq!((sound.rate, sound.channels), (16_000, 1), "{name}");
        assert_eq!(sound.samples.len(), expected.len(), "{name}");
        assert!(
            sound
                .samples
                .iter()
                .zip(&expected)
                .all(|(actual, wanted)| actual.to_bits() == wanted.to_bits()),
            "{name}: samples differ"
        );
        let reply = post(app.port, "/inference", vec![("file", bytes)]).await;
        assert_eq!(reply.status, 200, "{name}: {}", reply.text());
        assert_eq!(reply.text(), r#"{"text":"clip7"}"#, "{name}");
    }
    let too_long = with_data_size(&wav, 3_232);
    assert!(audio::read(&too_long).is_err());
    let reply = post(app.port, "/inference", vec![("file", too_long)]).await;
    assert_error(&reply, 400, &["WAV", "16"]);
    let mut silent = with_data_size(&wav, 0);
    silent.truncate(44);
    let decoded = audio::read(&silent).expect("empty data chunk");
    let empty: &[f32] = &[];
    assert_eq!(decoded.sound().samples, empty);
    assert!(decoded.seconds().abs() < f64::EPSILON);
}

#[tokio::test]
async fn three_bodies_wait_and_the_fourth_gets_503() {
    let gate = Arc::new(Gate::default());
    let (fake, seen) = fake_engine(Mode::Gate(Arc::clone(&gate)));
    let wav = marker_wav(3);
    let fields: [(&str, &[u8]); 1] = [("file", wav.as_slice())];
    let (_boundary, body) = multipart(&fields);
    let limit = 3 * body.len();
    let app = serve_with_limit(fake, Settings::default(), limit).await;
    let port = app.port;
    let first = tokio::task::spawn_blocking(move || form_reply(port, 1));
    tokio::task::spawn_blocking({
        let gate = Arc::clone(&gate);
        move || gate.wait_entered()
    })
    .await
    .expect("entered");
    let waiters: Vec<_> = (0..3)
        .map(|i| tokio::task::spawn_blocking(move || form_reply(port, 40 + i)))
        .collect();
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.budget.available_permits() != 0 {
        assert!(
            Instant::now() < deadline,
            "available {}",
            app.budget.available_permits()
        );
        sleep_ms(10).await;
    }
    let fourth = post(port, "/inference", vec![("file", marker_wav(9))]).await;
    assert_error(&fourth, 503, &[]);
    gate.release();
    let first_reply = first.await.expect("first client");
    assert_eq!(first_reply.text(), r#"{"text":"clip1"}"#);
    let mut texts = Vec::new();
    for waiter in waiters {
        let reply = waiter.await.expect("waiter client");
        assert_eq!(reply.status, 200, "{}", reply.text());
        texts.push(reply.text().to_owned());
    }
    texts.sort();
    assert_eq!(
        texts,
        [
            r#"{"text":"clip40"}"#,
            r#"{"text":"clip41"}"#,
            r#"{"text":"clip42"}"#,
        ]
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.budget.available_permits() != limit {
        assert!(
            Instant::now() < deadline,
            "available {}",
            app.budget.available_permits()
        );
        sleep_ms(10).await;
    }
    let fifth = post(port, "/inference", vec![("file", marker_wav(9))]).await;
    assert_eq!(fifth.status, 200, "{}", fifth.text());
    assert_eq!(fifth.text(), r#"{"text":"clip9"}"#);
    assert_eq!(
        seen.markers()
            .iter()
            .copied()
            .collect::<std::collections::BTreeSet<_>>(),
        [1, 40, 41, 42, 9].into_iter().collect()
    );
}

#[tokio::test]
async fn a_hung_up_upload_returns_its_bytes() {
    let (fake, _) = fake_engine(Mode::Marker);
    let wav = marker_wav(5);
    let fields: [(&str, &[u8]); 1] = [("file", wav.as_slice())];
    let (boundary, body) = multipart(&fields);
    let limit = body.len();
    let app = serve_with_limit(fake, Settings::default(), limit).await;
    let port = app.port;
    let head = form_head(&boundary, "/inference", body.len());
    let partial = body.len() / 2;
    let stream = tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .expect("timeout");
        stream.write_all(head.as_bytes()).expect("head");
        stream.write_all(&body[..partial]).expect("partial body");
        stream
    })
    .await
    .expect("upload");
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.budget.available_permits() != limit - partial {
        assert!(
            Instant::now() < deadline,
            "available {}",
            app.budget.available_permits()
        );
        sleep_ms(10).await;
    }
    let blocked = post(port, "/inference", vec![("file", marker_wav(6))]).await;
    assert_error(&blocked, 503, &[]);
    drop(stream);
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.budget.available_permits() != limit {
        assert!(
            Instant::now() < deadline,
            "available {}",
            app.budget.available_permits()
        );
        sleep_ms(10).await;
    }
    let reply = post(port, "/inference", vec![("file", marker_wav(6))]).await;
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.text(), r#"{"text":"clip6"}"#);
}

#[tokio::test]
async fn body_memory_is_counted_while_reading() {
    let (fake, _) = fake_engine(Mode::Marker);
    let app = serve_with_limit(fake, Settings::default(), 16).await;
    let port = app.port;
    let reply = tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("read timeout");
        let body = b"--X\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\n0123456789abcdefghijklmnopqrstuvwxyz\r\n--X--\r\n";
        let head = "POST /inference HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
                    Content-Type: multipart/form-data; boundary=X\r\n\
                    Transfer-Encoding: chunked\r\n\r\n";
        // In one write: the server answers and closes before it has read the whole body.
        let mut request = head.as_bytes().to_vec();
        for chunk in body.chunks(10) {
            write!(request, "{:x}\r\n", chunk.len()).expect("chunk size");
            request.extend_from_slice(chunk);
            request.extend_from_slice(b"\r\n");
        }
        request.extend_from_slice(b"0\r\n\r\n");
        stream.write_all(&request).expect("request");
        read_reply(&mut stream)
    })
    .await
    .expect("client");
    assert_error(&reply, 503, &[]);
}

#[test]
fn log_write_ignores_a_closed_stderr() {
    let (reader, writer) = std::io::pipe().expect("pipe");
    drop(reader);
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "tests::closed_stderr_child", "--test-threads=1"])
        .env("CLOSED_STDERR_CHILD", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::from(writer))
        .output()
        .expect("run child test");
    assert!(output.status.success(), "child failed: {}", output.status);
}

#[test]
fn closed_stderr_child() {
    if std::env::var_os("CLOSED_STDERR_CHILD").is_none() {
        return;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let (fake, _) = fake_engine(Mode::Marker);
        let app = serve(fake, Settings::default()).await;
        let reply = post(app.port, "/inference", vec![("file", marker_wav(1))]).await;
        assert_json(&reply, 200, r#"{"text":"clip1"}"#);
        let reply = raw(app.port, "GET", "/inference", None, Vec::new(), Vec::new()).await;
        assert_error(&reply, 405, &["/inference", "/v1/audio/transcriptions"]);
    });
}
