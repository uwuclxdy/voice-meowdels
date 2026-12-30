use std::slice;

use serde_json::{Value, json};

use super::{Entry, ModelList};
use crate::{Cancel, Error, Store};

fn entry(id: &str, engine_type: &str, languages: &[&str]) -> Value {
    json!({
        "id": id,
        "revision": 1,
        "name": "A model",
        "author": "Somebody",
        "job": "listen",
        "languages": languages,
        "licence": "Apache-2.0",
        "page": "https://example.com/model",
        "bytes": 5,
        "engine": {
            "name": "transcribe.cpp",
            "min_version": "0.6.0",
            "type": engine_type,
            "files": { "model": "model.gguf", "speech_finder": "speech-finder.gguf" },
        },
        "files": [
            file("model.gguf", 3),
            file("speech-finder.gguf", 2),
        ],
    })
}

fn file(name: &str, bytes: u64) -> Value {
    json!({
        "name": name,
        "bytes": bytes,
        "sha256": "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824",
        "url": "https://example.com/file",
    })
}

fn nano() -> Value {
    entry("cohere-transcribe-2-nano", "cohere_v2", &["en", "de"])
}

fn words() -> Value {
    json!({
        "id": "english-words",
        "revision": 2,
        "name": "English words",
        "author": "Somebody",
        "job": "words",
        "languages": ["en"],
        "licence": "BSD-2-Clause-CMUDict",
        "page": "https://example.com/words",
        "bytes": 5,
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
        "files": [
            file("lexicon.bin", 2),
            file("g2p.bin", 1),
            file("names.tsv", 1),
            file("shapes.txt", 1),
        ],
    })
}

fn words_with(pointer: &str, value: Value) -> Value {
    let mut entry = words();
    *entry.pointer_mut(pointer).expect("a field of the entry") = value;
    entry
}

/// `nano` with one value replaced.
fn nano_with(pointer: &str, value: Value) -> Value {
    let mut entry = nano();
    *entry.pointer_mut(pointer).expect("a field of the entry") = value;
    entry
}

fn list(entries: &[Value]) -> ModelList {
    let json = json!({ "schema": 1, "models": entries }).to_string();
    ModelList::read(&json).expect("a valid list")
}

fn ids<'a>(entries: impl Iterator<Item = &'a Entry>) -> Vec<&'a str> {
    entries.map(Entry::id).collect()
}

#[test]
fn listening_offers_what_this_version_can_run_in_list_order() {
    let mut finderless = nano_with("/id", json!("no-finder"));
    finderless["engine"]["files"] = json!({ "model": "model.gguf" });
    let mut sherpa = entry("other-engine", "parakeet", &["en", "de", "sl"]);
    sherpa["engine"]["name"] = json!("sherpa-onnx");
    let mut newer = nano_with("/id", json!("newer-engine"));
    newer["engine"]["min_version"] = json!("0.10.0");
    let mut speaking = nano_with("/id", json!("speaking"));
    speaking["job"] = json!("speak");
    let list = list(&[
        entry("unknown-type", "whisper", &["en", "de", "sl"]),
        newer,
        sherpa,
        speaking,
        finderless,
        nano(),
        entry("parakeet-ultra", "parakeet", &["en", "de", "sl"]),
    ]);
    let (nano, ultra) = ("cohere-transcribe-2-nano", "parakeet-ultra");
    assert_eq!(ids(list.listening(Some("sl"))), [ultra]);
    assert_eq!(ids(list.listening(Some("de"))), [nano, ultra]);
    assert_eq!(ids(list.listening(None)), [nano, ultra]);

    // An app can show the others, but not install them.
    let store = Store::new("a folder nobody makes");
    assert_eq!(list.entries().len(), 7);
    for other in &list.entries()[..5] {
        let refused = store.install(other, &Cancel::new(), |_| {});
        assert_eq!(refused, Err(Error::EntryRefused), "{other:?}");
    }
}

#[test]
fn words_offers_only_readable_word_entries_for_the_language() {
    let listed = list(&[nano(), words()]);
    let found: Vec<&str> = ids(listed.words("en")).into_iter().collect();
    assert_eq!(found, ["english-words"]);
    assert_eq!(ids(listed.words("de")), [""; 0]);
    assert_eq!(ids(listed.listening(None)), ["cohere-transcribe-2-nano"]);

    let refused = [
        ("newer", words_with("/engine/min_version", json!("0.2.0"))),
        ("other type", words_with("/engine/type", json!("other"))),
        ("other engine", words_with("/engine/name", json!("other"))),
        (
            "wrong shapes name",
            words_with("/engine/files/shapes", json!("g2p.bin")),
        ),
        (
            "missing key",
            words_with("/engine/files", json!({ "lexicon": "lexicon.bin" })),
        ),
        ("another job", words_with("/job", json!("listen"))),
    ];
    let store = Store::new("a folder nobody makes");
    for (what, entry) in refused {
        let listed = list(&[entry]);
        assert_eq!(ids(listed.words("en")), [""; 0], "{what}");
        let entry = listed.entries().first().unwrap_or_else(|| panic!("{what}"));
        assert_eq!(
            store.install_words(entry, &Cancel::new(), |_| {}),
            Err(Error::EntryRefused),
            "{what}"
        );
    }
    let other_language = words_with("/languages", json!(["de"]));
    assert_eq!(ids(list(&[other_language]).words("en")), [""; 0]);
}

