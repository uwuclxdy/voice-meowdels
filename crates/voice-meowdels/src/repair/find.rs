//! Which list words sound like the written ones.

use std::ops::Range;
use std::sync::LazyLock;

use super::Repair;
use crate::sounds::{self, Sounds, together};

/// Small words that a run of several words neither begins nor ends with.
const EDGE: &[&str] = &[
    "the", "a", "an", "of", "to", "in", "and", "is", "it", "i", "uh", "um", "if", "for", "on",
    "that", "this", "at", "or", "as", "be", "by", "was", "are", "he", "she", "we", "you", "they",
    "so", "but", "with", "from", "its",
];

/// What may stand behind a list word that is used in a sentence, as in `mutexes`.
const ENDINGS: &[&str] = &[
    "ed", "med", "ted", "ped", "s", "es", "ing", "er", "ers", "ting",
];

/// The longest run of parts that one list word replaces.
pub(super) const LONGEST_RUN: usize = 3;

/// The distance at which two words sound the same.
pub(super) const SAME_SOUND: f32 = 0.02;

/// A part of a written word between the signs `-`, `.`, `_` and `/`, without marks at its edges.
pub(crate) struct Part<'a> {
    pub(super) core: &'a str,
    pub(super) norm: String,
    /// Whether it begins a sentence.
    pub(super) first: bool,
    /// The number of its word, and its place in it.
    pub(super) word: usize,
    pub(super) place: Range<usize>,
}

/// Whether the words of a run exist: a wrong word is often none.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    /// One of them does not.
    Non,
    /// One word, known as a name, a compound or a shorthand.
    Rare,
    Real,
}

/// A list word that a run of parts may stand for.
pub(crate) struct Candidate {
    pub(crate) run: Range<usize>,
    pub(crate) entry: usize,
    pub(crate) distance: f32,
    pub(crate) class: Class,
    /// Whether the run is another shorthand of the same sound, as `YML` for `YAML`.
    pub(crate) shorthand: bool,
}

/// A letter, digit or combining mark that belongs to the letter before it.
fn in_word(c: char) -> bool {
    c.is_alphanumeric()
        || matches!(
            u32::from(c),
            0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F
        )
}

pub(crate) fn parts<'a>(texts: impl IntoIterator<Item = &'a str>) -> Vec<Part<'a>> {
    let mut parts = Vec::new();
    let mut first = true;
    for (word, text) in texts.into_iter().enumerate() {
        let bytes = text.as_bytes();
        let cuts = (1..bytes.len().saturating_sub(1)).filter(|&at| {
            matches!(bytes[at], b'-' | b'.' | b'_' | b'/')
                && bytes[at - 1].is_ascii_alphanumeric()
                && bytes[at + 1].is_ascii_alphabetic()
        });
        let mut from = 0;
        for end in cuts.chain([bytes.len()]) {
            let part = &text[from..end];
            let marks_before = part.find(in_word);
            if let Some(start) = marks_before {
                let core = part[start..].trim_end_matches(|c: char| !in_word(c));
                let start = from + start;
                parts.push(Part {
                    core,
                    norm: sounds::norm(core),
                    first,
                    word,
                    place: start..start + core.len(),
                });
                first = part
                    .trim_end_matches(['"', '\'', ')'])
                    .ends_with(['.', '?', '!', ':']);
            } else {
                first |= part.ends_with(['.', '?', '!']);
            }
            from = end + 1;
        }
    }
    parts
}

