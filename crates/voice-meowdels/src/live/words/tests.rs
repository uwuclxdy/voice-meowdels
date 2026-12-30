use super::*;
use crate::repair::tests::{heard, sounds};
use crate::rules::is_filler;
use crate::{OwnWord, RemoveUh, Settings, Software, WordList};

fn timed(text: &str) -> Vec<Word> {
    text.split(' ')
        .zip(0..)
        .map(|(text, i)| Word {
            text: text.into(),
            start_ms: 1000 * i,
            end_ms: 1000 * i + 500,
            hesitation_ms: is_filler(text).then_some(300),
        })
        .collect()
}

fn english() -> Settings {
    Settings {
        language: Some("en".into()),
        ..Settings::default()
    }
}

fn plain() -> Settings {
    Settings {
        spoken_quotes: false,
        ..english()
    }
}

fn own_words() -> WordList {
    let own = ["clauth", "DeepSeek", "herdr-voice", "visual studio"].map(OwnWord::new);
    sounds().list(&own, Software::Off).unwrap()
}

fn live(settings: &Settings) -> LiveWords {
    LiveWords::new(Rules::new(settings, false))
}

impl LiveWords {
    /// Have the first `settled` of the words settled, and all of them heard.
    fn show(&mut self, words: &Spoken, settled: usize) {
        self.settled = words.clone();
        self.open = self.settled.split_off(settled);
        self.write();
    }

    fn whole(&self) -> String {
        let parts = [self.fixed.as_str(), self.rest.as_str()];
        joined(parts.into_iter().filter(|part| !part.is_empty()))
    }

    /// The fixed and the open text have to be what the rules make of all heard words at once.
    pub(crate) fn assert_whole(&self, settings: &Settings) {
        let mut spoken = self.settled.clone();
        spoken.append(self.open.clone());
        let mut once = Self::new(self.rules.clone());
        once.show(&spoken, 0);
        assert_eq!(once.fixed, "");
        assert_eq!(self.whole(), once.rest, "{settings:?}");
    }
}

/// Settle `heard` word by word, each time with nothing behind and then with two open words that
/// change once. With every set of rules, the fixed text and its rest have to be what the rules make of all words at once:
/// a word that was fixed too early would differ, be missing or stand twice.
pub(crate) fn assert_fixed_stands(heard: &[Word], list: Option<&WordList>) {
    for rules in 1..9 {
        let modes: &[RemoveUh] = if rules & 1 != 0 || rules == 8 {
            &[RemoveUh::No, RemoveUh::Short, RemoveUh::All]
        } else {
            &[RemoveUh::No]
        };
        for &remove_uh in modes {
            let settings = Settings {
                remove_uh,
                remove_stutters: rules & 2 != 0 || rules == 8,
                spoken_quotes: rules & 4 != 0 || rules == 8,
                punctuation: rules != 8,
                repair: list.cloned(),
                ..english()
            };
            let mut looks = live(&settings);
            for settled in 0..=heard.len() {
                let two = heard[..heard.len().min(settled + 2)].to_vec();
                let mut changed = two.clone();
                if let Some(last) = changed[settled..].last_mut() {
                    last.text.push('x');
                }
                for words in [heard[..settled].to_vec(), changed, two] {
                    let spoken = Spoken {
                        words,
                        allowed: Vec::new(),
                    };
                    looks.show(&spoken, settled);
                    looks.assert_whole(&settings);
                }
            }
        }
    }
}

#[test]
fn fixed_text_stands_in_long_and_mixed_texts() {
    let many = |word: &str| vec![word; 38].join(" ");
    for text in [
        "start hello, uh um. oh",
        "start hello, uh um. ah",
        "say quote hello meow end quote ...",
        "Get a quote from them and a quote from us.",
        &format!("he said {}", many("and")),
        &format!("say quote {} unquote.", many("word")),
        &format!("The, the header {}", many("and")),
        &format!("Uh, I think {} ready.", many("um")),
    ] {
        assert_fixed_stands(&timed(text), None);
    }
    let list = own_words();
    for text in [
        "I use deep seek and Clouth now",
        "for the, for the deep seek um, quote Clouth unquote.",
        "visualstudio, deep seek deep seek. Deep seek - deep, seek",
        "Clouth-based deep deep seek Clouth closed door",
        "um deep uh seek, uh, deep. Clouth",
    ] {
        assert_fixed_stands(&timed(text), Some(&list));
    }
}

