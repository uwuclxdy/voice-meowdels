//! Model-dependent checks against the built server binary.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "voice-meowdels-server-{}-{name}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).expect("temp directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.path);
    }
}

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).unwrap_or_else(|| panic!("set {name}")))
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("reserve port");
    listener.local_addr().expect("local address").port()
}

fn config(port: u16, extra: &str) -> String {
    format!(
        "model = \"{}\"\nspeech_finder = \"{}\"\nport = {port}\n{extra}",
        env_path("NANO_MODEL").display(),
        env_path("SPEECH_FINDER").display()
    )
}

struct Server {
    child: Child,
    port: u16,
    log: PathBuf,
}

impl Server {
    fn start(dir: &TempDir, port: u16, contents: &str) -> Self {
        let home = dir.path().join("home");
        fs::create_dir_all(&home).expect("home");
        let config_path = dir.path().join("server.toml");
        fs::write(&config_path, contents).expect("config");
        let log = dir.path().join("stderr.log");
        let stderr = File::create(&log).expect("log file");
        let child = Command::new(env!("CARGO_BIN_EXE_voice-meowdels-server"))
            .arg("--config")
            .arg(&config_path)
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME")
            .stderr(Stdio::from(stderr))
            .spawn()
            .expect("start server");
        let server = Self { child, port, log };
        server.wait_ready();
        server
    }

