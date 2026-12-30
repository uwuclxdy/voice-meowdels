use std::sync::Arc;

use transcribe_cpp::{Token, Transcript, Word as Row};

use super::*;
use crate::rules::Rules;
use crate::sounds::tests::write_files;
use crate::words::{Spoken, Written, joined};
use crate::{Settings, Word};

const LEX: &[(&str, u8, &[&str])] = &[
    ("cloud", 1, &["K", "L", "AW", "D"]),
    ("cloth", 1, &["K", "L", "AO", "TH"]),
    ("closed", 1, &["K", "L", "OW", "Z", "D"]),
    ("door", 1, &["D", "AO", "R"]),
    ("code", 1, &["K", "OW", "D"]),
    ("reviews", 1, &["R", "IY", "V", "Y", "UW", "Z"]),
    ("header", 1, &["HH", "EH", "D", "ER"]),
    ("page", 1, &["P", "EY", "JH"]),
    ("the", 1, &["DH", "AH"]),
    ("is", 1, &["IH", "Z"]),
    ("down", 1, &["D", "AW", "N"]),
    ("again", 1, &["AH", "G", "EH", "N"]),
    ("a", 1, &["AH"]),
    ("of", 1, &["AH", "V"]),
    ("deep", 1, &["D", "IY", "P"]),
    ("seek", 1, &["S", "IY", "K"]),
    ("visual", 1, &["V", "IH", "ZH", "AH", "W", "AH", "L"]),
    ("studio", 1, &["S", "T", "UW", "D", "IY", "OW"]),
    ("see", 1, &["S", "IY"]),
    ("plus", 1, &["P", "L", "AH", "S"]),
    ("voice", 1, &["V", "OY", "S"]),
    ("for", 1, &["F", "AO", "R"]),
    ("quote", 1, &["K", "W", "OW", "T"]),
    ("unquote", 1, &["AH", "N", "K", "W", "OW", "T"]),
    ("uh", 1, &["AH"]),
];

const NAMES: &[(&str, &str)] = &[
    ("clauth", "K L AO1 TH"),
    ("herdr", "HH ER1 D ER0"),
    ("reviewzy", "R IY1 V Y UW0 Z IY0"),
    ("psps", "P IY1 EH1 S P IY1 EH1 S"),
];

/// What the letter-to-sound model would say.
const MODELLED: &[(&str, &[&str])] = &[("clouth", &["K", "L", "AW", "TH"])];

pub(crate) fn sounds() -> Words {
    Words(Arc::new(Sounds::for_test(LEX, NAMES, MODELLED)))
}

fn texts(words: &[Word]) -> Vec<String> {
    words.iter().map(|w| w.text.clone()).collect()
}

fn word(text: &str, start_ms: u64, end_ms: u64) -> Word {
    Word {
        text: text.into(),
        start_ms,
        end_ms,
        hesitation_ms: None,
    }
}

fn timed(text: &str) -> Vec<Word> {
    text.split(' ')
        .enumerate()
        .map(|(i, text)| word(text, 200 * i as u64, 200 * i as u64 + 100))
        .collect()
}

fn piece_and_result(texts: &[&str], p: f32) -> (Vec<Word>, Transcript) {
    let piece: Vec<Word> = texts
        .iter()
        .enumerate()
        .map(|(i, text)| word(text, 1000 * i as u64, 1000 * i as u64 + 500))
        .collect();
    let tokens = texts
        .iter()
        .enumerate()
        .map(|(i, text)| Token {
            text: format!(" {text}"),
            p,
            word_index: i32::try_from(i).expect("index fits"),
            ..Token::default()
        })
        .collect();
    let rows = piece
        .iter()
        .enumerate()
        .map(|(i, w)| Row {
            text: w.text.clone(),
            t0_ms: w.start_ms as i64,
            t1_ms: w.end_ms as i64,
            first_token: i32::try_from(i).expect("index fits"),
            n_tokens: 1,
            ..Row::default()
        })
        .collect();
    let result = Transcript {
        text: texts.join(" "),
        tokens,
        words: rows,
        ..Transcript::default()
    };
    (piece, result)
}