#[test]
fn text_is_fixed_as_soon_as_no_rule_can_change_it() {
    let stutters = Settings {
        remove_stutters: true,
        ..plain()
    };
    let hesitations = Settings {
        remove_uh: RemoveUh::All,
        ..english()
    };
    let short = Settings {
        remove_uh: RemoveUh::Short,
        ..english()
    };
    let list = Settings {
        repair: Some(own_words()),
        ..plain()
    };
    let german = Settings {
        language: Some("de".into()),
        remove_uh: RemoveUh::All,
        remove_stutters: true,
        ..Settings::default()
    };
    let numbers = |range: std::ops::Range<u32>| {
        let words: Vec<_> = range.map(|n| format!("w{n}")).collect();
        words.join(" ")
    };
    let long_quote = format!("say quote {}", numbers(0..50));
    for (settings, settled, fixed) in [
        (plain(), "one two three", "one two three"),
        (german, "um the, the quote", "um the, the quote"),
        (english(), "one two three four", "one two"),
        (english(), "one two, three ... ,", "one"),
        (english(), "She said quote hello there", "She said"),
        (english(), "say hello end quote", "say hello end"),
        (hesitations, "start one hello, uh um.", "start"),
        (short.clone(), "start one hello, uh um.", "start"),
        (
            english(),
            &long_quote,
            &format!("say quote {}", numbers(0..48)),
        ),
        (stutters.clone(), &numbers(0..25), &numbers(0..5)),
        (
            stutters,
            &format!("he said{}", " and".repeat(23)),
            "he said",
        ),
        (list.clone(), "we like deep", "we"),
        (list.clone(), "we like deep seek", "we like"),
        (list.clone(), "we like deep seek now", "we like"),
        (list, "we like deep seek now then", "we like DeepSeek"),
    ] {
        let mut words = live(&settings);
        let settled = Spoken {
            words: timed(settled),
            allowed: Vec::new(),
        };
        words.show(&settled, settled.words.len());
        assert_eq!(words.fixed, fixed, "{settings:?}");
    }
    // A long hesitation stayed: the last two kept settled words hold it back.
    let long = timed("start one hello, uh um.")
        .into_iter()
        .map(|word| Word {
            hesitation_ms: is_filler(&word.text).then_some(700),
            ..word
        })
        .collect();
    let mut words = live(&short);
    let settled = Spoken {
        words: long,
        allowed: Vec::new(),
    };
    words.show(&settled, settled.words.len());
    assert_eq!(words.fixed, "start one hello,");
}

#[test]
fn a_measured_hesitation_is_judged_again_while_open_and_fixed_once_long() {
    let settings = Settings {
        remove_uh: RemoveUh::Short,
        ..english()
    };
    let measured = |text: &str, uh_ms: u64| Spoken {
        words: timed(text)
            .into_iter()
            .map(|word| Word {
                hesitation_ms: is_filler(&word.text).then_some(uh_ms),
                ..word
            })
            .collect(),
        allowed: Vec::new(),
    };
    let all = "hello uh there friend okay now then";
    let mut words = live(&settings);
    for _ in 0..2 {
        look(&mut words, measured(all, 300), 8000);
    }
    assert_eq!(words.fixed, "hello there");
    assert_eq!(words.rest, "friend okay now then");
    assert!(!words.whole().contains("uh"));

    let mut words = live(&settings);
    let mut last = String::new();
    for _ in 0..2 {
        look(&mut words, measured(all, 700), 8000);
        assert!(words.fixed.starts_with(&last));
        last.clone_from(&words.fixed);
    }
    assert_eq!(words.fixed, "hello uh there");
    assert_eq!(words.whole(), all);

    // Still open, the same hesitation goes from short to long, and appears.
    let mut words = live(&settings);
    let mut open = measured("hello uh there", 300);
    words.show(&open, 1);
    assert_eq!(words.whole(), "hello there");
    open.words[1].hesitation_ms = Some(700);
    words.show(&open, 1);
    assert_eq!(words.whole(), "hello uh there");
    assert_eq!(words.fixed, "");
}

