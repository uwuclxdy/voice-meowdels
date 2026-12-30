//! Own words: the files, the word list and its preparation.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;
use std::sync::Arc;

use crate::Error;
use crate::sounds::Sounds;

mod apply;
mod find;
mod hear;
#[cfg(test)]
pub(crate) mod tests;

#[cfg(test)]
pub(crate) use apply::{Choice, pick, unknown_rank};
pub(crate) use apply::{Settled, apply};
#[cfg(test)]
pub(crate) use find::{Candidate, Class, candidates, parts};
#[cfg(test)]
pub(crate) use hear::rank;
pub(crate) use hear::{Allowed, allowed};

const SOFTWARE: &str = include_str!("software.txt");

/// The four word files (`lexicon.bin`, `names.tsv`, `g2p.bin`, `shapes.txt`).
#[derive(Clone)]
pub struct Words(Arc<Sounds>);

impl fmt::Debug for Words {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Words").finish_non_exhaustive()
    }
}

#[cfg(test)]
impl Words {
    pub(crate) fn sounds(&self) -> &Arc<Sounds> {
        &self.0
    }
}

impl Words {
    /// Read the word files in `folder`.
    ///
    /// # Errors
    /// Returns [`Error::InvalidWords`] for a file that is missing, cut or not a word file.
    pub fn open(folder: impl AsRef<Path>) -> Result<Self, Error> {
        Ok(Self(Arc::new(Sounds::open(folder.as_ref())?)))
    }

    /// Prepare a list once, for [`Settings::repair`](crate::Settings::repair).
    ///
    /// # Errors
    /// Returns [`Error::OwnWordRefused`] with the place of the first refused own word.
    pub fn list(&self, own: &[OwnWord], software: Software) -> Result<WordList, Error> {
        let mut list = Repair {
            sounds: Arc::clone(&self.0),
            entries: Vec::new(),
            spelled: HashMap::new(),
        };
        for (index, word) in own.iter().enumerate() {
            let likes: Vec<&str> = word
                .likes
                .iter()
                .map(String::as_str)
                .filter(|like| !like.trim().is_empty())
                .collect();
            if !self.takes(&word.word, &likes) {
                return Err(Error::OwnWordRefused { index });
            }
            list.add(&word.word, &likes, true);
        }
        if software == Software::On {
            for word in SOFTWARE.split_whitespace() {
                if !list.spelled.contains_key(&letters(word)) {
                    list.add(word, &[], false);
                }
            }
        }
        Ok(WordList(Arc::new(list)))
    }

    /// Whether an own word can be repaired without harm to others.
    fn takes(&self, word: &str, likes: &[&str]) -> bool {
        let written = |c: char| c.is_ascii_alphanumeric() || " -._'".contains(c);
        let parts = word.split([' ', '-', '.', '_']);
        let parts = parts.filter(|part| !part.is_empty()).count();
        let mut sounds = vec![0usize; likes.len()];
        let mut empty = false;
        for (at, like) in likes.iter().enumerate() {
            for token in like.split_whitespace() {
                let ways = self.0.readings(token);
                empty |= ways.is_empty();
                sounds[at] += ways.first().map_or(0, Vec::len);
            }
        }
        let own = self.0.readings(word);
        // Shorter ones would swallow words such as `are`.
        let long_enough = if likes.is_empty() {
            !own.is_empty() && own.iter().all(|ways| ways.len() >= 3)
        } else {
            !empty && sounds.iter().all(|&len| len >= 3)
        };
        word.chars().count() <= 40
            && (1..=3).contains(&parts)
            && (word.chars().all(written) || !likes.is_empty())
            && long_enough
    }
}

/// One own word, its spelling and how it may be said.
#[derive(Clone, PartialEq, Eq)]
pub struct OwnWord {
    word: String,
    likes: Vec<String>,
}

impl fmt::Debug for OwnWord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OwnWord").finish_non_exhaustive()
    }
}

impl OwnWord {
    /// A word written as the person writes it.
    pub fn new(word: impl Into<String>) -> Self {
        Self {
            word: word.into(),
            likes: Vec::new(),
        }
    }

    /// A word read by the sounds of `sounds_like` as well as its letters.
    pub fn said_like(word: impl Into<String>, sounds_like: impl Into<String>) -> Self {
        Self {
            word: word.into(),
            likes: vec![sounds_like.into()],
        }
    }
}

/// Whether the general software words join the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Software {
    /// Add the shipped software words.
    On,
    /// Keep the person's words alone.
    Off,
}

/// A prepared word list. Cloning is cheap and `Debug` shows no word.
#[derive(Clone)]
pub struct WordList(Arc<Repair>);

impl fmt::Debug for WordList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WordList").finish_non_exhaustive()
    }
}

impl PartialEq for WordList {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0.entries == other.0.entries
    }
}

impl Eq for WordList {}

impl WordList {
    pub(crate) fn repair(&self) -> &Repair {
        &self.0
    }
}

pub(crate) struct Repair {
    sounds: Arc<Sounds>,
    pub(crate) entries: Vec<Entry>,
    /// The entry of each word by its [`letters`].
    spelled: HashMap<String, usize>,
}

/// What tells a list word from others. `DeepSeek` and `deep-seek` are one, but `C++` and `C#` are
/// two, and neither is `C`. Letters, digits and signs count, without spaces and `-`, `.`, `_`, `'`.
fn letters(word: &str) -> String {
    let word = word.to_lowercase();
    let letters: String = word.chars().filter(|c| !" -._'".contains(*c)).collect();
    if letters.is_empty() { word } else { letters }
}

/// A word of the list.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) word: String,
    /// The person's own, not one of the software words.
    pub(crate) own: bool,
    /// A common word of the dictionary, which is right without its capitals too.
    everyday: bool,
    /// Every way to say it, and those that the person named, or every way again.
    reads: Vec<Vec<u8>>,
    said: Vec<Vec<u8>>,
    /// The word and what it sounds like, in letters.
    forms: Vec<String>,
}

impl Repair {
    /// Add a word, or more ways to say one that stands in the list.
    fn add(&mut self, word: &str, likes: &[&str], own: bool) {
        let sounds = &self.sounds;
        let at = *self.spelled.entry(letters(word)).or_insert_with(|| {
            let reads = sounds.readings(word);
            self.entries.push(Entry {
                word: word.to_owned(),
                own,
                everyday: sounds.everyday(word),
                said: reads.clone(),
                reads,
                forms: vec![word.replace('-', " ")],
            });
            self.entries.len() - 1
        });
        let entry = &mut self.entries[at];
        for like in likes {
            if entry.forms[1..].iter().any(|form| form == like) {
                continue;
            }
            if entry.forms.len() == 1 {
                entry.said.clear();
            }
            entry.forms.push((*like).to_owned());
            let ways = like.split_whitespace();
            let way = ways.filter_map(|token| sounds.readings(token).into_iter().next());
            let way = way.collect::<Vec<_>>().concat();
            for ways in [&mut entry.said, &mut entry.reads] {
                if !ways.contains(&way) {
                    ways.push(way.clone());
                }
            }
        }
    }
}
