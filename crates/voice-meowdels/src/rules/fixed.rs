//! Up to which heard word the written text stays, whatever is said next.
//!
//! Each function takes the settled words and gives the first one that its rule can still
//! change, or whose written word it can.

use super::fillers::is_filler;
use super::{join, quotes};
use crate::Word;
use crate::words::{Written, letters};

/// A start of 8 words can be said again with 2 more, with a word on each side of both.
const LONGEST_STUTTER: usize = 20;
/// A quotation that is not closed after so many words was none.
const LONGEST_QUOTE: usize = 50;

pub(super) fn by_stutters(settled: &[Word]) -> usize {
    let start = settled
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, word)| !is_filler(&word.text))
        .nth(LONGEST_STUTTER - 1)
        .map_or(0, |(at, _)| at);
    // A single word can be said any number of times.
    let last = settled.last().map(|word| letters(&word.text));
    let same = settled
        .iter()
        .rev()
        .take_while(|word| Some(letters(&word.text)) == last)
        .count();
    if same > 1 && last.is_some_and(|word| !word.is_empty()) {
        start.min(settled.len() - same)
    } else {
        start
    }
}

/// The last two settled words that the rules keep: a closing word or a hesitation changes the
/// marks of the word before it, and `end` can become `end quote`.
pub(super) fn by_marks(written: &[Written], settled: usize) -> usize {
    let mut kept: Vec<usize> = written
        .iter()
        .flat_map(|word| &word.origins)
        .copied()
        .filter(|&origin| origin < settled)
        .collect();
    kept.sort_unstable();
    kept.dedup();
    kept.iter().rev().nth(1).copied().unwrap_or(0)
}

/// The opening command that waits for its closing word.
pub(super) fn by_open_quote(settled: &[Word]) -> Option<usize> {
    let mut from = 0;
    loop {
        let (text, spans) = join(settled[from..].iter().map(|word| word.text.as_str()));
        let command = quotes::waiting(&text)?;
        let at = from + spans.iter().position(|span| span.contains(&command))?;
        if settled.len() - (at + 1) < LONGEST_QUOTE {
            return Some(at);
        }
        from = at + 1;
    }
}
