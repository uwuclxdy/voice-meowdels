//! Installs from a server on this machine, by a program of its own as an app would do it.
#![expect(clippy::unwrap_used, reason = "test helpers: a panic fails the test")]

mod server;

use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use aws_lc_rs::digest::{SHA256, digest};
use serde_json::{Value, json};
use server::{Answer, Server, Stop};
use voice_meowdels::{Cancel, Error, ModelFiles, ModelList, Store};

const LIST: &str = "/uwuclxdy/voice-meowdels/mommy/models.json";
const OUTCOME: &str = "outcome: ";

/// The app: fetch the list and install its first model. A line on its input cancels.
///
/// It is a program of its own because `SSL_CERT_FILE` counts for a whole process.
#[test]
#[ignore = "started by the other tests"]
#[expect(clippy::use_debug, reason = "the other tests compare the whole result")]
fn app() {
    let cancel = Cancel::new();
    let stop = cancel.clone();
    thread::spawn(move || {
        if io::stdin().read_line(&mut String::new()).unwrap() > 0 {
            stop.cancel();
        }
    });
    if env::var_os("APP_CANCEL_FIRST").is_some() {
        cancel.cancel();
    }
    let cancel_on_progress = env::var_os("APP_CANCEL_ON_PROGRESS").is_some();
    let cancel_at: Option<u64> = env::var("APP_CANCEL_AT").ok().map(|v| v.parse().unwrap());
    let trace = env::var_os("APP_TRACE").is_some();
    let mut steps = Vec::new();
    let mut total = 0;
    let outcome = ModelList::fetch(&cancel).and_then(|list| {
        let store_path = PathBuf::from(env::var_os("STORE").unwrap());
        let store = Store::new(&store_path);
        let wanted = env::var("APP_MODEL").ok();
        let revision: Option<u32> = env::var("APP_REVISION").ok().map(|r| r.parse().unwrap());
        let model = list
            .listening(None)
            .find(|entry| {
                wanted.as_deref().is_none_or(|id| entry.id() == id)
                    && revision.is_none_or(|revision| entry.revision() == revision)
            })
            .unwrap();
        total = model.bytes();
        let folder = store_path
            .join(model.id())
            .join(model.revision().to_string());
        store.install(model, &cancel, |progress| {
            steps.push(progress);
            if trace {
                println!("step {} {}", progress.done, progress.total);
                if progress.done == progress.total {
                    println!(
                        "at_total entry_json_exists={}",
                        folder.join("entry.json").exists()
                    );
                }
            }
            if let Some(at) = cancel_at
                && progress.done >= at
            {
                cancel.cancel();
            }
            if cancel_on_progress && steps.len() == 1 {
                cancel.cancel();
            }
        })
    });
    assert!(steps.is_sorted_by_key(|progress| progress.done));
    assert!(steps.iter().all(|progress| progress.done <= progress.total));
    if outcome.is_ok() {
        let last = steps.last().unwrap();
        assert_eq!((last.done, last.total), (total, total));
    }
    println!("\n{OUTCOME}{outcome:?}");
    if let Ok(ms) = env::var("APP_LINGER_MS") {
        thread::sleep(Duration::from_millis(ms.parse().unwrap()));
    }
}

/// The words app: fetch the list and install its English word entry. A line cancels.
#[test]
#[ignore = "started by the other tests"]
#[expect(clippy::use_debug, reason = "the other tests compare the whole result")]
fn app_words() {
    let cancel = Cancel::new();
    let stop = cancel.clone();
    thread::spawn(move || {
        if io::stdin().read_line(&mut String::new()).unwrap() > 0 {
            stop.cancel();
        }
    });
    let cancel_on_progress = env::var_os("APP_CANCEL_ON_PROGRESS").is_some();
    let trace = env::var_os("APP_TRACE").is_some();
    let mut steps = Vec::new();
    let mut total = 0;
    let outcome = ModelList::fetch(&cancel).and_then(|list| {
        let store_path = PathBuf::from(env::var_os("STORE").unwrap());
        let store = Store::new(&store_path);
        let wanted = env::var("APP_MODEL").ok();
        let revision: Option<u32> = env::var("APP_REVISION").ok().map(|r| r.parse().unwrap());
        let entry = list
            .words("en")
            .find(|entry| {
                wanted.as_deref().is_none_or(|id| entry.id() == id)
                    && revision.is_none_or(|revision| entry.revision() == revision)
            })
            .unwrap();
        total = entry.bytes();
        let folder = store_path
            .join(entry.id())
            .join(entry.revision().to_string());
        store.install_words(entry, &cancel, |progress| {
            steps.push(progress);
            if trace {
                println!("step {} {}", progress.done, progress.total);
                if progress.done == progress.total {
                    println!(
                        "at_total entry_json_exists={}",
                        folder.join("entry.json").exists()
                    );
                }
            }
            if cancel_on_progress && steps.len() == 1 {
                cancel.cancel();
            }
        })
    });
    assert!(steps.is_sorted_by_key(|progress| progress.done));
    assert!(steps.iter().all(|progress| progress.done <= progress.total));
    if outcome.is_ok() {
        let last = steps.last().unwrap();
        assert_eq!((last.done, last.total), (total, total));
    }
    println!("\n{OUTCOME}{outcome:?}");
}

struct App {
    program: Child,
    input: ChildStdin,
}

impl App {
    /// Start [`app`]. It takes the list from `server`, and trusts only that server.
    fn start(server: &Server, folder: &TempDir) -> Self {
        Self::pick(server, folder, None, None)
    }

    /// Start [`app`] with extra environment variables.
    fn start_env(server: &Server, folder: &TempDir, envs: &[(&str, &str)]) -> Self {
        Self::spawn_named("app", server, folder, None, None, envs)
    }

    /// Start [`app`] for the model `id` (and `revision`, if given).
    fn pick(server: &Server, folder: &TempDir, model: Option<&str>, revision: Option<u32>) -> Self {
        Self::spawn_named("app", server, folder, model, revision, &[])
    }

    /// Start [`app_words`] for the words entry of `revision`, if given.
    fn words(server: &Server, folder: &TempDir, revision: Option<u32>) -> Self {
        Self::spawn_named("app_words", server, folder, None, revision, &[])
    }

    fn spawn_named(
        test_name: &str,
        server: &Server,
        folder: &TempDir,
        model: Option<&str>,
        revision: Option<u32>,
        envs: &[(&str, &str)],
    ) -> Self {
        let trusted = folder.0.join("trusted.pem");
        fs::write(&trusted, &server.certificate).unwrap();
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args([test_name, "--exact", "--ignored", "--nocapture"])
            .env("SSL_CERT_FILE", trusted)
            .env_remove("SSL_CERT_DIR")
            .env("ALL_PROXY", format!("http://{}", server.address))
            .env("NO_PROXY", "127.0.0.1")
            .env("STORE", folder.store())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if let Some(model) = model {
            command.env("APP_MODEL", model);
        }
        if let Some(revision) = revision {
            command.env("APP_REVISION", revision.to_string());
        }
        for (key, value) in envs {
            command.env(key, value);
        }
        let mut program = command.spawn().unwrap();
        let input = program.stdin.take().unwrap();
        Self { program, input }
    }

    fn cancel(&mut self) {
        self.input.write_all(b"cancel\n").unwrap();
    }

    fn kill(&mut self) {
        let _cleanup = self.program.kill();
        let _cleanup = self.program.wait();
    }

