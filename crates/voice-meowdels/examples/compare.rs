//! Compare public 16 kHz mono WAVs with Nano, or measure word loss across joined clips.
//! `cargo run --release --features vulkan --example compare -- MODEL FINDER WAVS LISTS CLI|joins`
//! Each LISTS/*.jsonl contains `set`, `lang`, and `wav`; WAVS/set holds the named files.
//! The CLI mode uses `/dev/stdin` for the path list. No recording or answer is saved.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use transcribe_cpp::{Model, VadOptions, VadSession, VadSessionOptions};
use voice_meowdels::{Cancel, Device, Error, Heard, Listener, ModelFiles, Settings, Sound};

#[derive(Deserialize)]
struct Clip {
    set: String,
    lang: String,
    wav: PathBuf,
}

impl Clip {
    fn samples(&self) -> Result<Vec<f32>> {
        let reader = hound::WavReader::open(&self.wav)?;
        let spec = reader.spec();
        ensure!((spec.channels, spec.sample_rate, spec.bits_per_sample) == (1, 16_000, 16));
        Ok(reader
            .into_samples::<i16>()
            .map(|s| s.map(|v| f32::from(v) / 32_768.0))
            .collect::<hound::Result<_>>()?)
    }
}

fn listen(listener: &mut Listener, samples: &[f32], lang: &str) -> Result<Heard, Error> {
    let sound = Sound {
        samples,
        rate: 16_000,
        channels: 1,
    };
    let settings = Settings {
        language: Some(lang.into()),
        ..Settings::default()
    };
    listener.listen(sound, &settings, &Cancel::new())
}

#[derive(Deserialize)]
struct Bare {
    file: PathBuf,
    text: String,
    error: Option<String>,
}

