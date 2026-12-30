//! Which repairs win, and the words they leave.

use std::ops::Range;

use super::find::{self, Candidate, Class, LONGEST_RUN, Part};
use super::{Allowed, Entry, Repair};
use crate::words::{Written, joined};

/// The largest distance for a word that does not exist.
const UNKNOWN_MAX: f32 = 0.18;

/// A repair that is possible. The lowest rank wins.
#[derive(Clone)]
pub(crate) struct Choice {
    pub(crate) run: Range<usize>,
    pub(crate) entry: usize,
    pub(crate) rank: f64,
}

/// The repaired words that no later word can change. A live call repairs each word once and
/// keeps them from one look to the next.
#[derive(Default)]
pub(crate) struct Settled {
    words: Vec<Written>,
    /// The first heard word that is not in them.
    upto: usize,
}

/// Repair `words`. Those from before the heard word `known` stay as they are whatever comes
/// behind them; gives back the first heard word whose repair can still change.
pub(crate) fn apply(
    list: &Repair,
    words: &mut Vec<Written>,
    allowed: &[Allowed],
    known: usize,
    settled: &mut Settled,
) -> usize {
    let from = words.partition_point(|word| word.last < settled.upto);
    let parts = find::parts(words.iter().map(|word| word.text.as_str()));
    let choices = choices(list, words, &parts, from, allowed);

    let standing = words.partition_point(|word| word.last < known);
    let open = words.get(first_open(&choices, &parts, standing));
    let upto = open.map_or(known, |word| {
        let first = word.origins.first().copied();
        first.unwrap_or(word.last).min(known)
    });

    let mut result = settled.words.clone();
    let mut at = from;
    for choice in one_per_word(pick(choices, parts.len()), &parts) {
        let run = &parts[choice.run];
        let place = run[0].word..run[run.len() - 1].word + 1;
        result.extend_from_slice(&words[at..place.start]);
        at = place.end;
        result.extend(replaced(&list.entries[choice.entry], run, &words[place]));
    }
    result.extend_from_slice(&words[at..]);
    let settles = result[settled.words.len()..].iter();
    let settles = settles.take_while(|word| word.last < upto).cloned();
    settled.words.extend(settles);
    settled.upto = settled.upto.max(upto);
    *words = result;
    upto
}