    /// What the install gave, as `Debug` prints it.
    fn outcome(self) -> String {
        let output = self.program.wait_with_output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        let outcome = text.lines().find_map(|line| line.strip_prefix(OUTCOME));
        outcome
            .unwrap_or_else(|| panic!("no outcome: {text}"))
            .to_owned()
    }

    /// Everything the app printed.
    fn printed(self) -> String {
        let output = self.program.wait_with_output().unwrap();
        String::from_utf8(output.stdout).unwrap()
    }

    /// The outcome if the app ends within `limit`, else kill it and return `None`.
    fn outcome_within(mut self, limit: Duration) -> Option<String> {
        let deadline = Instant::now() + limit;
        loop {
            if self.program.try_wait().unwrap().is_some() {
                let mut text = String::new();
                if let Some(mut out) = self.program.stdout.take() {
                    out.read_to_string(&mut text).unwrap();
                }
                let outcome = text.lines().find_map(|line| line.strip_prefix(OUTCOME));
                return Some(
                    outcome
                        .unwrap_or_else(|| panic!("no outcome: {text}"))
                        .to_owned(),
                );
            }
            if Instant::now() >= deadline {
                let _cleanup = self.program.kill();
                let _cleanup = self.program.wait();
                return None;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "voice-meowdels-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let path = env::temp_dir().join(name);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn store(&self) -> PathBuf {
        self.0.join("store")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.0);
    }
}

fn model() -> Vec<u8> {
    b"model\n".repeat(50_000)
}

fn file(server: &Server, name: &str, bytes: usize, sha256: &str) -> Value {
    json!({ "name": name, "bytes": bytes, "sha256": sha256, "url": server.url(&format!("/{name}")) })
}

/// The list with one model, whose files come from `files`.
fn list(files: &Server) -> Value {
    json!({
        "schema": 1,
        "models": [{
            "id": "a-model",
            "revision": 1,
            "name": "A model",
            "author": "Somebody",
            "job": "listen",
            "languages": ["en"],
            "licence": "Apache-2.0",
            "page": "https://example.com/model",
            "bytes": 300_014,
            "a field of tomorrow": true,
            "engine": {
                "name": "transcribe.cpp",
                "min_version": "0.6.0",
                "type": "cohere_v2",
                "files": { "model": "model.gguf", "speech_finder": "speech-finder.gguf" },
            },
            "files": [
                file(
                    files,
                    "model.gguf",
                    300_000,
                    "63cc8d89ba4a7df5c148825c329e14207c69a5b71f364e6d810014c0490ab0b0",
                ),
                file(
                    files,
                    "speech-finder.gguf",
                    7,
                    "a9ebb2a1976084bff8b5023575476542da105396305301057f2ebbfeac6b80e5",
                ),
                file(
                    files,
                    "NOTICE",
                    7,
                    "5de37b4c620461f2b695f1cf6b8ee36e7d025da8334a3693c4ed9aa48a5c7d6a",
                ),
            ],
        }],
    })
}

/// A server with the list and all files of its model.
fn good_server() -> Server {
    let server = Server::start();
    server.answer(LIST, Answer::file(list(&server).to_string()));
    server.answer("/model.gguf", Answer::file(model()));
    server.answer("/speech-finder.gguf", Answer::file("finder\n"));
    server.answer("/NOTICE", Answer::file("notice\n"));
    server
}

/// What [`App::outcome`] is after an install into `folder`.
fn installed_in(folder: &TempDir) -> String {
    installed_in_model(folder, "a-model", 1)
}

fn installed_in_model(folder: &TempDir, id: &str, revision: u32) -> String {
    let files = folder.store().join(id).join(revision.to_string());
    let files = ModelFiles::new(files.join("model.gguf"), files.join("speech-finder.gguf"));
    format!("Ok({files:?})")
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn requested_paths(requests: &[String]) -> Vec<String> {
    requests
        .iter()
        .map(|request| request.split(' ').nth(1).unwrap().to_owned())
        .collect()
}

fn wait_until_len(path: &Path, len: u64) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while fs::metadata(path).map(|meta| meta.len()).ok() != Some(len) {
        assert!(
            Instant::now() < deadline,
            "{} did not reach {len} bytes",
            path.display()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn range_of(request: &str) -> Option<String> {
    request.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        name.eq_ignore_ascii_case("range").then(|| value.to_owned())
    })
}

fn sha256(bytes: &[u8]) -> String {
    digest(&SHA256, bytes)
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn file_at(server: &Server, name: &str, body: &[u8], path: &str) -> Value {
    json!({
        "name": name,
        "bytes": body.len(),
        "sha256": sha256(body),
        "url": server.url(path),
    })
}

fn model_with(
    id: &str,
    revision: u32,
    engine_type: &str,
    languages: &[&str],
    files: &[Value],
) -> Value {
    let bytes: u64 = files
        .iter()
        .map(|file| file["bytes"].as_u64().unwrap())
        .sum();
    json!({
        "id": id,
        "revision": revision,
        "name": id,
        "author": "Somebody",
        "job": "listen",
        "languages": languages,
        "licence": "Apache-2.0",
        "page": "https://example.com/model",
        "bytes": bytes,
        "engine": {
            "name": "transcribe.cpp",
            "min_version": "0.6.0",
            "type": engine_type,
            "files": { "model": "model.gguf", "speech_finder": "speech-finder.gguf" },
        },
        "files": files,
    })
}

/// A server with two revisions of one model sharing model and finder.
fn revision_server() -> Server {
    let server = Server::start();
    let notice1 = b"notice one\n".to_vec();
    let notice2 = b"notice two\n".to_vec();
    let entry = |revision: u32, notice: &[u8], path: &str| {
        model_with(
            "a-model",
            revision,
            "cohere_v2",
            &["en"],
            &[
                file_at(&server, "model.gguf", &model(), "/model.gguf"),
                file_at(
                    &server,
                    "speech-finder.gguf",
                    b"finder\n",
                    "/speech-finder.gguf",
                ),
                file_at(&server, "NOTICE", notice, path),
            ],
        )
    };
    server.answer(
        LIST,
        Answer::file(
            json!({
                "schema": 1,
                "models": [
                    entry(1, &notice1, "/notice1"),
                    entry(2, &notice2, "/notice2"),
                ],
            })
            .to_string(),
        ),
    );
    server.answer("/model.gguf", Answer::file(model()));
    server.answer("/speech-finder.gguf", Answer::file("finder\n"));
    server.answer("/notice1", Answer::file(notice1));
    server.answer("/notice2", Answer::file(notice2));
    server
}

#[test]
fn a_model_from_the_list_is_installed_and_then_needs_no_connection() {
    let (server, folder) = (good_server(), TempDir::new());
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    let files = folder.store().join("a-model/1");
    assert_eq!(
        names(&files),
        ["NOTICE", "entry.json", "model.gguf", "speech-finder.gguf"]
    );
    assert!(fs::read(files.join("model.gguf")).unwrap() == model());
    assert_eq!(
        fs::read(files.join("speech-finder.gguf")).unwrap(),
        b"finder\n"
    );
    let entry: Value =
        serde_json::from_slice(&fs::read(files.join("entry.json")).unwrap()).unwrap();
    assert_eq!(entry, list(&server)["models"][0]);

    // Whole requests: a header that says more about the person or the app shows up here.
    let request = |host: &str, path: &str| {
        format!(
            "GET {path} HTTP/1.1\r\nuser-agent: voice-meowdels\r\naccept: */*\r\nhost: {host}\r\n\r\n"
        )
    };
    let host = server.address.to_string();
    let expected = [
        request("raw.githubusercontent.com", LIST),
        request(&host, "/model.gguf"),
        request(&host, "/speech-finder.gguf"),
        request(&host, "/NOTICE"),
    ];
    assert_eq!(server.take_requests(), expected);

    // This process does not trust the server: a connection would be an error.
    let store = Store::new(folder.store());
    let installed = store.installed().unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].folder, files);
    assert!(installed[0].folder.join("NOTICE").exists());
    let again = store.install(&installed[0].entry, &Cancel::new(), |_| {});
    assert_eq!(again.as_ref(), Ok(&installed[0].files));
    assert_eq!(server.take_requests(), [""; 0]);
}

#[test]
fn a_wrong_file_is_named_and_never_counts() {
    let mut one_wrong = model();
    one_wrong[150_000] ^= 1;
    // A body that does not end has to stop at the length in the list, or it fills the disk.
    let endless = Answer {
        stop: Some((600_000, Stop::Hold)),
        ..Answer::file(model().repeat(3))
    };
    for wrong in [Answer::file(one_wrong), endless] {
        let (server, folder) = (good_server(), TempDir::new());
        server.answer("/model.gguf", wrong);
        assert_eq!(
            App::start(&server, &folder)
                .outcome_within(Duration::from_secs(10))
                .as_deref(),
            Some(r#"Err(WrongFile { file: "model.gguf" })"#)
        );
        assert_eq!(Store::new(folder.store()).installed(), Ok(vec![]));
        assert_eq!(names(&folder.store().join("a-model/1")), [""; 0]);
        server.answer("/model.gguf", Answer::file(model()));
        assert_eq!(
            App::start(&server, &folder).outcome(),
            installed_in(&folder)
        );
    }
}

#[test]
fn an_install_that_stops_halfway_does_not_count_and_can_be_repeated() {
    let server = good_server();
    let half = |stop| Answer {
        stop: Some((150_000, stop)),
        ..Answer::file(model())
    };
    // A server that breaks off, and one that takes half of the file for the whole.
    for answer in [half(Stop::Cut), Answer::file(&model()[..150_000])] {
        let folder = TempDir::new();
        server.answer("/model.gguf", answer);
        assert_eq!(
            App::start(&server, &folder).outcome(),
            r#"Err(Unreachable { file: "model.gguf" })"#
        );
        assert_eq!(Store::new(folder.store()).installed(), Ok(vec![]));
    }

    let folder = TempDir::new();
    server.answer("/model.gguf", half(Stop::Hold));
    let mut app = App::start(&server, &folder);
    server.wait_for_hold();
    app.cancel();
    assert_eq!(app.outcome(), "Err(Stopped)");
    assert_eq!(Store::new(folder.store()).installed(), Ok(vec![]));

    server.answer("/model.gguf", Answer::file(model()));
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
}

// An app shows its kept list then. After `ListInvalid` it would report a broken one.
#[test]
fn half_a_list_is_an_unreachable_list() {
    let (server, folder) = (good_server(), TempDir::new());
    server.answer(
        LIST,
        Answer {
            stop: Some((100, Stop::Cut)),
            ..Answer::file(list(&server).to_string())
        },
    );
    let outcome = App::start(&server, &folder).outcome();
    assert_eq!(outcome, "Err(ListUnreachable)");
}

#[test]
fn files_come_only_over_https_from_a_server_with_a_known_certificate() {
    let folder = TempDir::new();
    let unreachable = r#"Err(Unreachable { file: "model.gguf" })"#;

    let stranger = good_server();
    let server = good_server();
    server.answer(LIST, Answer::file(list(&stranger).to_string()));
    assert_eq!(App::start(&server, &folder).outcome(), unreachable);
    assert_eq!(stranger.take_requests(), [""; 0]);

    let plain = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = plain.local_addr().unwrap();
    let server = good_server();
    server.answer(
        "/model.gguf",
        Answer {
            redirect: Some(format!("http://{address}/model.gguf")),
            ..Answer::file("")
        },
    );
    assert_eq!(App::start(&server, &folder).outcome(), unreachable);
    plain.set_nonblocking(true).unwrap();
    let nobody = plain.accept().unwrap_err();
    assert_eq!(nobody.kind(), io::ErrorKind::WouldBlock);
}

#[test]
fn a_damaged_model_is_not_installed_until_it_is_repaired() {
    let (server, folder) = (good_server(), TempDir::new());
    let outcome = App::start(&server, &folder).outcome();
    assert_eq!(outcome, installed_in(&folder));
    let store = Store::new(folder.store());
    let files = folder.store().join("a-model/1");

    fs::write(files.join("speech-finder.gguf"), "find").unwrap();
    assert_eq!(store.installed(), Ok(vec![]));
    server.take_requests();
    let outcome = App::start(&server, &folder).outcome();
    assert_eq!(outcome, installed_in(&folder));
    // The files that are whole stay: only the list and the damaged one are asked for.
    let asked: Vec<_> = server
        .take_requests()
        .iter()
        .map(|request| request.split(' ').nth(1).unwrap().to_owned())
        .collect();
    assert_eq!(asked, [LIST, "/speech-finder.gguf"]);
    assert_eq!(store.installed().unwrap().len(), 1);

    fs::remove_file(files.join("entry.json")).unwrap();
    assert_eq!(store.installed(), Ok(vec![]));
}

#[test]
fn an_interrupted_file_resumes_from_the_byte_it_reached() {
    let (server, folder) = (good_server(), TempDir::new());
    server.answer(
        "/model.gguf",
        Answer {
            stop: Some((150_000, Stop::Cut)),
            ..Answer::file(model())
        },
    );
    assert_eq!(
        App::start(&server, &folder).outcome(),
        r#"Err(Unreachable { file: "model.gguf" })"#
    );
    let files = folder.store().join("a-model/1");
    let reached = fs::metadata(files.join("model.gguf.part")).unwrap().len();
    assert!(reached > 0 && reached < 300_000);
    server.take_requests();
    server.answer("/model.gguf", Answer::file(model()));
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    let requests = server.take_requests();
    assert_eq!(
        requested_paths(&requests),
        [LIST, "/model.gguf", "/speech-finder.gguf", "/NOTICE"]
    );
    assert_eq!(
        range_of(&requests[1]).as_deref(),
        Some(format!("bytes={reached}-").as_str())
    );
    assert!(fs::read(files.join("model.gguf")).unwrap() == model());
    assert_eq!(Store::new(folder.store()).installed().unwrap().len(), 1);
}

// `ranges: false` makes the server ignore the Range and send the whole file again.
#[test]
fn a_cancelled_install_resumes_and_an_ignored_range_restarts_the_file() {
    let (server, folder) = (good_server(), TempDir::new());
    server.answer(
        "/model.gguf",
        Answer {
            stop: Some((150_000, Stop::Hold)),
            ..Answer::file(model())
        },
    );
    let mut app = App::start(&server, &folder);
    server.wait_for_hold();
    let files = folder.store().join("a-model/1");
    wait_until_len(&files.join("model.gguf.part"), 150_000);
    app.cancel();
    let started = Instant::now();
    assert_eq!(app.outcome(), "Err(Stopped)");
    assert!(started.elapsed() < Duration::from_secs(1));
    server.take_requests();
    server.answer(
        "/model.gguf",
        Answer {
            ranges: false,
            ..Answer::file(model())
        },
    );
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    let requests = server.take_requests();
    assert_eq!(
        requested_paths(&requests),
        [LIST, "/model.gguf", "/speech-finder.gguf", "/NOTICE"]
    );
    assert_eq!(range_of(&requests[1]).as_deref(), Some("bytes=150000-"));
    assert!(fs::read(files.join("model.gguf")).unwrap() == model());
}

#[test]
fn a_range_past_the_servers_end_starts_the_file_again() {
    let (server, folder) = (good_server(), TempDir::new());
    let files = folder.store().join("a-model/1");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("model.gguf.part"), &model()[..150_000]).unwrap();
    server.refuse_range_once("/model.gguf");
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    let requests = server.take_requests();
    assert_eq!(
        requested_paths(&requests),
        [
            LIST,
            "/model.gguf",
            "/model.gguf",
            "/speech-finder.gguf",
            "/NOTICE"
        ]
    );
    assert_eq!(range_of(&requests[1]).as_deref(), Some("bytes=150000-"));
    assert_eq!(range_of(&requests[2]), None);
    assert!(fs::read(files.join("model.gguf")).unwrap() == model());
    assert!(!files.join("model.gguf.part").exists());
}

#[test]
fn a_killed_install_leaves_finished_files_alone() {
    let (server, folder) = (good_server(), TempDir::new());
    server.answer(
        "/speech-finder.gguf",
        Answer {
            stop: Some((3, Stop::Hold)),
            ..Answer::file("finder\n")
        },
    );
    let mut app = App::start(&server, &folder);
    server.wait_for_hold();
    let files = folder.store().join("a-model/1");
    wait_until_len(&files.join("speech-finder.gguf.part"), 3);
    app.kill();
    assert!(fs::read(files.join("model.gguf")).unwrap() == model());
    assert_eq!(
        fs::metadata(files.join("speech-finder.gguf.part"))
            .unwrap()
            .len(),
        3
    );
    assert_eq!(Store::new(folder.store()).installed(), Ok(vec![]));
    server.take_requests();
    server.answer("/speech-finder.gguf", Answer::file("finder\n"));
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    let requests = server.take_requests();
    assert_eq!(
        requested_paths(&requests),
        [LIST, "/speech-finder.gguf", "/NOTICE"]
    );
    assert_eq!(range_of(&requests[1]).as_deref(), Some("bytes=3-"));
    assert_eq!(
        fs::read(files.join("speech-finder.gguf")).unwrap(),
        b"finder\n"
    );
}

// The delay keeps the first app holding the lock while the second one starts.
#[test]
fn two_installs_share_one_download() {
    let (server, folder) = (good_server(), TempDir::new());
    server.delay(Duration::from_millis(100));
    let first = App::start(&server, &folder);
    thread::sleep(Duration::from_millis(20));
    let second = App::start(&server, &folder);
    assert_eq!(first.outcome(), installed_in(&folder));
    assert_eq!(second.outcome(), installed_in(&folder));
    let requests = server.take_requests();
    let paths = requested_paths(&requests);
    assert_eq!(paths.iter().filter(|path| *path == LIST).count(), 2);
    let mut files: Vec<String> = paths.into_iter().filter(|path| path != LIST).collect();
    files.sort();
    assert_eq!(files, ["/NOTICE", "/model.gguf", "/speech-finder.gguf"]);
}

// The hold keeps the first lock until the kill; the second may not ask for a file before.
#[test]
fn a_killed_install_hands_the_lock_to_the_waiting_one() {
    let (server, folder) = (good_server(), TempDir::new());
    server.answer(
        "/model.gguf",
        Answer {
            stop: Some((150_000, Stop::Hold)),
            ..Answer::file(model())
        },
    );
    let mut first = App::start(&server, &folder);
    server.wait_for_hold();
    wait_until_len(&folder.store().join("a-model/1/model.gguf.part"), 150_000);
    server.take_requests();
    server.answer("/model.gguf", Answer::file(model()));
    let second = App::start(&server, &folder);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut requests = Vec::new();
    loop {
        requests.extend(server.take_requests());
        if requested_paths(&requests).iter().any(|path| path == LIST) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the second app never asked for the list"
        );
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(150));
    requests.extend(server.take_requests());
    assert_eq!(requested_paths(&requests), [LIST]);
    first.kill();
    assert_eq!(second.outcome(), installed_in(&folder));
    requests.extend(server.take_requests());
    assert_eq!(
        requested_paths(&requests),
        [LIST, "/model.gguf", "/speech-finder.gguf", "/NOTICE"]
    );
    assert_eq!(range_of(&requests[1]).as_deref(), Some("bytes=150000-"));
    assert!(fs::read(folder.store().join("a-model/1/model.gguf")).unwrap() == model());
}

