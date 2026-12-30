use crate::hearing::Pieces;
use crate::rules::{Rules, is_closing_mark};
use crate::words::{Spoken, joined, letters};
use crate::{LiveText, Word, repair};

/// Two looks that hear a word less than this apart heard the same one.
const SAME_PLACE_MS: u64 = 400;
/// A word so near to the end of the sound can still be going on.
const UNFINISHED_MS: u64 = 500;
/// Nano ends a sentence where the sound ends, so a word settles once two more are known.
const KNOWN_BEHIND: usize = 2;

/// The words of a live call, as they were heard and as they are written.
pub(super) struct LiveWords {
    rules: Rules,
    /// Heard words that stood still. They never change.
    pub(super) settled: Spoken,
    /// The ones behind them in the last look that asked the model.
    open: Spoken,
    /// All words of that look.
    before: Option<Vec<Word>>,
    repaired: repair::Settled,
    /// The first heard word whose written word is not in `fixed`.
    pub(super) boundary: usize,
    fixed: String,
    rest: String,
}

impl LiveWords {
    pub(super) fn new(rules: Rules) -> Self {
        Self {
            rules,
            settled: Spoken::default(),
            open: Spoken::default(),
            before: None,
            repaired: repair::Settled::default(),
            boundary: 0,
            fixed: String::new(),
            rest: String::new(),
        }
    }

    pub(super) fn forget(&mut self) {
        *self = Self::new(self.rules.clone());
    }

    /// Take in what a look heard in sound that ended at `end_ms`. Tells whether the look before
    /// heard the same.
    pub(super) fn hear(&mut self, pieces: Pieces, end_ms: u64) -> bool {
        let mut look = pieces.spoken;
        let before = self.before.replace(look.words.clone());
        let same = before.as_ref().is_some_and(|before| {
            before.len() == look.words.len()
                && holds_all(before, &look.words)
                && holds_all(&look.words, before)
        });
        let before = before.unwrap_or_default();

        let mut known = self.settled_among(&look.words);
        let mut fresh = look.split_off(known);
        if let Some(last) = self.settled.words.last()
            && let Some(word) = fresh.words.first()
            && last.start_ms < last.end_ms
            && word.start_ms < last.start_ms.midpoint(last.end_ms)
        {
            // A word of this look that begins where a settled one stands and ends after it
            // belongs to the settled one, not beside it.
            fresh = fresh.split_off(1);
            known += 1;
        }
        let stand = if pieces.last_cut > 0 {
            // The model never hears the pieces before the last one again.
            pieces.last_word.saturating_sub(known)
        } else {
            let stood = fresh
                .words
                .iter()
                .take_while(|word| word.end_ms + UNFINISHED_MS <= end_ms && holds(&before, word));
            stood.count().saturating_sub(KNOWN_BEHIND)
        };
        self.open = fresh.split_off(stand);
        self.settled.append(fresh);
        self.open = self.open.split_off(self.settled_among(&self.open.words));
        self.write();
        same
    }

    /// How many of `words` lie before the end of the settled ones, by their middle.
    fn settled_among(&self, words: &[Word]) -> usize {
        let Some(last) = self.settled.words.last() else {
            return 0;
        };
        let end = last.end_ms;
        let at_edge = |word: &Word| word.start_ms == word.end_ms && word.end_ms == end;
        let mut known = words.partition_point(|word| word.start_ms + word.end_ms <= 2 * end);
        // A word of no length at the edge stands after a longer settled word, not on it.
        let at_end = words[..known]
            .iter()
            .rev()
            .take_while(|word| at_edge(word))
            .count();
        let settled = self
            .settled
            .words
            .iter()
            .rev()
            .take_while(|word| at_edge(word))
            .count();
        known -= at_end.saturating_sub(settled);
        known
    }

    /// Write all words again, and add to the fixed text what the boundary passed.
    fn write(&mut self) {
        let mut spoken = self.settled.clone();
        let settled = spoken.words.len();
        spoken.append(self.open.clone());
        let (words, boundary) = self.rules.write(&spoken, settled, &mut self.repaired);
        let boundary = boundary.max(self.boundary);
        let from = words.partition_point(|word| word.last < self.boundary);
        let to = words.partition_point(|word| word.last < boundary);
        self.boundary = boundary;
        for word in &words[from..to] {
            if !self.fixed.is_empty() {
                self.fixed.push(' ');
            }
            self.fixed.push_str(&word.text);
        }
        self.rest = joined(words[to..].iter().map(|word| word.text.as_str()));
    }

    /// The text, with dots at its end when somebody wrote a word and pauses now.
    pub(super) fn text(&self, speech: bool, dots: bool) -> LiveText {
        let empty = self.fixed.is_empty() && self.rest.is_empty();
        LiveText {
            fixed: self.fixed.clone(),
            open: if dots && !empty {
                with_dots(&self.rest)
            } else {
                self.rest.clone()
            },
            speech,
        }
    }
}

fn holds(words: &[Word], one: &Word) -> bool {
    words.iter().any(|word| {
        word.start_ms.abs_diff(one.start_ms) < SAME_PLACE_MS
            && letters(&word.text) == letters(&one.text)
    })
}

fn holds_all(words: &[Word], all: &[Word]) -> bool {
    all.iter().all(|word| holds(words, word))
}

fn with_dots(text: &str) -> String {
    let body = text.trim_end_matches(is_closing_mark);
    let words = body.trim_end_matches(['.', ',', ';', ':', '\u{2026}']);
    if words.len() == body.len() {
        format!("{text}...")
    } else {
        format!("{words}...{}", &text[body.len()..])
    }
}

#[cfg(test)]
pub(super) mod tests;
