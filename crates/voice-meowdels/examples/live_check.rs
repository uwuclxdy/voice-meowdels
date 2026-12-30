//! Measure the live text against the text of the finished recording.
//!
//! `cargo run --release --features vulkan --example live_check -- words MODEL FINDER CLIPS`
//! looks every 0.75 s and counts the fixed words that the finished text lacks. `CLIPS` is a
//! folder of WAV files, or a list as JSON lines, of which 12 recordings of 4 clips are made.
//!
//! `cargo run --release --features vulkan --example live_check -- timing MODEL FINDER WAV`
//! measures how long a look takes, and how long after a word was said it shows.

mod clips;

use std::env;
use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use clips::{Clip, shared};
use voice_meowdels::{Cancel, Device, Listener, ModelFiles, Settings};

const SECOND: usize = 16_000;

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let [mode, model, finder, path] = args.as_slice() else {
        bail!("expected words MODEL FINDER CLIPS or timing MODEL FINDER WAV");
    };
    let mut listener = Listener::load(&ModelFiles::new(model, finder), Device::Auto)?;
    let clips = Clip::all(Path::new(path))?;
    match mode.as_str() {
        "words" => words(&mut listener, &clips, Path::new(path).is_file()),
        "timing" => timing(&mut listener, clips.first().context("no recording")?),
        _ => bail!("expected words or timing"),
    }
}

/// Without the rules every settled word is fixed at once, as it was heard.
fn settings() -> Settings {
    let mut settings = Settings::default();
    settings.language = Some("en".into());
    settings.spoken_quotes = false;
    settings
}

/// The letters of the words of a text, with the words themselves.
fn words_of(text: &str) -> (Vec<String>, Vec<&str>) {
    text.split_whitespace()
        .map(|word| {
            let letters = word.to_lowercase();
            let letters = letters.replace(|c: char| !c.is_alphanumeric() && !"_'".contains(c), "");
            (letters, word)
        })
        .filter(|(letters, _)| !letters.is_empty())
        .unzip()
}

fn ends_sentence(word: &str) -> bool {
    word.trim_end_matches(['"', '\'', ')'])
        .ends_with(['.', '!', '?', '…'])
}

fn words(listener: &mut Listener, clips: &[Clip], public: bool) -> Result<()> {
    let recordings: Vec<_> = if public {
        clips.chunks(4).take(12).collect()
    } else {
        clips.chunks(1).collect()
    };
    let (mut all_settled, mut all_missing, mut all_stops, mut short) = (0, 0, 0, 0);
    for clips in recordings {
        let samples: Result<Vec<_>> = clips.iter().map(|clip| clip.read()?.plain()).collect();
        let samples = samples?.join(&vec![0.0; SECOND * 6 / 10][..]);
        let (microphone, mut live) = listener.live(16_000, 1, &settings())?;
        let mut fixed = String::new();
        for sound in samples.chunks(SECOND * 3 / 4) {
            microphone.push(sound)?;
            fixed = live.look(&Cancel::new())?.fixed;
        }
        let finished = live.finish(&Cancel::new())?.text;
        let (settled, fixed) = words_of(&fixed);
        let (heard, finished) = words_of(&finished);
        let same = shared(&settled, &heard);
        let missing = settled.len() - same.len();
        let stops = same
            .iter()
            .filter(|&&(i, j)| ends_sentence(fixed[i]) && !ends_sentence(finished[j]))
            .count();
        println!(
            "{}: settled {}, missing {missing}, false full stops {stops}",
            clips[0].id,
            settled.len()
        );
        all_settled += settled.len();
        all_missing += missing;
        all_stops += stops;
        short += usize::from(settled.len() < 20);
    }
    println!("all: settled {all_settled}, missing {all_missing}, false full stops {all_stops}");
    ensure!(
        all_settled > 0 && all_missing * 100 <= all_settled * 2,
        "more than 2 % of the settled words are missing"
    );
    if public {
        ensure!(short == 0, "a recording settles fewer than 20 words");
    } else {
        ensure!(all_stops <= 8, "more than 8 false full stops");
    }
    Ok(())
}

fn timing(listener: &mut Listener, clip: &Clip) -> Result<()> {
    let samples = clip.read()?.plain()?;
    ensure!(
        samples.len() >= 40 * SECOND,
        "expected 40 s of speech or more"
    );
    let mut looks = Vec::new();
    for _ in 0..10 {
        let (microphone, mut live) = listener.live(16_000, 1, &settings())?;
        microphone.push(&samples[..25 * SECOND])?;
        let start = Instant::now();
        live.look(&Cancel::new())?;
        looks.push(start.elapsed().as_secs_f64());
    }

    let (microphone, mut live) = listener.live(16_000, 1, &settings())?;
    let mut shown = Vec::new();
    for (at, sound) in samples[..40 * SECOND].chunks(SECOND / 2).enumerate() {
        microphone.push(sound)?;
        let start = Instant::now();
        let text = live.look(&Cancel::new())?;
        let end = (at + 1) as f64 / 2.0 + start.elapsed().as_secs_f64();
        shown.push((end, words_of(&format!("{} {}", text.fixed, text.open)).0));
    }
    let heard = live.finish(&Cancel::new())?.words;
    let letters: Vec<_> = heard.iter().map(|w| words_of(&w.text).0.concat()).collect();
    let mut late = vec![None; heard.len()];
    for (end, words) in &shown {
        for (at, _) in shared(&letters, words) {
            late[at].get_or_insert_with(|| end - heard[at].end_ms as f64 / 1000.0);
        }
    }

    let (look, _) = print_times("a look at 25 s of open sound", looks);
    let (_, word) = print_times(
        "a word after it was said",
        late.into_iter().flatten().collect(),
    );
    ensure!(look <= 0.5, "a look takes longer than 0.5 s");
    ensure!(word <= 1.5, "a word shows later than 1.5 s");
    Ok(())
}

/// Print and give back the median and what 9 of 10 stay below.
fn print_times(what: &str, mut seconds: Vec<f64>) -> (f64, f64) {
    seconds.sort_by(f64::total_cmp);
    let at = |tenths: usize| seconds[(seconds.len() - 1) * tenths / 10];
    let (median, most) = (at(5), at(9));
    println!(
        "{what}: median {median:.3} s, 9 of 10 within {most:.3} s, {} measured",
        seconds.len()
    );
    (median, most)
}