fn baseline(cli: &Path, model: &Path, clips: &[Clip]) -> Result<Vec<Bare>> {
    let mut child = Command::new(cli)
        .arg("--model")
        .arg(model)
        .args([
            "--backend",
            "vulkan",
            "--language",
            &clips[0].lang,
            "--batch",
            "/dev/stdin",
            "--batch-jsonl",
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().context("CLI stdin unavailable")?;
    let sent = clips
        .iter()
        .try_for_each(|clip| writeln!(input, "{}", clip.wav.display()));
    drop(input);
    let out = child.wait_with_output()?;
    sent?;
    ensure!(
        out.status.success(),
        "transcribe-cli exited with {}",
        out.status
    );
    let rows = std::str::from_utf8(&out.stdout)?
        .lines()
        .skip(1)
        .map(serde_json::from_str)
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(rows.len() == clips.len(), "incomplete CLI batch");
    Ok(rows)
}

fn cause(finder: &mut VadSession, pcm: &[f32], heard: &Heard) -> Result<&'static str> {
    if !heard.speech {
        return Ok("no speech");
    }
    let options = VadOptions {
        threshold: 0.35,
        min_speech_ms: 100,
        ..VadOptions::default()
    };
    let speech = finder
        .run(pcm, &options)
        .map_err(|_| anyhow::anyhow!("speech finder failed"))?;
    let mut end = 0;
    for s in speech.segments {
        if s.start_sample - end > 80_000 {
            return Ok("trimmed pause");
        }
        end = s.end_sample;
    }
    Ok(if i64::try_from(pcm.len())? - end > 80_000 {
        "trimmed pause"
    } else if pcm.len() > 480_000 {
        "cut"
    } else {
        "unexplained"
    })
}

fn main() -> Result<()> {
    let args: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    let [model, speech_finder, wavs, lists, mode] = args.as_slice() else {
        anyhow::bail!("Expected MODEL FINDER WAVS LISTS CLI|joins.");
    };
    let files = ModelFiles::new(model.clone(), speech_finder.clone());
    let mut listener = Listener::load(&files, Device::Vulkan)?;
    let mut finder =
        Model::load(speech_finder)?.vad_session_with(&VadSessionOptions { n_threads: 1 })?;
    let mut paths = fs::read_dir(lists)?
        .map(|p| p.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    let (mut speech, mut different, mut unknown, mut silent, mut unexplained) = (0, 0, 0, 0, 0);
    let (mut joins, mut losses, mut missing, mut doubled) = (0, 0, 0, 0);
    for path in paths {
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            continue;
        }
        let mut clips = fs::read_to_string(&path)?
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<Vec<Clip>, _>>()?;
        let first = clips.first().context("empty list")?;
        let set = first.set.clone();
        ensure!(clips.iter().all(|c| c.lang == first.lang && c.set == set));
        ensure!(path.file_stem() == Some(set.as_ref()));
        for c in &mut clips {
            c.wav = wavs
                .join(&set)
                .join(c.wav.file_name().context("missing filename")?);
            ensure!(
                !c.wav
                    .to_str()
                    .context("expected UTF-8 path")?
                    .contains(['\n', '\r'])
            );
        }
        if mode == Path::new("joins") {
            if matches!(
                set.as_str(),
                "fleurs-en" | "fleurs-de" | "fleurs-es" | "fleurs-fr"
            ) {
                for group in clips.chunks(10) {
                    let counts = joined(&mut listener, group)?;
                    joins += 1;
                    losses += counts.0;
                    missing += counts.1;
                    doubled += counts.2;
                }
            }
        } else if set == "silence" || set == "fleurs-sl" {
            for c in clips {
                let answer = listen(&mut listener, &c.samples()?, &c.lang);
                if set == "silence" {
                    ensure!(answer? == Heard::default());
                    silent += 1;
                } else {
                    ensure!(
                        matches!(answer, Err(Error::UnknownLanguage { code, .. }) if code == "sl")
                    );
                    unknown += 1;
                }
            }
        } else {
            for (clip, bare) in clips.iter().zip(baseline(mode, model, &clips)?) {
                ensure!(clip.wav == bare.file && bare.error.is_none());
                let pcm = clip.samples()?;
                let heard = listen(&mut listener, &pcm, &clip.lang)?;
                speech += 1;
                if bare.text.trim() != heard.text {
                    different += 1;
                    let why = cause(&mut finder, &pcm, &heard)?;
                    unexplained += usize::from(why == "unexplained");
                    println!("{}: {why}", clip.wav.strip_prefix(wavs)?.display());
                }
            }
        }
        println!(
            "{set}: speech={speech} different={different} unexplained={unexplained} unknown={unknown} silent={silent} joins={joins} lost>20%={losses} missing={missing} doubled={doubled}"
        );
    }
    if mode == Path::new("joins") {
        ensure!(joins > 0 && losses * 40 <= joins * 10 && missing + doubled == 0);
    } else {
        ensure!(speech > 0 && different <= 15 && unexplained == 0);
    }
    Ok(())
}

fn words(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|s| {
            s.to_lowercase()
                .chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

// Longest common subsequence: each occurrence can match once and order matters.
fn retained(expected: &[String], actual: &[String]) -> usize {
    let mut counts = vec![0; actual.len() + 1];
    for word in expected {
        let mut prior = 0;
        for (i, found) in actual.iter().enumerate() {
            let score = if word == found {
                prior + 1
            } else {
                counts[i].max(counts[i + 1])
            };
            prior = counts[i + 1];
            counts[i + 1] = score;
        }
    }
    counts[actual.len()]
}

fn joined(listener: &mut Listener, clips: &[Clip]) -> Result<(usize, usize, usize)> {
    let mut pcm = Vec::new();
    let mut alone = Vec::new();
    for c in clips {
        if !pcm.is_empty() {
            pcm.extend(std::iter::repeat_n(0.0, 6400));
        }
        let audio = c.samples()?;
        let reference = words(&listen(listener, &audio, &c.lang)?.text);
        ensure!(!reference.is_empty());
        alone.push(reference);
        pcm.extend(audio);
    }
    ensure!((960_000..=2_880_000).contains(&pcm.len()));
    let text = words(&listen(listener, &pcm, &clips[0].lang)?.text);
    let (mut losses, mut missing, mut doubled) = (0, 0, 0);
    for (c, reference) in clips.iter().zip(alone) {
        let kept = retained(&reference, &text);
        let copies = text
            .windows(reference.len())
            .filter(|w| *w == reference)
            .count();
        if kept * 5 < reference.len() * 4 || copies > 1 {
            println!(
                "{}: retained={kept}/{} exact copies={copies}",
                c.wav.file_name().context("filename")?.to_string_lossy(),
                reference.len()
            );
            losses += usize::from(kept * 5 < reference.len() * 4);
            missing += usize::from(kept == 0);
            doubled += usize::from(copies > 1);
        }
    }
    Ok((losses, missing, doubled))
}
