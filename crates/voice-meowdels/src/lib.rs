//! Turn speech into text locally.
//!
//! [`ModelList`] knows the published models, [`Store`] installs one into a folder, and
//! [`Listener`] turns a recording into text with it, or gives text while a person speaks
//! ([`Listener::live`]). [`Words`] spells a person's own words right. Only [`ModelList::fetch`]
//! and the installs of [`Store`] go online.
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
mod g2p;
#[cfg(test)]
mod golden_tests;
mod hearing;
mod list;
mod live;
mod punctuation;
mod repair;
mod rules;
mod seam;
mod sounds;
mod store;
mod stretches;
#[cfg(test)]
mod tests;
mod words;

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::{fmt, io};

use transcribe_cpp::{
    Backend, ErrorKind, Feature, Model, ModelOptions, Role, Session, SessionOptions, VadSession,
    VadSessionOptions,
};

pub use list::{Entry, ModelList};
pub use live::{Live, LiveText, Microphone};
pub use repair::{OwnWord, Software, WordList, Words};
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

/// What to do with filled pauses such as `uh` and `um`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum RemoveUh {
    /// Keep them.
    #[default]
    No,
    /// Leave out those shorter than 0.45 s, in English only.
    Short,
    /// Leave out every one: a model's clean style, or by rule for English.
    All,
}

/// Options for one recording. By default the model chooses the language and keeps fillers.
///
/// Later versions can add options, so start from the defaults and set what you need:
///
/// ```
/// use voice_meowdels::{RemoveUh, Settings};
///
/// let mut settings = Settings::default();
/// settings.language = Some("en".into());
/// settings.remove_uh = RemoveUh::All;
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
    /// What to do with filled pauses such as `uh` and `um`. Keep them by default.
    pub remove_uh: RemoveUh,
    /// Remove repeated English false starts. Off by default.
    pub remove_stutters: bool,
    /// Repair misheard words from this list. Off by default.
    pub repair: Option<WordList>,
    /// End the open live text in `...` during a pause. Off by default.
    pub live_dots: bool,
}

impl Settings {
    fn is_english(&self) -> bool {
        self.language.as_deref() == Some("en")
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            punctuation: true,
            spoken_quotes: true,
            remove_uh: RemoveUh::No,
            remove_stutters: false,
            repair: None,
            live_dots: false,
        }
    }
}

/// An app that could write this would not build with the next option.
///
/// ```compile_fail,E0639
/// let settings = voice_meowdels::Settings {
///     remove_uh: voice_meowdels::RemoveUh::All,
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
    pub(crate) hesitation_ms: Option<u64>,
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
    /// The live call has given its text, is finishing, or is gone.
    #[error("live call closed")]
    Closed,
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
    /// A word file is missing, cut or not a word file.
    #[error("invalid word files {0:?}")]
    InvalidWords(PathBuf),
    /// An own word is empty, too long, has too many parts or signs, or sounds too short.
    #[error("own word {index} refused")]
    OwnWordRefused {
        /// Place of the word in the list.
        index: usize,
    },
}

/// Reusable models for one recording at a time. A listener can move between threads.
#[derive(Debug)]
pub struct Listener {
    finder: VadSession,
    recognizer: Session,
    languages: Vec<String>,
    clean_style: bool,
    spelling_scores: bool,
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
        let spelling_scores = model.supports(Feature::SpellingScores);
        let finder = load(&files.speech_finder, Backend::Cpu, Role::Vad)?;
        Ok(Self {
            languages: model.capabilities().map_err(engine_error)?.languages,
            clean_style,
            spelling_scores,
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
        self.check_language(settings)?;
        sound.check()?;
        cancel.check()?;
        self.transcribe(sound.mono()?, settings, cancel)
    }

    /// Give the text of sound while it is recorded, at `rate` Hz with `channels` channels.
    ///
    /// [`Microphone::push`] takes the sound on the thread that records, [`Live::look`] gives the
    /// text so far on another one, and [`Live::finish`] gives what [`listen`](Self::listen) gives.
    ///
    /// ```no_run
    /// use voice_meowdels::{Cancel, Device, Listener, ModelFiles, Settings};
    /// let files = ModelFiles::new("model.gguf", "speech-finder.gguf");
    /// let mut listener = Listener::load(&files, Device::Auto)?;
    /// let (microphone, mut live) = listener.live(48_000, 2, &Settings::default())?;
    /// microphone.push(&[0.0; 960])?;
    /// let text = live.look(&Cancel::new())?;
    /// println!("{} {}", text.fixed, text.open);
    /// let heard = live.finish(&Cancel::new())?;
    /// println!("{}", heard.text);
    /// # Ok::<(), voice_meowdels::Error>(())
    /// ```
    ///
    /// # Errors
    /// Returns [`Error::UnknownLanguage`], or [`Error::UnusableSound`] for a rate or a number
    /// of channels that [`Sound`] does not take.
    pub fn live(
        &mut self,
        rate: u32,
        channels: u16,
        settings: &Settings,
    ) -> Result<(Microphone, Live<'_>), Error> {
        self.check_language(settings)?;
        Live::start(self, rate, channels, settings)
    }

    fn check_language(&self, settings: &Settings) -> Result<(), Error> {
        match &settings.language {
            Some(code) if !self.languages.contains(code) => Err(Error::UnknownLanguage {
                code: code.clone(),
                known: self.languages.clone(),
            }),
            _ => Ok(()),
        }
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
