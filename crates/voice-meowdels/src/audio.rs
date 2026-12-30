use std::ops::Range;

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};

use crate::stretches::{EDGE, SECOND, Stretches};
use crate::{Error, Sound};

impl Sound<'_> {
    pub(crate) fn check(self) -> Result<(), Error> {
        if !(8_000..=192_000).contains(&self.rate) {
            return Err(Error::UnusableSound("expected 8000 to 192000 Hz"));
        }
        if self.channels == 0 {
            return Err(Error::UnusableSound("expected at least one channel"));
        }
        if !self
            .samples
            .len()
            .is_multiple_of(usize::from(self.channels))
        {
            return Err(Error::UnusableSound("incomplete channel frame"));
        }
        if self.samples.iter().any(|s| !s.is_finite()) {
            return Err(Error::UnusableSound("non-finite sample"));
        }
        Ok(())
    }

    /// One sample for each frame, the average of its channels.
    pub(crate) fn frames(&self) -> impl Iterator<Item = f64> {
        let channels = self.channels;
        self.samples
            .chunks_exact(usize::from(channels))
            .map(move |frame| {
                let sum: f64 = frame.iter().copied().map(f64::from).sum();
                sum / f64::from(channels)
            })
    }

    pub(crate) fn mono(self) -> Result<Vec<f32>, Error> {
        let samples: Vec<_> = self
            .frames()
            .map(|sample| sample.clamp(-1.0, 1.0) as f32)
            .collect();
        if self.rate == 16_000 || samples.is_empty() {
            return Ok(samples);
        }
        let input = InterleavedSlice::new(&samples, 1, samples.len()).map_err(|_| Error::Engine)?;
        Ok(converter(self.rate)?
            .process_all(&input, samples.len(), None)
            .map_err(|_| Error::Engine)?
            .take_data())
    }
}

/// From `rate` to 16,000 Hz. A short filter limits ringing at the two ends of a finite recording.
pub(crate) fn converter(rate: u32) -> Result<Fft<f32>, Error> {
    let block = (rate as usize / 125).max(384);
    Fft::new(rate as usize, SECOND, block, 1, FixedSync::Both).map_err(|_| Error::Engine)
}

/// Sound as the model hears it.
pub(crate) struct Recording {
    pub(crate) samples: Vec<f32>,
    stretches: Stretches,
}

impl Recording {
    /// `samples` are those of `stretches`, and `loudest` the peak of the whole recording, which
    /// can lie outside them.
    pub(crate) fn new(mut samples: Vec<f32>, stretches: Stretches, loudest: f32) -> Self {
        if stretches.needs_balance() {
            balance(&mut samples, stretches.pauses(), loudest);
        }
        Self { samples, stretches }
    }

    /// A whole recording, its long pauses shortened.
    pub(crate) fn trim(mut samples: Vec<f32>, speech: &[Range<usize>]) -> Self {
        let stretches = Stretches::whole(samples.len()).shorten(speech);
        let mut len = 0;
        for stretch in stretches.kept() {
            samples.copy_within(stretch.clone(), len);
            len += stretch.len();
        }
        samples.truncate(len);
        let loudest = peak(&samples);
        Self::new(samples, stretches, loudest)
    }

    pub(crate) fn time_ms(&self, sample: usize) -> u64 {
        (self.stretches.recorded(sample) / 16) as u64
    }

    pub(crate) fn cuts(&self) -> Vec<usize> {
        let mut cuts = vec![0];
        let mut start = 0;
        let end = self.samples.len();
        let pauses = self.stretches.pauses();
        while end - start > 30 * SECOND {
            let lo = start + 15 * SECOND;
            let hi = (start + 30 * SECOND).min(end - 5 * SECOND);
            let first = pauses.partition_point(|p| p.end <= lo);
            let longest = pauses[first..]
                .iter()
                .take_while(|p| p.start < hi)
                .map(|p| p.start.max(lo)..p.end.min(hi))
                .max_by_key(Range::len);
            start = longest.map_or_else(
                || lo + quietest(&self.samples[lo..hi]),
                |p| p.start.midpoint(p.end),
            );
            cuts.push(start);
        }
        cuts.push(end);
        cuts
    }
}

pub(crate) fn peak(samples: &[f32]) -> f32 {
    samples.iter().map(|v| v.abs()).fold(0.0, f32::max)
}

// A loud speaker can drown out a quiet one even when they speak in turn. Change gain
// only across pauses, and never raise a stretch the finder marked as silence alone.
fn balance(samples: &mut [f32], pauses: &[Range<usize>], loudest: f32) {
    let mut start = 0;
    let mut speech = 0;
    let end = samples.len();
    for pause in pauses
        .iter()
        .filter(|p| p.len() >= EDGE)
        .chain([&(end..end)])
    {
        let stop = pause.start.midpoint(pause.end);
        if speech < pause.start {
            let section = &mut samples[start..stop];
            let level = peak(section);
            if level > 0.0 && level * 32.0 < loudest {
                let gain = (loudest / level).min(100.0);
                for sample in section {
                    *sample *= gain;
                }
            }
        }
        start = stop;
        speech = pause.end;
    }
}

fn quietest(samples: &[f32]) -> usize {
    let energy = |s: &f32| f64::from(*s).powi(2);
    let mut sum: f64 = samples[..EDGE].iter().map(energy).sum();
    let (mut lowest, mut center) = (sum, EDGE / 2);
    for (i, (old, new)) in samples.iter().zip(&samples[EDGE..]).enumerate() {
        sum += energy(new) - energy(old);
        if sum < lowest {
            lowest = sum;
            center = i + 1 + EDGE / 2;
        }
    }
    center
}