#[test]
fn a_file_any_installed_model_has_is_copied() {
    let server = Server::start();
    let finder = b"finder\n".to_vec();
    let nano_model = model();
    let ultra_model = b"ultra\n".repeat(50_000);
    let notices = [
        b"notice one\n".to_vec(),
        b"notice two\n".to_vec(),
        b"notice three\n".to_vec(),
    ];
    let entries = [
        model_with(
            "cohere-transcribe-2-nano",
            1,
            "cohere_v2",
            &["en"],
            &[
                file_at(&server, "model.gguf", &nano_model, "/nano.gguf"),
                file_at(
                    &server,
                    "speech-finder.gguf",
                    &finder,
                    "/speech-finder.gguf",
                ),
                file_at(&server, "NOTICE", &notices[0], "/notice1"),
            ],
        ),
        model_with(
            "parakeet-ultra",
            1,
            "parakeet",
            &["en", "sl"],
            &[
                file_at(&server, "model.gguf", &ultra_model, "/ultra.gguf"),
                file_at(
                    &server,
                    "speech-finder.gguf",
                    &finder,
                    "/speech-finder.gguf",
                ),
                file_at(&server, "NOTICE", &notices[1], "/notice2"),
            ],
        ),
        model_with(
            "parakeet-ultra",
            2,
            "parakeet",
            &["en", "sl"],
            &[
                file_at(&server, "model.gguf", &ultra_model, "/ultra.gguf"),
                file_at(
                    &server,
                    "speech-finder.gguf",
                    &finder,
                    "/speech-finder.gguf",
                ),
                file_at(&server, "NOTICE", &notices[2], "/notice3"),
            ],
        ),
    ];
    server.answer(
        LIST,
        Answer::file(json!({ "schema": 1, "models": entries }).to_string()),
    );
    server.answer("/nano.gguf", Answer::file(nano_model.clone()));
    server.answer("/ultra.gguf", Answer::file(ultra_model.clone()));
    server.answer("/speech-finder.gguf", Answer::file(finder.clone()));
    server.answer("/notice1", Answer::file(notices[0].clone()));
    server.answer("/notice2", Answer::file(notices[1].clone()));
    server.answer("/notice3", Answer::file(notices[2].clone()));

    let folder = TempDir::new();
    let steps = [
        (
            "cohere-transcribe-2-nano",
            1,
            vec![LIST, "/nano.gguf", "/speech-finder.gguf", "/notice1"],
        ),
        ("parakeet-ultra", 1, vec![LIST, "/ultra.gguf", "/notice2"]),
        ("parakeet-ultra", 2, vec![LIST, "/notice3"]),
    ];
    for (id, revision, expected) in steps {
        assert_eq!(
            App::pick(&server, &folder, Some(id), Some(revision)).outcome(),
            installed_in_model(&folder, id, revision)
        );
        assert_eq!(requested_paths(&server.take_requests()), expected);
    }
    for (id, revision, bytes, notice) in [
        ("cohere-transcribe-2-nano", 1, &nano_model, &notices[0]),
        ("parakeet-ultra", 1, &ultra_model, &notices[1]),
        ("parakeet-ultra", 2, &ultra_model, &notices[2]),
    ] {
        let files = folder.store().join(id).join(revision.to_string());
        assert!(fs::read(files.join("model.gguf")).unwrap() == *bytes);
        assert_eq!(fs::read(files.join("speech-finder.gguf")).unwrap(), finder);
        assert!(fs::read(files.join("NOTICE")).unwrap() == *notice);
    }
    assert_eq!(Store::new(folder.store()).installed().unwrap().len(), 3);
}

