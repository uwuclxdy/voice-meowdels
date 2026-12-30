//! Which parts of a recording the model hears.

use std::ops::Range;

/// Samples per second of all sound inside the library.
pub(crate) const SECOND: usize = 16_000;
/// What stays of a long pause at each of its ends, and the shortest pause that is one for a cut.
pub(crate) const EDGE: usize = 4_800;
// Nano invents words from about 20 s of digital silence on, and a shorter limit
// changes texts for nothing: 99 of 1,629 public clips at 2 s, 4 at 5 s.
pub(crate) const LONG_PAUSE: usize = 5 * SECOND;

/// The stretches of a recording that are left once its long pauses are shortened.
///
/// A place is a number of samples on one of two clocks: that of the recording, or that of the
/// prepared sound, which is the stretches one behind the other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stretches {
    /// On the clock of the recording.
    kept: Vec<Range<usize>>,
    /// Where nobody speaks, on the clock of the prepared sound.
    pauses: Vec<Range<usize>>,
    /// Whether a pause was ever shortened, also one that lies before the first stretch now.
    shortened: bool,
}

impl Stretches {
    /// The first `len` samples of a recording, whole.
    pub(crate) fn whole(len: usize) -> Self {
        let mut all = Self::default();
        all.extend_to(len);
        all
    }

    /// Take in what was recorded since, up to `end` of the recording.
    pub(crate) fn extend_to(&mut self, end: usize) {
        match self.kept.last_mut() {
            Some(last) => last.end = end,
            None => self.kept.push(0..end),
        }
    }

    /// The length of the prepared sound.
    pub(crate) fn len(&self) -> usize {
        self.kept.iter().map(Range::len).sum()
    }

    /// The end of the last stretch in the recording.
    pub(crate) fn end(&self) -> usize {
        self.kept.last().map_or(0, |last| last.end)
    }

    pub(crate) fn kept(&self) -> &[Range<usize>] {
        &self.kept
    }

    pub(crate) fn pauses(&self) -> &[Range<usize>] {
        &self.pauses
    }

    /// Whether a quiet voice in it is raised: other recordings are heard as they are.
    pub(crate) fn needs_balance(&self) -> bool {
        self.shortened || self.end() > 30 * SECOND
    }

    /// Where a place of the prepared sound lies in the recording.
    pub(crate) fn recorded(&self, prepared: usize) -> usize {
        let mut before = 0;
        for stretch in &self.kept {
            if prepared < before + stretch.len() {
                return stretch.start + prepared - before;
            }
            before += stretch.len();
        }
        self.end()
    }

    /// Where a place of the recording lies in the prepared sound; a place that was taken out
    /// lies where the next stretch begins.
    pub(crate) fn prepared(&self, recorded: usize) -> usize {
        self.kept
            .iter()
            .map(|stretch| recorded.clamp(stretch.start, stretch.end) - stretch.start)
            .sum()
    }

    /// The same sound with the pauses that `speech` leaves in it, the long ones shortened.
    /// `speech` is on the clock of the prepared sound, in order and without overlaps.
    pub(crate) fn shorten(&self, speech: &[Range<usize>]) -> Self {
        let len = self.len();
        let mut result = Self {
            shortened: self.shortened,
            ..Self::default()
        };
        let (mut from, mut previous, mut removed) = (0, 0, 0);
        for next in speech.iter().chain([&(len..len)]) {
            let start = previous - removed;
            if next.start - previous > LONG_PAUSE {
                result.kept.extend(self.part(from..previous + EDGE));
                from = next.start - EDGE;
                removed += next.start - previous - 2 * EDGE;
                result.shortened = true;
            }
            if previous < next.start {
                result.pauses.push(start..next.start - removed);
            }
            previous = next.end;
        }
        result.kept.extend(self.part(from..len));
        result
    }

    /// Drop everything before `cut` of the prepared sound.
    pub(crate) fn start_from(&mut self, cut: usize) {
        self.kept = self.part(cut..self.len()).collect();
        self.pauses.retain_mut(|pause| {
            *pause = pause.start.saturating_sub(cut)..pause.end.saturating_sub(cut);
            pause.start < pause.end
        });
    }

