//! Startup behavior and configuration errors of the server binary.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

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

    fn write(&self, relative: &str, contents: &str) -> PathBuf {
        let file = self.path.join(relative);
        if let Some(parent) = file.parent() {
            fs::create_dir_all(parent).expect("temp parent");
        }
        fs::write(&file, contents).expect("temp file");
        file
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _cleanup = fs::remove_dir_all(&self.path);
    }
}

fn run(home: &Path, xdg: Option<&Path>, args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_voice-meowdels-server"));
    command.env("HOME", home).args(args);
    match xdg {
        Some(xdg) => command.env("XDG_CONFIG_HOME", xdg),
        None => command.env_remove("XDG_CONFIG_HOME"),
    };
    command.output().expect("run voice-meowdels-server")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_one_line(output: &Output, expected: &str) {
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(output));
    assert_eq!(stderr(output), expected);
}

#[test]
fn missing_default_config_names_the_home_file() {
    let home = TempDir::new("missing");
    let output = run(home.path(), None, &[]);
    assert_one_line(
        &output,
        "voice-meowdels-server: ~/.config/voice-meowdels/server.toml not found. \
         Create it or pass --config <file>.\n",
    );
}

#[test]
fn unknown_key_stops_start_with_file_and_key() {
    let home = TempDir::new("typo");
    home.write(
        ".config/voice-meowdels/server.toml",
        "model = \"/m/nano.gguf\"\nspeech_finder = \"/m/vad.gguf\"\nlangauge = \"en\"\n",
    );
    let output = run(home.path(), None, &[]);
    assert_one_line(
        &output,
        "voice-meowdels-server: ~/.config/voice-meowdels/server.toml: unknown key \"langauge\"\n",
    );
}

#[test]
fn xdg_config_home_is_used_when_set() {
    let base = TempDir::new("xdg");
    let home = base.path().join("home");
    let xdg = base.path().join("xdg");
    fs::create_dir_all(&home).expect("home");
    let config = xdg.join("voice-meowdels/server.toml");
    fs::create_dir_all(config.parent().expect("config parent")).expect("config dir");
    fs::write(
        &config,
        "model = \"/m\"\nspeech_finder = \"/v\"\nunknown_key = 1\n",
    )
    .expect("config");
    let output = run(&home, Some(&xdg), &[]);
    assert_one_line(
        &output,
        &format!(
            "voice-meowdels-server: {}: unknown key \"unknown_key\"\n",
            config.display()
        ),
    );
}

#[test]
fn explicit_config_path_is_read() {
    let base = TempDir::new("explicit");
    let home = base.path().join("home");
    fs::create_dir_all(&home).expect("home");
    let config = base.write(
        "server.toml",
        "model = \"/m\"\nspeech_finder = \"/v\"\nport = 0\n",
    );
    let path = config.to_string_lossy().into_owned();
    let output = run(&home, None, &["--config", &path]);
    assert_one_line(
        &output,
        &format!(
            "voice-meowdels-server: {}: key \"port\": expected a whole number from 1 to 65535\n",
            config.display()
        ),
    );
}