fn stand_in(value: f32) -> impl FnMut(i64, i64, &[&str]) -> Result<Vec<f32>, Error> {
    move |_, _, spellings| {
        Ok(spellings
            .iter()
            .map(|s| if s.contains("clauth") { value } else { 0.0 })
            .collect())
    }
}

/// The words as they are after the repair alone.
fn repaired(list: &WordList, words: &[Word], allowed: &[Allowed]) -> Vec<Word> {
    let mut written = Written::all(words);
    let known = words.len();
    apply(
        list.repair(),
        &mut written,
        allowed,
        known,
        &mut Settled::default(),
    );
    written.into_iter().map(Word::from).collect()
}

/// What the model heard when it gives each word the probability `p`, and `clauth` the score
/// `value` against what it wrote.
pub(crate) fn heard(list: &WordList, text: &str, p: f32, value: f32) -> Spoken {
    let texts: Vec<_> = text.split(' ').collect();
    let (words, result) = piece_and_result(&texts, p);
    let allowed = allowed(list.repair(), &result, &words, stand_in(value)).unwrap();
    Spoken { words, allowed }
}

fn scored(list: &WordList, text: &str, p: f32, value: f32) -> String {
    let spoken = heard(list, text, p, value);
    texts(&repaired(list, &spoken.words, &spoken.allowed)).join(" ")
}

#[test]
fn a_real_word_is_repaired_when_the_model_was_unsure_and_the_sound_fits() {
    let words = sounds();
    let list = words
        .list(&[OwnWord::new("clauth")], Software::Off)
        .unwrap();
    for (spoken, p, value, expected) in [
        ("Cloud", 0.94, -29.0, "clauth"),
        ("Cloud", 0.96, -29.0, "Cloud"),
        ("Cloud", 0.94, -31.0, "Cloud"),
        ("Cloth", 0.94, -99.0, "clauth"),
        ("Clouth", 0.99, 0.0, "clauth"),
    ] {
        let got = scored(&list, spoken, p, value);
        assert_eq!(got, expected, "{spoken:?} p {p} value {value}");
    }
}

#[test]
fn right_words_stay_when_the_model_was_sure() {
    let words = sounds();
    let own = [
        OwnWord::new("clauth"),
        OwnWord::new("herdr"),
        OwnWord::new("reviewzy"),
    ];
    let list = words.list(&own, Software::Off).unwrap();
    for sentence in [
        "The cloud is down again",
        "a closed door",
        "code reviews",
        "the header of the page",
    ] {
        assert_eq!(scored(&list, sentence, 0.99, 0.0), sentence);
    }
}

fn piece_of(text: &str) -> Vec<Word> {
    text.split_whitespace()
        .enumerate()
        .map(|(i, text)| word(text, 100 * i as u64, 100 * i as u64 + 50))
        .collect()
}