#[test]
fn remove_deletes_one_revision_and_leaves_the_other() {
    let (server, folder) = (revision_server(), TempDir::new());
    for revision in [1, 2] {
        assert_eq!(
            App::pick(&server, &folder, Some("a-model"), Some(revision)).outcome(),
            installed_in_model(&folder, "a-model", revision)
        );
    }
    let store = Store::new(folder.store());
    store.remove("a-model", 1).unwrap();
    let installed = store.installed().unwrap();
    assert_eq!(installed.len(), 1);
    assert_eq!(installed[0].entry.revision(), 2);
    assert!(fs::read(&installed[0].files.model).unwrap() == model());
    assert!(fs::read(&installed[0].files.speech_finder).unwrap() == b"finder\n");
    assert_eq!(store.remove("a-model", 1), Ok(()));
    assert!(!folder.store().join("a-model/1").exists());

    let outside = folder.0.join("outside.txt");
    fs::write(&outside, "keep").unwrap();
    for id in ["../outside", "a-model/..", "", "a/b"] {
        assert_eq!(store.remove(id, 1), Err(Error::EntryRefused), "{id:?}");
    }
    assert_eq!(fs::read(&outside).unwrap(), b"keep");

    store.remove("a-model", 2).unwrap();
    assert_eq!(store.installed(), Ok(vec![]));
    assert_eq!(store.remove("a-model", 2), Ok(()));
    assert!(folder.store().join(".a-model-1.lock").exists());
}

