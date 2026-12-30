//! The one way of sound through the models, for a finished recording and for a live call.

use std::ops::Range;

use transcribe_cpp::{
    ErrorKind, RunOptions, Session, TimestampKind, Transcript, TranscriptStyle, VadOptions,
    VadSegment,
};

use crate::audio::Recording;
use crate::live::REST;
use crate::rules::Rules;
use crate::stretches::{LONG_PAUSE, SECOND};
use crate::words::{Spoken, joined, timed};
use crate::{Cancel, Error, Heard, Listener, Settings, Word, WordList, engine_error, repair, seam};

/// After loud speech the finder can miss a quieter speaker. Run it again with fresh state on
/// every shortened pause, and on the sound behind the last speech once it outlasts a rest.
fn confirm_pauses(
    pcm: &[f32],
    speech: &mut Vec<Range<usize>>,
    cancel: &Cancel,
    mut find: impl FnMut(&[f32]) -> Result<Vec<Range<usize>>, Error>,
) -> Result<(), Error> {
    let (mut previous, mut missed) = (0, Vec::new());
    for next in speech.iter().chain([&(pcm.len()..pcm.len())]) {
        let pause = &pcm[previous..next.start];
        let tail = next.start == pcm.len();
        let longest = if tail { REST } else { LONG_PAUSE };
        if pause.len() > longest && pause.iter().any(|sample| *sample != 0.0) {
            cancel.check()?;
            let found = find(pause)?.into_iter();
            missed.extend(found.map(|s| previous + s.start..previous + s.end));
        }
        previous = next.end;
    }
    speech.append(&mut missed);
    speech.sort_unstable_by_key(|stretch| stretch.start);
    cancel.check()
}

impl Listener {
    pub(crate) fn transcribe(
        &mut self,
        pcm: Vec<f32>,
        settings: &Settings,
        cancel: &Cancel,
    ) -> Result<Heard, Error> {
        let speech = self.find_speech(&pcm, cancel)?;
        if speech.is_empty() {
            return Ok(Heard::default());
        }
        let recording = Recording::trim(pcm, &speech);
        cancel.check()?;
        let spoken = self.hear(&recording, settings, cancel)?.spoken;
        let rules = Rules::new(settings, self.clean_style);
        let (words, _) = rules.write(&spoken, spoken.words.len(), &mut repair::Settled::default());
        cancel.check()?;
        let words: Vec<_> = words.into_iter().map(Word::from).collect();
        Ok(Heard {
            text: joined(words.iter().map(|word| word.text.as_str())),
            words,
            speech: true,
        })
    }

    /// Where somebody speaks, in order.
    pub(crate) fn find_speech(
        &mut self,
        pcm: &[f32],
        cancel: &Cancel,
    ) -> Result<Vec<Range<usize>>, Error> {
        cancel.check()?;
        self.finder.set_cancel_token(&cancel.0);
        let mut speech = self.speech_in(pcm)?;
        cancel.check()?;
        if speech.is_empty() {
            return Ok(speech);
        }
        confirm_pauses(pcm, &mut speech, cancel, |pause| self.speech_in(pause))?;
        Ok(speech)
    }

    fn speech_in(&mut self, pcm: &[f32]) -> Result<Vec<Range<usize>>, Error> {
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        let options = VadOptions {
            threshold: 0.35,
            min_speech_ms: 100,
            ..VadOptions::default()
        };
        let found = self.finder.run(pcm, &options).map_err(engine_error)?;
        let mut previous = 0;
        let stretch = |found: VadSegment| {
            let start = usize::try_from(found.start_sample).ok()?;
            let end = usize::try_from(found.end_sample).ok()?;
            let fits = previous <= start && start <= end && end <= pcm.len();
            previous = end;
            fits.then_some(start..end)
        };
        let speech: Option<_> = found.segments.into_iter().map(stretch).collect();
        speech.ok_or(Error::Engine)
    }

    /// Have the model listen to a recording, in pieces when it is long.
    pub(crate) fn hear(
        &mut self,
        recording: &Recording,
        settings: &Settings,
        cancel: &Cancel,
    ) -> Result<Pieces, Error> {
        let mut list = None;
        if self.spelling_scores {
            list = settings.repair.as_ref().filter(|_| settings.is_english());
            self.recognizer
                .set_spelling_scores(list.is_some())
                .map_err(engine_error)?;
        }
        self.recognizer.set_cancel_token(&cancel.0);
        let options = RunOptions {
            language: settings.language.clone(),
            timestamps: TimestampKind::Word,
            transcript_style: match (self.clean_style, settings.remove_uh) {
                (false, _) => TranscriptStyle::Default,
                (true, crate::RemoveUh::All) => TranscriptStyle::Clean,
                (true, _) => TranscriptStyle::Verbatim,
            },
            ..RunOptions::default()
        };
        let mut model = Recognizer {
            session: &mut self.recognizer,
            options: &options,
        };
        Pieces::hear(&mut model, recording, list, cancel)
    }
}