#[test]
fn known_endings_keep_words_and_misheard_words_repair() {
    let mut lex = LEX.to_vec();
    let said: &[&str] = &["B", "AE", "T"];
    let extra = [
        "are", "argument", "audio", "button", "cache", "function", "gray", "in", "its", "list",
        "menu", "method", "mutate", "out", "place", "rate", "recheck", "slow", "stub", "support",
        "ted", "this", "three", "we",
    ];
    lex.extend(extra.map(|word| (word, 3u8, said)));
    let modelled: &[(&str, &[&str])] = &[
        ("caching", &["K", "R", "EY", "T"]),
        ("cerde", &["S", "ER", "D", "IY"]),
        ("clouth", &["K", "L", "AW", "TH"]),
        ("codecs", &["K", "OW", "D", "EH", "K", "S"]),
        ("codex", &["K", "OW", "D", "EH", "K", "S"]),
        ("crate", &["K", "R", "EY", "T"]),
        ("grayed", &["K", "R", "EY", "T"]),
        ("grep", &["G", "R", "EH", "P"]),
        ("grepped", &["G", "R", "EH", "P", "T"]),
        ("herdrs", &["HH", "ER", "D", "ER", "Z"]),
        ("limiter", &["L", "IH", "M", "IH", "T", "ER"]),
        ("linter", &["L", "IH", "N", "T", "ER"]),
        ("logs", &["L", "AA", "G", "Z"]),
        ("margon", &["M", "AA", "R", "K", "D", "AW", "N"]),
        ("markdown", &["M", "AA", "R", "K", "D", "AW", "N"]),
        ("meowdels", &["M", "OW", "D", "AH", "L", "Z"]),
        ("meowdells", &["M", "OW", "D", "AH", "L", "Z"]),
        ("modeler", &["M", "AA", "D", "AH", "L", "ER"]),
        ("modelers", &["M", "AA", "D", "AH", "L", "ER", "Z"]),
        ("mutates", &["M", "Y", "UW", "T", "EH", "K", "S"]),
        ("mutex", &["M", "Y", "UW", "T", "EH", "K", "S"]),
        ("natlify", &["N", "EH", "T", "L", "AH", "F", "AY"]),
        ("netlify", &["N", "EH", "T", "L", "AH", "F", "AY"]),
        ("pandas", &["P", "AE", "N", "D", "AH", "S"]),
        ("pandoc", &["P", "AE", "N", "D", "AH", "K"]),
        ("regex", &["R", "IY", "G", "EH", "K", "S"]),
        ("rechecks", &["R", "IY", "G", "EH", "K", "S"]),
        ("reviewsy", &["R", "IY", "V", "Y", "UW", "Z", "IY"]),
        ("script", &["S", "K", "R", "IH", "P", "T"]),
        ("serde", &["S", "ER", "D", "IY"]),
        ("stubbed", &["K", "R", "EY", "T"]),
        (
            "subscript",
            &["S", "AH", "B", "S", "K", "R", "IH", "P", "T"],
        ),
        ("type", &["T", "AY", "P"]),
    ];
    let sounds = Words(Arc::new(Sounds::for_test(&lex, NAMES, modelled)));
    let own = ["clauth", "herdr", "reviewzy", "psps", "meowdels"].map(OwnWord::new);
    let list = sounds.list(&own, Software::On).unwrap();
    for text in [
        "This function mutates the list in place",
        "The method mutates its argument",
        "We support three audio codecs",
        "The codecs are slow",
        "The button is grayed out in the menu",
        "rechecks",
        "caching",
        "stubbed",
        "rate limiter",
        "modelers",
        "modeler's",
        "subscript",
        "Pandoc",
        "I grepped the logs",
    ] {
        let got = texts(&repaired(&list, &timed(text), &[])).join(" ");
        assert_eq!(got, text);
    }
    for (misheard, expected) in [
        ("Clouth", "clauth"),
        ("Reviewsy", "reviewzy"),
        ("CERDE", "serde"),
        ("Natlify", "Netlify"),
        ("Margon", "markdown"),
        ("meowdells", "meowdels"),
        ("the PSPS is", "the psps is"),
    ] {
        let got = texts(&repaired(&list, &timed(misheard), &[])).join(" ");
        assert_eq!(got, expected, "{misheard}");
    }
    let level = |word| crate::repair::find::level(sounds.sounds(), word);
    for misheard in [
        "Clouth",
        "Clouths",
        "Reviewsy",
        "CERDE",
        "Natlify",
        "Margon",
        "meowdells",
        "herdrs",
        "teds",
    ] {
        assert_eq!(level(misheard), None, "{misheard}");
    }
    assert_eq!(level("PSPS"), Some(5));
    let teds = candidates(list.repair(), &parts(["teds"]), 0, 0.26);
    assert!(!teds.is_empty());
    assert!(teds.iter().all(|candidate| candidate.class == Class::Non));
}

