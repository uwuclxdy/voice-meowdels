//! Print the text of one WAV recording, recognized on the processor.
//! `cargo run --release --example listen -- MODEL FINDER WAV [LANGUAGE]`

use std::env;
use std::path::Path;

use anyhow::{Context, Result, bail};
use hound::{SampleFormat, WavReader};
use voice_meowdels::{Cancel, Device, Listener, ModelFiles, Settings, Sound};

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let (files, wav, language) = match args.as_slice() {
        [model, finder, wav] => (ModelFiles::new(model, finder), wav, None),
        [model, finder, wav, language] => {
            (ModelFiles::new(model, finder), wav, Some(language.clone()))
        }
        _ => bail!("expected MODEL FINDER WAV [LANGUAGE]"),
    };
    let (samples, rate, channels) =
        read(Path::new(wav)).with_context(|| format!("cannot read {wav:?}"))?;
    let sound = Sound {
        samples: &samples,
        rate,
        channels,
    };
    let mut settings = Settings::default();
    settings.language = language;
    let mut listener = Listener::load(&files, Device::Cpu)?;
    let heard = listener.listen(sound, &settings, &Cancel::new())?;
    println!("{}", heard.text);
    Ok(())
}

fn read(wav: &Path) -> hound::Result<(Vec<f32>, u32, u16)> {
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
    Ok((samples, spec.sample_rate, spec.channels))
}
