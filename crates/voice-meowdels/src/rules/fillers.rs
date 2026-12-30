//! The hesitation rule, for English: all hesitations, or only the short ones.

use super::stutters;
use crate::RemoveUh;
use crate::punctuation::is_quote;
use crate::words::Written;

const SHORT_MS: u64 = 450;

/// Removes hesitation fillers (all of them with `All`, the short ones with `Short`) with the
/// commas around them, handing a removed word's capital and opening marks to the next word, and
/// its closing marks and sentence end to the word before. Marks around nothing but fillers go too.
/// A word ending in a colon or semicolon takes no comma or sentence end from a filler, a capital is
/// dropped only when no mark it opened stays open, and an unclosed `'er` is no filler.
pub(crate) fn remove_fillers(words: &mut Vec<Written>, remove: RemoveUh) {
    let all = std::mem::take(words);
    let mut kept = Vec::with_capacity(all.len());
    let mut capitalize = false;
    // Within a run of removed fillers: whether a comma stood before the run.
    let mut run: Option<bool> = None;
    // The opening marks of removed fillers, on their way to the next word.
    let mut opened = String::new();
    let mut i = 0;
    while let Some(word) = all.get(i) {
        i += 1;
        let short = word.hesitation_ms.is_some_and(|ms| ms < SHORT_MS);
        let hesitation = is_filler(&word.text)
            && (remove == RemoveUh::All || remove == RemoveUh::Short && short);
        // `Uh oh`, `uh huh`, `um hum` and the like are words, not hesitations.
        if !hesitation || followed_by_pair(&all, i) || unclosed_apostrophe(&all[i..], &word.text) {
            let mut word = word.clone();
            word.text.insert_str(0, &opened);
            opened.clear();
            if capitalize {
                give_capital(&mut word.text);
                capitalize = false;
            }
            kept.push(word);
            run = None;
            continue;
        }
        let comma_before = *run.get_or_insert_with(|| has_comma_before(&kept));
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
            hand_back(&mut kept, &marks, comma_before, all[i - 1].last);
        }
        if closes_fillers && opened.is_empty() {
            capitalize &= kept
                .last()
                .is_none_or(|last: &Written| ends_sentence(&last.text));
        }
    }
    // The comma stood between the last word and the hesitation.
    if run.is_some() && has_comma_before(&kept) {
        remove_comma_before(&mut kept);
    }
    *words = kept;
}

/// Give the marks behind a removed filler to the word before it. They come from the heard word
/// `source`. A comma goes with the run of fillers when one stood before it (`comma_before`), and
/// is kept once when it only stood in it.
fn hand_back(kept: &mut Vec<Written>, marks: &str, comma_before: bool, source: usize) {
    if marks.contains(is_closing_mark) {
        while has_comma_before(kept) {
            remove_comma_before(kept);
        }
        if let Some(prev) = kept.last_mut() {
            prev.last = source;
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
        hand_sentence_end(kept, &marks.replace(',', ""), source);
    } else if marks.contains(',') {
        if comma_before {
            if has_comma_before(kept) {
                remove_comma_before(kept);
            }
        } else if let Some(prev) = kept.last_mut()
            && !ends_sentence(&prev.text)
            && !ends_clause(&prev.text)
            && !ends_with_comma(&prev.text)
        {
            prev.last = source;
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
fn unclosed_apostrophe(rest: &[Written], text: &str) -> bool {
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

pub(crate) fn is_filler(text: &str) -> bool {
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

fn followed_by_pair(words: &[Written], from: usize) -> bool {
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

fn has_comma_before(kept: &[Written]) -> bool {
    kept.last()
        .is_some_and(|last| is_comma_word(&last.text) || last.text.ends_with(','))
}

fn remove_comma_before(kept: &mut Vec<Written>) {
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
pub(crate) fn is_closing_mark(c: char) -> bool {
    is_quote(c) || matches!(c, ')' | ']' | '}' | '>' | '》' | '〉')
}

/// Give a removed filler's sentence end to the word before it. A sentence of nothing but
/// fillers leaves no mark behind.
fn hand_sentence_end(kept: &mut Vec<Written>, mark: &str, source: usize) {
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
    prev.last = source;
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