#[test]
fn repairs_follow_the_links_of_the_engine_when_tokens_and_words_differ() {
    let words = sounds();
    let own = [OwnWord::new("clauth")];
    let list = words.list(&own, Software::Off).expect("list");
    let text = "Clouth — $25.50 ... 東京  Cloud";
    let tokens = vec![
        (" Clouth", 0.99, 0),
        (" ", 0.5, -1),
        ("—", 0.5, -1),
        (" $", 0.75, 1),
        ("2", 0.999, 1),
        ("5.", 0.89, 1),
        ("5", 0.998, 1),
        ("0", 0.999, 1),
        (" ", 0.5, -1),
        ("...", 0.5, -1),
        (" ", 0.5, -1),
        ("東", 0.99, 2),
        ("京", 0.99, 3),
        (" ", 0.5, -1),
        (" Cloud", 0.94, 4),
    ]
    .into_iter()
    .map(|(text, p, word_index)| Token {
        text: text.into(),
        p,
        word_index,
        ..Token::default()
    })
    .collect();
    let rows = [
        ("Clouth", 100, 300, 0, 1),
        ("$25.50", 500, 800, 3, 5),
        ("東", 900, 1000, 11, 1),
        ("京", 1000, 1100, 12, 1),
        ("Cloud", 1200, 1400, 14, 1),
    ]
    .into_iter()
    .map(|(text, t0_ms, t1_ms, first_token, n_tokens)| Row {
        text: text.into(),
        t0_ms,
        t1_ms,
        first_token,
        n_tokens,
        ..Row::default()
    })
    .collect();
    let result = Transcript {
        text: text.into(),
        tokens,
        words: rows,
        ..Transcript::default()
    };
    let piece = piece_of(text);
    let sound = allowed(list.repair(), &result, &piece, stand_in(-29.0)).unwrap();
    let piece = repaired(&list, &piece, &sound);
    assert_eq!(
        texts(&piece),
        ["clauth", "—", "$25.50", "...", "東京", "clauth"]
    );

    // An unmatched word keeps only its own candidate; its matched neighbour still repairs.
    let text = "Cloud — Cloud";
    let tokens = [
        (" Cloud", 0.94, 0),
        (" ", 0.5, -1),
        ("—", 0.5, -1),
        (" ", 0.5, -1),
        (" Cloud", 0.94, -1),
    ]
    .into_iter()
    .map(|(text, p, word_index)| Token {
        text: text.into(),
        p,
        word_index,
        ..Token::default()
    })
    .collect();
    let rows = [Row {
        text: "Cloud".into(),
        t0_ms: 100,
        t1_ms: 300,
        first_token: 0,
        n_tokens: 1,
        ..Row::default()
    }]
    .into_iter()
    .collect();
    let result = Transcript {
        text: text.into(),
        tokens,
        words: rows,
        ..Transcript::default()
    };
    let piece = piece_of(text);
    let sound = allowed(list.repair(), &result, &piece, stand_in(-29.0)).unwrap();
    let piece = repaired(&list, &piece, &sound);
    assert_eq!(texts(&piece), ["clauth", "—", "Cloud"]);
}

fn letters_name(index: usize) -> String {
    let a = char::from(b'a' + (index % 26) as u8);
    let b = char::from(b'a' + (index / 26 % 26) as u8);
    let c = char::from(b'a' + (index / 676 % 26) as u8);
    format!("w{a}{b}{c}")
}

