use std::fmt;
use std::sync::{Arc, Mutex};

use super::converter::Converter;
use crate::audio::Recording;
use crate::stretches::Stretches;
use crate::{Error, Sound};

/// Takes the sound of a live call. Clones add to the same sound, each push whole.
#[derive(Clone)]
pub struct Microphone(pub(super) Arc<Mutex<Stream>>);

impl fmt::Debug for Microphone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Microphone").finish_non_exhaustive()
    }
}

impl Microphone {
    /// Add samples, those of the channels in turn. Never waits for the model.
    ///
    /// # Errors
    /// Returns [`Error::Closed`] from the start of [`Live::finish`](crate::Live::finish) or once
    /// [`Live`](crate::Live) is gone, and [`Error::UnusableSound`] for a number that is not finite
    /// or an incomplete frame. Nothing is added then.
    pub fn push(&self, samples: &[f32]) -> Result<(), Error> {
        self.0.lock().expect("lock poisoned").push(samples)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Open,
    Finishing,
    Closed,
}

/// The sound of a live call so far, between those who record and the one who looks.
pub(super) struct Stream {
    rate: u32,
    channels: u16,
    converter: Converter,
    /// One channel at 16,000 Hz, in half the memory that the model needs for it.
    kept: Vec<i16>,
    /// The loudest sample of all, from 0 to 1.
    peak: f32,
    state: State,
}

impl Stream {
    pub(super) fn new(rate: u32, channels: u16) -> Result<Self, Error> {
        let nothing = Sound {
            samples: &[],
            rate,
            channels,
        };
        nothing.check()?;
        Ok(Self {
            rate,
            channels,
            converter: Converter::new(rate)?,
            kept: Vec::new(),
            peak: 0.0,
            state: State::Open,
        })
    }

    fn push(&mut self, samples: &[f32]) -> Result<(), Error> {
        if self.state != State::Open {
            return Err(Error::Closed);
        }
        let sound = Sound {
            samples,
            rate: self.rate,
            channels: self.channels,
        };
        sound.check()?;
        let before = self.kept.len();
        self.converter.push(sound, &mut self.kept)?;
        let loudest = self.kept[before..].iter().copied().map(level);
        self.peak = loudest.map(f32::abs).fold(self.peak, f32::max);
        Ok(())
    }

    /// The number of samples so far.
    pub(super) fn end(&self) -> Result<usize, Error> {
        if self.state == State::Closed {
            return Err(Error::Closed);
        }
        Ok(self.kept.len())
    }

    pub(super) fn samples(&self, stretches: &Stretches) -> Vec<f32> {
        let mut samples = Vec::with_capacity(stretches.len());
        for stretch in stretches.kept() {
            samples.extend(self.kept[stretch.clone()].iter().copied().map(level));
        }
        samples
    }

    pub(super) fn recording(&self, stretches: &Stretches) -> Recording {
        Recording::new(self.samples(stretches), stretches.clone(), self.peak)
    }

    /// Take no more sound, and give all of it.
    pub(super) fn finish(&mut self) -> Result<Vec<f32>, Error> {
        self.end()?;
        let tail = self.converter.tail()?;
        self.state = State::Finishing;
        Ok(self.kept.iter().chain(&tail).copied().map(level).collect())
    }

    /// Take sound again: nobody got the text.
    pub(super) fn reopen(&mut self) {
        self.state = State::Open;
    }

    pub(super) fn close(&mut self) {
        self.state = State::Closed;
        self.kept = Vec::new();
    }
}

fn level(sample: i16) -> f32 {
    f32::from(sample) / 32_768.0
}
