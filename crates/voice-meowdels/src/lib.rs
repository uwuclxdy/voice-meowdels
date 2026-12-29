//! Transcribe a finished recording locally.
//!
//! [`ModelList`] knows the published models, [`Store`] installs one into a folder, and
//! [`Listener`] turns a recording into text with it. Only [`ModelList::fetch`] and
//! [`Store::install`] go online.
//!
//! ```no_run
//! use voice_meowdels::{Cancel, Device, Listener, ModelFiles, Settings, Sound};
//! // From `Store::install`, or files of your own.
//! let files = ModelFiles::new("model.gguf", "speech-finder.gguf");
//! let mut listener = Listener::load(&files, Device::Auto)?;
//! let silence = Sound { samples: &[0.0; 48_000], rate: 48_000, channels: 1 };
//! let heard = listener.listen(silence, &Settings::default(), &Cancel::new())?;
//! assert!(!heard.speech);
//! # Ok::<(), voice_meowdels::Error>(())
//! ```

mod audio;
mod content;
mod download;
mod list;
mod punctuation;
mod rules;
mod seam;
mod store;
#[cfg(test)]
mod tests;
mod words;

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::{fmt, io};

use transcribe_cpp::{
    Backend, ErrorKind, Feature, Model, ModelOptions, Role, RunOptions, Session, SessionOptions,
    TimestampKind, Transcript, TranscriptStyle, VadOptions, VadSession, VadSessionOptions,
};

use audio::{Recording, SECOND};

pub use list::{Entry, ModelList};
pub use store::{Installed, Progress, Store};

/// Local files used to recognize words and distinguish speech from silence.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelFiles {
    /// Speech-to-text model in GGUF format, such as Cohere Transcribe 2 Nano or Parakeet Ultra.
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
///
/// Later versions can add options, so start from the defaults and set what you need:
///
/// ```
/// use voice_meowdels::Settings;
///
/// let mut settings = Settings::default();
/// settings.language = Some("en".into());
/// settings.remove_uh = true;
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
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
    /// Remove filled pauses such as `uh` and `um`: a model's clean style, or by rule
    /// for English. Off by default.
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

/// An app that could write this would not build with the next option.
///
/// ```compile_fail,E0639
/// let settings = voice_meowdels::Settings {
///     remove_uh: true,
///     ..voice_meowdels::Settings::default()
/// };
/// ```
#[cfg(doctest)]
struct SettingsAreOpen;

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

/// A one-way stop signal. Give a clone to the thread that can stop the call.
#[derive(Clone, Debug, Default)]
pub struct Cancel(transcribe_cpp::CancelToken);

impl Cancel {
    /// Make a fresh signal for one call, such as [`Listener::listen`] or [`Store::install`].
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

/// Why a call did not give what it was asked for.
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
    /// The model list could not be downloaded.
    #[error("model list unreachable")]
    ListUnreachable,
    /// The text is not a model list.
    #[error("invalid model list")]
    ListInvalid,
    /// The model list needs a newer version of this library.
    #[error("model list too new for this version")]
    ListTooNew,
    /// This version cannot run the model, or its entry in the list is damaged or unsafe.
    #[error("model entry refused")]
    EntryRefused,
    /// A file of a model could not be downloaded to its end.
    #[error("cannot download {file:?}")]
    Unreachable {
        /// Name of the file in the list.
        file: String,
    },
    /// A downloaded file is not the one in the list. It has been deleted.
    #[error("wrong content in {file:?}")]
    WrongFile {
        /// Name of the file in the list.
        file: String,
    },
    /// No space is left for the model.
    #[error("disk full")]
    DiskFull,
    /// The folder of the models could not be read or written.
    #[error("cannot use the model folder: {0}")]
    Storage(io::ErrorKind),
}

/// Reusable models for one recording at a time. A listener can move between threads.
#[derive(Debug)]
pub struct Listener {
    finder: VadSession,
    recognizer: Session,
    languages: Vec<String>,
    clean_style: bool,
}

impl Listener {
    /// Open both models and silence the native engine's process-wide diagnostics.
    ///
    /// Takes every model that [`ModelList::listening`] offers.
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
        let clean_style = model.supports(Feature::TranscriptStyle);
        let finder = load(&files.speech_finder, Backend::Cpu, Role::Vad)?;
        Ok(Self {
            languages: model.capabilities().map_err(engine_error)?.languages,
            clean_style,
            finder: finder
                .vad_session_with(&VadSessionOptions { n_threads: 1 })
                .map_err(engine_error)?,
            recognizer: model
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
            transcript_style: if !self.clean_style {
                TranscriptStyle::Default
            } else if settings.remove_uh {
                TranscriptStyle::Clean
            } else {
                TranscriptStyle::Verbatim
            },
            ..RunOptions::default()
        };
        self.recognizer.set_cancel_token(&cancel.0);
        let mut words = decode(&recording, &cuts, cancel, |pcm| {
            self.recognizer.run(pcm, &options)
        })?;
        cancel.check()?;
        if settings.language.as_deref() == Some("en") {
            if settings.remove_uh && !self.clean_style {
                rules::remove_fillers(&mut words);
            }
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

#[expect(
    clippy::needless_pass_by_value,
    reason = "`map_err` hands the error over"
)]
fn storage_error(error: io::Error) -> Error {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Error::DiskFull,
        kind => Error::Storage(kind),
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
