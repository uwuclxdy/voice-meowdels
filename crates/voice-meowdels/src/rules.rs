use std::ops::Range;

use crate::{Settings, Word};

mod quotes;
mod stutters;

/// Applies the enabled English rules in order: stutters, then spoken quotes.
pub(crate) fn apply(words: &mut Vec<Word>, settings: &Settings) {
    if settings.remove_stutters {
        apply_stutters(words);
    }
    if settings.spoken_quotes {
        apply_quotes(words);
    }
}

fn apply_stutters(words: &mut Vec<Word>) {
    rewrite(words, |text| {
        let output = stutters::stutters(text);
        let sources = stutters::sources(text).into_iter().map(Some).collect();
        (output, sources)
    });
}

fn apply_quotes(words: &mut Vec<Word>) {
    rewrite(words, quotes::spoken_quotes_with_sources);
}

struct Piece {
    text: String,
    span: Option<(u64, u64)>,
}

// A rule rewrites the whole text. Its source list ties every output character to the
// input character it came from, so each output word takes the times of the input words
// that supplied its letters or digits, in order.
fn rewrite(words: &mut Vec<Word>, rule: impl FnOnce(&str) -> (String, Vec<Option<usize>>)) {
    let (text, spans) = join(words);
    let (output, sources) = rule(&text);
    let output_chars: Vec<char> = output.chars().collect();
    debug_assert_eq!(output_chars.len(), sources.len());
    let mut pieces = Vec::new();
    if !output.is_empty() {
        let mut start = 0;
        for end in 0..=output_chars.len() {
            if end < output_chars.len() && output_chars[end] != ' ' {
                continue;
            }
            if start == end {
                start = end + 1;
                continue;
            }
            let mut spoken = Vec::new();
            let mut touched = Vec::new();
            for (offset, source) in sources[start..end].iter().enumerate() {
                let Some(source) = *source else { continue };
                let Some(index) = input_word(&spans, source) else {
                    continue;
                };
                let ch = output_chars[start + offset];
                if ch.is_alphanumeric() && !spoken.contains(&index) {
                    spoken.push(index);
                }
                if !touched.contains(&index) {
                    touched.push(index);
                }
            }
            let chosen = if spoken.is_empty() { touched } else { spoken };
            let span = if chosen.is_empty() {
                None
            } else {
                let first = chosen
                    .iter()
                    .map(|&index| words[index].start_ms)
                    .min()
                    .unwrap_or_default();
                let last = chosen
                    .iter()
                    .map(|&index| words[index].end_ms)
                    .max()
                    .unwrap_or(first);
                Some((first, last))
            };
            pieces.push(Piece {
                text: output_chars[start..end].iter().copied().collect(),
                span,
            });
            start = end + 1;
        }
    }
    let mut result = Vec::with_capacity(pieces.len());
    let mut previous = 0;
    for (i, piece) in pieces.iter().enumerate() {
        let (start_ms, end_ms) = if let Some((start, end)) = piece.span {
            let start = start.max(previous);
            let end = end.max(start);
            previous = end;
            (start, end)
        } else {
            let next = pieces[i + 1..]
                .iter()
                .find_map(|later| later.span.map(|(start, _)| start))
                .unwrap_or(previous);
            let at = previous.midpoint(next.max(previous));
            previous = at;
            (at, at)
        };
        result.push(Word {
            text: piece.text.clone(),
            start_ms,
            end_ms,
        });
    }
    *words = result;
}

fn join(words: &[Word]) -> (String, Vec<Range<usize>>) {
    let mut text = String::new();
    let mut spans = Vec::with_capacity(words.len());
    let mut at = 0;
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            text.push(' ');
            at += 1;
        }
        let start = at;
        text.push_str(&word.text);
        at += word.text.chars().count();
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
pub(crate) fn check_rule(input: &str, expected: &str, rule: fn(&mut Vec<Word>)) {
    let texts: Vec<&str> = if input.is_empty() {
        Vec::new()
    } else {
        input.split(' ').collect()
    };
    let mut words: Vec<Word> = texts
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let start_ms = 100 * (i as u64 + 1);
            Word {
                text: text.to_owned(),
                start_ms,
                end_ms: start_ms + 50,
            }
        })
        .collect();
    let original = words.clone();
    rule(&mut words);
    let joined = words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(joined, expected);
    let count = if expected.is_empty() {
        0
    } else {
        expected.split(' ').count()
    };
    assert_eq!(words.len(), count);
    let ceiling = original.last().map_or(0, |word| word.end_ms);
    let mut previous_end = 0;
    for word in &words {
        assert!(word.start_ms <= word.end_ms, "{input:?}");
        assert!(word.start_ms >= previous_end, "{input:?}");
        assert!(word.end_ms <= ceiling, "{input:?}");
        previous_end = word.end_ms;
    }
    if input == expected && original.iter().all(|word| !word.text.is_empty()) {
        assert_eq!(words, original, "{input:?}");
    }
}
