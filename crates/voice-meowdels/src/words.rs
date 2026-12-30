use std::ops::Range;

use transcribe_cpp::{Transcript, Word as Row};

use crate::audio::Recording;
use crate::{Word, repair};

/// Words as the model wrote them, with the repairs of real words that their sound allows.
#[derive(Clone, Default)]
pub(crate) struct Spoken {
    pub(crate) words: Vec<Word>,
    pub(crate) allowed: Vec<repair::Allowed>,
}

impl Spoken {
    pub(crate) fn append(&mut self, mut later: Self) {
        for allowed in &mut later.allowed {
            allowed.last += self.words.len();
        }
        self.words.append(&mut later.words);
        self.allowed.append(&mut later.allowed);
    }

    /// Keep the first `at` words and give back the rest. A repair goes with its last word.
    pub(crate) fn split_off(&mut self, at: usize) -> Self {
        let words = self.words.split_off(at);
        let (mut later, kept): (Vec<_>, _) = std::mem::take(&mut self.allowed)
            .into_iter()
            .partition(|allowed| allowed.last >= at);
        self.allowed = kept;
        for allowed in &mut later {
            allowed.last -= at;
        }
        Self {
            words,
            allowed: later,
        }
    }
}

/// A word on its way through the rules. It knows the heard words it was made from by their number.
#[derive(Clone, Debug)]
pub(crate) struct Written {
    pub(crate) text: String,
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
    /// The heard words whose letters stand in it.
    pub(crate) origins: Vec<usize>,
    /// The last heard word that had a part in it, which can be one that gave it only a mark.
    pub(crate) last: usize,
}

impl Written {
    pub(crate) fn all(heard: &[Word]) -> Vec<Self> {
        heard
            .iter()
            .enumerate()
            .map(|(at, word)| Self {
                text: word.text.clone(),
                start_ms: word.start_ms,
                end_ms: word.end_ms,
                origins: vec![at],
                last: at,
            })
            .collect()
    }
}

impl From<Written> for Word {
    fn from(word: Written) -> Self {
        Self {
            text: word.text,
            start_ms: word.start_ms,
            end_ms: word.end_ms,
        }
    }
}

pub(crate) fn joined<'a>(texts: impl IntoIterator<Item = &'a str>) -> String {
    texts.into_iter().collect::<Vec<_>>().join(" ")
}

/// A word without marks and capitals, to compare what two looks heard.
pub(crate) fn letters(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|&c| c.is_alphanumeric() || c == '_' || c == '\'')
        .collect()
}

/// The place in the text of each word that spaces set apart.
pub(crate) fn printed(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut offset = 0;
    text.split_whitespace().map(move |word| {
        let start = offset
            + text[offset..]
                .find(word)
                .expect("word comes from the remaining text");
        offset = start + word.len();
        start..offset
    })
}

// Nano skips untimed punctuation and can time several parts of a single printed word.
// Locate those parts in the text, never rebuild the text from the timing rows.
pub(crate) fn rows(result: &Transcript) -> impl Iterator<Item = (Range<usize>, &Row)> {
    let mut cursor = 0;
    result.words.iter().filter_map(move |row| {
        let text = row.text.trim();
        if text.is_empty() || row.t0_ms < 0 || row.t1_ms < row.t0_ms {
            return None;
        }
        let start = cursor + result.text[cursor..].find(text)?;
        cursor = start + text.len();
        Some((start..cursor, row))
    })
}

pub(crate) fn timed(result: &Transcript, recording: &Recording, piece: Range<usize>) -> Vec<Word> {
    let time = |ms: i64| {
        let offset = usize::try_from(ms).unwrap_or(0).saturating_mul(16);
        recording.time_ms(piece.start + offset.min(piece.len()))
    };
    let mut spans = rows(result)
        .map(|(span, row)| (span, time(row.t0_ms), time(row.t1_ms)))
        .peekable();
    let mut previous = time(0);
    let mut words = Vec::new();
    for place in printed(&result.text) {
        let mut first = None;
        let mut last = previous;
        while let Some((span, from, to)) = spans.peek()
            && span.start < place.end
        {
            first.get_or_insert_with(|| (*from).max(previous));
            last = last.max(*to);
            if span.end > place.end {
                break;
            }
            spans.next();
        }
        let start_ms = first.unwrap_or_else(|| {
            let next = spans
                .peek()
                .map_or_else(|| recording.time_ms(piece.end), |(_, from, _)| *from);
            previous.midpoint(next.max(previous))
        });
        previous = last.max(start_ms);
        words.push(Word {
            text: result.text[place].to_owned(),
            start_ms,
            end_ms: previous,
        });
    }
    words
}
