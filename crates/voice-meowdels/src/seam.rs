use crate::Word;
use crate::punctuation::{is_dash, is_mark, is_quote};

pub(crate) fn repair(left: &mut [Word], right: &mut Vec<Word>, heard: &[Word]) {
    let window: Vec<_> = heard.iter().map(|word| word.text.as_str()).collect();
    let keys: Vec<_> = window.iter().map(|word| key(word)).collect();
    for (before, after) in [(3, 2), (2, 2), (2, 1), (1, 2), (1, 1)] {
        if left.len() < before || right.len() < after {
            continue;
        }
        let target: Vec<_> = left[left.len() - before..]
            .iter()
            .chain(&right[..after])
            .map(|w| key(&w.text))
            .collect();
        if target.iter().any(String::is_empty) {
            continue;
        }
        let mut hits = keys
            .windows(target.len())
            .enumerate()
            .filter(|(_, row)| *row == target);
        if let Some((at, _)) = hits.next()
            && hits.next().is_none()
        {
            let boundary = at + before;
            let last = &mut left.last_mut().expect("at least one left word").text;
            *last = join_ending(last, window[boundary - 1]);
            copy_case(&mut right[0].text, window[boundary]);
            return;
        }
    }
    repair_gap(left, right, heard, &keys);
}

// When the two pieces do not meet in the second look, insert the words it heard
// between their last three and first three words if those stand once each, in order.
fn repair_gap(left: &mut [Word], right: &mut Vec<Word>, heard: &[Word], keys: &[String]) {
    if left.len() < 3 || right.len() < 3 {
        return;
    }
    let tail = &left[left.len() - 3..];
    let left_keys: Vec<_> = tail.iter().map(|w| key(&w.text)).collect();
    let right_keys: Vec<_> = right[..3].iter().map(|w| key(&w.text)).collect();
    if left_keys.iter().chain(&right_keys).any(String::is_empty) {
        return;
    }
    let (Some(at_left), Some(at_right)) = (unique(keys, &left_keys), unique(keys, &right_keys))
    else {
        return;
    };
    let between = at_left + 3;
    if at_right <= between {
        return;
    }
    let end_left = left.last().expect("left word").end_ms;
    let start_right = right.first().expect("right word").start_ms;
    if end_left > start_right {
        return;
    }
    let inserted = &heard[between..at_right];
    let low = end_left.saturating_sub(200);
    let high = start_right.saturating_add(200);
    if !inserted
        .iter()
        .all(|w| w.start_ms >= low && w.end_ms <= high && w.start_ms <= w.end_ms)
    {
        return;
    }
    let last = &mut left.last_mut().expect("left word").text;
    *last = join_ending(last, &heard[at_left + 2].text);
    copy_case(&mut right[0].text, &heard[at_right].text);
    right.splice(
        0..0,
        inserted.iter().map(|w| Word {
            text: w.text.clone(),
            start_ms: w.start_ms.clamp(end_left, start_right),
            end_ms: w.end_ms.clamp(end_left, start_right),
            hesitation_ms: w.hesitation_ms,
        }),
    );
}

fn unique(keys: &[String], target: &[String]) -> Option<usize> {
    let mut hits = keys
        .windows(target.len())
        .enumerate()
        .filter(|&(_, row)| row == target);
    let at = hits.next()?.0;
    hits.next().is_none().then_some(at)
}

fn key(word: &str) -> String {
    word.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

// Keep the first pass's letters and signs; take only sentence marks, quotation marks
// and dashes after the last letter or digit from the second look. A first pass without a
// sign takes that too: `C.` becomes `C++`.
fn join_ending(first: &str, heard: &str) -> String {
    let cut = ending_start(first);
    let heard_cut = ending_start(heard);
    let mut tail = String::new();
    if letters_end(first) == cut {
        let signs = heard[letters_end(heard)..heard_cut].chars();
        tail.extend(signs.filter(|c| !matches!(c, ')' | ']' | '}')));
    }
    tail.push_str(&heard[heard_cut..]);
    if !tail.chars().any(is_quote) {
        tail.extend(first[cut..].chars().filter(|&c| is_quote(c)));
    }
    format!("{}{tail}", &first[..cut])
}

fn letters_end(word: &str) -> usize {
    word.char_indices()
        .rev()
        .find(|(_, c)| c.is_alphanumeric())
        .map_or(0, |(at, c)| at + c.len_utf8())
}

fn ending_start(word: &str) -> usize {
    word.char_indices()
        .rev()
        .find(|&(_, c)| !(is_mark(c) || is_quote(c) || is_dash(c)))
        .map_or(0, |(at, c)| at + c.len_utf8())
}

// Matching ignores internal punctuation. Copy only case equivalents, keeping apostrophes,
// hyphens and accents exactly as the first pass wrote them.
fn copy_case(word: &mut String, heard: &str) {
    let mut letters = heard.chars().filter(|c| c.is_alphanumeric());
    let mut changed = String::with_capacity(word.len());
    for c in word.chars() {
        if !c.is_alphanumeric() {
            changed.push(c);
            continue;
        }
        let Some(other) = letters.next() else { return };
        if !c.to_lowercase().eq(other.to_lowercase()) {
            return;
        }
        changed.push(other);
    }
    if letters.next().is_none() {
        *word = changed;
    }
}
