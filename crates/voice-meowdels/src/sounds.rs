//! Reading written words as base ARPAbet phones and measuring their distance.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use crate::Error;
use crate::g2p::{self, G2p};

const PHONES: usize = 39;
/// The number of the first vowel.
const VOWELS: usize = 24;

/// Consonants then vowels, in the order the lexicon and the model number them.
const BASE: [&str; PHONES] = [
    "B", "CH", "D", "DH", "F", "G", "HH", "JH", "K", "L", "M", "N", "NG", "P", "R", "S", "SH", "T",
    "TH", "V", "W", "Y", "Z", "ZH", "AA", "AE", "AH", "AO", "AW", "AY", "EH", "ER", "EY", "IH",
    "IY", "OW", "OY", "UH", "UW",
];

/// Where the mouth forms each vowel: how open, and how far back.
const VOWEL_POS: [(f32, f32); PHONES - VOWELS] = [
    (1.0, 0.75),
    (0.9, 0.25),
    (0.65, 0.6),
    (0.8, 0.95),
    (0.85, 0.75),
    (0.8, 0.45),
    (0.65, 0.2),
    (0.5, 0.5),
    (0.45, 0.1),
    (0.25, 0.15),
    (0.0, 0.0),
    (0.5, 0.95),
    (0.6, 0.85),
    (0.25, 0.8),
    (0.0, 0.9),
];

const LETTER: [&str; 26] = [
    "EY",
    "B IY",
    "S IY",
    "D IY",
    "IY",
    "EH F",
    "JH IY",
    "EY CH",
    "AY",
    "JH EY",
    "K EY",
    "EH L",
    "EH M",
    "EH N",
    "OW",
    "P IY",
    "K Y UW",
    "AA R",
    "EH S",
    "T IY",
    "Y UW",
    "V IY",
    "D AH B AH L Y UW",
    "EH K S",
    "W AY",
    "Z IY",
];

const DIGIT: [&str; 10] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine",
];

/// What it costs to take one sound for another where neither two vowels nor the usual price
/// decide.
const PAIRS: [(f32, &str); 5] = [
    (0.3, "T/D S/Z F/V K/G P/B SH/ZH CH/JH TH/DH"),
    (
        0.45,
        "TH/T TH/F TH/S TH/D DH/D DH/V DH/Z DH/T M/N N/NG CH/SH JH/ZH S/SH Z/ZH W/V CH/T JH/D TH/V TH/Z DH/S",
    ),
    (0.5, "ER/R"),
    (
        0.7,
        "L/R L/W R/W M/NG P/T K/T B/D G/D P/K B/G B/V P/F Y/JH T/S D/Z F/S V/Z HH/F NG/G M/B N/D Z/JH S/CH F/P L/N",
    ),
    (0.8, "IY/Y UW/W OW/W"),
];

/// How `names.tsv` says a word.
enum Name {
    Spelled,
    Like(Vec<String>),
    Phones(Vec<u8>),
}

pub(crate) struct Sounds {
    lexicon: Vec<u8>,
    names: HashMap<String, Name>,
    g2p: G2p,
    /// What it costs to take one phone for another, and to drop one.
    swap: [[f32; PHONES]; PHONES],
    drop: [f32; PHONES],
    /// What the slow model said, because the same unknown word comes again and again.
    modelled: Mutex<HashMap<String, Vec<u8>>>,
}

#[cfg(test)]
pub(crate) mod tests;

fn phone_id(name: &str) -> Option<u8> {
    BASE.iter().position(|&p| p == name).map(|i| i as u8)
}

#[cfg(test)]
pub(crate) fn phone_name(id: u8) -> &'static str {
    BASE[usize::from(id)]
}

/// The lexicon and the model number a vowel once for each of its three stresses.
pub(crate) fn base_phone(stressed: usize) -> u8 {
    let phone = if stressed < VOWELS {
        stressed
    } else {
        VOWELS + (stressed - VOWELS) / 3
    };
    phone as u8
}

/// A vowel has a stress behind it and a consonant has none.
fn parse_phone(token: &str) -> Option<u8> {
    let base = token.strip_suffix(['0', '1', '2']);
    let id = phone_id(base.unwrap_or(token))?;
    ((usize::from(id) >= VOWELS) == base.is_some()).then_some(id)
}

fn spelled(word: &str) -> Vec<u8> {
    word.bytes()
        .filter(u8::is_ascii_lowercase)
        .flat_map(|letter| LETTER[usize::from(letter - b'a')].split(' '))
        .filter_map(phone_id)
        .collect()
}

pub(crate) fn norm(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|&c| !c.is_whitespace() && !" -._'".contains(c))
        .collect()
}

