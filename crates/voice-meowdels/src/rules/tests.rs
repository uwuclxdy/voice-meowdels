use super::fillers::remove_fillers;
use super::*;
use crate::live::assert_fixed_stands;
use crate::{Word, words::joined};

fn timed(text: &str) -> Vec<Word> {
    text.split(' ')
        .zip(0..)
        .map(|(text, i)| word(text, 200 * i, 200 * i + 100))
        .collect()
}

fn word(text: &str, start_ms: u64, end_ms: u64) -> Word {
    Word {
        text: text.into(),
        start_ms,
        end_ms,
        hesitation_ms: None,
    }
}

fn ruled(words: &[Word], rule: impl FnOnce(&mut Vec<Written>)) -> Vec<Word> {
    let mut words = Written::all(words);
    rule(&mut words);
    words.into_iter().map(Word::from).collect()
}

fn text(words: &[Word]) -> String {
    joined(words.iter().map(|word| word.text.as_str()))
}

fn heard(text: &str) -> Vec<Word> {
    if text.is_empty() {
        Vec::new()
    } else {
        timed(text)
    }
}

fn all_fillers(words: &mut Vec<Written>) {
    remove_fillers(words, RemoveUh::All);
}

/// Check what one rule makes of a text, also when it comes word by word in a live call.
pub(super) fn check_rule(input: &str, expected: &str, rule: fn(&mut Vec<Written>)) {
    check_times(input, expected, rule);
    assert_fixed_stands(&heard(input), None);
}

/// Check what one rule makes of a text, and that the words keep the times of what was heard.
pub(super) fn check_times(input: &str, expected: &str, rule: fn(&mut Vec<Written>)) {
    let heard = heard(input);
    let words = ruled(&heard, rule);
    assert_eq!(text(&words), expected);
    assert!(words.iter().all(|word| !word.text.contains(' ')));
    let ceiling = heard.last().map_or(0, |word| word.end_ms);
    let mut previous_end = 0;
    for word in &words {
        assert!(word.start_ms <= word.end_ms, "{input:?}");
        assert!(word.start_ms >= previous_end, "{input:?}");
        assert!(word.end_ms <= ceiling, "{input:?}");
        previous_end = word.end_ms;
    }
    if input == expected && heard.iter().all(|word| !word.text.is_empty()) {
        assert_eq!(words, heard, "{input:?}");
    }
}

#[test]
fn english_rules_keep_each_word_its_own_time() {
    let both = |words: &mut Vec<Written>| {
        apply_stutters(words);
        apply_quotes(words);
    };
    assert_eq!(
        ruled(
            &timed("She said, quote, hello there, unquote, and left."),
            both
        ),
        [
            word("She", 0, 100),
            word("said,", 200, 300),
            word("\"hello", 600, 700),
            word("there\"", 800, 900),
            word("and", 1200, 1300),
            word("left.", 1400, 1500),
        ]
    );
    assert_eq!(
        ruled(&timed("say quote one, quote two unquote"), both),
        [
            word("say", 0, 100),
            word("quote", 200, 300),
            word("one,", 400, 500),
            word("\"two\"", 800, 900),
        ]
    );
    assert_eq!(
        ruled(&timed("Say quote \"quote\" unquote"), both),
        [word("Say", 0, 100), word("\"quote\"", 400, 500)]
    );
    assert_eq!(
        ruled(&timed("The, the header"), both),
        [word("The", 200, 300), word("header", 400, 500)]
    );
    assert_eq!(
        ruled(&timed("Write the, the quote hello unquote."), both),
        [
            word("Write", 0, 100),
            word("the", 400, 500),
            word("\"hello\".", 800, 900),
        ]
    );
    assert_eq!(
        ruled(&timed("quote hello \" world unquote"), both),
        [word("\"hello", 200, 300), word("world\"", 600, 700)]
    );
}

