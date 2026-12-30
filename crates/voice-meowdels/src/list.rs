use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::num::NonZeroU32;
use std::path::Path;

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::content::Content;
use crate::download::{Client, Failure};
use crate::{Cancel, Error, ModelFiles, store};

#[cfg(test)]
mod tests;

const ADDRESS: &str = "https://raw.githubusercontent.com/uwuclxdy/voice-meowdels/mommy/models.json";
/// A list has a few dozen kilobytes. The limit keeps a broken server from filling the memory.
const MAX_BYTES: usize = 4 << 20;
const SCHEMA: u64 = 1;
/// The version of `tts_meowdels` word files this library reads.
const WORDS_VERSION: &str = "0.1.0";
const WORDS_FILES: [(&str, &str); 4] = [
    ("lexicon", "lexicon.bin"),
    ("g2p", "g2p.bin"),
    ("names", "names.tsv"),
    ("shapes", "shapes.txt"),
];

/// The published models an app can offer.
///
/// ```
/// # let json = r#"{ "schema": 1, "models": [] }"#;
/// use voice_meowdels::ModelList;
///
/// let list = ModelList::read(json)?;
/// for model in list.listening(Some("en")) {
///     println!("{} by {}, {} bytes", model.name(), model.author(), model.bytes());
/// }
/// # assert_eq!(list.json(), json);
/// # Ok::<(), voice_meowdels::Error>(())
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelList {
    json: String,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Version {
    schema: u64,
}

#[derive(Deserialize)]
struct Models<'a> {
    #[serde(borrow)]
    models: Vec<&'a RawValue>,
}

impl ModelList {
    /// Download the current list. The request says nothing about the person, app or device.
    ///
    /// # Errors
    /// Returns [`Error::ListUnreachable`] if the list cannot be downloaded, [`Error::Stopped`]
    /// on cancellation, or an error of [`ModelList::read`].
    pub fn fetch(cancel: &Cancel) -> Result<Self, Error> {
        cancel.check()?;
        let lost = |failure: Failure| failure.into_error(Error::ListUnreachable);
        let client = Client::new();
        let body = client.get(ADDRESS, 0, cancel).map_err(lost)?;
        body.start(cancel).map_err(lost)?;
        let mut json = Vec::new();
        while let Some(chunk) = body.next(cancel).map_err(lost)? {
            json.extend(chunk);
            if json.len() > MAX_BYTES {
                return Err(Error::ListInvalid);
            }
        }
        Self::read(str::from_utf8(&json).map_err(|_| Error::ListInvalid)?)
    }

    /// Read a list that the app has kept, without a connection. See [`ModelList::json`].
    ///
    /// # Errors
    /// Returns [`Error::ListTooNew`] if the list needs a newer version of this library, or
    /// [`Error::ListInvalid`] if the text is no list. One damaged or unsafe entry is no error:
    /// it is left out.
    pub fn read(json: &str) -> Result<Self, Error> {
        let invalid = |_| Error::ListInvalid;
        let Version { schema } = serde_json::from_str(json).map_err(invalid)?;
        if schema == 0 {
            return Err(Error::ListInvalid);
        }
        if schema > SCHEMA {
            return Err(Error::ListTooNew);
        }
        let Models { models } = serde_json::from_str(json).map_err(invalid)?;
        Ok(Self {
            json: json.to_owned(),
            entries: models
                .into_iter()
                .filter_map(|entry| Entry::read(entry.get()).ok())
                .collect(),
        })
    }

    /// The text of the list, for the app to keep and to [`read`](ModelList::read) when offline.
    pub fn json(&self) -> &str {
        &self.json
    }

    /// The speech-to-text models this version can run, in the order of the list: the first one
    /// is the one to recommend.
    ///
    /// With a language code such as `sl` these are the models that know this language.
    pub fn listening(&self, language: Option<&str>) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |entry| {
            entry.listener_files().is_some()
                && language.is_none_or(|code| entry.languages().iter().any(|known| known == code))
        })
    }

    /// The word file entries this version can read for a language such as `en`, in list order.
    ///
    /// [`Store::install_words`](crate::Store::install_words) installs one for
    /// [`Words::open`](crate::Words::open).
    pub fn words(&self, language: &str) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |entry| {
            entry.has_words() && entry.languages().iter().any(|known| known == language)
        })
    }

    /// All models of the list, also those that need another program or a newer version of this
    /// library. [`Store::install`](crate::Store::install) refuses the ones that do.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

/// One revision of one model, as the list describes it.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    json: String,
    facts: Facts,
    bytes: u64,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
struct Facts {
    id: String,
    revision: NonZeroU32,
    name: String,
    author: String,
    job: String,
    languages: Vec<String>,
    licence: String,
    page: String,
    engine: Engine,
    files: Vec<ListedFile>,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
struct Engine {
    name: String,
    min_version: String,
    #[serde(rename = "type")]
    model_type: String,
    files: BTreeMap<String, String>,
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
pub(crate) struct ListedFile {
    pub(crate) name: String,
    pub(crate) url: String,
    #[serde(flatten)]
    pub(crate) content: Content,
}

impl Entry {
    /// The only way to make an entry, from a list or from a store: whoever holds one can use
    /// its names as file names and its addresses for a download.
    pub(crate) fn read(json: &str) -> Result<Self, Error> {
        let facts: Facts = serde_json::from_str(json).map_err(|_| Error::EntryRefused)?;
        let bytes = facts
            .files
            .iter()
            .try_fold(0_u64, |sum, file| sum.checked_add(file.content.bytes))
            .filter(|_| facts.is_safe())
            .ok_or(Error::EntryRefused)?;
        Ok(Self {
            json: json.to_owned(),
            facts,
            bytes,
        })
    }