/// `ReviewZ` -> `Review Z`; `Next.js` -> `Next js`; numbers as words.
pub(crate) fn parts(tok: &str) -> Vec<String> {
    let mut spaced = String::new();
    let mut after_small = false;
    for c in tok.chars() {
        if after_small && c.is_ascii_uppercase() {
            spaced.push(' ');
        }
        after_small = c.is_ascii_lowercase();
        match c.to_digit(10) {
            Some(digit) => spaced.extend([" ", DIGIT[digit as usize], " "]),
            None => spaced.push(if c == '\u{2019}' { '\'' } else { c }),
        }
    }
    spaced
        .split(|c: char| !c.is_ascii_alphabetic() && c != '\'')
        .filter(|part| !part.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn read<T>(folder: &Path, name: &str, parse: impl FnOnce(&[u8]) -> Option<T>) -> Result<T, Error> {
    let path = folder.join(name);
    std::fs::read(&path)
        .ok()
        .and_then(|bytes| parse(&bytes))
        .ok_or(Error::InvalidWords(path))
}

/// Each line is a word, a tab, its level and its phones; the words are sorted.
fn parse_lexicon(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut previous: &[u8] = &[];
    for line in bytes.strip_suffix(b"\n")?.split(|&b| b == b'\n') {
        let tab = line.iter().position(|&b| b == b'\t')?;
        let (word, rest) = line.split_at(tab);
        let [_, level, phones @ ..] = rest else {
            return None;
        };
        if previous >= word
            || !word.iter().all(|&b| b.is_ascii_lowercase() || b == b'\'')
            || !(b'1'..=b'5').contains(level)
            || phones.is_empty()
            || phones.iter().any(|b| !(0x21..=0x21 + 68).contains(b))
        {
            return None;
        }
        previous = word;
    }
    Some(bytes.to_vec())
}

fn parse_names(bytes: &[u8]) -> Option<HashMap<String, Name>> {
    let text = std::str::from_utf8(bytes).ok()?;
    if !text.is_empty() && !text.ends_with('\n') {
        return None;
    }
    let mut names = HashMap::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (word, reading) = line.split_once('\t')?;
        if word.is_empty() || !word.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let reading = reading.trim();
        let name = if reading == "*" {
            Name::Spelled
        } else if let Some(like) = reading.strip_prefix("= ") {
            Name::Like(like.split(' ').map(ToOwned::to_owned).collect())
        } else {
            Name::Phones(reading.split(' ').map(parse_phone).collect::<Option<_>>()?)
        };
        if let Name::Like(words) = &name
            && words
                .iter()
                .any(|w| w.is_empty() || !w.chars().all(|c| c.is_ascii_lowercase() || c == '\''))
        {
            return None;
        }
        names.insert(word.to_owned(), name);
    }
    Some(names)
}

/// Two lines of small words. Nothing here reads them, but a cut file is a broken download.
fn parse_shapes(bytes: &[u8]) -> Option<()> {
    let text = std::str::from_utf8(bytes).ok()?;
    let lines: Vec<_> = text.trim_end_matches('\n').split('\n').collect();
    let word = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase());
    (lines.len() == 2 && lines.iter().all(|line| line.split(' ').all(word))).then_some(())
}

#[expect(
    clippy::suboptimal_flops,
    reason = "same vowel distance formula as the reference"
)]
fn costs() -> ([[f32; PHONES]; PHONES], [f32; PHONES]) {
    let swap = std::array::from_fn(|a| {
        std::array::from_fn(|b| match (a.checked_sub(VOWELS), b.checked_sub(VOWELS)) {
            _ if a == b => 0.0,
            (Some(a), Some(b)) => {
                let ((x, y), (u, v)) = (VOWEL_POS[a], VOWEL_POS[b]);
                let (dx, dy) = (x - u, y - v);
                (0.15 + 0.75 * (dx * dx + dy * dy).sqrt()).min(0.9)
            }
            (None, None) => 1.0,
            _ => 1.3,
        })
    });
    let mut costs: ([[f32; PHONES]; PHONES], _) = (
        swap,
        std::array::from_fn(|phone| match BASE[phone] {
            "AH" | "IH" | "HH" | "T" | "D" | "R" => 0.5,
            _ if phone >= VOWELS => 0.7,
            _ => 0.8,
        }),
    );
    for (cost, pairs) in PAIRS {
        for (a, b) in pairs.split(' ').filter_map(|pair| pair.split_once('/')) {
            if let (Some(a), Some(b)) = (phone_id(a), phone_id(b)) {
                costs.0[usize::from(a)][usize::from(b)] = cost;
                costs.0[usize::from(b)][usize::from(a)] = cost;
            }
        }
    }
    costs
}

impl Sounds {
    pub(crate) fn open(folder: &Path) -> Result<Self, Error> {
        let lexicon = read(folder, "lexicon.bin", parse_lexicon)?;
        let names = read(folder, "names.tsv", parse_names)?;
        let g2p = read(folder, "g2p.bin", g2p::load)?;
        read(folder, "shapes.txt", parse_shapes)?;
        Ok(Self::new(lexicon, names, g2p))
    }

    fn new(lexicon: Vec<u8>, names: HashMap<String, Name>, g2p: G2p) -> Self {
        let (swap, drop) = costs();
        Self {
            lexicon,
            names,
            g2p,
            swap,
            drop,
            modelled: Mutex::default(),
        }
    }