#[test]
fn filler_removal_takes_fillers_their_comma_and_hands_the_capital_on() {
    assert_eq!(
        ruled(
            &timed("Um, I think, uh, the changes are ready."),
            all_fillers
        ),
        [
            word("I", 200, 300),
            word("think", 400, 500),
            word("the", 800, 900),
            word("changes", 1000, 1100),
            word("are", 1200, 1300),
            word("ready.", 1400, 1500),
        ]
    );
    for (input, expected) in [
        ("Uh, the changes", "The changes"),
        ("uh, the changes", "the changes"),
        ("The changes, um, are ready.", "The changes are ready."),
        ("ER is big", "ER is big"),
        ("um", ""),
        ("Um.", ""),
        ("Um. Uh.", ""),
        ("I said, um, hello.", "I said hello."),
        ("Uh, 3rd time's the charm.", "3rd time's the charm."),
        ("Uh, 3pm meeting.", "3pm meeting."),
        ("Uh, über alles.", "Über alles."),
        ("Uh, \"hello\" there", "\"Hello\" there"),
        ("Uh, (hello) there", "(Hello) there"),
        ("Uh, Übung", "Übung"),
        ("Uh oh, that is bad.", "Uh oh, that is bad."),
        ("Uh, oh no.", "Uh, oh no."),
        ("uh huh.", "uh huh."),
        ("Um hum, I agree.", "Um hum, I agree."),
        ("But, um, the", "But the"),
        ("I think, uh, the changes", "I think the changes"),
        ("I think uh, the", "I think, the"),
        ("But, um the", "But, the"),
        ("I went home, uh. Then", "I went home. Then"),
        ("I went home uh. Then", "I went home. Then"),
        ("I went home. Uh. Then", "I went home. Then"),
        ("It's, uh, uh, a lot", "It's a lot"),
        ("It's, uh, um, uh, a lot", "It's a lot"),
        ("I think uh, um, the", "I think, the"),
        ("I think uh, um, uh, the", "I think, the"),
        ("I went home, uh", "I went home"),
        ("I went home uh,", "I went home"),
        ("I went home, uh um.", "I went home."),
        ("\"Uh, hello,\" she said", "\"Hello,\" she said"),
        ("\"Uh, um. Hello,\" she said", "\"Hello,\" she said"),
        ("She said, “uh, um, hello.”", "She said, “hello.”"),
        ("I like (uh, big) dogs.", "I like (big) dogs."),
        ("\"Hello, uh,\" she said", "\"Hello,\" she said"),
        ("\"Hello, uh,\" um, she said", "\"Hello,\" she said"),
        ("\"Hello,\" um, she said", "\"Hello,\" she said"),
        ("\"Hello, uh\", she said", "\"Hello\", she said"),
        ("\"Hello uh, um.\" Then", "\"Hello.\" Then"),
        ("\"Hello. Uh.\" Then", "\"Hello.\" Then"),
        ("I (said, um) hello.", "I (said) hello."),
        ("She said, \"Uh, um.\" Then", "She said. Then"),
        ("He said \"Um\" and left.", "He said and left."),
        ("He said \"(Um) hello.\" Then", "He said \"Hello.\" Then"),
        ("He said (Um) hello.", "He said hello."),
        ("\"Um,\" she said", "She said"),
        ("\"Uh oh,\" she said", "\"Uh oh,\" she said"),
        ("'Er, yes,' he said", "'Yes,' he said"),
        ("Get 'er done.", "Get 'er done."),
        ("Fire 'er up.", "Fire 'er up."),
        (
            "Here is the thing: uh, we should go.",
            "Here is the thing: we should go.",
        ),
        (
            "Here is the thing: um. We should go.",
            "Here is the thing: We should go.",
        ),
        (
            "Here is the thing; uh, we should go.",
            "Here is the thing; we should go.",
        ),
        (
            "Here is the thing; um. We should go.",
            "Here is the thing; We should go.",
        ),
    ] {
        check_rule(input, expected, all_fillers);
    }
}

