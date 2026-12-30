use crate::words::Written;

/// Lowers every word and removes sentence punctuation, dropping words left empty.
pub(crate) fn remove(words: &mut Vec<Written>) {
    words.retain_mut(|word| {
        let stripped = strip(&word.text.to_lowercase());
        if stripped.is_empty() {
            return false;
        }
        word.text = stripped;
        true
    });
}

fn strip(text: &str) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    strip_edges(&mut chars);
    if chars.iter().any(|&c| is_cjk(c)) {
        chars = chars
            .iter()
            .enumerate()
            .filter(|&(i, &c)| !is_mark(c) || between_ascii_alphanumeric(&chars, i))
            .map(|(_, &c)| c)
            .collect();
    }
    chars.into_iter().collect()
}

// A quotation mark may stand outside a mark at either edge; both stay.
fn strip_edges(chars: &mut Vec<char>) {
    loop {
        if chars.first().is_some_and(|&c| is_mark(c)) {
            chars.remove(0);
        } else if chars.len() > 1 && is_quote(chars[0]) && is_mark(chars[1]) {
            chars.remove(1);
        } else if chars.last().is_some_and(|&c| is_mark(c)) {
            chars.pop();
        } else {
            let len = chars.len();
            if len > 1 && is_quote(chars[len - 1]) && is_mark(chars[len - 2]) {
                chars.remove(len - 2);
            } else {
                break;
            }
        }
    }
}

fn between_ascii_alphanumeric(chars: &[char], at: usize) -> bool {
    at > 0
        && at + 1 < chars.len()
        && chars[at - 1].is_ascii_alphanumeric()
        && chars[at + 1].is_ascii_alphanumeric()
}

pub(crate) fn is_quote(c: char) -> bool {
    matches!(
        c,
        '"' | '\''
            | '`'
            | '\u{00AB}'
            | '\u{00BB}'
            | '\u{2018}'
            | '\u{2019}'
            | '\u{201A}'
            | '\u{201B}'
            | '\u{201C}'
            | '\u{201D}'
            | '\u{201E}'
            | '\u{201F}'
            | '\u{2039}'
            | '\u{203A}'
            | '\u{300C}'
            | '\u{300D}'
            | '\u{300E}'
            | '\u{300F}'
            | '\u{301D}'
            | '\u{301E}'
            | '\u{FF02}'
    )
}

pub(crate) fn is_dash(c: char) -> bool {
    matches!(c, '-' | '\u{2013}' | '\u{2014}')
}

pub(crate) fn is_mark(c: char) -> bool {
    matches!(
        c,
        '.' | ','
            | '?'
            | '!'
            | ':'
            | ';'
            | '\u{00B7}'
            | '\u{037E}'
            | '\u{0387}'
            | '\u{060C}'
            | '\u{061B}'
            | '\u{061F}'
            | '\u{06D4}'
            | '\u{2026}'
            | '\u{3001}'
            | '\u{3002}'
            | '\u{FE50}'
            | '\u{FE51}'
            | '\u{FE52}'
            | '\u{FE54}'
            | '\u{FE55}'
            | '\u{FE56}'
            | '\u{FE57}'
            | '\u{FF01}'
            | '\u{FF0C}'
            | '\u{FF0E}'
            | '\u{FF1A}'
            | '\u{FF1B}'
            | '\u{FF1F}'
            | '\u{FF61}'
            | '\u{FF64}'
    )
}

fn is_cjk(c: char) -> bool {
    matches!(
        c,
        '\u{3040}'..='\u{30FF}'
            | '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{FF66}'..='\u{FF9D}'
            | '\u{20000}'..='\u{2FFFF}'
    )
}