// The held connection keeps the first app's lock while the second waits on it.
#[test]
fn cancel_ends_a_wait_for_the_lock_and_a_download_within_a_second() {
    let (server, folder) = (good_server(), TempDir::new());
    server.answer(
        "/model.gguf",
        Answer {
            stop: Some((150_000, Stop::Hold)),
            ..Answer::file(model())
        },
    );
    let mut holder = App::start(&server, &folder);
    server.wait_for_hold();
    server.take_requests();
    let mut waiter = App::start(&server, &folder);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut requests = Vec::new();
    loop {
        requests.extend(server.take_requests());
        if requested_paths(&requests).iter().any(|path| path == LIST) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the waiter never asked for the list"
        );
        thread::sleep(Duration::from_millis(10));
    }
    thread::sleep(Duration::from_millis(150));
    requests.extend(server.take_requests());
    assert_eq!(requested_paths(&requests), [LIST]);
    waiter.cancel();
    let started = Instant::now();
    assert_eq!(
        waiter.outcome_within(Duration::from_secs(1)).as_deref(),
        Some("Err(Stopped)")
    );
    assert!(started.elapsed() < Duration::from_secs(1));
    holder.cancel();
    let started = Instant::now();
    assert_eq!(holder.outcome(), "Err(Stopped)");
    assert!(started.elapsed() < Duration::from_secs(1));
}

// `/dev/full` gives the same ENOSPC a full filesystem gives on write.
#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_is_named_and_keeps_the_part() {
    use std::os::unix::fs::symlink;

    let (server, folder) = (good_server(), TempDir::new());
    let files = folder.store().join("a-model/1");
    fs::create_dir_all(&files).unwrap();
    symlink("/dev/full", files.join("model.gguf.part")).unwrap();
    assert_eq!(App::start(&server, &folder).outcome(), "Err(DiskFull)");
    assert_eq!(Store::new(folder.store()).installed(), Ok(vec![]));
    assert!(files.join("model.gguf.part").exists());
    fs::remove_file(files.join("model.gguf.part")).unwrap();
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    assert!(fs::read(files.join("model.gguf")).unwrap() == model());

    // New facts about an installed model need only a new `entry.json`, so a full disk still
    // gives its files.
    let mut new_facts = list(&server);
    new_facts["models"][0]["page"] = json!("https://example.com/new-page");
    server.answer(LIST, Answer::file(new_facts.to_string()));
    symlink("/dev/full", files.join("entry.json.part")).unwrap();
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    // Other files on a full disk still fail.
    let mut other_file = list(&server);
    other_file["models"][0]["files"][2] = file_at(&server, "NOTICE", b"NOTICE\n", "/other");
    server.answer(LIST, Answer::file(other_file.to_string()));
    server.answer("/other", Answer::file("NOTICE\n"));
    symlink("/dev/full", files.join("NOTICE.part")).unwrap();
    assert_eq!(App::start(&server, &folder).outcome(), "Err(DiskFull)");
}

fn steps_of(output: &str) -> Vec<(u64, u64)> {
    output
        .lines()
        .filter_map(|line| line.strip_prefix("step "))
        .map(|text| {
            let (done, total) = text.split_once(' ').unwrap();
            (done.parse().unwrap(), total.parse().unwrap())
        })
        .collect()
}

fn two_models_with_shared_finder() -> (Server, Vec<u8>, Vec<u8>) {
    let server = Server::start();
    let finder = b"finder\n".to_vec();
    let notice = b"notice\n".to_vec();
    let first = model();
    let second = b"second\n".repeat(50_000);
    let entries = [
        model_with(
            "a-model",
            1,
            "cohere_v2",
            &["en"],
            &[
                file_at(&server, "model.gguf", &first, "/first.gguf"),
                file_at(
                    &server,
                    "speech-finder.gguf",
                    &finder,
                    "/speech-finder.gguf",
                ),
                file_at(&server, "NOTICE", &notice, "/notice"),
            ],
        ),
        model_with(
            "b-model",
            1,
            "cohere_v2",
            &["en"],
            &[
                file_at(&server, "model.gguf", &second, "/second.gguf"),
                file_at(
                    &server,
                    "speech-finder.gguf",
                    &finder,
                    "/speech-finder.gguf",
                ),
                file_at(&server, "NOTICE", &notice, "/notice"),
            ],
        ),
    ];
    server.answer(
        LIST,
        Answer::file(json!({ "schema": 1, "models": entries }).to_string()),
    );
    server.answer("/first.gguf", Answer::file(first));
    server.answer("/second.gguf", Answer::file(second.clone()));
    server.answer("/speech-finder.gguf", Answer::file(finder.clone()));
    server.answer("/notice", Answer::file(notice));
    (server, second, finder)
}

