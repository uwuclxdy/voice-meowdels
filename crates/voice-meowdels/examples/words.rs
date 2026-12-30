//! Print every change that a word list makes on English recordings, and count them.
//!
//! `cargo run --release --example words -- MODEL FINDER WORDS LIST [--software] CLIPS...`
//!
//! `LIST` holds an own word on each line, `word` or `word<TAB>sounds like|sounds like`. `CLIPS`
//! are WAV files, lists of them as JSON lines with `wav`, `id` and `lang`, or folders of either.

mod clips;

use std::path::Path;
use std::{env, fs};

use anyhow::{Context, Result, bail, ensure};
use clips::{Clip, shared};
use voice_meowdels::{
    Cancel, Device, Listener, ModelFiles, OwnWord, Settings, Software, Word, Words,
};

fn main() -> Result<()> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    let all = args.len();
    args.retain(|arg| arg != "--software");
    let software = if args.len() < all {
        Software::On
    } else {
        Software::Off
    };
    let [model, finder, words, list, paths @ ..] = args.as_slice() else {
        bail!("expected MODEL FINDER WORDS LIST [--software] CLIPS...");
    };
    let own = read_list(list).with_context(|| format!("cannot read list {list}"))?;
    let mut settings = Settings::default();
    settings.language = Some("en".into());
    // The bar counts the words as the model wrote them, before spoken quotes merge them.
    settings.spoken_quotes = false;
    let mut repaired = settings.clone();
    repaired.repair = Some(Words::open(words)?.list(&own, software)?);

    let mut listener = Listener::load(&ModelFiles::new(model, finder), Device::Auto)?;
    let (mut clips, mut heard, mut changed, mut changes) = (0, 0, 0, 0);
    for path in paths {
        for clip in Clip::all(Path::new(path))? {
            if !clip.lang.is_empty() && clip.lang != "en" {
                continue;
            }
            let samples = clip.read()?;
            let before = listener.listen(samples.sound(), &settings, &Cancel::new())?;
            let after = listener.listen(samples.sound(), &repaired, &Cancel::new())?;
            clips += 1;
            heard += before.words.len();
            let found = print_changes(&clip.id, &before.words, &after.words);
            changes += found;
            changed += usize::from(found > 0);
        }
    }
    ensure!(clips > 0, "no recordings found");
    println!(
        "clips {clips}, words {heard}, changed clips {changed}, changes {changes}, software {}",
        if software == Software::On {
            "on"
        } else {
            "off"
        }
    );
    Ok(())
}

fn read_list(path: &str) -> Result<Vec<OwnWord>> {
    let mut own = Vec::new();
    for line in fs::read_to_string(path)?.lines() {
        let (word, likes) = line.split_once('\t').unwrap_or((line, ""));
        own.extend(likes.split('|').map(|like| OwnWord::said_like(word, like)));
    }
    Ok(own)
}

fn print_changes(id: &str, before: &[Word], after: &[Word]) -> usize {
    let texts = |words: &[Word]| -> Vec<_> { words.iter().map(|word| word.text.clone()).collect() };
    let mut same = shared(&texts(before), &texts(after));
    same.push((before.len(), after.len()));
    let mut changes = 0;
    let (mut i, mut j) = (0, 0);
    for (next_i, next_j) in same {
        if (i, j) != (next_i, next_j) {
            changes += 1;
            println!(
                "{id}: {} [{}] -> [{}] {}",
                timed(&before[i.saturating_sub(4)..i]),
                timed(&before[i..next_i]),
                timed(&after[j..next_j]),
                timed(&before[next_i..before.len().min(next_i + 4)])
            );
        }
        (i, j) = (next_i + 1, next_j + 1);
    }
    changes
}

fn timed(words: &[Word]) -> String {
    let words: Vec<_> = words
        .iter()
        .map(|word| format!("{}({}-{})", word.text, word.start_ms, word.end_ms))
        .collect();
    words.join(" ")
}