#[test]
fn every_bad_config_value_exits_one_with_one_sentence() {
    let base = TempDir::new("bad");
    let home = base.path().join("home");
    fs::create_dir_all(&home).expect("home");
    let cases = [
        (
            "model = \"/m\"\n",
            "missing key \"speech_finder\"".to_owned(),
        ),
        (
            "model = 1\nspeech_finder = \"/v\"\n",
            "key \"model\": expected a string".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\nport = \"80\"\n",
            "key \"port\": expected a whole number from 1 to 65535".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\nport = 65536\n",
            "key \"port\": expected a whole number from 1 to 65535".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\nsettings = 1\n",
            "key \"settings\": expected a table".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\n[settings]\npunctation = true\n",
            "unknown key \"settings.punctation\"".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\n[settings]\nremove_uh = \"yes\"\n",
            "key \"settings.remove_uh\": expected true, false or \"short\"".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\n[settings]\nremove_uh = \"long\"\n",
            "key \"settings.remove_uh\": expected true, false or \"short\"".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\n[settings]\nremove_uh = \"\"\n",
            "key \"settings.remove_uh\": expected true, false or \"short\"".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\n[settings]\nremove_uh = 1\n",
            "key \"settings.remove_uh\": expected true, false or \"short\"".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\n[settings]\nremove_uh = \"short\"\n",
            "key \"settings.remove_uh\": \"short\" needs language = \"en\"".to_owned(),
        ),
        (
            "model = \"/m\"\nspeech_finder = \"/v\"\nlanguage = \"de\"\n[settings]\nremove_uh = \"short\"\n",
            "key \"settings.remove_uh\": \"short\" needs language = \"en\"".to_owned(),
        ),
        ("model = \n", "invalid TOML at line 1".to_owned()),
    ];
    for (index, (contents, message)) in cases.iter().enumerate() {
        let config = base.write(&format!("case{index}.toml"), contents);
        let path = config.to_string_lossy().into_owned();
        let output = run(&home, None, &["--config", &path]);
        assert_one_line(
            &output,
            &format!("voice-meowdels-server: {}: {message}\n", config.display()),
        );
    }
    let word_cases = [
        ("words = 1\n", "key \"words\""),
        (
            "[settings]\nown_words = [\"psps\"]\n",
            "key \"settings.own_words\"",
        ),
        (
            "words = \"/w\"\n[settings]\nsoftware_words = \"yes\"\n",
            "key \"settings.software_words\"",
        ),
    ];
    for (index, (contents, key)) in word_cases.into_iter().enumerate() {
        let base_text = "model = \"/m\"\nspeech_finder = \"/v\"\n";
        let config = base.write(
            &format!("word{index}.toml"),
            &format!("{base_text}{contents}"),
        );
        let path = config.to_string_lossy().into_owned();
        let output = run(&home, None, &["--config", &path]);
        let text = one_sentence(&output);
        assert!(text.contains(key), "{text}");
    }
}

fn one_sentence(output: &Output) -> String {
    assert_eq!(output.status.code(), Some(1), "stderr: {}", stderr(output));
    let text = stderr(output);
    let body = text
        .strip_suffix('\n')
        .expect("message ends with a newline");
    assert!(!body.is_empty() && !body.contains('\n'), "{text}");
    text
}

#[test]
fn model_that_does_not_load_stops_start() {
    let base = TempDir::new("model");
    let home = base.path().join("home");
    fs::create_dir_all(&home).expect("home");
    let missing = base.path().join("missing.gguf");
    let config = base.write(
        "server.toml",
        &format!(
            "model = {:?}\nspeech_finder = {:?}\n",
            missing,
            base.path().join("missing-vad.gguf")
        ),
    );
    let path = config.to_string_lossy().into_owned();
    let output = run(&home, None, &["--config", &path]);
    assert_one_line(
        &output,
        &format!(
            "voice-meowdels-server: {}: key \"model\": cannot read \"{}\"\n",
            config.display(),
            missing.display()
        ),
    );

    let junk = base.write("junk.gguf", "not a model");
    let config = base.write(
        "junk.toml",
        &format!(
            "model = {:?}\nspeech_finder = {:?}\n",
            junk,
            base.path().join("missing-vad.gguf")
        ),
    );
    let path = config.to_string_lossy().into_owned();
    let output = run(&home, None, &["--config", &path]);
    assert_one_line(
        &output,
        &format!(
            "voice-meowdels-server: {}: key \"model\": \"{}\" is not a listening model\n",
            config.display(),
            junk.display()
        ),
    );
}

#[test]
fn bad_arguments_print_one_usage_sentence() {
    let home = TempDir::new("args");
    let usage = "voice-meowdels-server: usage: voice-meowdels-server [--config <file>]\n";
    for args in [
        &["--other"][..],
        &["--config"][..],
        &["--config", "a", "extra"][..],
    ] {
        let output = run(home.path(), None, args);
        assert_one_line(&output, usage);
    }
}