#[test]
fn thousand_word_list_repairs_with_its_last_word() {
    let others: Vec<String> = (0..999).map(letters_name).collect();
    let others = others.iter().map(|name| (name.as_str(), "B AE1 T"));
    let names: Vec<_> = NAMES.iter().copied().chain(others).collect();
    let words = Words(Arc::new(Sounds::for_test(LEX, &names, MODELLED)));
    let mut own: Vec<OwnWord> = (0..999).map(|i| OwnWord::new(letters_name(i))).collect();
    own.push(OwnWord::new("clauth"));
    let list = words.list(&own, Software::Off).expect("list");
    assert_eq!(list.repair().entries.len(), 1000);
    let piece = repaired(&list, &[word("Clouth", 0, 100)], &[]);
    assert_eq!(texts(&piece), ["clauth"]);
}

#[test]
fn own_words_are_refused_by_place_or_taken() {
    let words = sounds();
    let refused = |own: Vec<OwnWord>| words.list(&own, Software::Off).unwrap_err();
    assert_eq!(
        refused(vec![OwnWord::new("")]),
        Error::OwnWordRefused { index: 0 }
    );
    assert_eq!(
        refused(vec![OwnWord::new("clauth"), OwnWord::new("C++")]),
        Error::OwnWordRefused { index: 1 }
    );
    assert_eq!(
        refused(vec![OwnWord::new("R")]),
        Error::OwnWordRefused { index: 0 }
    );
    assert_eq!(
        refused(vec![OwnWord::new("a".repeat(41))]),
        Error::OwnWordRefused { index: 0 }
    );
    assert_eq!(
        refused(vec![OwnWord::new("a-b-c-d")]),
        Error::OwnWordRefused { index: 0 }
    );
    let signs = "!\"#$%&()*+,/:;<=>?@[\\]^`{|}~€©±§µ¿¡“”‘’—–…†‡•°";
    let signs: Vec<char> = signs.chars().take(41).collect();
    assert_eq!(signs.len(), 41);
    for sign in signs {
        let bad = format!("a{sign}b");
        assert_eq!(
            refused(vec![OwnWord::new("clauth"), OwnWord::new(bad)]),
            Error::OwnWordRefused { index: 1 },
            "{sign:?}"
        );
    }
    let list = words
        .list(
            &[
                OwnWord::said_like("C++", "see plus plus"),
                OwnWord::new("herdr-voice"),
                OwnWord::new("visual studio"),
                OwnWord::new("psps"),
                OwnWord::new("psps"),
            ],
            Software::Off,
        )
        .expect("taken");
    assert_eq!(list.repair().entries.len(), 4);
}

#[test]
fn words_that_differ_in_a_sign_are_two() {
    let own = [
        OwnWord::said_like("C++", "see plus plus"),
        OwnWord::said_like("C#", "see closed"),
        OwnWord::said_like("東京", "cloud door"),
        OwnWord::said_like("大阪", "cloud page"),
    ];
    let list = sounds().list(&own, Software::Off).unwrap();
    for (spoken, expected) in [
        ("a see plus plus door", "a C++ door"),
        ("a see closed door", "a C# door"),
        ("a cloud door", "a 東京"),
        ("a cloud page", "a 大阪"),
        ("a C door", "a C door"),
    ] {
        assert_eq!(scored(&list, spoken, 0.5, 0.0), expected);
    }
}

