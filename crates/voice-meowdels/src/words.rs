use std::ops::Range;

use transcribe_cpp::{Transcript, Word as Row};

use crate::audio::Recording;
use crate::rules::is_filler;
use crate::stretches::SECOND;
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
    pub(crate) hesitation_ms: Option<u64>,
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
                hesitation_ms: word.hesitation_ms,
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
            hesitation_ms: word.hesitation_ms,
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
        .map(|(span, row)| (span, row.t0_ms, row.t1_ms, time(row.t0_ms), time(row.t1_ms)))
        .peekable();
    let piece_end = (piece.len() / 16) as i64;
    let (mut previous, mut words, mut clocks) = ((time(0), 0), Vec::new(), Vec::new());
    for place in printed(&result.text) {
        let (mut first, mut last): (Option<(u64, i64)>, _) = (None, previous);
        while let Some((span, t0, t1, from, to)) = spans.peek()
            && span.start < place.end
        {
            first.get_or_insert_with(|| ((*from).max(previous.0), (*t0).max(previous.1)));
            last = (last.0.max(*to), last.1.max(*t1));
            if span.end > place.end {
                break;
            }
            spans.next();
        }
        let start = first.unwrap_or_else(|| {
            let next = spans.peek().map_or_else(
                || (recording.time_ms(piece.end), piece_end),
                |(_, t0, _, from, _)| (*from, *t0),
            );
            (
                previous.0.midpoint(next.0.max(previous.0)),
                previous.1.midpoint(next.1.max(previous.1)),
            )
        });
        previous = (last.0.max(start.0), last.1.max(start.1));
        words.push(Word {
            text: result.text[place].to_owned(),
            start_ms: start.0,
            end_ms: previous.0,
            hesitation_ms: None,
        });
        clocks.push((start.1, previous.1));
    }
    if words.iter().any(|word| is_filler(&word.text)) {
        let db = loudness(&recording.samples[piece]);
        for (n, word) in words.iter_mut().enumerate() {
            if is_filler(&word.text) {
                let (start, end) = clocks[n];
                let before = if n == 0 { 0 } else { clocks[n - 1].1 };
                let behind = clocks.get(n + 1).map(|&(start, _)| start);
                word.hesitation_ms = Some(span_ms(&db, start, end, before, behind));
            }
        }
    }
    words
}

fn loudness(x: &[f32]) -> Vec<f64> {
    let (hop, win) = (SECOND / 100, SECOND / 40);
    (0..x.len().saturating_sub(win) / hop + 1)
        .map(|i| {
            let f = &x[i * hop..(i * hop + win).min(x.len())];
            let p: f64 = f.iter().map(|&s| f64::from(s).powi(2)).sum();
            10.0 * (p / f.len().max(1) as f64 + 1e-10).log10()
        })
        .collect()
}

fn span_ms(db: &[f64], start: i64, end: i64, before: i64, behind: Option<i64>) -> u64 {
    let frame = |ms: i64| usize::try_from(ms / 10).unwrap_or(0);
    let len = db.len();
    let a = frame(start).min(len - 1);
    let b = frame(end).max(a + 1).min(len);
    let low = frame(before).min(a);
    let high = behind.map_or(len, |ms| frame(ms).clamp(b, len));
    let peak = (a..b).fold(a, |p, i| if db[i] > db[p] { i } else { p });
    let mut sorted = db.to_vec();
    sorted.sort_unstable_by(f64::total_cmp);
    let at = 0.1 * (sorted.len() - 1) as f64;
    let tenth = at.floor() as usize;
    let next = (tenth + 1).min(sorted.len() - 1);
    let noise = (at - tenth as f64).mul_add(sorted[next] - sorted[tenth], sorted[tenth]);
    let loud = (db[peak] - 15.0).max((noise + 8.0).min(db[peak] - 6.0));
    let louds: Vec<usize> = (low..high).filter(|&i| db[i] >= loud).collect();
    let at = louds.iter().position(|&i| i == peak).expect("peak is loud");
    let (mut from, mut to) = (at, at);
    while from > 0 && louds[from] - louds[from - 1] <= 7 {
        from -= 1;
    }
    while to + 1 < louds.len() && louds[to + 1] - louds[to] <= 7 {
        to += 1;
    }
    (louds[to] + 1 - louds[from]) as u64 * 10
}
