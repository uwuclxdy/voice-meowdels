//! Checks over the golden folder named by `WORDS_GOLDEN` and the word files
//! named by `WORDS_DATA`; ignored because the folder is not in the repo.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::PathBuf;

use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::repair::{self, Candidate, Choice, Class, OwnWord, Software, WordList, Words};
use crate::sounds;

#[derive(Deserialize)]
struct SoundRow {
    word: String,
    readings: Vec<Vec<String>>,
}

#[derive(Deserialize)]
struct Doc {
    id: String,
    hyp: Vec<String>,
}

#[derive(Deserialize)]
struct Row {
    id: String,
    list: String,
    i: usize,
    n: usize,
    word: String,
    s: f32,
    cls: String,
    p: f32,
    ctc: Option<f32>,
}

#[derive(Deserialize)]
struct Selected {
    file: String,
    id: String,
    list: String,
    i: usize,
    n: usize,
    word: String,
}

fn golden(name: &str) -> String {
    let folder = PathBuf::from(env::var_os("WORDS_GOLDEN").expect("set WORDS_GOLDEN"));
    fs::read_to_string(folder.join(name)).unwrap()
}

fn rows<T: DeserializeOwned>(name: &str) -> Vec<T> {
    let rows = golden(name);
    let rows = rows.lines().map(|line| serde_json::from_str(line).unwrap());
    rows.collect()
}

fn words() -> Words {
    Words::open(env::var_os("WORDS_DATA").expect("set WORDS_DATA")).unwrap()
}

fn own_list(words: &Words) -> WordList {
    let text = golden("list_her.tsv");
    let own: Vec<_> = text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .flat_map(|(word, likes)| {
            likes
                .split('|')
                .map(move |like| OwnWord::said_like(word, like))
        })
        .collect();
    words.list(&own, Software::Off).unwrap()
}

#[test]
#[ignore = "needs WORDS_GOLDEN and WORDS_DATA"]
fn golden_sounds_match_reference() {
    let words = words();
    let rows: Vec<SoundRow> = rows("sounds_expected.jsonl");
    let mut wrong = Vec::new();
    for row in &rows {
        let readings = words.sounds().readings(&row.word).into_iter();
        let names = |reading: Vec<u8>| reading.into_iter().map(sounds::phone_name).collect();
        let readings: Vec<Vec<&str>> = readings.map(names).collect();
        if readings != row.readings {
            wrong.push(&row.word);
        }
    }
    println!("sounds checked {}, mismatches {}", rows.len(), wrong.len());
    assert_eq!(wrong, [""; 0]);
}

/// The start and the length of a run, and the list word.
type Key = (usize, usize, String);

#[test]
#[ignore = "needs WORDS_GOLDEN and WORDS_DATA"]
fn golden_candidates_and_rules_match_reference() {
    let words = words();
    let lists = [
        ("her", own_list(&words)),
        ("long", words.list(&[], Software::On).unwrap()),
    ];
    let expected: Vec<Selected> = rows("final_changes.jsonl");
    let (mut candidates, mut selections) = (0, 0);
    let (mut wrong_candidates, mut wrong_selections) = (Vec::new(), Vec::new());
    for file in ["fresh", "public", "tts", "ttsc"] {
        let docs: Vec<Doc> = rows(&format!("docs_{file}.jsonl"));
        let rows: Vec<Row> = rows(&format!("cand_{file}.jsonl"));
        for (doc, (name, list)) in docs
            .iter()
            .flat_map(|doc| lists.iter().map(move |l| (doc, l)))
        {
            let list = list.repair();
            let word = |entry: usize| list.entries[entry].word.clone();
            let parts = repair::parts(doc.hyp.iter().map(String::as_str));
            let ours: BTreeMap<Key, Candidate> = repair::candidates(list, &parts, 0, 0.26)
                .into_iter()
                .filter(|found| found.class != Class::Real || found.distance <= 0.21)
                .map(|found| ((found.run.start, found.run.len(), word(found.entry)), found))
                .collect();
            let theirs: BTreeMap<Key, &Row> = rows
                .iter()
                .filter(|row| row.id == doc.id && row.list == *name)
                .map(|row| ((row.i, row.n, row.word.clone()), row))
                .collect();
            candidates += theirs.len();
            let class = |class| match class {
                Class::Non => "non",
                Class::Rare => "rare",
                Class::Real => "real",
            };
            let same = |(ours, theirs): ((&Key, &Candidate), (&Key, &&Row))| {
                ours.0 == theirs.0
                    && (ours.1.distance - theirs.1.s).abs() <= 0.001
                    && class(ours.1.class) == theirs.1.cls
            };
            if ours.len() != theirs.len() || !ours.iter().zip(&theirs).all(same) {
                wrong_candidates.push((file, doc.id.clone(), name));
            }

            let choice = |(key, row): (&Key, &&Row)| {
                let found = ours.get(key)?;
                let own = list.entries[found.entry].own;
                let real = repair::rank(own, found, row.p, || Ok(row.ctc)).unwrap();
                let ranks = [repair::unknown_rank(found), real].into_iter().flatten();
                Some(Choice {
                    rank: ranks.reduce(f64::min)?,
                    run: found.run.clone(),
                    entry: found.entry,
                })
            };
            let picked = repair::pick(theirs.iter().filter_map(choice).collect(), parts.len());
            let mut ours: Vec<Key> = picked
                .into_iter()
                .map(|choice| (choice.run.start, choice.run.len(), word(choice.entry)))
                .collect();
            ours.sort();
            let mut theirs: Vec<Key> = expected
                .iter()
                .filter(|row| row.file == file && row.id == doc.id && row.list == *name)
                .map(|row| (row.i, row.n, row.word.clone()))
                .collect();
            theirs.sort();
            selections += theirs.len();
            if ours != theirs {
                wrong_selections.push((file, doc.id.clone(), name));
            }
        }
    }
    println!(
        "candidates {candidates} (mismatches {}), selections {selections} (mismatches {})",
        wrong_candidates.len(),
        wrong_selections.len()
    );
    assert!(candidates > 0 && selections > 0);
    assert_eq!((wrong_candidates, wrong_selections), (vec![], vec![]));
}