fn short_fillers(input: &str, lengths: &[u64]) -> Vec<Word> {
    let mut lengths = lengths.iter();
    let mut heard = heard(input);
    for word in &mut heard {
        if is_filler(&word.text) {
            word.hesitation_ms = Some(*lengths.next().expect("length for each filler"));
        }
    }
    let mut words = Written::all(&heard);
    remove_fillers(&mut words, RemoveUh::Short);
    words.into_iter().map(Word::from).collect()
}

#[test]
fn short_removal_takes_only_hesitations_below_450_ms() {
    for (input, lengths, expected) in [
        ("Can I ask, uh, when", &[300][..], "Can I ask when"),
        ("Can I ask, uh, when", &[440][..], "Can I ask when"),
        ("Can I ask, uh, when", &[450][..], "Can I ask, uh, when"),
        ("Can I ask, uh, when", &[700][..], "Can I ask, uh, when"),
        ("Uh, tell him", &[300][..], "Tell him"),
        ("uh huh", &[300][..], "uh huh"),
        ("Um, uh, okay.", &[700, 300][..], "Um okay."),
        ("I went home, uh", &[300][..], "I went home"),
        ("I went home, uh", &[700][..], "I went home, uh"),
    ] {
        let words = short_fillers(input, lengths);
        assert_eq!(text(&words), expected, "{input:?}");
        assert!(words.iter().all(|word| !word.text.contains(' ')));
    }
    let words = short_fillers("Um, uh, okay.", &[700, 300]);
    assert_eq!(
        words
            .iter()
            .map(|word| (word.text.as_str(), word.start_ms, word.end_ms))
            .collect::<Vec<_>>(),
        [("Um", 0, 100), ("okay.", 400, 500)]
    );
    assert_eq!(words[0].hesitation_ms, Some(700));
    // Without a measured length a hesitation is kept.
    assert_eq!(
        text(&ruled(&timed("Can I ask, uh, when"), |words| {
            remove_fillers(words, RemoveUh::Short);
        })),
        "Can I ask, uh, when"
    );
}

#[test]
fn short_removal_runs_in_english_only() {
    let mut heard = heard("Uh, hello");
    heard[0].hesitation_ms = Some(100);
    let spoken = Spoken {
        words: heard,
        allowed: Vec::new(),
    };
    let written = |settings: &Settings| {
        let rules = Rules::new(settings, false);
        let (words, _) = rules.write(&spoken, spoken.words.len(), &mut repair::Settled::default());
        let words: Vec<Word> = words.into_iter().map(Word::from).collect();
        text(&words)
    };
    for language in [None, Some("de".into())] {
        let settings = Settings {
            language,
            remove_uh: RemoveUh::Short,
            ..Settings::default()
        };
        assert_eq!(written(&settings), "Uh, hello");
    }
    let english = Settings {
        language: Some("en".into()),
        remove_uh: RemoveUh::Short,
        ..Settings::default()
    };
    assert_eq!(written(&english), "Hello");
}

#[test]
fn punctuation_off_lowers_and_trims_sentence_marks() {
    for (input, expected) in [
        (
            "It costs $25.50, don't pay before 6:30.",
            "it costs $25.50 don't pay before 6:30",
        ),
        ("\"Hello, meow.\"", "\"hello meow\""),
        ("...", ""),
        ("\"Hello,\"", "\"hello\""),
        (".\"", "\""),
        ("$25.50 don't 6:30.", "$25.50 don't 6:30"),
        ("你好，世界。", "你好世界"),
        ("你好 ， 世界 。", "你好 世界"),
        ("价格25.50，太贵。", "价格25.50太贵"),
        ("そう、です。", "そうです"),
        ("مرحبا، كيف؟", "مرحبا كيف"),
        ("αυτό· τι;", "αυτό τι"),
        ("Wait…", "wait"),
        ("！！", ""),
    ] {
        let words = ruled(&timed(input), punctuation::remove);
        assert_eq!(text(&words), expected, "{input:?}");
    }
    let words = ruled(&timed("\"Hello, , meow."), punctuation::remove);
    assert_eq!(words, [word("\"hello", 0, 100), word("meow", 400, 500)]);
}