fn word_files(base: &Path) -> PathBuf {
    let folder = base.join("word-files");
    fs::create_dir_all(&folder).expect("words folder");
    fs::write(folder.join("lexicon.bin"), b"cloud\t1\x29\x2A\x45\x23\n").expect("lexicon");
    fs::write(folder.join("names.tsv"), "zzqx\tK L AO1 TH\n").expect("names");
    let head = br#"{"d":8,"heads":1,"ff":8,"enc":0,"dec":0}"#;
    let matrices = 4 * 28 + 28 * 8 + 4 * 48 + 48 * 8 + 4 * 72 + 72 * 8 + 4 * 48 + 48 * 8;
    let tail = 8 * 8 + 8 * 8 + (8 * 72 + 72 * 8);
    let mut g2p = u32::try_from(head.len())
        .expect("head")
        .to_le_bytes()
        .to_vec();
    g2p.extend_from_slice(head);
    g2p.resize(4 + head.len() + matrices + tail, 0);
    fs::write(folder.join("g2p.bin"), g2p).expect("g2p");
    fs::write(folder.join("shapes.txt"), "b c\nd e\n").expect("shapes");
    folder
}

#[test]
fn word_settings_name_the_key_and_hide_every_word() {
    let base = TempDir::new("words");
    let home = base.path().join("home");
    fs::create_dir_all(&home).expect("home");
    let words = word_files(base.path());

    let missing = base.path().join("no-words");
    let config = base.write(
        "missing.toml",
        &format!("model = \"/m\"\nspeech_finder = \"/v\"\nwords = {missing:?}\n"),
    );
    let path = config.to_string_lossy().into_owned();
    let output = run(&home, None, &["--config", &path]);
    let text = one_sentence(&output);
    assert!(text.contains("key \"words\""), "{text}");
    assert!(
        text.contains(&missing.join("lexicon.bin").display().to_string()),
        "{text}"
    );

    let secret = "Zzqx+";
    let config = base.write(
        "refused.toml",
        &format!(
            "model = \"/m\"\nspeech_finder = \"/v\"\nlanguage = \"en\"\nwords = {words:?}\n\
             [settings]\nown_words = [{{ word = {secret:?} }}]\n"
        ),
    );
    let path = config.to_string_lossy().into_owned();
    let output = run(&home, None, &["--config", &path]);
    let text = one_sentence(&output);
    assert!(text.contains("key \"settings.own_words[0]\""), "{text}");
    assert!(!text.contains(secret), "{text}");

    let config = base.write(
        "taken.toml",
        &format!(
            "model = \"/m\"\nspeech_finder = \"/v\"\nlanguage = \"en\"\nwords = {words:?}\n\
             [settings]\nown_words = [\"zzqx\"]\nsoftware_words = true\n"
        ),
    );
    let path = config.to_string_lossy().into_owned();
    let output = run(&home, None, &["--config", &path]);
    let text = one_sentence(&output);
    assert!(text.contains("key \"model\""), "{text}");
    assert!(!text.contains("zzqx"), "{text}");
}

#[test]
fn service_unit_disables_core_dumps() {
    let unit = include_str!("../voice-meowdels-server.service");
    assert!(unit.contains("[Service]\n"), "{unit}");
    assert!(unit.contains("LimitCORE=0\n"), "{unit}");
    assert!(
        unit.contains("UnsetEnvironment=TRANSCRIBE_DUMP_DIR\n"),
        "{unit}"
    );
    assert!(unit.contains("ExecStart="), "{unit}");
}

#[test]
fn dump_variable_stops_start() {
    let base = TempDir::new("dump");
    let home = base.path().join("home");
    fs::create_dir_all(&home).expect("home");
    let config = base.write(
        "server.toml",
        "model = \"/m/nano.gguf\"\nspeech_finder = \"/m/vad.gguf\"\n",
    );
    let path = config.to_string_lossy().into_owned();
    let run_with = |value: &str| {
        Command::new(env!("CARGO_BIN_EXE_voice-meowdels-server"))
            .arg("--config")
            .arg(&path)
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME")
            .env("TRANSCRIBE_DUMP_DIR", value)
            .output()
            .expect("run server")
    };
    let output = run_with("/tmp/recordings");
    assert_one_line(
        &output,
        &format!(
            "voice-meowdels-server: {}: TRANSCRIBE_DUMP_DIR is set: the engine would write recordings to disk\n",
            config.display()
        ),
    );
    let output = run_with("");
    assert_one_line(
        &output,
        &format!(
            "voice-meowdels-server: {}: key \"model\": cannot read \"/m/nano.gguf\"\n",
            config.display()
        ),
    );
}