    fn wait_ready(&self) {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if TcpStream::connect(("127.0.0.1", self.port)).is_ok() {
                return;
            }
            assert!(
                Instant::now() <= deadline,
                "server did not start: {}",
                fs::read_to_string(&self.log).unwrap_or_default()
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn finish(mut self) -> String {
        self.child.kill().unwrap_or_default();
        self.child.wait().unwrap_or_default();
        fs::read_to_string(&self.log).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().unwrap_or_default();
        self.child.wait().unwrap_or_default();
    }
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
        std::str::from_utf8(&self.body).expect("UTF-8 body")
    }
}

fn exchange(port: u16, head: &str, body: &[u8]) -> Reply {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .expect("read timeout");
    stream
        .set_write_timeout(Some(Duration::from_secs(120)))
        .expect("write timeout");
    stream.write_all(head.as_bytes()).expect("request head");
    stream.write_all(body).expect("request body");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("response");
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("header end");
    let head = std::str::from_utf8(&raw[..split]).expect("ASCII head");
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

fn multipart(fields: &[(&str, &[u8])]) -> (String, Vec<u8>) {
    let boundary = "----voice-server-test";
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

fn post_fields(port: u16, path: &str, fields: &[(&str, &[u8])], headers: &[(&str, &str)]) -> Reply {
    let (boundary, body) = multipart(fields);
    let mut all = headers.to_vec();
    let content_type = format!("multipart/form-data; boundary={boundary}");
    all.push(("Content-Type", &content_type));
    request(port, "POST", path, &all, &body)
}

fn herdr_body(wav: &[u8], model: &str, language: &str, bias: &str) -> Vec<u8> {
    let boundary = "----herdr-voice-boundary";
    let mut body = Vec::new();
    let mut field = |name: &str, value: &[u8], as_file: bool| {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        if as_file {
            body.extend_from_slice(
                format!(
                    "Content-Disposition: form-data; name=\"{name}\"; filename=\"take.wav\"\r\n\
                     Content-Type: application/octet-stream\r\n\r\n"
                )
                .as_bytes(),
            );
        } else {
            body.extend_from_slice(
                format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
            );
        }
        body.extend_from_slice(value);
        body.extend_from_slice(b"\r\n");
    };
    field("file", wav, true);
    if !model.is_empty() {
        field("model", model.as_bytes(), false);
    }
    if language != "auto" {
        field("language", language.as_bytes(), false);
    }
    if !bias.is_empty() {
        field("prompt", bias.as_bytes(), false);
    }
    body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    body
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next().expect("escape") {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
                let hex: String = chars.by_ref().take(4).collect();
                out.push(
                    char::from_u32(u32::from_str_radix(&hex, 16).expect("hex"))
                        .expect("scalar value"),
                );
            }
            other => panic!("unknown escape {other}"),
        }
    }
    out
}

fn json_field(body: &str, key: &str) -> String {
    let prefix = format!("{{\"{key}\":\"");
    let rest = body
        .strip_prefix(&prefix)
        .unwrap_or_else(|| panic!("expected {key} in {body:?}"));
    let inner = rest
        .strip_suffix("\"}")
        .unwrap_or_else(|| panic!("expected closing JSON in {body:?}"));
    unescape(inner)
}

fn silence_wav(rate: u32) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec).expect("WAV writer");
        for _ in 0..rate / 2 {
            writer.write_sample(0_i16).expect("sample");
        }
        writer.finalize().expect("WAV output");
    }
    cursor.into_inner()
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, CLIP_A, CLIP_DE and CLIP_UM; runs the server binary with the models"]
fn answers_herdr_voice_openai_and_every_field() {
    let dir = TempDir::new("answers");
    let port = free_port();
    let server = Server::start(&dir, port, &config(port, "language = \"en\"\n"));
    let english = fs::read(env_path("CLIP_A")).expect("CLIP_A");
    let german = fs::read(env_path("CLIP_DE")).expect("CLIP_DE");
    let filler = fs::read(env_path("CLIP_UM")).expect("CLIP_UM");

    let body = herdr_body(&english, "whisper-1", "auto", "bias word");
    let reply = request(
        port,
        "POST",
        "/inference",
        &[
            (
                "Content-Type",
                "multipart/form-data; boundary=----herdr-voice-boundary",
            ),
            ("Authorization", "Bearer token"),
        ],
        &body,
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.header("content-type"), Some("application/json"));
    let herdr_text = json_field(reply.text(), "text");
    assert_ne!(herdr_text, "");
    println!("herdr text: {herdr_text}");

    let reply = post_fields(
        port,
        "/v1/audio/transcriptions",
        &[("file", &english), ("model", b"whisper-1")],
        &[],
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(json_field(reply.text(), "text"), herdr_text);

    let reply = post_fields(port, "/inference", &[("file", &english)], &[]);
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(json_field(reply.text(), "text"), herdr_text);

    let reply = post_fields(
        port,
        "/inference",
        &[("file", &english), ("response_format", b"text")],
        &[],
    );
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply.header("content-type"),
        Some("text/plain; charset=utf-8")
    );
    assert_eq!(reply.text(), herdr_text);

    let silence = silence_wav(16_000);
    let reply = post_fields(port, "/inference", &[("file", &silence)], &[]);
    assert_eq!(reply.status, 200, "{}", reply.text());
    assert_eq!(reply.text(), "{\"text\":\"\"}");
    let reply = post_fields(
        port,
        "/inference",
        &[("file", &silence), ("response_format", b"text")],
        &[],
    );
    assert_eq!(reply.status, 200);
    assert_eq!(reply.text(), "");

    let reply = post_fields(
        port,
        "/inference",
        &[("file", &english), ("language", b"sl")],
        &[],
    );
    assert_eq!(reply.status, 400);
    let error = json_field(reply.text(), "error");
    assert!(
        error.starts_with("unknown language \"sl\"; this model knows "),
        "{error}"
    );
    assert!(error.contains("en"), "{error}");

    let reply = post_fields(port, "/inference", &[("file", &silence_wav(4000))], &[]);
    assert_eq!(reply.status, 400);
    assert!(
        json_field(reply.text(), "error").starts_with("the WAV needs a rate of"),
        "{}",
        reply.text()
    );

    let reply = post_fields(port, "/inference", &[("file", b"not a wav")], &[]);
    assert_eq!(reply.status, 400);
    assert!(
        json_field(reply.text(), "error").starts_with("file must be a WAV with"),
        "{}",
        reply.text()
    );

    let reply = post_fields(
        port,
        "/inference",
        &[("file", &german), ("language", b"de")],
        &[],
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    let german_text = json_field(reply.text(), "text");
    let reply = post_fields(port, "/inference", &[("file", &german)], &[]);
    assert_eq!(reply.status, 200, "{}", reply.text());
    let configured_text = json_field(reply.text(), "text");
    let reply = post_fields(
        port,
        "/inference",
        &[("file", &german), ("language", b"auto")],
        &[],
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    let automatic = json_field(reply.text(), "text");
    println!("german: {german_text}\nconfigured en: {configured_text}\nauto: {automatic}");
    assert!(!german_text.is_empty() && !automatic.is_empty());

    let reply = post_fields(port, "/inference", &[("file", &filler)], &[]);
    assert_eq!(reply.status, 200, "{}", reply.text());
    let verbatim = json_field(reply.text(), "text");
    let reply = post_fields(
        port,
        "/inference",
        &[("file", &filler), ("remove_uh", b"true")],
        &[],
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    let clean = json_field(reply.text(), "text");
    println!("verbatim: {verbatim}\nclean: {clean}");
    assert!(has_uh(&verbatim), "{verbatim}");
    assert!(!has_uh(&clean), "{clean}");
    assert_ne!(verbatim, clean);
    let _log = server.finish();
}

fn has_uh(text: &str) -> bool {
    text.to_lowercase().split_whitespace().any(|word| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        word == "uh" || word == "um"
    })
}

#[test]
#[ignore = "needs NANO_MODEL and SPEECH_FINDER; loads the models to check a configured language"]
fn unknown_config_language_stops_start() {
    let dir = TempDir::new("language");
    let port = free_port();
    let config_path = dir.path().join("server.toml");
    fs::write(&config_path, config(port, "language = \"sl\"\n")).expect("config");
    let home = dir.path().join("home");
    fs::create_dir_all(&home).expect("home");
    let output = Command::new(env!("CARGO_BIN_EXE_voice-meowdels-server"))
        .arg("--config")
        .arg(&config_path)
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("run server");
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    let expected_prefix = format!(
        "voice-meowdels-server: {}: key \"language\": unknown language \"sl\"; this model knows ",
        config_path.display()
    );
    assert!(stderr.starts_with(&expected_prefix), "{stderr}");
    assert!(stderr.contains("en"), "{stderr}");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and CLIP_A; starts the server and inspects its log"]
fn log_lines_keep_shape_and_private_data_out() {
    let dir = TempDir::new("logs");
    let port = free_port();
    let server = Server::start(&dir, port, &config(port, "language = \"en\"\n"));
    let english = fs::read(env_path("CLIP_A")).expect("CLIP_A");
    let silence = silence_wav(16_000);

    let reply = post_fields(
        port,
        "/v1/audio/transcriptions",
        &[
            ("file", &english),
            ("model", b"whisper-1"),
            ("prompt", b"SECRETPROMPT"),
        ],
        &[("X-Secret", "SECRETHEADER")],
    );
    assert_eq!(reply.status, 200, "{}", reply.text());
    let transcript = json_field(reply.text(), "text");
    assert_ne!(transcript, "");
    let spoken_word = transcript
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| !c.is_alphanumeric()).to_owned())
        .find(|word| word.len() > 5)
        .expect("a long spoken word");

    assert_eq!(
        post_fields(
            port,
            "/inference",
            &[("file", &english), ("response_format", b"text")],
            &[],
        )
        .status,
        200
    );
    assert_eq!(
        post_fields(port, "/inference", &[("file", &silence)], &[]).status,
        200
    );
    let reply = post_fields(
        port,
        "/inference",
        &[("file", &english), ("language", b"sl")],
        &[],
    );
    assert_eq!(reply.status, 400);
    let reply = request(
        port,
        "POST",
        "/inference",
        &[("Content-Type", "multipart/form-data; boundary=X")],
        b"--X\r\nSECRETBODY",
    );
    assert_eq!(reply.status, 400);
    let reply = post_fields(
        port,
        "/inference",
        &[("file", &silence)],
        &[("Origin", "http://example.com")],
    );
    assert_eq!(reply.status, 403);
    assert_eq!(request(port, "POST", "/other", &[], b"").status, 404);
    assert_eq!(request(port, "GET", "/inference", &[], b"").status, 405);
    let large_head = "POST /inference HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\
                      Content-Length: 200000001\r\n\r\n";
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect 413");
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .expect("timeout 413");
    stream.write_all(large_head.as_bytes()).expect("head 413");
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).expect("response 413");
    assert!(
        String::from_utf8_lossy(&raw).starts_with("HTTP/1.1 413"),
        "{}",
        String::from_utf8_lossy(&raw)
    );
    let reply = request(
        port,
        "POST",
        "/inference",
        &[("Content-Type", "application/json")],
        b"{\"secret\":\"SECRETJSON\"}",
    );
    assert_eq!(reply.status, 400);

    let log = server.finish();
    println!("{log}");
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 11, "{log}");
    let started = lines[0];
    let stamp = started.split(' ').next().expect("start timestamp");
    assert_timestamp(stamp);
    assert_eq!(started, format!("{stamp} listening on 127.0.0.1:{port}"));
    for line in &lines[1..] {
        let parts: Vec<&str> = line.split(' ').collect();
        assert_timestamp(parts[0]);
        if parts.len() == 2 {
            let kind = parts[1].strip_prefix("failed=").expect("failed kind");
            assert!(
                !kind.is_empty() && kind.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{line}"
            );
        } else {
            assert_eq!(parts.len(), 4, "{line}");
            assert!(
                parts[1].starts_with("audio=") && parts[1].ends_with('s'),
                "{line}"
            );
            parts[1][6..parts[1].len() - 1]
                .parse::<f64>()
                .expect("audio seconds");
            assert!(
                parts[2].starts_with("took=") && parts[2].ends_with("ms"),
                "{line}"
            );
            parts[2][5..parts[2].len() - 2]
                .parse::<u128>()
                .expect("took milliseconds");
            assert!(
                parts[3] == "speech=yes" || parts[3] == "speech=no",
                "{line}"
            );
        }
    }
    for forbidden in [
        "meeting.wav",
        "SECRETPROMPT",
        "SECRETHEADER",
        "SECRETBODY",
        "SECRETJSON",
        "Origin",
        "Host",
        "language",
        spoken_word.as_str(),
    ] {
        assert!(!log.contains(forbidden), "log holds {forbidden:?}: {log}");
    }
    assert!(
        lines.iter().any(|line| line.ends_with("failed=forbidden")),
        "{log}"
    );
    assert!(
        lines.iter().any(|line| line.ends_with("failed=not_found")),
        "{log}"
    );
    assert!(
        lines
            .iter()
            .any(|line| line.ends_with("failed=method_not_allowed")),
        "{log}"
    );
    assert!(
        lines.iter().any(|line| line.ends_with("failed=too_large")),
        "{log}"
    );
    assert!(
        lines.iter().any(|line| line.contains(" speech=no")),
        "{log}"
    );
    assert!(
        lines.iter().any(|line| line.contains(" speech=yes")),
        "{log}"
    );
}