    /// Where to cut before the model hears more than it can, on the clock of the prepared
    /// sound: far enough from both ends, among words that are settled. `settled` are the ends of
    /// those words in the recording, in order.
    pub(crate) fn cut(&self, settled: impl Iterator<Item = usize>) -> Option<usize> {
        let ends: Vec<_> = settled.map(|end| self.prepared(end)).collect();
        let from = (10 * SECOND).max(self.len().saturating_sub(30 * SECOND));
        let to = ends.last()?.saturating_sub(5 * SECOND);
        let middle = from.midpoint(to);
        let nearest = ends
            .into_iter()
            .filter(|end| (from..to).contains(end))
            .min_by_key(|end| end.abs_diff(middle))?;
        let longest = self
            .pauses
            .iter()
            .map(|pause| pause.start.max(from)..pause.end.min(to))
            .filter(|pause| pause.len() >= EDGE)
            .max_by_key(Range::len);
        Some(longest.map_or(nearest, |pause| pause.start.midpoint(pause.end)))
    }

    /// The part of each stretch that lies in `wanted` of the prepared sound.
    fn part(&self, wanted: Range<usize>) -> impl Iterator<Item = Range<usize>> {
        let mut before = 0;
        self.kept.iter().filter_map(move |stretch| {
            let start = wanted.start.max(before);
            let end = wanted.end.min(before + stretch.len());
            let part =
                (start < end).then(|| stretch.start + start - before..stretch.start + end - before);
            before += stretch.len();
            part
        })
    }
}

#[cfg(test)]
#[expect(
    clippy::single_range_in_vec_init,
    reason = "somebody speaks in one stretch"
)]
mod tests {
    use super::*;

    const S: usize = SECOND;

    #[test]
    fn a_shortened_pause_stays_shortened_and_places_keep_their_time() {
        let first = Stretches::whole(20 * S).shorten(&[2 * S..4 * S, 14 * S..20 * S]);
        assert_eq!(first.kept, [0..4 * S + EDGE, 14 * S - EDGE..20 * S]);
        assert_eq!(first.pauses, [0..2 * S, 4 * S..4 * S + 2 * EDGE]);
        for (prepared, recorded) in [
            (4 * S, 4 * S),
            (4 * S + EDGE - 1, 4 * S + EDGE - 1),
            (4 * S + EDGE, 14 * S - EDGE),
            (first.len(), 20 * S),
        ] {
            assert_eq!(first.recorded(prepared), recorded);
            assert_eq!(first.prepared(recorded), prepared);
        }
        assert_eq!(first.prepared(9 * S), 4 * S + EDGE);

        // An hour of silence later: the second pause goes on at the end of the first look's sound.
        let mut later = first.clone();
        later.extend_to(3620 * S);
        let end = first.len();
        let later = later.shorten(&[2 * S..4 * S, 4 * S + 2 * EDGE..end]);
        assert_eq!(
            later.kept,
            [
                0..4 * S + EDGE,
                14 * S - EDGE..20 * S + EDGE,
                3620 * S - EDGE..3620 * S
            ]
        );
        assert_eq!(later.len(), end + 2 * EDGE);
    }

    #[test]
    fn a_cut_takes_the_longest_pause_among_settled_words_or_a_word_end() {
        let settled = || (1..=26).map(|second| second * S);
        let speech = [0..11 * S, 12 * S..15 * S, 17 * S..23 * S, 26 * S..28 * S];
        let mut open = Stretches::whole(28 * S).shorten(&speech);
        // The pause at 23 s is the longest, but too near to the end of what is settled.
        assert_eq!(open.cut(settled()), Some(16 * S));
        open.start_from(16 * S);
        assert_eq!(open.kept, [16 * S..28 * S]);
        assert_eq!(open.pauses, [0..S, 7 * S..10 * S]);
        assert_eq!(open.recorded(0), 16 * S);

        let speech = Stretches::whole(28 * S).shorten(&[0..28 * S]);
        assert_eq!(speech.cut(settled()), Some(15 * S));
        assert_eq!(speech.cut((1..=14).map(|second| second * S)), None);
        assert_eq!(speech.cut(std::iter::empty()), None);
        // What is left has to fit into one run of the model.
        let long = Stretches::whole(50 * S).shorten(&[0..50 * S]);
        assert_eq!(long.cut([15 * S, 22 * S, 40 * S].into_iter()), Some(22 * S));
        assert_eq!(long.cut([15 * S, 40 * S].into_iter()), None);
    }
}
