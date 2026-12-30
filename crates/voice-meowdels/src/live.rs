//! Text while a person speaks.
//!
//! A look hears the open sound, which is what was recorded since the last cut. Words that two
//! looks hear alike settle, and the written text of settled words becomes fixed as soon as no
//! rule can change it.

mod converter;
mod stream;
mod words;

use std::fmt;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::rules::Rules;
use crate::stretches::{SECOND, Stretches};
use crate::{Cancel, Error, Heard, Listener, Settings};

pub use stream::Microphone;
use stream::Stream;
use words::LiveWords;

/// Open sound that is longer is cut before the model hears it.
const LONGEST_OPEN: usize = 25 * SECOND;
/// So long after the last speech a look that hears the same again hears nothing new later.
pub(crate) const REST: usize = SECOND / 2;
/// A pause of this length ends the live text in dots.
const PAUSE: usize = SECOND * 7 / 10;

/// The text so far, in two parts: the whole text is both, with a space between them.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LiveText {
    /// What no later look changes: each one begins with the one before. Only the text of
    /// [`Live::finish`] can differ.
    pub fixed: String,
    /// The rest, which can change with every look.
    pub open: String,
    /// Whether anybody was heard so far.
    pub speech: bool,
}

impl fmt::Debug for LiveText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveText")
            .field("speech", &self.speech)
            .finish_non_exhaustive()
    }
}

/// A recording that is still going on, from [`Listener::live`]. The listener is free again once
/// this is dropped, and the sound is deleted.
pub struct Live<'a> {
    listener: &'a mut Listener,
    call: Call,
}

impl fmt::Debug for Live<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Live").finish_non_exhaustive()
    }
}

impl<'a> Live<'a> {
    pub(crate) fn start(
        listener: &'a mut Listener,
        rate: u32,
        channels: u16,
        settings: &Settings,
    ) -> Result<(Microphone, Self), Error> {
        let (microphone, call) = Call::start(listener, rate, channels, settings)?;
        Ok((microphone, Self { listener, call }))
    }

    /// The text of the sound so far. Without new sound it is the same again, and the model is
    /// not asked.
    ///
    /// # Errors
    /// Returns [`Error::Stopped`] on cancellation and [`Error::Engine`] on recognition failure;
    /// the next look hears the same sound again. [`Error::Closed`] once
    /// [`finish`](Self::finish) has given its text.
    pub fn look(&mut self, cancel: &Cancel) -> Result<LiveText, Error> {
        self.call.look(self.listener, cancel)
    }

    /// The text of the whole recording, as [`Listener::listen`] gives it. The sound is deleted
    /// then.
    ///
    /// # Errors
    /// Returns the errors of [`Listener::listen`]; the recording goes on then, and `finish` can be
    /// called again. [`Error::Closed`] once it has given its text.
    pub fn finish(&mut self, cancel: &Cancel) -> Result<Heard, Error> {
        self.call.finish(self.listener, cancel)
    }
}

/// All that a live call knows. It does not hold the listener it was started with, but needs it
/// for each step.
struct Call {
    stream: Arc<Mutex<Stream>>,
    settings: Settings,
    /// The open sound, up to the end of the last look that worked.
    open: Stretches,
    words: LiveWords,
    asked: Option<Asked>,
    /// The end, on the recording, of the last speech heard before the open sound.
    spoken_to: usize,
    text: LiveText,
}

/// The last look that asked the model.
struct Asked {
    /// Where its sound ended in the recording.
    end: usize,
    /// Whether it heard only what the look before had heard, some time after the last speech.
    at_rest: bool,
}

impl Drop for Call {
    fn drop(&mut self) {
        let stream = self.stream.lock();
        stream.unwrap_or_else(PoisonError::into_inner).close();
    }
}

impl Call {
    fn start(
        listener: &Listener,
        rate: u32,
        channels: u16,
        settings: &Settings,
    ) -> Result<(Microphone, Self), Error> {
        let stream = Arc::new(Mutex::new(Stream::new(rate, channels)?));
        let call = Self {
            stream: Arc::clone(&stream),
            settings: settings.clone(),
            open: Stretches::default(),
            words: LiveWords::new(Rules::new(settings, listener.clean_style)),
            asked: None,
            spoken_to: 0,
            text: LiveText::default(),
        };
        Ok((Microphone(stream), call))
    }

    fn stream(&self) -> MutexGuard<'_, Stream> {
        self.stream.lock().expect("lock poisoned")
    }

    fn look(&mut self, listener: &mut Listener, cancel: &Cancel) -> Result<LiveText, Error> {
        cancel.check()?;
        let mut open = self.open.clone();
        let sound = {
            let stream = self.stream();
            let end = stream.end()?;
            if end == open.end() {
                return Ok(self.text.clone());
            }
            open.extend_to(end);
            stream.samples(&open)
        };
        let speech = listener.find_speech(&sound, cancel)?;
        drop(sound);
        let spoken_to = last_speech(&open, &speech, self.spoken_to);
        open = open.shorten(&speech);

        let known = |asked: &Asked| asked.at_rest && spoken_to <= asked.end;
        let heard = if speech.is_empty() || self.asked.as_ref().is_some_and(known) {
            None
        } else {
            if open.len() > LONGEST_OPEN {
                let settled = self.words.settled.words.iter();
                // The words around this cut were heard with both sides, and are settled.
                if let Some(cut) = open.cut(settled.map(|word| word.end_ms as usize * 16)) {
                    open.start_from(cut);
                }
            }
            let recording = self.stream().recording(&open);
            let pieces = listener.hear(&recording, &self.settings, cancel)?;
            open.start_from(pieces.last_cut);
            Some(pieces)
        };

        // Nothing fails from here on: a look that stopped has changed nothing.
        let end = open.end();
        self.open = open;
        self.spoken_to = spoken_to;
        if let Some(pieces) = heard {
            let same = self.words.hear(pieces, (end / 16) as u64);
            self.asked = Some(Asked {
                end,
                at_rest: same && spoken_to + REST <= end,
            });
        }
        let dots = self.settings.live_dots && spoken_to + PAUSE <= end;
        let speech = self.text.speech || !speech.is_empty();
        self.text = self.words.text(speech, dots);
        Ok(self.text.clone())
    }

    fn finish(&mut self, listener: &mut Listener, cancel: &Cancel) -> Result<Heard, Error> {
        let pcm = self.stream().finish()?;
        let heard = listener.transcribe(pcm, &self.settings, cancel);
        if heard.is_ok() {
            self.stream().close();
            self.words.forget();
            self.text = LiveText::default();
        } else {
            self.stream().reopen();
        }
        heard
    }
}

/// The end, on the recording, of the last speech in `speech`, or `before` if it is empty.
fn last_speech(open: &Stretches, speech: &[Range<usize>], before: usize) -> usize {
    speech.last().map_or(before, |last| open.recorded(last.end))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use words::tests::assert_fixed_stands;
