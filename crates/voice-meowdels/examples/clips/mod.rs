//! Recordings and their texts, for the examples that measure.

#![allow(
    dead_code,
    clippy::allow_attributes,
    reason = "each example uses its own part"
)]

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use hound::{SampleFormat, WavReader};
use serde::Deserialize;
use voice_meowdels::Sound;

/// A line of a list of recordings.
#[derive(Clone, Deserialize)]
pub(crate) struct Clip {
    #[serde(default)]
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) set: String,
    #[serde(default)]
    pub(crate) lang: String,
    pub(crate) wav: PathBuf,
}

impl Clip {
    /// Those of a JSON-lines file, of all such files in a folder, or the WAV files themselves.
    pub(crate) fn all(path: &Path) -> Result<Vec<Self>> {
        let is = |path: &Path, kind| path.extension().is_some_and(|ext| ext == kind);
        if path.is_dir() {
            let mut inside: Vec<_> = fs::read_dir(path)?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect::<Result<_, _>>()?;
            inside.sort();
            let kind = ["jsonl", "wav"]
                .into_iter()
                .find(|kind| inside.iter().any(|path| is(path, *kind)))
                .context("no recordings in the folder")?;
            inside.retain(|path| is(path, kind));
            let clips: Result<Vec<_>> = inside.iter().map(|path| Self::all(path)).collect();
            return Ok(clips?.concat());
        }
        if is(path, "wav") {
            let id = path.file_stem().unwrap_or_default();
            return Ok(vec![Self {
                id: id.to_string_lossy().into_owned(),
                set: String::new(),
                lang: String::new(),
                wav: path.to_owned(),
            }]);
        }
        fs::read_to_string(path)?
            .lines()
            .map(|line| Ok(serde_json::from_str(line)?))
            .collect()
    }

    pub(crate) fn read(&self) -> Result<Samples> {
        Samples::read(&self.wav).with_context(|| format!("cannot read {}", self.wav.display()))
    }
}

/// A WAV file in memory.
pub(crate) struct Samples {
    pub(crate) samples: Vec<f32>,
    rate: u32,
    channels: u16,
}

impl Samples {
    fn read(wav: &Path) -> Result<Self> {
        let reader = WavReader::open(wav)?;
        let spec = reader.spec();
        let samples = match spec.sample_format {
            SampleFormat::Float => reader.into_samples().collect::<hound::Result<_>>()?,
            SampleFormat::Int => {
                let loudest = 2_f32.powi(i32::from(spec.bits_per_sample) - 1);
                reader
                    .into_samples::<i32>()
                    .map(|sample| Ok(sample? as f32 / loudest))
                    .collect::<hound::Result<_>>()?
            }
        };
        Ok(Self {
            samples,
            rate: spec.sample_rate,
            channels: spec.channels,
        })
    }

    pub(crate) fn sound(&self) -> Sound<'_> {
        Sound {
            samples: &self.samples,
            rate: self.rate,
            channels: self.channels,
        }
    }

    /// The samples, when they are what the model hears.
    pub(crate) fn plain(self) -> Result<Vec<f32>> {
        if (self.rate, self.channels) != (16_000, 1) {
            bail!("expected 16 kHz mono");
        }
        Ok(self.samples)
    }
}

/// The places of the items that two lists share: as many as possible, in order.
pub(crate) fn shared<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let mut most = vec![vec![0_usize; b.len() + 1]; a.len() + 1];
    for (i, x) in a.iter().enumerate().rev() {
        for (j, y) in b.iter().enumerate().rev() {
            most[i][j] = if x == y {
                most[i + 1][j + 1] + 1
            } else {
                most[i + 1][j].max(most[i][j + 1])
            };
        }
    }
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if most[i + 1][j] >= most[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}