#[test]
fn a_damaged_installed_file_is_downloaded_instead_of_copied() {
    let (server, _second, finder) = two_models_with_shared_finder();
    let folder = TempDir::new();
    assert_eq!(
        App::pick(&server, &folder, Some("a-model"), Some(1)).outcome(),
        installed_in_model(&folder, "a-model", 1)
    );
    let damaged = folder.store().join("a-model/1/speech-finder.gguf");
    let mut bytes = fs::read(&damaged).unwrap();
    bytes[0] ^= 1;
    fs::write(&damaged, &bytes).unwrap();
    server.take_requests();
    assert_eq!(
        App::pick(&server, &folder, Some("b-model"), Some(1)).outcome(),
        installed_in_model(&folder, "b-model", 1)
    );
    assert_eq!(
        requested_paths(&server.take_requests()),
        [LIST, "/second.gguf", "/speech-finder.gguf"]
    );
    assert_eq!(
        fs::read(folder.store().join("b-model/1/speech-finder.gguf")).unwrap(),
        finder
    );
    assert_eq!(Store::new(folder.store()).installed().unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn an_unreadable_copy_source_is_downloaded_instead() {
    use std::os::unix::fs::PermissionsExt;

    let (server, _second, finder) = two_models_with_shared_finder();
    let folder = TempDir::new();
    assert_eq!(
        App::pick(&server, &folder, Some("a-model"), Some(1)).outcome(),
        installed_in_model(&folder, "a-model", 1)
    );
    let source = folder.store().join("a-model/1/speech-finder.gguf");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::File::open(&source).is_ok() {
        // A privileged runner reads it anyway.
        return;
    }
    server.take_requests();
    let outcome = App::pick(&server, &folder, Some("b-model"), Some(1)).outcome();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(outcome, installed_in_model(&folder, "b-model", 1));
    assert!(requested_paths(&server.take_requests()).contains(&"/speech-finder.gguf".to_owned()));
    assert_eq!(
        fs::read(folder.store().join("b-model/1/speech-finder.gguf")).unwrap(),
        finder
    );
}

#[test]
fn cancel_stops_before_a_part_is_renamed_or_entry_json_written() {
    let (server, folder) = (good_server(), TempDir::new());
    let files = folder.store().join("a-model/1");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("model.gguf.part"), model()).unwrap();
    fs::write(files.join("speech-finder.gguf.part"), b"finder\n").unwrap();
    fs::write(files.join("NOTICE.part"), b"not").unwrap();
    server.take_requests();
    let out = App::start_env(&server, &folder, &[("APP_CANCEL_ON_PROGRESS", "1")]).printed();
    assert!(out.contains("outcome: Err(Stopped)"), "{out}");
    for name in ["model.gguf", "speech-finder.gguf", "NOTICE", "entry.json"] {
        assert!(!files.join(name).exists(), "{name} was written: {out}");
    }
    assert!(files.join("model.gguf.part").exists());
    assert_eq!(Store::new(folder.store()).installed(), Ok(vec![]));
}

#[test]
fn a_cancelled_fetch_uses_no_connection() {
    let (server, folder) = (good_server(), TempDir::new());
    let out = App::start_env(&server, &folder, &[("APP_CANCEL_FIRST", "1")]).printed();
    assert!(out.contains("outcome: Err(Stopped)"), "{out}");
    assert_eq!(server.take_requests(), [""; 0]);
}

#[test]
fn the_total_report_comes_only_after_entry_json_is_named() {
    let (server, folder) = (good_server(), TempDir::new());
    let out = App::start_env(&server, &folder, &[("APP_TRACE", "1")]).printed();
    assert!(out.contains("outcome: Ok("), "{out}");
    assert!(!out.contains("at_total entry_json_exists=false"), "{out}");
    assert!(out.contains("at_total entry_json_exists=true"), "{out}");
    let total = 300_014;
    let steps = steps_of(&out);
    assert!(steps.windows(2).all(|pair| pair[0].0 <= pair[1].0));
    assert_eq!(steps.last(), Some(&(total, total)));
    assert_eq!(steps.iter().filter(|step| step.0 == total).count(), 1);

    let mut wrong = model();
    wrong[150_000] ^= 1;
    let (server, folder) = (good_server(), TempDir::new());
    server.answer("/model.gguf", Answer::file(wrong));
    let out = App::start_env(&server, &folder, &[("APP_TRACE", "1")]).printed();
    assert!(
        out.contains(r#"outcome: Err(WrongFile { file: "model.gguf" })"#),
        "{out}"
    );
    assert!(!out.contains(&format!("step {total} {total}")), "{out}");
}

#[test]
fn the_first_report_counts_what_is_already_there() {
    let (server, folder) = (good_server(), TempDir::new());
    let files = folder.store().join("a-model/1");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("model.gguf.part"), &model()[..150_000]).unwrap();
    let out = App::start_env(&server, &folder, &[("APP_TRACE", "1")]).printed();
    assert!(out.contains("outcome: Ok("), "{out}");
    let steps = steps_of(&out);
    assert_eq!(steps.first(), Some(&(150_000, 300_014)));
    assert_eq!(steps.last(), Some(&(300_014, 300_014)));
    assert!(steps.windows(2).all(|pair| pair[0].0 <= pair[1].0));

    let (server, folder) = (good_server(), TempDir::new());
    let files = folder.store().join("a-model/1");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("model.gguf"), model()).unwrap();
    fs::write(files.join("speech-finder.gguf"), b"finder\n").unwrap();
    fs::write(files.join("NOTICE"), b"notice\n").unwrap();
    let out = App::start_env(&server, &folder, &[("APP_TRACE", "1")]).printed();
    assert!(out.contains("outcome: Ok("), "{out}");
    assert_eq!(steps_of(&out), [(300_014, 300_014)]);
}

#[test]
fn a_short_body_after_a_416_restart_is_wrong_file() {
    let (server, folder) = (good_server(), TempDir::new());
    server.answer("/model.gguf", Answer::file(&model()[..150_000]));
    assert_eq!(
        App::start(&server, &folder).outcome(),
        r#"Err(Unreachable { file: "model.gguf" })"#
    );
    let files = folder.store().join("a-model/1");
    assert!(files.join("model.gguf.part").exists());
    server.take_requests();
    assert_eq!(
        App::start(&server, &folder).outcome(),
        r#"Err(WrongFile { file: "model.gguf" })"#
    );
    assert!(!files.join("model.gguf.part").exists());
    let requests = server.take_requests();
    assert_eq!(
        requested_paths(&requests),
        [LIST, "/model.gguf", "/model.gguf"]
    );
    assert_eq!(range_of(&requests[1]).as_deref(), Some("bytes=150000-"));
    assert_eq!(range_of(&requests[2]), None);
}

#[test]
fn installed_reports_a_store_that_is_a_file() {
    let folder = TempDir::new();
    let store = folder.store();
    fs::write(&store, "not a folder").unwrap();
    assert_eq!(
        Store::new(&store).installed(),
        Err(Error::Storage(io::ErrorKind::NotADirectory))
    );
    let stray = folder.0.join("stray-store");
    fs::create_dir_all(&stray).unwrap();
    fs::write(stray.join("stray.txt"), "x").unwrap();
    fs::write(stray.join("some-id"), "x").unwrap();
    assert_eq!(Store::new(&stray).installed(), Ok(vec![]));
}

#[test]
fn install_rewrites_entry_json_for_new_facts_without_a_connection() {
    let server = good_server();
    let mut first = list(&server);
    first["models"][0]["engine"]["min_version"] = json!("0.5.0");
    server.answer(LIST, Answer::file(first.to_string()));
    let folder = TempDir::new();
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    let mut second = list(&server);
    second["models"][0]["page"] = json!("https://example.com/new-page");
    second["models"][0]["engine"]["min_version"] = json!("0.6.0");
    server.answer(LIST, Answer::file(second.to_string()));
    server.take_requests();
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    assert_eq!(requested_paths(&server.take_requests()), [LIST]);
    let files = folder.store().join("a-model/1");
    let stored: Value =
        serde_json::from_slice(&fs::read(files.join("entry.json")).unwrap()).unwrap();
    assert_eq!(stored, second["models"][0]);
    let store = Store::new(folder.store());
    let installed = store.installed().unwrap();
    assert_eq!(installed[0].entry.page(), "https://example.com/new-page");
    assert_eq!(installed[0].folder, files);
    assert!(installed[0].folder.join("NOTICE").exists());

    // The old `entry.json` stays until the new one is whole: here that one cannot be written.
    fs::create_dir_all(files.join("entry.json.part")).unwrap();
    App::start(&good_server(), &folder).outcome();
    assert_eq!(store.installed(), Ok(installed));
}

