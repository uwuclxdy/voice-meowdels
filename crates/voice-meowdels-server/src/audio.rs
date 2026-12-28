use std::io::Read;

use hound::{SampleFormat, WavReader};
use voice_meowdels::Sound;

use crate::server::MAX_BODY;

pub(crate) struct Audio {
    samples: Vec<f32>,
    rate: u32,
    channels: u16,
}

impl Audio {
    pub(crate) fn sound(&self) -> Sound<'_> {
        Sound {
            samples: &self.samples,
            rate: self.rate,
            channels: self.channels,
        }
    }

    pub(crate) fn seconds(&self) -> f64 {
        if self.channels == 0 || self.rate == 0 {
            return 0.0;
        }
        let frames = self.samples.len() / usize::from(self.channels);
        frames as f64 / f64::from(self.rate)
    }
}

pub(crate) fn read(bytes: &[u8]) -> hound::Result<Audio> {
    if let Some((field, length)) = placeholder_length(bytes) {
        let patched = length.to_le_bytes();
        let reader = (&bytes[..field])
            .chain(&patched[..])
            .chain(&bytes[field + 4..]);
        return decode(reader, bytes.len());
    }
    decode(bytes, bytes.len())
}

fn placeholder_length(bytes: &[u8]) -> Option<(usize, u32)> {
    let (field, size) = data_chunk(bytes)?;
    let remaining = bytes.len() - (field + 4);
    let limit = u32::try_from(MAX_BODY).unwrap_or(u32::MAX);
    if size > limit || (size == 0 && remaining > 0) {
        let length = u32::try_from(remaining).ok()?;
        Some((field, length))
    } else {
        None
    }
}

fn data_chunk(bytes: &[u8]) -> Option<(usize, u32)> {
    if bytes.len() < 12 || &bytes[..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    while let Some(header) = bytes.get(at..at + 8) {
        let size = u32::from_le_bytes(header[4..8].try_into().ok()?);
        if &header[..4] == b"data" {
            return Some((at + 4, size));
        }
        let length = usize::try_from(size).ok()?;
        let next = at
            .checked_add(8)?
            .checked_add(length)?
            .checked_add(length & 1)?;
        if next > bytes.len() {
            return None;
        }
        at = next;
    }
    None
}

fn decode<R: Read>(reader: R, bytes: usize) -> hound::Result<Audio> {
    let reader = WavReader::new(reader)?;
    let spec = reader.spec();
    if reader.len() as usize > bytes / 2 {
        return Err(hound::Error::FormatError("truncated WAV"));
    }
    let samples = match (spec.sample_format, spec.bits_per_sample) {
        (SampleFormat::Int, bits @ (16 | 24 | 32)) => {
            let scale = 2.0_f32.powi(i32::from(bits) - 1);
            reader
                .into_samples::<i32>()
                .map(|s| s.map(|v| v as f32 / scale))
                .collect::<hound::Result<_>>()?
        }
        (SampleFormat::Float, 32) => reader.into_samples::<f32>().collect::<hound::Result<_>>()?,
        _ => return Err(hound::Error::Unsupported),
    };
    Ok(Audio {
        samples,
        rate: spec.sample_rate,
        channels: spec.channels,
    })
}
