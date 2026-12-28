use std::ops::Range;

use transcribe_cpp::Transcript;

use crate::{Recording, Word};

// Nano skips untimed punctuation and can time several parts of a single printed word.
// Locate those parts in the text, never rebuild the text from the timing rows.
pub(crate) fn timed(result: &Transcript, recording: &Recording, piece: Range<usize>) -> Vec<Word> {
    let time = |ms: i64| {
        let offset = usize::try_from(ms).unwrap_or(0).saturating_mul(16);
        recording.time_ms(piece.start + offset.min(piece.len()))
    };
    let mut cursor = 0;
    let mut spans = result
        .words
        .iter()
        .filter_map(|part| {
            let text = part.text.trim();
            if text.is_empty() || part.t0_ms < 0 || part.t1_ms < part.t0_ms {
                return None;
            }
            let start = cursor + result.text[cursor..].find(text)?;
            cursor = start + text.len();
            Some((start..cursor, time(part.t0_ms), time(part.t1_ms)))
        })
        .peekable();
    let mut previous = time(0);
    let mut words = Vec::new();
    let mut offset = 0;
    for text in result.text.split_whitespace() {
        let start = offset
            + result.text[offset..]
                .find(text)
                .expect("word comes from the remaining text");
        offset = start + text.len();
        let mut first = None;
        let mut last = previous;
        while let Some((span, from, to)) = spans.peek()
            && span.start < offset
        {
            first.get_or_insert_with(|| (*from).max(previous));
            last = last.max(*to);
            if span.end > offset {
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
            text: text.to_owned(),
            start_ms,
            end_ms: previous,
        });
    }
    words
}