#[test]
fn a_long_quotation_loses_no_word_when_it_is_closed_after_all() {
    let text = format!("say quote{} unquote and more", " word".repeat(60));
    let heard = timed(&text);
    let mut words = live(&english());
    for settled in 0..=heard.len() {
        let spoken = Spoken {
            words: heard[..heard.len().min(settled + 2)].to_vec(),
            allowed: Vec::new(),
        };
        words.show(&spoken, settled);
    }
    assert_eq!(words.whole().matches("word").count(), 60);
    assert!(words.whole().starts_with("say quote word"));
    assert!(words.whole().ends_with("word\" and more"));
}

fn look(words: &mut LiveWords, spoken: Spoken, end_ms: u64) -> bool {
    let pieces = Pieces {
        spoken,
        ..Pieces::default()
    };
    words.hear(pieces, end_ms)
}

#[test]
fn words_settle_once_two_looks_hear_them_alike() {
    let mut words = live(&plain());
    let heard = |text: &str| Spoken {
        words: timed(text),
        allowed: Vec::new(),
    };
    assert!(!look(&mut words, heard("one two tree four."), 4000));
    assert_eq!((&*words.fixed, &*words.rest), ("", "one two tree four."));
    // `three` was heard otherwise before, and nothing behind it counts.
    assert!(!look(&mut words, heard("one two three four five"), 5000));
    assert_eq!(words.fixed, "");
    // `five` ended just now, and of the rest the last two wait.
    assert!(look(&mut words, heard("One, two three four five"), 4900));
    assert_eq!(
        (&*words.fixed, &*words.rest),
        ("One, two", "three four five")
    );
    // What is settled stays, whatever a look hears there.
    look(&mut words, heard("Won too three four five six"), 9000);
    assert_eq!(words.whole(), "One, two three four five six");

    // Of a sound in pieces only the last piece is heard again.
    let pieces = Pieces {
        spoken: heard("x x three for five six seven eight"),
        last_cut: 1,
        last_word: 5,
    };
    words.hear(pieces, 9000);
    assert_eq!(words.fixed, "One, two three for five");
    assert_eq!(words.rest, "six seven eight");
}

#[test]
fn a_repair_goes_with_the_look_that_settled_its_last_word() {
    let list = own_words();
    let settings = Settings {
        repair: Some(list.clone()),
        ..plain()
    };
    let unsure = |text: &str| heard(&list, text, 0.5, 0.0);
    let sure = |text: &str| heard(&list, text, 0.99, 0.0);
    let text = "the cloud is down again and we wait";

    let mut words = live(&settings);
    look(&mut words, unsure("the cloud is down"), 3600);
    assert_eq!(words.whole(), "the clauth is down");
    look(&mut words, unsure("the cloud is down again"), 9000);
    assert_eq!(words.settled.words.len(), 2);
    for _ in 0..2 {
        look(&mut words, sure(text), 9000);
        assert_eq!(words.whole(), "the clauth is down again and we wait");
    }
    assert_eq!(words.fixed, "the clauth is down");

    let mut words = live(&settings);
    look(&mut words, sure("the cloud is down again"), 9000);
    look(&mut words, sure("the cloud is down again"), 9000);
    look(&mut words, unsure(text), 9000);
    look(&mut words, unsure(text), 9000);
    assert_eq!(words.whole(), text);
}