/// The listening model: hears a piece, and rates how well spellings fit the sound between two
/// times of the piece it heard last.
pub(crate) trait Model {
    fn run(&mut self, samples: &[f32]) -> transcribe_cpp::Result<Transcript>;
    fn score(&self, from_ms: i64, to_ms: i64, spellings: &[&str]) -> Result<Vec<f32>, Error>;
}

struct Recognizer<'a> {
    session: &'a mut Session,
    options: &'a RunOptions,
}

impl Model for Recognizer<'_> {
    fn run(&mut self, samples: &[f32]) -> transcribe_cpp::Result<Transcript> {
        self.session.run(samples, self.options)
    }

    fn score(&self, from_ms: i64, to_ms: i64, spellings: &[&str]) -> Result<Vec<f32>, Error> {
        self.session
            .score_spellings(0, from_ms, to_ms, spellings)
            .map_err(engine_error)
    }
}

/// What the model heard in all pieces of a recording.
#[derive(Default)]
pub(crate) struct Pieces {
    pub(crate) spoken: Spoken,
    /// The sample at which the last piece begins, and the number of its first word.
    pub(crate) last_cut: usize,
    pub(crate) last_word: usize,
}

impl Pieces {
    pub(crate) fn hear(
        model: &mut impl Model,
        recording: &Recording,
        list: Option<&WordList>,
        cancel: &Cancel,
    ) -> Result<Self, Error> {
        let mut heard = Self::default();
        for piece in recording.cuts().windows(2) {
            cancel.check()?;
            let cut = piece[0];
            let result = model
                .run(&recording.samples[cut..piece[1]])
                .map_err(engine_error)?;
            cancel.check()?;
            let words = timed(&result, recording, cut..piece[1]);
            let allowed = match list {
                Some(list) => {
                    repair::allowed(list.repair(), &result, &words, |from, to, texts| {
                        model.score(from, to, texts)
                    })?
                }
                None => Vec::new(),
            };
            let mut right = Spoken { words, allowed };
            if cut != 0 {
                heard.mend(model, recording, cut, &mut right)?;
            }
            heard.last_cut = cut;
            heard.last_word = heard.spoken.words.len();
            heard.spoken.append(right);
        }
        Ok(heard)
    }

    /// Hear the place of a cut again, with both sides, and correct the words around it.
    fn mend(
        &mut self,
        model: &mut impl Model,
        recording: &Recording,
        cut: usize,
        right: &mut Spoken,
    ) -> Result<(), Error> {
        let window = cut - 8 * SECOND..(cut + 8 * SECOND).min(recording.samples.len());
        match model.run(&recording.samples[window.clone()]) {
            Ok(answer) => {
                let heard = timed(&answer, recording, window);
                let left = &mut self.spoken.words[self.last_word..];
                let before = right.words.len();
                seam::repair(left, &mut right.words, &heard);
                let inserted = right.words.len() - before;
                for allowed in &mut right.allowed {
                    allowed.last += inserted;
                }
                Ok(())
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::OutputTruncated | ErrorKind::OutputRepetition
                ) =>
            {
                Ok(())
            }
            Err(error) => Err(engine_error(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[expect(
        clippy::single_range_in_vec_init,
        reason = "the speaker is heard in one stretch"
    )]
    fn sound_behind_the_last_speech_is_confirmed_once_it_outlasts_a_rest() {
        let second = SECOND;
        let loud = [0..second];
        let check = |pcm: &[f32],
                     speech: &mut Vec<Range<usize>>,
                     expected: &[Range<usize>],
                     calls: usize| {
            let mut made = 0;
            let find = |pause: &[f32]| -> Result<Vec<Range<usize>>, Error> {
                made += 1;
                assert!(pause.len() >= second, "a rest or a longer pause");
                Ok(vec![second / 2..second])
            };
            confirm_pauses(pcm, speech, &Cancel::new(), find).unwrap();
            assert_eq!(speech, expected);
            assert_eq!(made, calls);
        };
        // One second behind the last speech and not digital silence: found with fresh state.
        let mut quiet = vec![1.0; 2 * second];
        quiet[second..second + second / 10].fill(0.0);
        quiet[second + second / 10..].fill(0.1);
        check(
            &quiet,
            &mut loud.to_vec(),
            &[0..second, second + second / 2..2 * second],
            1,
        );
        // A rest or less, or digital silence: the finder does not run.
        check(
            &vec![1.0; second + second / 2],
            &mut loud.to_vec(),
            &loud,
            0,
        );
        let mut silent = vec![1.0; 2 * second];
        silent[second..].fill(0.0);
        check(&silent, &mut loud.to_vec(), &loud, 0);
        // A pause that would be shortened is still confirmed.
        let mut gap = vec![0.1; 8 * second];
        gap[7 * second..].fill(1.0);
        let mut speech = vec![0..second, 7 * second..8 * second];
        check(
            &gap,
            &mut speech,
            &[
                0..second,
                second + second / 2..2 * second,
                7 * second..8 * second,
            ],
            1,
        );
    }
}