fn assert_timestamp(stamp: &str) {
    let bytes = stamp.as_bytes();
    assert_eq!(bytes.len(), 20, "timestamp {stamp:?}");
    assert_eq!(bytes[4], b'-');
    assert_eq!(bytes[7], b'-');
    assert_eq!(bytes[10], b'T');
    assert_eq!(bytes[13], b':');
    assert_eq!(bytes[16], b':');
    assert_eq!(bytes[19], b'Z');
    for (index, byte) in bytes.iter().enumerate() {
        if [4, 7, 10, 13, 16, 19].contains(&index) {
            continue;
        }
        assert!(byte.is_ascii_digit(), "timestamp {stamp:?}");
    }
}

#[test]
#[ignore = "needs NANO_MODEL and SPEECH_FINDER; starts the server from the default configuration path"]
fn default_config_path_starts_the_server() {
    let dir = TempDir::new("default-path");
    let port = free_port();
    let home = dir.path().join("home");
    let config_path = home.join(".config/voice-meowdels/server.toml");
    fs::create_dir_all(config_path.parent().expect("config parent")).expect("config dir");
    fs::write(&config_path, config(port, "")).expect("config");
    let log = dir.path().join("stderr.log");
    let stderr = File::create(&log).expect("log file");
    let mut child = Command::new(env!("CARGO_BIN_EXE_voice-meowdels-server"))
        .env("HOME", &home)
        .env_remove("XDG_CONFIG_HOME")
        .stderr(Stdio::from(stderr))
        .spawn()
        .expect("start server");
    let deadline = Instant::now() + Duration::from_secs(60);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            Instant::now() < deadline,
            "server did not start: {}",
            fs::read_to_string(&log).unwrap_or_default()
        );
        thread::sleep(Duration::from_millis(50));
    }
    let silence = silence_wav(16_000);
    let reply = post_fields(port, "/inference", &[("file", &silence)], &[]);
    assert_eq!(reply.status, 200, "{}", reply.text());
    child.kill().unwrap_or_default();
    child.wait().unwrap_or_default();
}