#[test]
fn a_list_of_another_kind_is_refused() {
    let read = |json: &str| ModelList::read(json).unwrap_err();
    // The rest of a later schema may have any shape.
    assert_eq!(read(r#"{ "schema": 2, "models": {} }"#), Error::ListTooNew);
    for json in [
        "",
        "<html>",
        "[]",
        r#"{ "models": [] }"#,
        r#"{ "schema": 0, "models": [] }"#,
        r#"{ "schema": 1 }"#,
    ] {
        assert_eq!(read(json), Error::ListInvalid, "{json}");
    }
}

#[test]
fn a_cancelled_fetch_returns_stopped() {
    let cancel = Cancel::new();
    cancel.cancel();
    assert_eq!(ModelList::fetch(&cancel), Err(Error::Stopped));
}

#[test]
fn the_published_list_is_understood() {
    let json = include_str!("../../../../models.json");
    let list = ModelList::read(json).unwrap();
    assert_eq!(list.json(), json);
    let first: Vec<_> = ids(list.entries().iter()).into_iter().take(4).collect();
    let expected = [
        "parakeet-0.6b",
        "parakeet-110m",
        "kokoro-82m",
        "kokoro-82m-timed",
    ];
    assert_eq!(first, expected);
}

// Whatever a list says, no path outside `<store>/<id>/<revision>/` and no plain http address
// gets past this point.
#[test]
fn an_entry_with_an_unsafe_name_or_address_is_refused() {
    let read = |entry: &Value| Entry::read(&entry.to_string());
    let good = read(&nano()).unwrap();
    assert_eq!(
        (good.id(), good.revision(), good.bytes()),
        ("cohere-transcribe-2-nano", 1, 5)
    );

    let mut refused = vec![
        (
            "the largest sizes",
            nano_with("/files/0/bytes", json!(u64::MAX)),
        ),
        (
            "a short checksum",
            nano_with("/files/0/sha256", json!("2cf2")),
        ),
        (
            "a file nobody listed",
            nano_with("/engine/files/model", json!("../model.gguf")),
        ),
        (
            "an http file",
            nano_with("/files/1/url", json!("http://example.com/file")),
        ),
        (
            "an http page",
            nano_with("/page", json!("http://example.com/model")),
        ),
    ];
    for revision in [json!("1/.."), json!(0), json!(-1), json!(1.5)] {
        refused.push(("a revision", nano_with("/revision", revision)));
    }
    let traversals = [
        "../x", "/x", r"a\b", "C:x", "..", ".", "", "x.", "x\0", "\u{e9}",
    ];
    for id in traversals {
        refused.push(("an id", nano_with("/id", json!(id))));
    }
    let taken = [
        "entry.json",
        "Entry.JSON",
        "x.part",
        "x.PART",
        "model.gguf",
        "MODEL.gguf",
    ];
    for name in traversals.into_iter().chain(taken) {
        let mut entry = nano();
        let files = entry["files"].as_array_mut().unwrap();
        files.push(file(name, 1));
        refused.push(("a file name", entry));
    }
    for name in [
        "CON", "con", "prn", "Aux", "nul", "COM1", "com9", "LPT1", "lpt9", "CON.txt", "nul.gguf",
    ] {
        refused.push(("a device id", nano_with("/id", json!(name))));
        let mut entry = nano();
        entry["files"].as_array_mut().unwrap().push(file(name, 1));
        refused.push(("a device file name", entry));
    }
    for id in [".b-model-1.lock", ".B-model-1.LOCK"] {
        refused.push(("the id of a lock file", nano_with("/id", json!(id))));
    }
    for (what, entry) in &refused {
        assert_eq!(read(entry), Err(Error::EntryRefused), "{what}: {entry}");
        // One bad entry does not take the others with it.
        let list = list(&[entry.clone(), nano()]);
        assert_eq!(list.entries(), slice::from_ref(&good), "{what}: {entry}");
    }
    for name in [
        "com0",
        "com10",
        "console",
        "nul_",
        "aux-1",
        "x.NUL",
        ".hidden",
        "b-model-1.lock",
    ] {
        assert!(read(&nano_with("/id", json!(name))).is_ok(), "{name}");
    }
}
