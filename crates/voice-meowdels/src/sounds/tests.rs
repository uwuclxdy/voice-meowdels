//! Word files made by hand, for the tests of the repair.

use std::io;
use std::path::Path;

use super::*;

/// Word, level and phones.
type Lexicon<'a> = &'a [(&'a str, u8, &'a [&'a str])];
type Names<'a> = &'a [(&'a str, &'a str)];

fn encode_lexicon(lexicon: Lexicon<'_>) -> Vec<u8> {
    let mut entries = lexicon.to_vec();
    entries.sort_by_key(|entry| entry.0);
    let mut bytes = Vec::new();
    for (word, level, phones) in entries {
        bytes.extend_from_slice(word.as_bytes());
        bytes.extend([b'\t', b'0' + level]);
        for name in phones {
            let id = phone_id(name).expect("phone");
            let slot = if id < 24 { id } else { 24 + (id - 24) * 3 };
            bytes.push(0x21 + slot);
        }
        bytes.push(b'\n');
    }
    bytes
}

fn encode_names(names: Names<'_>) -> String {
    let lines = names.iter().map(|(word, said)| format!("{word}\t{said}\n"));
    lines.collect()
}

impl Sounds {
    /// `modelled` stands in for what the letter-to-sound model says.
    pub(crate) fn for_test(
        lexicon: Lexicon<'_>,
        names: Names<'_>,
        modelled: &[(&str, &[&str])],
    ) -> Self {
        let lexicon = parse_lexicon(&encode_lexicon(lexicon)).expect("lexicon");
        let names = parse_names(encode_names(names).as_bytes()).expect("names");
        let sounds = Self::new(
            lexicon,
            names,
            g2p::load(&g2p::tiny_file()).expect("tiny model"),
        );
        for (word, phones) in modelled {
            let phones = phones.iter().filter_map(|name| phone_id(name)).collect();
            let mut said = sounds.modelled.lock().expect("lock poisoned");
            said.insert((*word).to_owned(), phones);
        }
        sounds
    }
}

pub(crate) fn write_files(folder: &Path, lexicon: Lexicon<'_>, names: Names<'_>) -> io::Result<()> {
    std::fs::create_dir_all(folder)?;
    std::fs::write(folder.join("lexicon.bin"), encode_lexicon(lexicon))?;
    std::fs::write(folder.join("names.tsv"), encode_names(names))?;
    std::fs::write(folder.join("g2p.bin"), g2p::tiny_file())?;
    std::fs::write(folder.join("shapes.txt"), "b c d\ne f g\n")?;
    Ok(())
}
