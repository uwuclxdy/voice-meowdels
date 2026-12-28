//! Transcribe a finished recording locally with Cohere Transcribe 2 Nano and Silero.
//!
//! ```no_run
//! use voice_meowdels::{Cancel, Device, Listener, ModelFiles, Settings, Sound};
//! let files = ModelFiles::new("nano.gguf", "silero.gguf");
//! let mut listener = Listener::load(&files, Device::Auto)?;
//! let silence = Sound { samples: &[0.0; 48_000], rate: 48_000, channels: 1 };
//! let heard = listener.listen(silence, &Settings::default(), &Cancel::new())?;
//! assert!(!heard.speech);
//! # Ok::<(), voice_meowdels::Error>(())
//! ```

mod audio;
mod punctuation;
mod rules;
mod seam;
#[cfg(test)]
mod tests;
mod words;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Once;

use transcribe_cpp::{
    Backend, ErrorKind, Model, ModelOptions, Role, RunOptions, Session, SessionOptions,
    TimestampKind, Transcript, TranscriptStyle, VadOptions, VadSession, VadSessionOptions,
};

use audio::{Recording, SECOND};

/// Local files used to recognize words and distinguish speech from silence.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelFiles {
    /// Cohere Transcribe 2 Nano in GGUF format.
    pub model: PathBuf,
    /// Silero voice activity detector in GGUF format.
    pub speech_finder: PathBuf,
}

impl ModelFiles {
    /// Make the pair of files one listener needs.
    pub fn new(model: impl Into<PathBuf>, speech_finder: impl Into<PathBuf>) -> Self {
        let (model, speech_finder) = (model.into(), speech_finder.into());
        Self {
            model,
            speech_finder,
        }
    }
}

/// Where to run the listening model. The speech finder uses the processor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Device {
    /// Pick an available device, falling back to the processor.
    #[default]
    Auto,
    /// Use only the processor.
    Cpu,
    /// Require a Vulkan graphics card and the `vulkan` feature.
    Vulkan,
    /// Require Apple Metal and the `metal` feature.
    Metal,
    /// Require NVIDIA CUDA and the `cuda` feature.
    Cuda,
    /// Require AMD ROCm and the `rocm` feature.
    Rocm,
}

/// One complete recording, with channel samples interleaved in playback order.
#[derive(Clone, Copy, PartialEq)]
pub struct Sound<'a> {
    /// Finite amplitudes, normally between -1 and 1. Stereo alternates left, right.
    pub samples: &'a [f32],
    /// Samples per second per channel, from 8,000 through 192,000.
    pub rate: u32,
    /// Number of channels per frame, at least one.
    pub channels: u16,
}

impl fmt::Debug for Sound<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sound")
            .field("rate", &self.rate)
            .field("channels", &self.channels)
            .finish_non_exhaustive()
    }
}

/// Options for one recording. By default the model chooses the language and keeps fillers.
#[derive(Clone, Debug, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each speech option is independent"
)]
pub struct Settings {
    /// A code from [`Listener::languages`]. Only `Some("en")` enables English rules.
    pub language: Option<String>,
    /// Keep punctuation and capitalization. On by default.
    pub punctuation: bool,
    /// Interpret spoken English quotation marks. On by default.
    pub spoken_quotes: bool,
    /// Ask Nano for clean text instead of verbatim speech. Off by default.
    pub remove_uh: bool,
    /// Remove repeated English false starts. Off by default.
    pub remove_stutters: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            punctuation: true,
            spoken_quotes: true,
            remove_uh: false,
            remove_stutters: false,
        }
    }
}

/// A space-delimited part of the text, sometimes a whole sentence in Japanese or Chinese.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Word {
    /// Original spelling with surrounding punctuation.
    pub text: String,
    /// Milliseconds from the start of the original recording to the first spoken part.
    pub start_ms: u64,
    /// Milliseconds from the start of the original recording to the end of the last part.
    pub end_ms: u64,
}

impl fmt::Debug for Word {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Word")
            .field("start_ms", &self.start_ms)
            .field("end_ms", &self.end_ms)
            .finish_non_exhaustive()
    }
}

/// A complete answer. Silence gives empty text and no words.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Heard {
    /// The words joined by single spaces.
    pub text: String,
    /// Words in recording order, including their times.
    pub words: Vec<Word>,
    /// Whether the speech finder heard someone speak.
    pub speech: bool,
}

