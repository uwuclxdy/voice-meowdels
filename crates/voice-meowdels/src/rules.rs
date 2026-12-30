//! From the words that the model heard to the written text.

use std::ops::Range;

use crate::words::{Spoken, Written};
use crate::{RemoveUh, Settings, WordList, punctuation, repair};

mod fillers;
mod fixed;
mod quotes;
mod stutters;

pub(crate) use fillers::{is_closing_mark, is_filler};

/// The rules that the settings switch on for a model. Only the last one is for other languages
/// than English.
#[derive(Clone)]
pub(crate) struct Rules {
    fillers: Option<RemoveUh>,
    stutters: bool,
    list: Option<WordList>,
    quotes: bool,
    no_punctuation: bool,
}

impl Rules {
    /// A model with a `clean_style` leaves the hesitations out itself.
    pub(crate) fn new(settings: &Settings, clean_style: bool) -> Self {
        let english = settings.is_english();
        let remove = settings.remove_uh;
        let fillers =
            english && (remove == RemoveUh::Short || remove == RemoveUh::All && !clean_style);
        Self {
            fillers: fillers.then_some(remove),
            stutters: english && settings.remove_stutters,
            list: settings.repair.clone().filter(|_| english),
            quotes: english && settings.spoken_quotes,
            no_punctuation: !settings.punctuation,
        }
    }

    /// Write `spoken`. Beside the text it gives the first of the `settled` heard words that is not
    /// fixed: what was made of the words before it stays, whatever is heard behind them.
    ///
    /// `repaired` keeps what a call finished with from one look to the next; `spoken` begins with
    /// the same settled words each time.
    pub(crate) fn write(
        &self,
        spoken: &Spoken,
        settled: usize,
        repaired: &mut repair::Settled,
    ) -> (Vec<Written>, usize) {
        let heard = &spoken.words[..settled];
        let mut words = Written::all(&spoken.words);
        let mut fixed = settled;
        if let Some(remove) = self.fillers {
            fillers::remove_fillers(&mut words, remove);
        }
        if self.stutters {
            apply_stutters(&mut words);
            fixed = fixed::by_stutters(heard);
        }
        if let Some(list) = &self.list {
            let known = if self.fillers.is_some() {
                fixed.min(fixed::by_marks(&words, settled))
            } else {
                fixed
            };
            let allowed = &spoken.allowed;
            let open = repair::apply(list.repair(), &mut words, allowed, known, repaired);
            fixed = fixed.min(open);
        }
        if self.quotes {
            apply_quotes(&mut words);
        }
        if self.no_punctuation {
            punctuation::remove(&mut words);
        }
        let quote = if self.quotes {
            fixed::by_open_quote(heard)
        } else {
            None
        };
        // An open quote holds back all that a mark can change.
        fixed = fixed.min(match quote {
            Some(quote) => quote,
            None if self.quotes || self.fillers.is_some() => fixed::by_marks(&words, settled),
            None => fixed,
        });
        (words, fixed)
    }
}

fn apply_stutters(words: &mut Vec<Written>) {
    rewrite(words, |text| {
        let sources = stutters::sources(text).into_iter().map(Some).collect();
        (stutters::stutters(text), sources)
    });
}

fn apply_quotes(words: &mut Vec<Written>) {
    rewrite(words, quotes::spoken_quotes_with_sources);
}

// A rule rewrites the whole text. Its source list ties every output character to the
// input character it came from, so each output word takes the times of the input words
// that supplied its letters or digits, in order, and is made from their heard words.
fn rewrite(words: &mut Vec<Written>, rule: impl FnOnce(&str) -> (String, Vec<Option<usize>>)) {
    let (text, spans) = join(words.iter().map(|word| word.text.as_str()));
    let (output, sources) = rule(&text);
    let output: Vec<char> = output.chars().collect();
    debug_assert_eq!(output.len(), sources.len());
    let mut result = Vec::with_capacity(words.len());
    let mut untimed = Vec::new();
    let mut last = 0;
    let mut from = 0;
    for piece in output.split(|&c| c == ' ') {
        let sources = &sources[from..from + piece.len()];
        from += piece.len() + 1;
        if piece.is_empty() {
            continue;
        }
        let mut spoken: Vec<usize> = Vec::new();
        let mut touched: Vec<usize> = Vec::new();
        for (c, source) in piece.iter().zip(sources) {
            let Some(index) = source.and_then(|source| input_word(&spans, source)) else {
                continue;
            };
            if c.is_alphanumeric() && !spoken.contains(&index) {
                spoken.push(index);
            }
            if !touched.contains(&index) {
                touched.push(index);
            }
        }
        let of = |indices: &[usize]| indices.iter().map(|&index| &words[index]).collect();
        let made_from: Vec<&Written> = of(&touched);
        last = made_from.iter().map(|w| w.last).max().unwrap_or(last);
        let voiced: Vec<&Written> = of(&spoken);
        let timed = if voiced.is_empty() {
            &made_from
        } else {
            &voiced
        };
        let start_ms = timed.iter().map(|word| word.start_ms).min();
        let end_ms = timed.iter().map(|word| word.end_ms).max();
        if start_ms.is_none() {
            untimed.push(result.len());
        }
        result.push(Written {
            text: piece.iter().collect(),
            start_ms: start_ms.unwrap_or_default(),
            end_ms: end_ms.unwrap_or_default(),
            origins: voiced.iter().flat_map(|w| w.origins.clone()).collect(),
            last,
            hesitation_ms: None,
        });
    }
    let mut previous = 0;
    for at in 0..result.len() {
        if untimed.contains(&at) {
            let next = (at + 1..result.len()).find(|later| !untimed.contains(later));
            let next = next.map_or(previous, |later| result[later].start_ms);
            let middle = previous.midpoint(next.max(previous));
            (result[at].start_ms, result[at].end_ms) = (middle, middle);
        }
        let word = &mut result[at];
        word.start_ms = word.start_ms.max(previous);
        word.end_ms = word.end_ms.max(word.start_ms);
        previous = word.end_ms;
    }
    *words = result;
}

/// The words with single spaces between them, and the characters of each.
fn join<'a>(words: impl Iterator<Item = &'a str>) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut spans = Vec::new();
    let mut at = 0;
    for word in words {
        if !spans.is_empty() {
            text.push(' ');
            at += 1;
        }
        let start = at;
        text.push_str(word);
        at += word.chars().count();
        spans.push(start..at);
    }
    (text, spans)
}

fn input_word(spans: &[Range<usize>], source: usize) -> Option<usize> {
    let index = spans.partition_point(|span| span.end <= source);
    let span = spans.get(index)?;
    span.contains(&source).then_some(index)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
use tests::{check_rule, check_times};
