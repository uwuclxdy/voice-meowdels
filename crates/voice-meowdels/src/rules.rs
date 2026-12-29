use std::ops::Range;

use crate::punctuation::is_quote;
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

/// Removes hesitation fillers with the commas around them, handing a removed
/// word's capital and opening marks to the next word, and its closing marks and
/// sentence end to the word before. Marks around nothing but fillers go too. A
/// word ending in a colon or semicolon takes no comma or sentence end from a
/// filler, a capital is dropped only when no mark it opened stays open, and an
/// unclosed `'er` is no filler. For English on a model without a clean
/// transcript style.
pub(crate) fn remove_fillers(words: &mut Vec<Word>) {
    let all = std::mem::take(words);
    let mut kept = Vec::with_capacity(all.len());
    let mut capitalize = false;
    // The opening marks of removed fillers, on their way to the next word.
    let mut opened = String::new();
    let mut i = 0;
    while let Some(word) = all.get(i) {
        i += 1;
        // `Uh oh`, `uh huh`, `um hum` and the like are words, not hesitations.
        if !is_filler(&word.text)
            || followed_by_pair(&all, i)
            || unclosed_apostrophe(&all[i..], &word.text)
        {
            let mut word = word.clone();
            word.text.insert_str(0, &opened);
            opened.clear();
            if capitalize {
                give_capital(&mut word.text);
                capitalize = false;
            }
            kept.push(word);
            continue;
        }
        capitalize |= starts_capital(&word.text);
        let (before, after) = word
            .text
            .split_once(filler_core(&word.text))
            .unwrap_or_default();
        opened.extend(before.chars().filter(|&c| is_opening_mark(c)));
        let mut marks = String::new();
        let mut closes_fillers = false;
        for c in after.chars() {
            if is_closing_mark(c) && opened.pop().is_some() {
                closes_fillers = true;
            } else if c == ',' || is_sentence_mark(c) || is_closing_mark(c) {
                marks.push(c);
            }
        }
        while all.get(i).is_some_and(|word| is_comma_word(&word.text)) {
            if !marks.contains(',') {
                marks.push(',');
            }
            i += 1;
        }
        // Behind an open mark the filler began a quotation of its own: its comma or sentence
        // end is none of the word before.
        if opened.is_empty() {
            hand_back(&mut kept, &marks);
        }
        if closes_fillers && opened.is_empty() {
            capitalize &= kept
                .last()
                .is_none_or(|last: &Word| ends_sentence(&last.text));
        }
    }
    *words = kept;
}

/// Give the marks behind a removed filler to the word before it.
fn hand_back(kept: &mut Vec<Word>, marks: &str) {
    if marks.contains(is_closing_mark) {
        while has_comma_before(kept) {
            remove_comma_before(kept);
        }
        if let Some(prev) = kept.last_mut() {
            if ends_clause(&prev.text) {
                // A colon or semicolon takes no comma or sentence end.
                let closing: String = marks.chars().filter(|&c| is_closing_mark(c)).collect();
                prev.text.push_str(&closing);
            } else if ends_sentence(&prev.text) {
                prev.text
                    .push_str(marks.trim_start_matches(|c| !is_closing_mark(c)));
            } else {
                prev.text.push_str(marks);
            }
        }
    } else if marks.contains(is_sentence_mark) {
        hand_sentence_end(kept, &marks.replace(',', ""));
    } else if marks.contains(',') {
        if has_comma_before(kept) {
            remove_comma_before(kept);
        } else if let Some(prev) = kept.last_mut()
            && !ends_sentence(&prev.text)
            && !ends_clause(&prev.text)
            && !ends_with_comma(&prev.text)
        {
            prev.text.push(',');
        }
    }
}

/// Whether `text` ends in a colon or semicolon, which takes no comma or sentence end.
fn ends_clause(text: &str) -> bool {
    text.ends_with([':', ';'])
}

/// Whether `text` ends in a comma, also before closing marks as in `"Hello,"`.
fn ends_with_comma(text: &str) -> bool {
    text.trim_end_matches(is_closing_mark).ends_with(',')
}