impl fmt::Debug for Heard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Heard")
            .field("speech", &self.speech)
            .finish_non_exhaustive()
    }
}

/// A one-way stop signal. Give a clone to the thread that can stop this recording.
#[derive(Clone, Debug, Default)]
pub struct Cancel(transcribe_cpp::CancelToken);

impl Cancel {
    /// Make a fresh signal for one call to [`Listener::listen`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop the call at the next checkpoint. This also sets every clone.
    pub fn cancel(&self) {
        self.0.cancel();
    }

    fn check(&self) -> Result<(), Error> {
        if self.0.is_cancelled() {
            Err(Error::Stopped)
        } else {
            Ok(())
        }
    }
}

/// Why the listener could not load or return a complete answer.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    /// A required file could not be opened for reading.
    #[error("cannot read model file {0:?}")]
    Unreadable(PathBuf),
    /// The file is not a listening model.
    #[error("invalid listening model {0:?}")]
    InvalidModel(PathBuf),
    /// The file is not a speech finder.
    #[error("invalid speech finder {0:?}")]
    InvalidSpeechFinder(PathBuf),
    /// The requested language is not available in this model.
    #[error("unknown language {code:?}; available codes: {}", .known.join(", "))]
    UnknownLanguage {
        /// Code supplied by the caller.
        code: String,
        /// Codes advertised by the loaded model.
        known: Vec<String>,
    },
    /// The recording does not meet the requirements of [`Sound`].
    #[error("unusable sound: {0}")]
    UnusableSound(&'static str),
    /// The engine would write recordings to disk.
    #[error("TRANSCRIBE_DUMP_DIR is set: the engine would write recordings to disk")]
    DumpDir,
    /// The caller requested cancellation.
    #[error("stopped")]
    Stopped,
    /// Recognition failed or returned an incomplete answer.
    #[error("speech recognition failed")]
    Engine,
}

/// Reusable models for one recording at a time. A listener can move between threads.
#[derive(Debug)]
pub struct Listener {
    finder: VadSession,
    nano: Session,
    languages: Vec<String>,
}

impl Listener {
    /// Open both models and silence the native engine's process-wide diagnostics.
    ///
    /// # Errors
    /// Returns [`Error::DumpDir`] if `TRANSCRIBE_DUMP_DIR` is set, a file error for
    /// unreadable or invalid models, or [`Error::Engine`] if the requested device or
    /// session cannot start.
    pub fn load(files: &ModelFiles, device: Device) -> Result<Self, Error> {
        static QUIET: Once = Once::new();
        if std::env::var_os("TRANSCRIBE_DUMP_DIR").is_some_and(|dir| !dir.is_empty()) {
            return Err(Error::DumpDir);
        }
        QUIET.call_once(transcribe_cpp::disable_logging);
        let backend = match device {
            Device::Auto => Backend::Auto,
            Device::Cpu => Backend::Cpu,
            Device::Vulkan => Backend::Vulkan,
            Device::Metal => Backend::Metal,
            Device::Cuda => Backend::Cuda,
            Device::Rocm => Backend::Rocm,
        };
        let model = load(&files.model, backend, Role::Asr)?;
        let finder = load(&files.speech_finder, Backend::Cpu, Role::Vad)?;
        Ok(Self {
            languages: model.capabilities().map_err(engine_error)?.languages,
            finder: finder
                .vad_session_with(&VadSessionOptions { n_threads: 1 })
                .map_err(engine_error)?,
            nano: model
                .session_with(&SessionOptions {
                    n_threads: 4,
                    ..SessionOptions::default()
                })
                .map_err(engine_error)?,
        })
    }

    /// Language codes accepted by this model, such as `en` for English.
    pub fn languages(&self) -> &[String] {
        &self.languages
    }

