//! Which real words of a piece may be list words: only the model that just heard it can tell.

use std::ops::Range;

use transcribe_cpp::{Token, Transcript, Word as Row};

use super::find::{self, Candidate, Class, SAME_SOUND};
use super::{Entry, Repair};
use crate::words::{joined, printed, rows};
use crate::{Error, Word, sounds};

/// The largest distance for an own word and for a software word.
const OWN_MAX: f32 = 0.20;
const SOFTWARE_MAX: f32 = 0.12;
/// The model was sure of a word with this probability.
const SURE: f32 = 0.95;
/// How far the sound of the list word may trail that of the written words. It belongs to the
/// 4-bit file of Nano.
const SCORE_MARGIN: f32 = 30.0;

/// A repair of words that exist, which their sound allows.
#[derive(Clone)]
pub(crate) struct Allowed {
    /// The number of the last word of the run.
    pub(crate) last: usize,
    /// The words of the run as they were heard: when one reads otherwise now, the repair is off.
    pub(super) heard: Vec<String>,
    /// The first part of the run in its first word, and the last one in its last word.
    pub(super) parts: (usize, usize),
    pub(super) entry: usize,
    pub(super) rank: f64,
}

/// What the model says about one printed word.
struct Sign {
    /// The lowest probability of a token of it.
    p: f32,
    from_ms: i64,
    to_ms: i64,
}

/// Look for the list words that `words`, the last result, may stand for. `score` rates how well
/// spellings fit the sound between two times of that result.
pub(crate) fn allowed(
    list: &Repair,
    result: &Transcript,
    words: &[Word],
    mut score: impl FnMut(i64, i64, &[&str]) -> Result<Vec<f32>, Error>,
) -> Result<Vec<Allowed>, Error> {
    let signs = signs(result);
    let parts = find::parts(words.iter().map(|word| word.text.as_str()));
    let place = |at: usize| {
        let word = parts[at].word;
        (word, at - parts.partition_point(|part| part.word < word))
    };
    let most = max_distance(list.entries.iter().any(|entry| entry.own));
    let mut allowed = Vec::new();
    for candidate in find::candidates(list, &parts, 0, most) {
        let (start, first) = place(candidate.run.start);
        let (last_word, last) = place(candidate.run.end - 1);
        let run = start..last_word + 1;
        let timed: Option<Vec<&Sign>> = signs[run.clone()].iter().map(Option::as_ref).collect();
        let Some(timed) = timed else {
            continue;
        };
        let p = timed.iter().map(|sign| sign.p).fold(1.0, f32::min);
        let entry = &list.entries[candidate.entry];
        let rank = rank(entry.own, &candidate, p, || {
            let spellings = spellings(entry, words, &run);
            if spellings.iter().any(String::is_empty) {
                return Ok(None);
            }
            let spellings: Vec<&str> = spellings.iter().map(String::as_str).collect();
            let sign = |at: Option<usize>| signs.get(at?)?.as_ref();
            let from_ms = sign(run.start.checked_sub(1)).map_or(timed[0].from_ms, |s| s.from_ms);
            let to_ms = sign(Some(run.end)).map_or(timed[timed.len() - 1].to_ms, |s| s.to_ms);
            // Whole frames of 80 ms, with the room before and behind that the engine asks for.
            let scores = score((from_ms / 80 - 1) * 80, (to_ms / 80 + 3) * 80, &spellings)?;
            let [written, split, forms @ ..] = scores.as_slice() else {
                return Ok(None);
            };
            let best = forms.iter().copied().reduce(f32::max);
            Ok(best.map(|best| best - written.max(*split)))
        })?;
        if let Some(rank) = rank {
            let heard = words[run].iter().map(|word| word.text.clone());
            allowed.push(Allowed {
                last: last_word,
                heard: heard.collect(),
                parts: (first, last),
                entry: candidate.entry,
                rank,
            });
        }
    }
    Ok(allowed)
}

/// The run as it was written, the same with its parts apart, and each form of the list word. The
/// words around it stand in all of them, because the span that is scored holds their sound too.
fn spellings(entry: &Entry, words: &[Word], run: &Range<usize>) -> Vec<String> {
    let text = |at: Option<usize>| {
        let word = at.and_then(|at| words.get(at));
        word.map_or("", |word| word.text.as_str())
    };
    let (before, after) = (text(run.start.checked_sub(1)), text(Some(run.end)));
    let written = joined(words[run.clone()].iter().map(|word| word.text.as_str()));
    let split = sounds::parts(&written).join(" ");
    let forms = [&written, &split].into_iter().chain(&entry.forms);
    forms
        .map(|form| {
            let all = [before, form, after];
            let words = all.iter().flat_map(|text| text.split_whitespace());
            // Only these letters have a class in the scores.
            let letters = |word: &str| {
                let word = word.to_lowercase();
                word.replace(|c: char| !c.is_ascii_lowercase(), "")
            };
            let words: Vec<_> = words.map(letters).filter(|word| !word.is_empty()).collect();
            words.join(" ")
        })
        .collect()
}

/// A real word is repaired when the model was unsure of it and its sound fits the list word as
/// well. The lowest rank wins. `score` says how much better the list word fits the sound.
pub(crate) fn rank(
    own: bool,
    candidate: &Candidate,
    p: f32,
    score: impl FnOnce() -> Result<Option<f32>, Error>,
) -> Result<Option<f64>, Error> {
    if candidate.class == Class::Non
        || candidate.shorthand
        || candidate.distance > max_distance(own)
        || p >= SURE
    {
        return Ok(None);
    }
    if candidate.distance < SAME_SOUND {
        return Ok(Some(0.0));
    }
    Ok(score()?
        .filter(|&score| score > -SCORE_MARGIN)
        .map(|score| 1.0 - f64::from(score) / 1000.0))
}

fn max_distance(own: bool) -> f32 {
    if own { OWN_MAX } else { SOFTWARE_MAX }
}

/// The signs of each printed word; none for one that the model did not time.
fn signs(result: &Transcript) -> Vec<Option<Sign>> {
    let places: Vec<_> = printed(&result.text).collect();
    let mut signs: Vec<Option<Sign>> = places.iter().map(|_| None).collect();
    for (span, row) in rows(result) {
        let holds = |place: &Range<usize>| place.start <= span.start && span.end <= place.end;
        let Some(at) = places.iter().position(holds) else {
            continue;
        };
        let sign = signs[at].get_or_insert(Sign {
            p: 1.0,
            from_ms: row.t0_ms,
            to_ms: row.t1_ms,
        });
        sign.p = sign.p.min(confidence(&result.tokens, row).unwrap_or(1.0));
        sign.to_ms = sign.to_ms.max(row.t1_ms);
    }
    signs
}

fn confidence(tokens: &[Token], row: &Row) -> Option<f32> {
    let first = usize::try_from(row.first_token).ok()?;
    let count = usize::try_from(row.n_tokens).ok()?;
    tokens
        .get(first..first.checked_add(count)?)?
        .iter()
        .filter(|token| {
            token
                .text
                .contains(|c: char| c.is_alphanumeric() || c == '_')
        })
        .map(|token| token.p)
        .reduce(f32::min)
}