#[test]
fn letters_that_are_not_plain_english_are_letters() {
    let lexicon: &[(&str, u8, &[&str])] = &[
        ("cafe", 1, &["K", "AE", "F", "EY"]),
        ("d", 1, &["D", "IY"]),
        ("flat", 1, &["F", "L", "AE", "T"]),
        ("good", 1, &["G", "UH", "D"]),
        ("is", 1, &["IH", "Z"]),
        ("it", 1, &["IH", "T"]),
        ("land", 1, &["L", "AE", "N", "D"]),
        ("load", 1, &["L", "OW", "D"]),
        ("nave", 1, &["N", "EY", "V"]),
        ("oh", 1, &["OW"]),
        ("old", 1, &["OW", "L", "D"]),
        ("silent", 1, &["S", "AY", "L", "AH", "N", "T"]),
        ("so", 1, &["S", "OW"]),
        ("the", 1, &["DH", "AH"]),
    ];
    let words = Words(Arc::new(Sounds::for_test(lexicon, NAMES, MODELLED)));
    let own = [
        OwnWord::said_like("Åland", "oh land"),
        OwnWord::said_like("Špela", "oh load"),
        OwnWord::said_like("Žiga", "oh load"),
        OwnWord::said_like("naïve", "nave"),
        OwnWord::said_like("Łódź", "load"),
        OwnWord::said_like("привет", "oh load"),
        OwnWord::said_like("cafe\u{301}", "cafe"),
        OwnWord::new("land"),
    ];
    let list = words.list(&own, Software::Off).expect("list");
    for accented in ["Åland", "Špela", "Žiga", "naïve", "Łódź", "привет"] {
        let piece = repaired(&list, &[word(accented, 0, 100)], &[]);
        assert_eq!(texts(&piece), [accented], "{accented}");
    }
    for text in [
        "the land is flat",
        "it is so good",
        "the nave is old",
        "the d is silent",
    ] {
        let piece = repaired(&list, &timed(text), &[]);
        assert_eq!(texts(&piece).join(" "), text, "{text}");
    }
    assert_eq!(list.repair().entries.len(), own.len());
    let text = "the cafe\u{301} is good";
    assert_eq!(scored(&list, text, 0.5, 0.0), text);
}

#[test]
fn a_short_sounds_like_is_refused() {
    let words = sounds();
    let refused = |own: Vec<OwnWord>| words.list(&own, Software::Off).unwrap_err();
    for own in [
        OwnWord::said_like("CLI", "see"),
        OwnWord::said_like("herdr", "the"),
    ] {
        assert_eq!(
            refused(vec![OwnWord::said_like("clauth", "cloth"), own]),
            Error::OwnWordRefused { index: 1 }
        );
    }
    let list = words
        .list(&[OwnWord::said_like("C++", "see plus plus")], Software::Off)
        .expect("C++ said like see plus plus");
    assert_eq!(list.repair().entries.len(), 1);
}

#[test]
fn a_small_list_word_keeps_the_capital_of_its_sentence() {
    let words = sounds();
    let list = words
        .list(
            &[OwnWord::new("DeepSeek"), OwnWord::new("clauth")],
            Software::Off,
        )
        .expect("list");
    let piece = repaired(&list, &timed("Clauth is deepseek"), &[]);
    assert_eq!(texts(&piece), ["Clauth", "is", "DeepSeek"]);
}

#[test]
fn marks_and_times_join_and_split() {
    let words = sounds();
    let own = [OwnWord::new("DeepSeek"), OwnWord::new("visual studio")];
    let list = words.list(&own, Software::Off).expect("list");
    let piece = repaired(
        &list,
        &[word("(deep", 100, 200), word("seek),", 200, 300)],
        &[],
    );
    assert_eq!(piece, [word("(DeepSeek),", 100, 300)]);
    let one = repaired(&list, &[word("visualstudio", 100, 300)], &[]);
    assert_eq!(one, [word("visual", 100, 200), word("studio", 200, 300)]);
}

#[test]
fn repair_runs_after_stutters_before_quotes_and_punctuation() {
    let words = sounds();
    let own = [OwnWord::new("DeepSeek"), OwnWord::new("clauth")];
    let settings = Settings {
        language: Some("en".into()),
        repair: Some(words.list(&own, Software::Off).unwrap()),
        ..Settings::default()
    };
    let written = |text: &str, settings: &Settings| {
        let spoken = Spoken {
            words: timed(text),
            allowed: Vec::new(),
        };
        let rules = Rules::new(settings, false);
        let (words, _) = rules.write(&spoken, spoken.words.len(), &mut Settled::default());
        joined(words.iter().map(|word| word.text.as_str()))
    };
    let stutters = Settings {
        remove_stutters: true,
        ..settings.clone()
    };
    let text = "for the, for the deep seek";
    assert_eq!(written(text, &stutters), "for the DeepSeek");
    let hesitations = Settings {
        remove_uh: crate::RemoveUh::All,
        ..settings.clone()
    };
    assert_eq!(written("uh Clouth", &hesitations), "clauth");
    assert_eq!(written("quote Clouth unquote", &settings), "\"clauth\"");
    let bare = Settings {
        punctuation: false,
        ..settings.clone()
    };
    assert_eq!(written("deep seek", &bare), "deepseek");
    let german = Settings {
        language: Some("de".into()),
        ..settings
    };
    assert_eq!(written("deep seek", &german), "deep seek");
}