// The sizes stay, so only `entry.json` could tell that the folder holds files of two entries.
#[test]
fn an_install_of_other_files_never_leaves_a_mix_that_counts() {
    let new_model = b"other\n".repeat(50_000);
    for stop in [Stop::Cut, Stop::Hold] {
        let (server, folder) = (good_server(), TempDir::new());
        let install = || App::start(&server, &folder);
        assert_eq!(install().outcome(), installed_in(&folder));
        let store = Store::new(folder.store());
        let old = store.installed().unwrap();

        let mut other = list(&server);
        other["models"][0]["files"][0] =
            file_at(&server, "model.gguf", &new_model, "/new-model.gguf");
        other["models"][0]["files"][1] =
            file_at(&server, "speech-finder.gguf", b"FINDER\n", "/new-finder");
        server.answer(LIST, Answer::file(other.to_string()));
        let stopped = |body: &[u8]| Answer {
            stop: Some((3, stop)),
            ..Answer::file(body)
        };
        let interrupted = || {
            let mut app = install();
            if matches!(stop, Stop::Hold) {
                server.wait_for_hold();
                app.kill();
            } else {
                assert!(app.outcome().starts_with("Err(Unreachable"));
            }
        };

        // No file has changed yet: the old model is whole.
        server.answer("/new-model.gguf", stopped(&new_model));
        interrupted();
        assert_eq!(store.installed().as_ref(), Ok(&old));

        server.answer("/new-model.gguf", Answer::file(new_model.clone()));
        server.answer("/new-finder", stopped(b"FINDER\n"));
        interrupted();
        assert!(fs::read(&old[0].files.model).unwrap() == new_model);
        assert_eq!(store.installed(), Ok(vec![]));

        server.answer("/new-finder", Answer::file("FINDER\n"));
        assert_eq!(install().outcome(), installed_in(&folder));
        assert_eq!(fs::read(&old[0].files.speech_finder).unwrap(), b"FINDER\n");
    }
}

// A kill between the last byte and the new name leaves this.
#[test]
fn a_whole_part_gets_its_name_without_a_request() {
    let (server, folder) = (good_server(), TempDir::new());
    let files = folder.store().join("a-model/1");
    fs::create_dir_all(&files).unwrap();
    fs::write(files.join("model.gguf.part"), model()).unwrap();
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    assert_eq!(
        requested_paths(&server.take_requests()),
        [LIST, "/speech-finder.gguf", "/NOTICE"]
    );
}

fn words_entry(id: &str, revision: u32, files: &[Value]) -> Value {
    let bytes: u64 = files
        .iter()
        .map(|file| file["bytes"].as_u64().unwrap())
        .sum();
    json!({
        "id": id,
        "revision": revision,
        "name": id,
        "author": "Somebody",
        "job": "words",
        "languages": ["en"],
        "licence": "BSD-2-Clause-CMUDict",
        "page": "https://example.com/words",
        "bytes": bytes,
        "engine": {
            "name": "tts_meowdels",
            "min_version": "0.1.0",
            "type": "english-words",
            "files": {
                "lexicon": "lexicon.bin",
                "g2p": "g2p.bin",
                "names": "names.tsv",
                "shapes": "shapes.txt",
            },
        },
        "files": files,
    })
}

fn words_files(server: &Server, lexicon: &[u8], notice: &[u8], path: &str) -> Vec<Value> {
    vec![
        file_at(server, "lexicon.bin", lexicon, "/lexicon.bin"),
        file_at(server, "g2p.bin", b"g2p\n", "/g2p.bin"),
        file_at(server, "names.tsv", b"clauth\tK L AO1 TH\n", "/names.tsv"),
        file_at(server, "shapes.txt", b"b c\nd e\n", "/shapes.txt"),
        file_at(server, "NOTICE", notice, path),
    ]
}

#[expect(
    clippy::unnecessary_debug_formatting,
    reason = "matches the PathBuf Debug printed by the app's outcome"
)]
fn words_in(folder: &TempDir, revision: u32) -> String {
    format!(
        "Ok({:?})",
        folder
            .store()
            .join("english-words")
            .join(revision.to_string())
    )
}

fn words_server() -> (Server, Vec<u8>, String) {
    let server = Server::start();
    let lexicon = b"lexicon\n".repeat(3750);
    let notice1 = b"notice one\n".to_vec();
    let notice2 = b"notice two\n".to_vec();
    let entries = json!({
        "schema": 1,
        "models": [
            words_entry(
                "english-words",
                1,
                &words_files(&server, &lexicon, &notice1, "/notice1"),
            ),
            words_entry(
                "english-words",
                2,
                &words_files(&server, &lexicon, &notice2, "/notice2"),
            ),
        ],
    });
    let list_json = entries.to_string();
    server.answer(LIST, Answer::file(list_json.clone()));
    server.answer("/lexicon.bin", Answer::file(lexicon.clone()));
    server.answer("/g2p.bin", Answer::file("g2p\n"));
    server.answer("/names.tsv", Answer::file("clauth\tK L AO1 TH\n"));
    server.answer("/shapes.txt", Answer::file("b c\nd e\n"));
    server.answer("/notice1", Answer::file(notice1));
    server.answer("/notice2", Answer::file(notice2));
    (server, lexicon, list_json)
}

#[test]
fn a_words_entry_installs_resumes_and_copies_like_a_model() {
    let (server, lexicon, list_json) = words_server();
    let folder = TempDir::new();
    assert_eq!(
        App::words(&server, &folder, None).outcome(),
        words_in(&folder, 1)
    );
    assert_eq!(
        requested_paths(&server.take_requests()),
        [
            LIST,
            "/lexicon.bin",
            "/g2p.bin",
            "/names.tsv",
            "/shapes.txt",
            "/notice1"
        ]
    );
    let files = folder.store().join("english-words/1");
    assert_eq!(
        names(&files),
        [
            "NOTICE",
            "entry.json",
            "g2p.bin",
            "lexicon.bin",
            "names.tsv",
            "shapes.txt"
        ]
    );
    assert!(fs::read(files.join("lexicon.bin")).unwrap() == lexicon);
    let entry: Value =
        serde_json::from_slice(&fs::read(files.join("entry.json")).unwrap()).unwrap();
    let expected: Value = serde_json::from_str(&list_json).unwrap();
    assert_eq!(entry, expected["models"][0]);

    let store = Store::new(folder.store());
    assert_eq!(store.installed(), Ok(vec![]));
    let list = ModelList::read(&list_json).unwrap();
    let first = list.words("en").next().expect("a words entry");
    assert_eq!(
        store.install_words(first, &Cancel::new(), |_| {}),
        Ok(files)
    );
    assert_eq!(server.take_requests(), [""; 0]);

    // Revision 2 copies the four shared files and fetches only its new NOTICE.
    assert_eq!(
        App::words(&server, &folder, Some(2)).outcome(),
        words_in(&folder, 2)
    );
    assert_eq!(requested_paths(&server.take_requests()), [LIST, "/notice2"]);
    assert_eq!(
        fs::read(folder.store().join("english-words/2/NOTICE")).unwrap(),
        b"notice two\n"
    );
    assert_eq!(store.installed(), Ok(vec![]));

    // One wrong byte names the file, leaves no entry behind and can be repeated.
    let mut wrong = lexicon.clone();
    wrong[1500] ^= 1;
    server.answer("/lexicon.bin", Answer::file(wrong));
    let broken = TempDir::new();
    assert_eq!(
        App::words(&server, &broken, Some(1)).outcome(),
        r#"Err(WrongFile { file: "lexicon.bin" })"#
    );
    assert_eq!(Store::new(broken.store()).installed(), Ok(vec![]));
    assert_eq!(names(&broken.store().join("english-words/1")), [""; 0]);

    // A cut connection resumes from the byte it reached.
    server.answer(
        "/lexicon.bin",
        Answer {
            stop: Some((10_000, Stop::Cut)),
            ..Answer::file(lexicon.clone())
        },
    );
    let resumed = TempDir::new();
    assert_eq!(
        App::words(&server, &resumed, Some(1)).outcome(),
        r#"Err(Unreachable { file: "lexicon.bin" })"#
    );
    let part = resumed.store().join("english-words/1/lexicon.bin.part");
    let reached = fs::metadata(&part).unwrap().len();
    assert!(reached > 0 && reached < lexicon.len() as u64);
    server.take_requests();
    server.answer("/lexicon.bin", Answer::file(lexicon.clone()));
    assert_eq!(
        App::words(&server, &resumed, Some(1)).outcome(),
        words_in(&resumed, 1)
    );
    let requests = server.take_requests();
    assert_eq!(
        requested_paths(&requests),
        [
            LIST,
            "/lexicon.bin",
            "/g2p.bin",
            "/names.tsv",
            "/shapes.txt",
            "/notice1"
        ]
    );
    assert_eq!(
        range_of(&requests[1]).as_deref(),
        Some(format!("bytes={reached}-").as_str())
    );
    assert!(fs::read(resumed.store().join("english-words/1/lexicon.bin")).unwrap() == lexicon);
}