    /// The name of the model for programs, such as `parakeet-ultra`. It never changes.
    pub fn id(&self) -> &str {
        &self.facts.id
    }

    /// The version of its files, counted from 1.
    pub fn revision(&self) -> u32 {
        self.facts.revision.get()
    }

    /// The name of the model for people.
    pub fn name(&self) -> &str {
        &self.facts.name
    }

    /// Who made the model.
    pub fn author(&self) -> &str {
        &self.facts.author
    }

    /// What the model does: `listen` turns speech into text, `speak` text into speech.
    pub fn job(&self) -> &str {
        &self.facts.job
    }

    /// The codes of the languages it knows, such as `en`.
    pub fn languages(&self) -> &[String] {
        &self.facts.languages
    }

    /// The licence of the model, such as `Apache-2.0`.
    pub fn licence(&self) -> &str {
        &self.facts.licence
    }

    /// The https address of the page about the model.
    pub fn page(&self) -> &str {
        &self.facts.page
    }

    /// The size of all its files together.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub(crate) fn json(&self) -> &str {
        &self.json
    }

    pub(crate) fn files(&self) -> &[ListedFile] {
        &self.facts.files
    }

    /// Whether each file of `other` is one of its files too, with the same name and content.
    pub(crate) fn has_files_of(&self, other: &Self) -> bool {
        other.files().iter().all(|wanted| {
            self.files()
                .iter()
                .any(|file| file.name == wanted.name && file.content == wanted.content)
        })
    }

    /// The files a listener loads from `folder`, or `None` if this version cannot run them.
    pub(crate) fn model_files(&self, folder: &Path) -> Option<ModelFiles> {
        let (model, speech_finder) = self.listener_files()?;
        Some(ModelFiles::new(
            folder.join(model),
            folder.join(speech_finder),
        ))
    }

    /// Whether this version can read the entry's word files.
    pub(crate) fn has_words(&self) -> bool {
        let Facts { job, engine, .. } = &self.facts;
        job == "words"
            && engine.name == "tts_meowdels"
            && engine.model_type == "english-words"
            && WORDS_FILES
                .iter()
                .all(|(key, name)| engine.files.get(*key).is_some_and(|file| file == name))
            && version_ok(&engine.min_version, WORDS_VERSION)
    }

    fn listener_files(&self) -> Option<(&str, &str)> {
        let Facts { job, engine, .. } = &self.facts;
        if job != "listen"
            || engine.name != "transcribe.cpp"
            || !matches!(engine.model_type.as_str(), "cohere_v2" | "parakeet")
            || !version_ok(&engine.min_version, &transcribe_cpp::version())
        {
            return None;
        }
        let model = engine.files.get("model")?;
        let speech_finder = engine.files.get("speech_finder")?;
        Some((model, speech_finder))
    }
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id())
            .field("revision", &self.revision())
            .finish_non_exhaustive()
    }
}

impl Facts {
    fn is_safe(&self) -> bool {
        let mut names = HashSet::new();
        is_id(&self.id)
            && is_https(&self.page)
            && self.files.iter().all(|file| {
                // Some file systems take `A` and `a` for the same name.
                let name = file.name.to_ascii_lowercase();
                is_plain(&name)
                    && name != store::ENTRY
                    && name.strip_suffix(".part").is_none()
                    && names.insert(name)
                    && is_https(&file.url)
            })
            && self
                .engine
                .files
                .values()
                .all(|name| self.files.iter().any(|file| file.name == *name))
    }
}

/// Whether `id` can name a model's folder. The lock files `.<id>-<revision>.lock` lie beside it.
pub(crate) fn is_id(id: &str) -> bool {
    is_plain(id) && !(id.starts_with('.') && id.to_ascii_lowercase().ends_with(".lock"))
}

/// Whether `name` is a single file name on every system.
///
/// Windows drops a dot at the end, and would take `entry.json.` for `entry.json`, and keeps
/// its device names whatever the case or extension.
fn is_plain(name: &str) -> bool {
    !name.is_empty()
        && !name.ends_with('.')
        && !is_device_name(name)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'))
}

fn is_https(address: &str) -> bool {
    address.starts_with("https://")
}

/// Whether `min_version` is not newer than `ours`.
fn version_ok(min_version: &str, ours: &str) -> bool {
    match (version(min_version), version(ours)) {
        (Some(min), Some(ours)) => min <= ours,
        _ => false,
    }
}

/// The numbers of a version, to compare: `0.10.0` is newer than `0.9`, and `0.6` is `0.6.0`.
fn version(text: &str) -> Option<Vec<u64>> {
    let mut numbers = text
        .split('.')
        .map(|number| number.parse().ok())
        .collect::<Option<Vec<u64>>>()?;
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    Some(numbers)
}