/// The runs from part `from` on that one list word can replace: inside a sentence, without a
/// digit, and without a small word at either end of several.
pub(super) fn runs(parts: &[Part<'_>], from: usize) -> impl Iterator<Item = Range<usize>> {
    let small = |at: usize| EDGE.contains(&parts[at].norm.as_str());
    (from..parts.len()).flat_map(move |start| {
        (start..parts.len().min(start + LONGEST_RUN))
            .take_while(move |&last| {
                !parts[last].core.contains(char::is_numeric)
                    && (last == start || !parts[last].first)
            })
            .filter(move |&last| last == start || !(small(start) || small(last)))
            .map(move |last| start..last + 1)
    })
}

/// The list word that is spelled like a run, cut otherwise or not.
pub(super) fn spelled_alike(list: &Repair, run: &[Part<'_>]) -> Option<usize> {
    let norm: String = run.iter().map(|part| part.norm.as_str()).collect();
    list.spelled.get(&norm).copied()
}

/// Which parts from `from` on belong to a list word already, also to one with an ending.
fn taken(list: &Repair, parts: &[Part<'_>], from: usize) -> Vec<bool> {
    let mut taken = vec![false; parts.len()];
    for start in from.saturating_sub(LONGEST_RUN - 1)..parts.len() {
        let mut norm = String::new();
        for last in start..parts.len().min(start + LONGEST_RUN) {
            norm.push_str(&parts[last].norm);
            let known = |norm: &str| list.spelled.contains_key(norm);
            if known(&norm) || norm.strip_suffix('s').is_some_and(known) {
                taken[start..=last].fill(true);
            }
        }
        taken[start] |= ENDINGS.iter().any(|ending| {
            let base = parts[start].norm.strip_suffix(ending);
            base.is_some_and(|base| base.len() > 3 && list.spelled.contains_key(base))
        });
    }
    taken
}

/// Words that exist although the dictionary lacks them: lower case, sorted.
static EXISTING: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut words: Vec<String> = include_str!("../existing.txt")
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    words.sort_unstable();
    words
});

/// Whether a word the dictionary lacks stands in `existing.txt`, whatever its capitals.
fn listed(word: &str) -> bool {
    EXISTING.binary_search(&word.to_lowercase()).is_ok()
}

/// Whether a word the dictionary lacks is an existing word with an ending (`mutates`, `grayed`,
/// `caching`, `stubbed`). Three letters or fewer as a base prove nothing (`teds`); names do not.
fn inflected(sounds: &Sounds, word: &str) -> bool {
    let low = word.to_lowercase();
    let known = |base: &str| base.len() > 3 && (sounds.level(base).is_some() || listed(base));
    ["s", "es", "d", "ed", "ing"].iter().any(|ending| {
        low.strip_suffix(ending).is_some_and(|base| {
            let bytes = base.as_bytes();
            let doubled = base.is_ascii()
                && bytes.len() > 1
                && bytes[bytes.len() - 1] == bytes[bytes.len() - 2];
            known(base)
                || known(&format!("{base}e"))
                || (doubled && known(&base[..base.len() - 1]))
                || (base.ends_with('i') && known(&format!("{}y", &base[..base.len() - 1])))
        })
    })
}

/// The level of a word that exists; 5 is a rare one.
pub(super) fn level(sounds: &Sounds, word: &str) -> Option<u8> {
    const RARE: Option<u8> = Some(5);
    let len = word.chars().count();
    if len == 1 {
        return Some(1);
    }
    if word.contains(char::is_numeric) {
        return RARE;
    }
    let base = || {
        word.strip_suffix("'s")
            .or_else(|| word.strip_suffix("\u{2019}s"))
    };
    let known = |word: &str| sounds.known(word).is_some() || listed(word);
    let common = |word: &str| matches!(sounds.level(word), Some(1..=2));
    sounds.known(word).or_else(|| {
        if listed(word) {
            return RARE;
        }
        let parts = sounds::parts(word);
        let low: String = word
            .to_lowercase()
            .chars()
            .filter(char::is_ascii_lowercase)
            .collect();
        let capitals = word.contains(char::is_uppercase) && !word.contains(char::is_lowercase);
        let exists = base().is_some_and(known)
            || inflected(sounds, word)
            || (parts.len() > 1 && parts.iter().all(|part| part.len() > 1 && known(part)))
            || (4..low.len().saturating_sub(3)).any(|at| common(&low[..at]) && common(&low[at..]))
            || (capitals && len <= 4);
        if exists { RARE } else { None }
    })
}

fn class_of(sounds: &Sounds, run: &[Part<'_>]) -> Class {
    let levels: Option<Vec<u8>> = run.iter().map(|part| level(sounds, part.core)).collect();
    match levels.as_deref() {
        None => Class::Non,
        Some([5]) => Class::Rare,
        Some(_) => Class::Real,
    }
}

/// The list words at most `most` away from a run of the parts from `from` on, the nearest first.
pub(crate) fn candidates(
    list: &Repair,
    parts: &[Part<'_>],
    from: usize,
    most: f32,
) -> Vec<Candidate> {
    let sounds = &list.sounds;
    let nearest = |said: &[Vec<u8>], listed: &[Vec<u8>]| {
        let pairs = said.iter().flat_map(|a| listed.iter().map(move |b| (a, b)));
        pairs
            .filter(|(a, b)| {
                // Each sound that one has more costs 0.5 or more.
                0.5 * a.len().abs_diff(b.len()) as f32 <= most * a.len().max(b.len()) as f32
            })
            .map(|(a, b)| sounds.distance(a, b))
            .filter(|&distance| distance <= most)
            .reduce(f32::min)
    };
    let taken = taken(list, parts, from);
    let said: Vec<_> = parts[from..]
        .iter()
        .map(|part| sounds.readings(part.core))
        .collect();
    let mut found = Vec::new();
    for run in runs(parts, from) {
        if taken[run.clone()].contains(&true) {
            continue;
        }
        let ways = said[run.start - from..run.end - from]
            .iter()
            .fold(vec![Vec::new()], |ways, next| together(&ways, next, 8));
        let mut class = None;
        for (entry, word) in list.entries.iter().enumerate() {
            let Some(mut distance) = nearest(&ways, &word.reads) else {
                continue;
            };
            let class = *class.get_or_insert_with(|| class_of(sounds, &parts[run.clone()]));
            if class != Class::Non {
                // A word that exists has to sound as the person says theirs.
                let Some(said_like) = nearest(&ways, &word.said) else {
                    continue;
                };
                distance = said_like;
            }
            let distance = ((f64::from(distance) * 10_000.0).round() / 10_000.0) as f32;
            let norm = &parts[run.start].norm;
            found.push(Candidate {
                run: run.clone(),
                entry,
                distance,
                class,
                shorthand: class == Class::Rare
                    && distance < SAME_SOUND
                    && sounds.level(norm).is_none()
                    && sounds.has_name(norm),
            });
        }
    }
    found.sort_by(|a, b| {
        let key = |c: &Candidate| (c.run.len(), c.run.start, c.entry);
        a.distance.total_cmp(&b.distance).then(key(a).cmp(&key(b)))
    });
    found
}
