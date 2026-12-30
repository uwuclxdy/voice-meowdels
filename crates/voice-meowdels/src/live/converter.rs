use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, Resampler};

use crate::audio::converter;
use crate::stretches::SECOND;
use crate::{Error, Sound};

/// Turns sound that comes bit by bit into one channel at 16,000 Hz.
pub(super) struct Converter {
    rate: u32,
    /// None when only the channels are averaged.
    filter: Option<Filter>,
}

/// Works in whole chunks, and gives out what it took in only after some samples of delay.
struct Filter {
    fft: Fft<f32>,
    /// Less than a chunk that waits for more.
    waiting: Vec<f32>,
    /// The last chunk that went in: the filter remembers nothing older.
    last: Vec<f32>,
    delay: usize,
    taken: usize,
    given: usize,
}

impl Converter {
    pub(super) fn new(rate: u32) -> Result<Self, Error> {
        let filter = if rate as usize == SECOND {
            None
        } else {
            Some(Filter::new(rate)?)
        };
        Ok(Self { rate, filter })
    }

    /// Convert `sound` and put what comes out behind `kept`.
    pub(super) fn push(&mut self, sound: Sound<'_>, kept: &mut Vec<i16>) -> Result<(), Error> {
        let Some(filter) = &mut self.filter else {
            kept.extend(sound.frames().map(quantize));
            return Ok(());
        };
        let before = filter.waiting.len();
        filter
            .waiting
            .extend(sound.frames().map(|sample| sample as f32));
        filter.taken += filter.waiting.len() - before;
        let waiting = std::mem::take(&mut filter.waiting);
        let chunks = waiting.chunks_exact(filter.fft.input_frames_next());
        filter.waiting.extend_from_slice(chunks.remainder());
        for chunk in chunks {
            filter.run(chunk, kept)?;
        }
        Ok(())
    }

    /// The samples that are still in the filter. It goes on as if nobody had asked, because a
    /// stopped `finish` takes more sound.
    pub(super) fn tail(&self) -> Result<Vec<i16>, Error> {
        let mut tail = Vec::new();
        let Some(filter) = &self.filter else {
            return Ok(tail);
        };
        let mut end = Filter::new(self.rate)?;
        if !filter.last.is_empty() {
            end.run(&filter.last, &mut Vec::new())?;
        }
        end.delay = filter.delay;
        let ratio = end.fft.resample_ratio();
        let missing = (ratio * filter.taken as f64).ceil() as usize - filter.given;
        let mut chunk = filter.waiting.clone();
        while tail.len() < missing {
            chunk.resize(end.fft.input_frames_next(), 0.0);
            end.run(&chunk, &mut tail)?;
            chunk.clear();
        }
        tail.truncate(missing);
        Ok(tail)
    }
}

impl Filter {
    fn new(rate: u32) -> Result<Self, Error> {
        let fft = converter(rate)?;
        Ok(Self {
            waiting: Vec::new(),
            last: Vec::new(),
            delay: fft.output_delay(),
            taken: 0,
            given: 0,
            fft,
        })
    }

    fn run(&mut self, chunk: &[f32], kept: &mut Vec<i16>) -> Result<(), Error> {
        let mut converted = vec![0.0; self.fft.output_frames_next()];
        let len = converted.len();
        let input = InterleavedSlice::new(chunk, 1, chunk.len()).map_err(|_| Error::Engine)?;
        let mut output =
            InterleavedSlice::new_mut(&mut converted, 1, len).map_err(|_| Error::Engine)?;
        self.fft
            .process_into_buffer(&input, &mut output, None)
            .map_err(|_| Error::Engine)?;
        let late = self.delay.min(len);
        self.delay -= late;
        self.given += len - late;
        kept.extend(
            converted[late..]
                .iter()
                .map(|&sample| quantize(sample.into())),
        );
        self.last.clear();
        self.last.extend_from_slice(chunk);
        Ok(())
    }
}

/// The nearest whole number of 16 bits, so that sound which came from 16 bits stays the same.
fn quantize(sample: f64) -> i16 {
    (sample * 32_768.0).round() as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pushed(samples: &[f32], rate: u32, channels: u16, size: usize) -> Vec<i16> {
        let mut converter = Converter::new(rate).unwrap();
        let mut kept = Vec::new();
        for samples in samples.chunks(size) {
            let sound = Sound {
                samples,
                rate,
                channels,
            };
            converter.push(sound, &mut kept).unwrap();
            // Asking for the end in between changes nothing.
            converter.tail().unwrap();
        }
        kept.extend(converter.tail().unwrap());
        kept
    }

    #[test]
    fn sound_of_16_bits_stays_as_it_is() {
        let values: Vec<i16> = (i16::MIN..=i16::MAX).collect();
        let samples: Vec<f32> = values.iter().map(|&v| f32::from(v) / 32_768.0).collect();
        assert!(pushed(&samples, 16_000, 1, 1000).iter().eq(&values));
        assert_eq!(pushed(&[2.0, -2.0], 16_000, 1, 1), [i16::MAX, i16::MIN]);
    }

    #[test]
    fn sound_in_pushes_is_converted_to_its_last_sample_like_the_whole() {
        for (rate, channels) in [(48_000, 2), (44_100, 1), (8_000, 1)] {
            // A tone that is loud to the end.
            let samples: Vec<f32> = (0..rate + 1234)
                .flat_map(|i| {
                    let sample = 0.4 * (0.05 * i as f32).sin();
                    std::iter::repeat_n(sample, usize::from(channels))
                })
                .collect();
            let whole = Sound {
                samples: &samples,
                rate,
                channels,
            };
            let whole = whole.mono().unwrap();
            for frames in [160, 100_000] {
                let kept = pushed(&samples, rate, channels, frames * usize::from(channels));
                assert_eq!(kept.len(), whole.len());
                let apart = kept
                    .iter()
                    .zip(&whole)
                    .map(|(&kept, whole)| (f32::from(kept) - whole * 32_768.0).abs())
                    .fold(0.0, f32::max);
                assert!(apart < 1.0, "{apart} at {rate} Hz in pushes of {frames}");
            }
        }
    }
}