/// Whether a filler's leading apostrophe belongs to the word as in `'er`: no closing
/// quote stands in it or later in its sentence.
fn unclosed_apostrophe(rest: &[Word], text: &str) -> bool {
    let core = filler_core(text);
    let Some((before, after)) = text.split_once(core) else {
        return false;
    };
    if !core.eq_ignore_ascii_case("er") || !before.contains('\'') || closes_apostrophe(after) {
        return false;
    }
    for word in rest {
        if closes_apostrophe(&word.text) {
            return false;
        }
        if ends_sentence(&word.text) {
            break;
        }
    }
    true
}

/// Whether `text` holds an apostrophe that closes a quote, not one inside a word like
/// `don't`.
fn closes_apostrophe(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    chars.iter().enumerate().any(|(i, &c)| {
        matches!(c, '\'' | '’') && chars.get(i + 1).is_none_or(|next| !next.is_alphanumeric())
    })
}

fn filler_core(text: &str) -> &str {
    text.trim_matches(|c: char| !c.is_ascii_alphabetic())
}

fn is_filler(text: &str) -> bool {
    let core = filler_core(text);
    if core.is_empty() || !core.is_ascii() {
        return false;
    }
    let lower = core.to_ascii_lowercase();
    if !stutters::FILLERS.contains(&lower.as_str()) {
        return false;
    }
    core == lower || (core.as_bytes()[0].is_ascii_uppercase() && core[1..] == lower[1..])
}

fn starts_capital(text: &str) -> bool {
    filler_core(text)
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_uppercase)
}

fn is_comma_word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c == ',')
}

fn followed_by_pair(words: &[Word], from: usize) -> bool {
    let mut i = from;
    while i < words.len() && is_comma_word(&words[i].text) {
        i += 1;
    }
    let Some(next) = words.get(i) else {
        return false;
    };
    matches!(
        filler_core(&next.text).to_ascii_lowercase().as_str(),
        "oh" | "huh" | "hum"
    )
}

fn has_comma_before(kept: &[Word]) -> bool {
    kept.last()
        .is_some_and(|last| is_comma_word(&last.text) || last.text.ends_with(','))
}

fn remove_comma_before(kept: &mut Vec<Word>) {
    match kept.last_mut() {
        Some(last) if is_comma_word(&last.text) => {
            kept.pop();
        }
        Some(last) if last.text.ends_with(',') => {
            last.text.pop();
        }
        _ => {}
    }
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', ')', ']', '}', '»', '”', '’'])
        .ends_with(is_sentence_mark)
}

fn is_sentence_mark(c: char) -> bool {
    matches!(c, '.' | '!' | '?' | '…')
}

/// Whether `c`, standing behind a word, closes a quotation or a bracket.
fn is_closing_mark(c: char) -> bool {
    is_quote(c) || matches!(c, ')' | ']' | '}' | '>' | '》' | '〉')
}

/// Give a removed filler's sentence end to the word before it. A sentence of nothing but
/// fillers leaves no mark behind.
fn hand_sentence_end(kept: &mut Vec<Word>, mark: &str) {
    while kept.last().is_some_and(|last| is_comma_word(&last.text)) {
        kept.pop();
    }
    let Some(prev) = kept.last_mut() else {
        return;
    };
    if ends_sentence(&prev.text) || ends_clause(&prev.text) {
        return;
    }
    while prev.text.ends_with(',') {
        prev.text.pop();
    }
    prev.text.push_str(mark);
}

fn give_capital(text: &mut String) {
    let Some((index, first)) = text.char_indices().find(|&(_, c)| !is_opening_mark(c)) else {
        return;
    };
    if !first.is_lowercase() {
        return;
    }
    let mut upper = first.to_uppercase();
    let Some(upper_first) = upper.next() else {
        return;
    };
    let mut result = String::with_capacity(text.len() + 2);
    result.push_str(&text[..index]);
    result.push(upper_first);
    result.extend(upper);
    result.push_str(&text[index + first.len_utf8()..]);
    *text = result;
}

fn is_opening_mark(c: char) -> bool {
    matches!(
        c,
        '"' | '\''
            | '`'
            | '('
            | '['
            | '{'
            | '<'
            | '«'
            | '‹'
            | '“'
            | '‘'
            | '„'
            | '‚'
            | '「'
            | '『'
            | '《'
            | '〈'
            | '¿'
            | '¡'
    )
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