#[test]
fn a_repair_of_several_words_holds_when_they_settle_one_after_another() {
    let own = [OwnWord::said_like("C#", "see closed")];
    let list = sounds().list(&own, Software::Off).unwrap();
    let settings = Settings {
        repair: Some(list.clone()),
        ..plain()
    };
    // Where the first word settled as another one, the run that was scored never stood there.
    for (first, whole) in [
        ("see closed door", "C# door is down"),
        ("code closed door", "code closed door is down"),
    ] {
        let mut words = live(&settings);
        for _ in 0..2 {
            look(&mut words, heard(&list, first, 0.5, 0.0), 9000);
        }
        assert_eq!(words.settled.words.len(), 1);
        for _ in 0..2 {
            let next = heard(&list, "see closed door is down", 0.5, 0.0);
            look(&mut words, next, 9000);
        }
        assert_eq!(words.settled.words.len(), 3);
        assert_eq!(words.whole(), whole);
    }
}

fn placed(words: &[(&str, u64, u64)]) -> Spoken {
    Spoken {
        words: words
            .iter()
            .map(|&(text, start_ms, end_ms)| Word {
                text: text.into(),
                start_ms,
                end_ms,
                hesitation_ms: None,
            })
            .collect(),
        allowed: Vec::new(),
    }
}

#[test]
fn an_untimed_dash_at_the_edge_of_the_settled_words_is_kept() {
    let without = [
        ("a", 0, 200),
        ("b", 500, 700),
        ("c", 1000, 1200),
        ("d", 1500, 1700),
        ("e", 2000, 2200),
        ("f", 4500, 4700),
    ];
    let mut dash = without.to_vec();
    dash.insert(4, ("\u{2014}", 1700, 1700));
    let mut words = live(&plain());
    look(&mut words, placed(&dash), 4700);
    look(&mut words, placed(&dash), 4700);
    assert_eq!(words.fixed, "a b c d");
    assert_eq!(words.rest, "\u{2014} e f");
    look(&mut words, placed(&dash), 5200);
    look(&mut words, placed(&dash), 5200);
    assert_eq!(words.fixed, "a b c d \u{2014}");
    assert_eq!(words.rest, "e f");

    // The dash may also first show in a look after the word before it settled.
    let mut words = live(&plain());
    look(&mut words, placed(&without), 5200);
    look(&mut words, placed(&without), 5200);
    assert_eq!(words.fixed, "a b c d");
    look(&mut words, placed(&dash), 5200);
    assert_eq!(words.whole(), "a b c d \u{2014} e f");
}

#[test]
fn a_rehearing_that_covers_a_settled_word_stands_for_it() {
    let first = [
        ("of", 36500, 36630),
        ("Via", 36860, 37070),
        ("Los", 37070, 37370),
        ("Astrias", 37440, 38110),
    ];
    let next = [
        ("of", 36500, 36630),
        ("Villalos", 36860, 37370),
        ("Astrias", 37440, 38110),
        ("and", 38110, 38300),
        ("then", 38400, 38600),
    ];
    let mut words = live(&plain());
    look(&mut words, placed(&first), 39000);
    look(&mut words, placed(&first), 39000);
    assert_eq!(words.fixed, "of Via");
    look(&mut words, placed(&next), 40000);
    assert_eq!(words.whole(), "of Via Astrias and then");
    look(&mut words, placed(&next), 40000);
    assert_eq!(words.fixed, "of Via Astrias");
    assert_eq!(words.rest, "and then");
    assert_eq!(words.whole(), "of Via Astrias and then");
}

#[test]
fn dots_take_the_place_of_marks_at_the_end() {
    let mut words = live(&plain());
    assert_eq!(words.text(true, true).open, "");
    for (rest, dotted) in [
        ("hello.", "hello..."),
        ("hello...", "hello..."),
        ("hello.\"", "hello...\""),
        ("really?", "really?..."),
        ("hello", "hello..."),
    ] {
        words.show(
            &Spoken {
                words: timed(rest),
                allowed: Vec::new(),
            },
            0,
        );
        assert_eq!(words.text(true, true).open, dotted);
        assert_eq!(words.text(true, false).open, rest);
    }
    let settled = Spoken {
        words: timed("hello."),
        allowed: Vec::new(),
    };
    words.show(&settled, 1);
    let text = words.text(true, true);
    assert_eq!((&*text.fixed, &*text.open), ("hello.", "..."));
}