    /// What the dictionary has for a word: the level, then its phones.
    fn entry(&self, word: &str) -> Option<&[u8]> {
        let mut lines = &self.lexicon[..];
        while !lines.is_empty() {
            let start = lines[..lines.len() / 2]
                .iter()
                .rposition(|&b| b == b'\n')
                .map_or(0, |at| at + 1);
            let end = start + lines[start..].iter().position(|&b| b == b'\n')?;
            let tab = start + lines[start..end].iter().position(|&b| b == b'\t')?;
            match word.as_bytes().cmp(&lines[start..tab]) {
                Ordering::Equal => return Some(&lines[tab + 1..end]),
                Ordering::Less => lines = &lines[..start],
                Ordering::Greater => lines = &lines[end + 1..],
            }
        }
        None
    }

    /// How common a word of the dictionary is, from 1 for the most common to 5.
    pub(crate) fn level(&self, word: &str) -> Option<u8> {
        self.entry(word).map(|entry| entry[0] - b'0')
    }

    pub(crate) fn has_name(&self, word: &str) -> bool {
        self.names.contains_key(word)
    }

    pub(crate) fn everyday(&self, word: &str) -> bool {
        matches!(self.level(&norm(word)), Some(1..=3))
    }

    /// The level of a word of the dictionary or the names, also with `'s` behind it.
    pub(crate) fn known(&self, tok: &str) -> Option<u8> {
        let low = tok.to_lowercase();
        let low = low.trim_matches('\'');
        self.level(low)
            .or_else(|| self.level(low.strip_suffix("'s")?))
            .or_else(|| self.has_name(low).then_some(5))
    }

    /// The edit distance of two readings, divided by the longer length.
    pub(crate) fn distance(&self, a: &[u8], b: &[u8]) -> f32 {
        let mut previous = vec![0.0f32; b.len() + 1];
        for (j, &q) in b.iter().enumerate() {
            previous[j + 1] = previous[j] + self.drop[usize::from(q)];
        }
        let mut current = previous.clone();
        for &p in a {
            let p = usize::from(p);
            current[0] = previous[0] + self.drop[p];
            for (j, &q) in b.iter().enumerate() {
                let q = usize::from(q);
                current[j + 1] = (previous[j] + self.swap[p][q])
                    .min(previous[j + 1] + self.drop[p])
                    .min(current[j] + self.drop[q]);
            }
            std::mem::swap(&mut previous, &mut current);
        }
        previous[b.len()] / a.len().max(b.len()).max(1) as f32
    }

    /// The reading of a word that neither the names nor the dictionary have.
    fn modelled(&self, word: &str) -> Vec<u8> {
        let lock = || self.modelled.lock().expect("lock poisoned");
        let known = lock().get(word).cloned();
        known.unwrap_or_else(|| {
            let read = word.as_bytes().chunks(20);
            let phones: Vec<u8> = read.flat_map(|part| self.g2p.phones(part)).collect();
            lock().insert(word.to_owned(), phones.clone());
            phones
        })
    }

    fn said(&self, part: &str) -> Vec<u8> {
        let word = part.trim_matches('\'');
        if word.len() <= 1 {
            return spelled(word);
        }
        match self.names.get(word) {
            Some(Name::Spelled) => return spelled(word),
            Some(Name::Like(words)) => return words.iter().flat_map(|w| self.said(w)).collect(),
            Some(Name::Phones(phones)) => return phones.clone(),
            None => {}
        }
        if let Some(entry) = self.entry(part).or_else(|| self.entry(word)) {
            let phones = entry[1..].iter();
            return phones.map(|&b| base_phone(usize::from(b - 0x21))).collect();
        }
        if let Some(base) = word.strip_suffix("'s") {
            let mut phones = self.said(base);
            phones.extend(phone_id("Z"));
            return phones;
        }
        self.modelled(&word.replace('\'', ""))
    }

    /// The ways to say a written word, the likeliest first.
    pub(crate) fn readings(&self, tok: &str) -> Vec<Vec<u8>> {
        let mut all: Vec<Vec<u8>> = vec![Vec::new()];
        for part in parts(tok) {
            let low = part.to_ascii_lowercase();
            // `API` is spelled; `NASA`, which the dictionary has, and `KUBERNETES` can be words.
            let spells = (2..=6).contains(&part.len())
                && part.bytes().all(|b| b.is_ascii_uppercase())
                && !self.has_name(&low);
            let ways = if !spells {
                vec![self.said(&low)]
            } else if part.len() > 4 || self.level(&low).is_some() {
                vec![spelled(&low), self.said(&low)]
            } else {
                vec![spelled(&low)]
            };
            all = together(&all, &ways, 6);
        }
        let mut unique: Vec<Vec<u8>> = Vec::new();
        for reading in all {
            if !reading.is_empty() && !unique.contains(&reading) {
                unique.push(reading);
            }
        }
        unique
    }
}

/// Each reading of `first` with each of `second` behind it, at most `most`.
pub(crate) fn together(first: &[Vec<u8>], second: &[Vec<u8>], most: usize) -> Vec<Vec<u8>> {
    first
        .iter()
        .flat_map(|a| second.iter().map(|b| [&a[..], b].concat()))
        .take(most)
        .collect()
}