    /// Transcribe the recording without writing it or its text to disk.
    ///
    /// # Errors
    /// Returns [`Error::UnknownLanguage`] before inspecting sound, [`Error::UnusableSound`]
    /// for malformed input, [`Error::Stopped`] on cancellation, or [`Error::Engine`] on
    /// recognition failure. The listener remains usable with a fresh [`Cancel`].
    pub fn listen(
        &mut self,
        sound: Sound<'_>,
        settings: &Settings,
        cancel: &Cancel,
    ) -> Result<Heard, Error> {
        cancel.check()?;
        if let Some(code) = &settings.language
            && !self.languages.contains(code)
        {
            return Err(Error::UnknownLanguage {
                code: code.clone(),
                known: self.languages.clone(),
            });
        }
        sound.check()?;
        cancel.check()?;
        let pcm = sound.mono()?;
        cancel.check()?;
        if pcm.is_empty() {
            return Ok(Heard::default());
        }
        self.finder.set_cancel_token(&cancel.0);
        let options = VadOptions {
            threshold: 0.35,
            min_speech_ms: 100,
            ..VadOptions::default()
        };
        let found = self.finder.run(&pcm, &options).map_err(engine_error)?;
        let mut speech = found.segments;
        cancel.check()?;
        if speech.is_empty() {
            return Ok(Heard::default());
        }
        audio::confirm_pauses(&pcm, &mut speech, &mut self.finder, &options, cancel)?;
        let recording = Recording::trim(pcm, &speech)?;
        cancel.check()?;
        let cuts = recording.cuts();
        cancel.check()?;
        let options = RunOptions {
            language: settings.language.clone(),
            timestamps: TimestampKind::Word,
            transcript_style: if settings.remove_uh {
                TranscriptStyle::Clean
            } else {
                TranscriptStyle::Verbatim
            },
            ..RunOptions::default()
        };
        self.nano.set_cancel_token(&cancel.0);
        let mut words = decode(&recording, &cuts, cancel, |pcm| {
            self.nano.run(pcm, &options)
        })?;
        cancel.check()?;
        if settings.language.as_deref() == Some("en") {
            rules::apply(&mut words, settings);
        }
        cancel.check()?;
        if !settings.punctuation {
            punctuation::remove(&mut words);
        }
        cancel.check()?;
        let text = words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        Ok(Heard {
            text,
            words,
            speech: true,
        })
    }
}

fn load(path: &Path, backend: Backend, role: Role) -> Result<Model, Error> {
    let invalid = || {
        if role == Role::Asr {
            Error::InvalidModel(path.to_owned())
        } else {
            Error::InvalidSpeechFinder(path.to_owned())
        }
    };
    let model = Model::load_with(
        path,
        &ModelOptions {
            backend,
            ..ModelOptions::default()
        },
    )
    .map_err(|e| match e.kind() {
        ErrorKind::ModelFileNotFound | ErrorKind::Nul => Error::Unreadable(path.to_owned()),
        ErrorKind::ModelLoad if std::fs::File::open(path).is_err() || path.is_dir() => {
            Error::Unreadable(path.to_owned())
        }
        ErrorKind::ModelLoad | ErrorKind::UnsupportedRole => invalid(),
        _ => engine_error(e),
    })?;
    if !model.roles().contains(role) {
        return Err(invalid());
    }
    Ok(model)
}

// Native errors can own a partial transcript, even when their display text looks harmless.
#[expect(
    clippy::needless_pass_by_value,
    reason = "`map_err` hands the error over"
)]
fn engine_error(error: transcribe_cpp::Error) -> Error {
    match error.kind() {
        ErrorKind::Aborted => Error::Stopped,
        _ => Error::Engine,
    }
}

fn decode(
    recording: &Recording,
    cuts: &[usize],
    cancel: &Cancel,
    mut run: impl FnMut(&[f32]) -> transcribe_cpp::Result<Transcript>,
) -> Result<Vec<Word>, Error> {
    let mut words = Vec::new();
    let mut previous = 0;
    for piece in cuts.windows(2) {
        cancel.check()?;
        let (start, end) = (piece[0], piece[1]);
        let result = run(&recording.samples[start..end]).map_err(engine_error)?;
        cancel.check()?;
        let mut right = words::timed(&result, recording, start..end);
        if start != 0 {
            let window = start - 8 * SECOND..(start + 8 * SECOND).min(recording.samples.len());
            match run(&recording.samples[window.clone()]) {
                Ok(answer) => {
                    let heard = words::timed(&answer, recording, window);
                    seam::repair(&mut words[previous..], &mut right, &heard);
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::OutputTruncated | ErrorKind::OutputRepetition
                    ) => {}
                Err(e) => return Err(engine_error(e)),
            }
        }
        previous = words.len();
        words.append(&mut right);
    }
    Ok(words)
}