#[test]
fn two_words_installs_share_one_download() {
    let (server, _lexicon, _list) = words_server();
    server.delay(Duration::from_millis(100));
    let folder = TempDir::new();
    let first = App::words(&server, &folder, Some(1));
    thread::sleep(Duration::from_millis(20));
    let second = App::words(&server, &folder, Some(1));
    assert_eq!(first.outcome(), words_in(&folder, 1));
    assert_eq!(second.outcome(), words_in(&folder, 1));
    let requests = server.take_requests();
    let paths = requested_paths(&requests);
    assert_eq!(paths.iter().filter(|path| *path == LIST).count(), 2);
    let mut files: Vec<String> = paths.into_iter().filter(|path| path != LIST).collect();
    files.sort();
    assert_eq!(
        files,
        [
            "/g2p.bin",
            "/lexicon.bin",
            "/names.tsv",
            "/notice1",
            "/shapes.txt"
        ]
    );
    assert_eq!(Store::new(folder.store()).installed(), Ok(vec![]));
}

#[test]
fn a_model_copied_to_another_folder_does_not_count() {
    let (server, folder) = (good_server(), TempDir::new());
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    let store = Store::new(folder.store());
    let installed = store.installed().unwrap();
    for copy in ["a-model/2", "b-model/1"] {
        let copy = folder.store().join(copy);
        fs::create_dir_all(&copy).unwrap();
        for name in names(&installed[0].folder) {
            fs::copy(installed[0].folder.join(&name), copy.join(&name)).unwrap();
        }
    }
    assert_eq!(store.installed(), Ok(installed));
}

// Takes over a second: the server is slow so that the cancel comes before its answer, and the
// app outlives its cancelled install because the end of a program closes every connection.
#[test]
fn a_cancelled_download_follows_no_redirect() {
    let (server, folder) = (good_server(), TempDir::new());
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = target.local_addr().unwrap();
    server.answer(
        "/model.gguf",
        Answer {
            redirect: Some(format!("https://{address}/model.gguf")),
            ..Answer::file("")
        },
    );
    server.delay(Duration::from_millis(400));
    let mut app = App::start_env(&server, &folder, &[("APP_LINGER_MS", "700")]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !requested_paths(&server.take_requests()).contains(&"/model.gguf".to_owned()) {
        assert!(
            Instant::now() < deadline,
            "the app never asked for the file"
        );
        thread::sleep(Duration::from_millis(10));
    }
    app.cancel();
    assert_eq!(app.outcome(), "Err(Stopped)");
    target.set_nonblocking(true).unwrap();
    let nobody = target.accept().unwrap_err();
    assert_eq!(nobody.kind(), io::ErrorKind::WouldBlock);
}

#[cfg(unix)]
#[test]
fn a_folder_that_may_not_be_read_breaks_nothing() {
    use std::os::unix::fs::PermissionsExt;

    let (server, _second, _finder) = two_models_with_shared_finder();
    let folder = TempDir::new();
    let locked = ["lost+found", "backup", "a-model/old"].map(|name| folder.store().join(name));
    let allow = |mode: u32| {
        for folder in &locked {
            fs::set_permissions(folder, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    for folder in &locked {
        fs::create_dir_all(folder).unwrap();
    }
    allow(0o000);
    if fs::read_dir(&locked[0]).is_ok() {
        // A privileged runner reads it anyway.
        return;
    }
    let outcomes =
        ["a-model", "b-model"].map(|id| App::pick(&server, &folder, Some(id), Some(1)).outcome());
    let installed = Store::new(folder.store()).installed();
    allow(0o755);
    assert_eq!(
        outcomes,
        ["a-model", "b-model"].map(|id| installed_in_model(&folder, id, 1))
    );
    assert_eq!(installed.unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn an_installed_model_is_used_from_a_store_that_cannot_be_written() {
    use std::os::unix::fs::PermissionsExt;

    let (server, folder) = (good_server(), TempDir::new());
    assert_eq!(
        App::start(&server, &folder).outcome(),
        installed_in(&folder)
    );
    let store = Store::new(folder.store());
    let installed = store.installed().unwrap();
    let entry_of = |list: &Value| ModelList::read(&list.to_string()).unwrap().entries()[0].clone();
    let mut new_facts = list(&server);
    new_facts["models"][0]["page"] = json!("https://example.com/new-page");
    let mut other_file = list(&server);
    other_file["models"][0]["files"][2] = file_at(&server, "NOTICE", b"NOTICE\n", "/other");

    let (root, files) = (folder.store(), folder.store().join("a-model/1"));
    let lock = root.join(".a-model-1.lock");
    let allow = |folders: u32, lock_file: u32| {
        for (path, mode) in [(&root, folders), (&files, folders), (&lock, lock_file)] {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    allow(0o555, 0o444);
    if fs::write(root.join("probe"), "").is_ok() {
        // A privileged runner writes anyway.
        return;
    }
    let install = |list: &Value| store.install(&entry_of(list), &Cancel::new(), |_| {});
    let same = install(&list(&server));
    let same_files = install(&new_facts);
    let other_files = install(&other_file);
    // A lock file that can be written: the new `entry.json` is what fails then.
    allow(0o555, 0o644);
    let same_files_locked = install(&new_facts);
    allow(0o755, 0o644);
    for answer in [same, same_files, same_files_locked] {
        assert_eq!(answer.as_ref(), Ok(&installed[0].files));
    }
    let refused = Err(Error::Storage(io::ErrorKind::PermissionDenied));
    assert_eq!(other_files, refused);
    assert_eq!(store.installed(), Ok(installed));
}

#[test]
fn an_empty_path_is_the_current_folder() {
    assert_eq!(Store::new(""), Store::new("."));
}