/// Every repair that is possible from the word `from` on.
fn choices(
    list: &Repair,
    words: &[Written],
    parts: &[Part<'_>],
    from: usize,
    allowed: &[Allowed],
) -> Vec<Choice> {
    let first = parts.partition_point(|part| part.word < from);
    let unknown = find::candidates(list, parts, first, UNKNOWN_MAX).into_iter();
    let unknown = unknown.filter_map(|candidate| {
        Some(Choice {
            rank: unknown_rank(&candidate)?,
            run: candidate.run,
            entry: candidate.entry,
        })
    });
    let real = allowed.iter().filter_map(|one| still(one, parts, words));
    same_letters(list, parts, words, first)
        .chain(unknown)
        .chain(real.filter(|choice| choice.run.start >= first))
        .filter(|choice| written(&parts[choice.run.clone()], words).is_some())
        .collect()
}

/// The first word whose repair a later word can change, when the first `known` words stand. A run
/// that begins in the last two parts can go on in later words. And of the choices that touch one
/// another the best wins, so the ones that touch a run that is open are open too.
fn first_open(choices: &[Choice], parts: &[Part<'_>], known: usize) -> usize {
    let known_parts = parts.partition_point(|part| part.word < known);
    let mut open = parts[..known_parts]
        .get(known_parts.saturating_sub(LONGEST_RUN - 1))
        .map_or(known, |part| part.word);
    while let Some(choice) = choices.iter().find(|choice| {
        parts[choice.run.start].word < open && parts[choice.run.end - 1].word >= open
    }) {
        open = parts[choice.run.start].word;
    }
    open
}

/// The text of a run in its words; none when a mark stands inside it.
fn written(run: &[Part<'_>], words: &[Written]) -> Option<String> {
    let (first, last) = (run.first()?, run.last()?);
    let text = joined(
        words[first.word..=last.word]
            .iter()
            .map(|word| word.text.as_str()),
    );
    let behind = words[last.word].text.len() - last.place.end;
    let text = &text[first.place.start..text.len() - behind];
    let inside = |c: char| c.is_alphanumeric() || " '\u{2019}-._/".contains(c);
    text.chars().all(inside).then(|| text.to_owned())
}

/// The runs that have the letters of a list word, cut or written otherwise.
fn same_letters(
    list: &Repair,
    parts: &[Part<'_>],
    words: &[Written],
    first: usize,
) -> impl Iterator<Item = Choice> {
    find::runs(parts, first).filter_map(move |run| {
        let entry = find::spelled_alike(list, &parts[run.clone()])?;
        let word = &list.entries[entry];
        let capitals_only =
            written(&parts[run.clone()], words)?.to_lowercase() == word.word.to_lowercase();
        // `rust` is an everyday word, and a small list word keeps the capital of its sentence.
        let stays = word.everyday || (parts[run.start].first && !has_capital(&word.word));
        (!(capitals_only && stays)).then_some(Choice {
            run,
            entry,
            rank: 0.0,
        })
    })
}

/// The rank of a word that does not exist, or of another shorthand of the same sound.
pub(crate) fn unknown_rank(candidate: &Candidate) -> Option<f64> {
    let wrong = candidate.class == Class::Non && candidate.distance <= UNKNOWN_MAX;
    (wrong || candidate.shorthand).then_some(f64::from(candidate.distance))
}

/// The choice that a repair allowed by the sound still is, when its words stand together as they
/// were heard.
fn still(allowed: &Allowed, parts: &[Part<'_>], words: &[Written]) -> Option<Choice> {
    let last = words
        .binary_search_by_key(&allowed.last, |word| word.last)
        .ok()?;
    let start = (last + 1).checked_sub(allowed.heard.len())?;
    let now = words[start..=last].iter().map(|word| &word.text);
    if !now.eq(&allowed.heard) {
        return None;
    }
    let part = |word: usize, at: usize| parts.partition_point(|part| part.word < word) + at;
    Some(Choice {
        run: part(start, allowed.parts.0)..part(last, allowed.parts.1) + 1,
        entry: allowed.entry,
        rank: allowed.rank,
    })
}

/// The best choices that share no part. Two list words that fit one run equally well leave it as
/// it is.
pub(crate) fn pick(mut choices: Vec<Choice>, parts: usize) -> Vec<Choice> {
    choices.sort_by(|a, b| {
        let key = |c: &Choice| (std::cmp::Reverse(c.run.len()), c.run.start, c.entry);
        a.rank.total_cmp(&b.rank).then_with(|| key(a).cmp(&key(b)))
    });
    let mut used = vec![false; parts];
    let mut picked = Vec::new();
    for equal in choices.chunk_by(|a, b| a.run == b.run && a.rank.total_cmp(&b.rank).is_eq()) {
        let run = &mut used[equal[0].run.clone()];
        if let [choice] = equal
            && !run.contains(&true)
        {
            picked.push(choice.clone());
            run.fill(true);
        } else if equal.len() > 1 {
            run.fill(true);
        }
    }
    picked
}

/// Leave the best of the choices that change the same word, in the order of the text.
fn one_per_word(picked: Vec<Choice>, parts: &[Part<'_>]) -> Vec<Choice> {
    let ends = |choice: &Choice| {
        let run = &parts[choice.run.clone()];
        (run[0].word, run[run.len() - 1].word)
    };
    let mut chosen: Vec<Choice> = Vec::new();
    for choice in picked {
        let (start, end) = ends(&choice);
        let apart = |other: &Choice| {
            let (first, last) = ends(other);
            last < start || end < first
        };
        if chosen.iter().all(apart) {
            chosen.push(choice);
        }
    }
    chosen.sort_by_key(|choice| choice.run.start);
    chosen
}

fn has_capital(word: &str) -> bool {
    word.contains(char::is_uppercase)
}

/// The list word in place of `words`, with the marks around them. A list word of several words
/// shares their time evenly.
fn replaced(entry: &Entry, run: &[Part<'_>], words: &[Written]) -> Vec<Written> {
    let (first, last) = (&words[0], &words[words.len() - 1]);
    let before = &first.text[..run[0].place.start];
    let behind = &last.text[run[run.len() - 1].place.end..];
    let mut word = entry.word.clone();
    if run[0].first
        && has_capital(&word)
        && let Some((at, c)) = word.char_indices().find(|&(_, c)| c.is_alphabetic())
    {
        word.replace_range(at..at + c.len_utf8(), &c.to_uppercase().to_string());
    }
    let text = format!("{before}{word}{behind}");
    let count = text.split_whitespace().count() as u64;
    let time = last.end_ms.saturating_sub(first.start_ms);
    let origins: Vec<usize> = words.iter().flat_map(|w| w.origins.clone()).collect();
    text.split_whitespace()
        .zip(0..)
        .map(|(text, at)| Written {
            text: text.to_owned(),
            start_ms: first.start_ms + time * at / count,
            end_ms: first.start_ms + time * (at + 1) / count,
            origins: origins.clone(),
            last: last.last,
            hesitation_ms: None,
        })
        .collect()
}
