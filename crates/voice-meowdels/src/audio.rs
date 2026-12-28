use std::ops::Range;

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Resampler};
use transcribe_cpp::{VadOptions, VadSegment, VadSession};

use crate::{Cancel, Error, Sound};

pub(crate) const SECOND: usize = 16_000;
const EDGE: usize = 4_800;
// Nano invents words from about 20 s of digital silence on, and a shorter limit
// changes texts for nothing: 99 of 1,629 public clips at 2 s, 4 at 5 s.
const LONG_PAUSE: usize = 5 * SECOND;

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

    pub(crate) fn mono(self) -> Result<Vec<f32>, Error> {
        let samples: Vec<_> = self
            .samples
            .chunks_exact(usize::from(self.channels))
            .map(|frame| {
                let sum: f64 = frame.iter().copied().map(f64::from).sum();
                (sum / f64::from(self.channels)).clamp(-1.0, 1.0) as f32
            })
            .collect();
        if self.rate == 16_000 || samples.is_empty() {
            return Ok(samples);
        }
        let input = InterleavedSlice::new(&samples, 1, samples.len()).map_err(|_| Error::Engine)?;
        // A short filter limits ringing at the two ends of a finite recording.
        let block = (self.rate as usize / 125).max(384);
        let mut converter = Fft::new(self.rate as usize, SECOND, block, 1, FixedSync::Both)
            .map_err(|_| Error::Engine)?;
        Ok(converter
            .process_all(&input, samples.len(), None)
            .map_err(|_| Error::Engine)?
            .take_data())
    }
}

// After loud speech Silero can miss a quieter speaker. Check each proposed deletion
// with fresh detector state before throwing away any samples.
pub(crate) fn confirm_pauses(
    pcm: &[f32],
    speech: &mut Vec<VadSegment>,
    finder: &mut VadSession,
    options: &VadOptions,
    cancel: &Cancel,
) -> Result<(), Error> {
    let mut previous = 0;
    let mut recovered = Vec::new();
    let end = i64::try_from(pcm.len()).map_err(|_| Error::Engine)?;
    for segment in speech.iter().map(Some).chain([None]) {
        let start = segment.map_or(end, |s| s.start_sample);
        let stop = segment.map_or(end, |s| s.end_sample);
        if !(previous..=end).contains(&start) || !(start..=end).contains(&stop) {
            return Err(Error::Engine);
        }
        if start - previous > LONG_PAUSE as i64 {
            let gap = &pcm[previous as usize..start as usize];
            if gap.iter().any(|s| *s != 0.0) {
                cancel.check()?;
                let run = finder.run(gap, options).map_err(crate::engine_error)?;
                for mut part in run.segments {
                    part.start_sample += previous;
                    part.end_sample += previous;
                    recovered.push(part);
                }
            }
        }
        previous = stop;
    }
    if !recovered.is_empty() {
        speech.append(&mut recovered);
        speech.sort_unstable_by_key(|s| s.start_sample);
    }
    cancel.check()
}

pub(crate) struct Recording {
    pub(crate) samples: Vec<f32>,
    pauses: Vec<Range<usize>>,
    // At each splice in the shorter recording, the cumulative number of samples skipped.
    skipped: Vec<(usize, usize)>,
}

impl Recording {
    pub(crate) fn trim(mut samples: Vec<f32>, speech: &[VadSegment]) -> Result<Self, Error> {
        let mut pauses = Vec::new();
        let mut skipped = Vec::new();
        let (mut previous, mut removed) = (0, 0);
        let end = samples.len();
        for segment in speech.iter().map(Some).chain([None]) {
            let (start, stop) = match segment {
                Some(s) => (
                    usize::try_from(s.start_sample).map_err(|_| Error::Engine)?,
                    usize::try_from(s.end_sample).map_err(|_| Error::Engine)?,
                ),
                None => (end, end),
            };
            if start < previous || stop < start || stop > end {
                return Err(Error::Engine);
            }
            let from = previous - removed;
            if start - previous > LONG_PAUSE {
                samples.copy_within(previous..previous + EDGE, from);
                removed += start - previous - 2 * EDGE;
                skipped.push((from + EDGE, removed));
                previous = start - EDGE;
            }
            if previous < start {
                pauses.push(from..start - removed);
            }
            if removed != 0 {
                samples.copy_within(previous..stop, previous - removed);
            }
            previous = stop;
        }
        samples.truncate(end - removed);
        if removed != 0 || end > 30 * SECOND {
            balance(&mut samples, &pauses);
        }
        Ok(Self {
            samples,
            pauses,
            skipped,
        })
    }

    pub(crate) fn time_ms(&self, sample: usize) -> u64 {
        let count = self.skipped.partition_point(|&(at, _)| at <= sample);
        let offset = self.skipped[..count].last().map_or(0, |&(_, n)| n);
        ((sample + offset) / 16) as u64
    }

    pub(crate) fn cuts(&self) -> Vec<usize> {
        let mut cuts = vec![0];
        let mut start = 0;
        let end = self.samples.len();
        while end - start > 30 * SECOND {
            let lo = start + 15 * SECOND;
            let hi = (start + 30 * SECOND).min(end - 5 * SECOND);
            let first = self.pauses.partition_point(|p| p.end <= lo);
            let longest = self.pauses[first..]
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

// A loud speaker can drown out a quiet one even when they speak in turn. Change gain
// only across pauses, and never raise a stretch the finder marked as silence alone.
fn balance(samples: &mut [f32], pauses: &[Range<usize>]) {
    let peak = |s: &[f32]| s.iter().map(|v| v.abs()).fold(0.0, f32::max);
    let loudest = peak(samples);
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