#[test]
fn diagnostics_show_no_word_or_list_text() {
    let words = Words(Arc::new(Sounds::for_test(
        LEX,
        &[
            ("qzzx", "K L AO1 TH"),
            ("zorpq", "Z AO1 R P K"),
            ("vlimt", "V L IH1 M T"),
        ],
        MODELLED,
    )));
    let own = OwnWord::new("qzzx");
    let list = words
        .list(
            &[
                OwnWord::new("qzzx"),
                OwnWord::new("zorpq"),
                OwnWord::new("vlimt"),
            ],
            Software::Off,
        )
        .expect("list");
    let heard = crate::Heard {
        text: "zorpq vlimt".into(),
        words: vec![word("zorpq", 0, 1)],
        speech: true,
    };
    let debug = format!("{own:?} {list:?} {heard:?}");
    for secret in ["qzzx", "zorpq", "vlimt"] {
        assert!(!debug.contains(secret), "{secret}");
    }
    let error = words
        .list(&[OwnWord::new("qzzx"), OwnWord::new("Q++")], Software::Off)
        .unwrap_err();
    assert_eq!(error, Error::OwnWordRefused { index: 1 });
    let message = error.to_string();
    for secret in ["Q++", "qzzx"] {
        assert!(!message.contains(secret), "{secret}");
    }
}

#[test]
fn word_files_must_be_whole() {
    let base = std::env::temp_dir().join(format!("voice-meowdels-words-{}", std::process::id()));
    drop(std::fs::remove_dir_all(&base));
    let missing = base.join("missing");
    assert_eq!(
        Words::open(&missing).unwrap_err(),
        Error::InvalidWords(missing.join("lexicon.bin"))
    );
    let folder = base.join("ok");
    write_files(&folder, LEX, NAMES).expect("fixture");
    let opened = Words::open(&folder).expect("open");
    let list = opened
        .list(&[OwnWord::new("clauth")], Software::Off)
        .expect("list");
    assert_eq!(list.repair().entries.len(), 1);

    let g2p = folder.join("g2p.bin");
    let mut bytes = std::fs::read(&g2p).expect("g2p");
    bytes.truncate(bytes.len() - 10);
    std::fs::write(&g2p, &bytes).expect("cut");
    assert_eq!(Words::open(&folder).unwrap_err(), Error::InvalidWords(g2p));

    write_files(&folder, LEX, NAMES).expect("fixture");
    let names = folder.join("names.tsv");
    std::fs::write(&names, "clauth\tnot a phone\n").expect("names");
    assert_eq!(
        Words::open(&folder).unwrap_err(),
        Error::InvalidWords(names)
    );

    write_files(&folder, LEX, NAMES).expect("fixture");
    let shapes = folder.join("shapes.txt");
    std::fs::write(&shapes, "onlyone\n").expect("shapes");
    assert_eq!(
        Words::open(&folder).unwrap_err(),
        Error::InvalidWords(shapes)
    );

    write_files(&folder, LEX, NAMES).expect("fixture");
    let lex = folder.join("lexicon.bin");
    std::fs::write(&lex, "not a word file\n").expect("lexicon");
    assert_eq!(Words::open(&folder).unwrap_err(), Error::InvalidWords(lex));
    std::fs::remove_dir_all(&base).expect("cleanup");
}
