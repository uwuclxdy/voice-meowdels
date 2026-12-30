#![expect(
    clippy::single_range_in_vec_init,
    reason = "somebody speaks in one stretch"
)]

use std::f64::consts::TAU;

use transcribe_cpp::{Error as NativeError, Transcript, Word as Part};

use crate::audio::Recording;
use crate::hearing::{Model, Pieces};
use crate::stretches::SECOND;
use crate::words::timed as timed_words;
use crate::{Cancel, Error, Heard, Sound, Word, seam};

/// A model that gives the answers of a test.
struct Answers<F>(F);

impl<F: FnMut() -> transcribe_cpp::Result<Transcript>> Model for Answers<F> {
    fn run(&mut self, _: &[f32]) -> transcribe_cpp::Result<Transcript> {
        (self.0)()
    }

    fn score(&self, _: i64, _: i64, _: &[&str]) -> Result<Vec<f32>, Error> {
        unreachable!("no list is given")
    }
}

fn hear(
    recording: &Recording,
    answer: impl FnMut() -> transcribe_cpp::Result<Transcript>,
) -> Result<Vec<Word>, Error> {
    let heard = Pieces::hear(&mut Answers(answer), recording, None, &Cancel::new())?;
    Ok(heard.spoken.words)
}

fn word(text: &str, start_ms: u64, end_ms: u64) -> Word {
    Word {
        text: text.into(),
        start_ms,
        end_ms,
    }
}

#[test]
fn malformed_frames_are_refused_before_conversion() {
    for (samples, rate, channels) in [
        (&[0.0][..], 7999, 1),
        (&[0.0], 192_001, 1),
        (&[], 16_000, 0),
        (&[0.0], 16_000, 2),
        (&[f32::NAN], 16_000, 1),
        (&[f32::INFINITY], 16_000, 1),
    ] {
        assert!(matches!(
            Sound {
                samples,
                rate,
                channels
            }
            .check(),
            Err(Error::UnusableSound(_))
        ));
    }
    for rate in [8000, 192_000] {
        Sound {
            samples: &[0.0; 4],
            rate,
            channels: 4,
        }
        .check()
        .unwrap();
    }
}

#[test]
fn conversion_averages_channels_and_rejects_aliases() {
    let frames = [0.0, 1.0, 0.5, -1.0];
    let mono = Sound {
        samples: &frames,
        rate: 16_000,
        channels: 2,
    }
    .mono()
    .unwrap();
    assert_eq!(mono, [0.5, -0.25]);
    let samples = [0.0, 0.0, 0.0, 1.0].repeat(192_000);
    let mono = Sound {
        samples: &samples,
        rate: 192_000,
        channels: 4,
    }
    .mono()
    .unwrap();
    assert_eq!(mono.len(), 16_000);
    assert!((mono[8000] - 0.25).abs() < 0.001);
    let tone: Vec<_> = (0..48_000)
        .map(|i| (TAU * f64::from(i) * 10_000.0 / 48_000.0).sin() as f32)
        .collect();
    let mono = Sound {
        samples: &tone,
        rate: 48_000,
        channels: 1,
    }
    .mono()
    .unwrap();
    let power = mono.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / mono.len() as f64;
    let db = 10.0 * (power / 0.5).log10();
    println!("10 kHz residual: {db:.2} dB");
    assert!(db < -50.0);
}

#[test]
fn trims_only_long_pauses_and_restores_the_original_clock() {
    // Silence of 6, exactly 5, and 7.5 seconds.
    let samples = (0..320_000).map(|n| n as f32).collect();
    let recording = Recording::trim(samples, &[96_000..112_000, 192_000..200_000]);
    assert_eq!(recording.samples.len(), 123_200);
    for (at, source, ms) in [
        (4799, 4799, 299),
        (4800, 91_200, 5700),
        (9600, 96_000, 6000),
        (105_600, 192_000, 12_000),
        (118_400, 315_200, 19_700),
    ] {
        assert_eq!(
            (recording.samples[at] as usize, recording.time_ms(at)),
            (source, ms)
        );
    }
}

#[test]
fn cuts_choose_the_longest_pause_without_stranding_a_short_tail() {
    let speech = [
        0..256_000,
        264_000..320_000,
        336_000..440_000,
        468_000..496_000,
    ];
    let recording = Recording::trim(vec![0.0; 496_000], &speech);
    assert_eq!(recording.cuts(), [0, 328_000, 496_000]);
    let mut samples = vec![1.0; 496_000];
    samples[300_000..304_800].fill(0.0);
    let recording = Recording::trim(samples, &[0..496_000]);
    assert_eq!(recording.cuts(), [0, 302_400, 496_000]);
}

#[test]
fn word_times_span_printed_parts_and_bridge_untimed_marks() {
    let recording = Recording::trim(vec![0.0; 40 * SECOND], &[0..640_000]);
    let answer = Transcript {
        text: "東京。 — next".into(),
        words: [("東", 100, 200), ("京", 210, 300), ("next", 500, 700)]
            .into_iter()
            .map(|(text, t0_ms, t1_ms)| Part {
                text: text.into(),
                t0_ms,
                t1_ms,
                ..Part::default()
            })
            .collect(),
        ..Transcript::default()
    };
    assert_eq!(
        timed_words(&answer, &recording, 20 * SECOND..40 * SECOND),
        [
            word("東京。", 20_100, 20_300),
            word("—", 20_400, 20_400),
            word("next", 20_500, 20_700)
        ]
    );
}

#[test]
fn seam_keeps_words_spelling_and_times() {
    let mut left = [word("μέσα", 0, 100), word("東京。", 120, 240)];
    let mut right = vec![word("DON'T!", 300, 400), word("leave.", 440, 500)];
    let original = [left.to_vec(), right.clone()].concat();
    seam::repair(
        &mut left,
        &mut right,
        &timed("other μέσα 東京、 dont leave again"),
    );
    assert_eq!(left, [word("μέσα", 0, 100), word("東京、", 120, 240)]);
    assert_eq!(right, [word("don't!", 300, 400), word("leave.", 440, 500)]);
    let letters = |w: &Word| {
        w.text
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .collect::<String>()
    };
    assert!(
        original
            .iter()
            .map(letters)
            .eq(left.iter().chain(&right).map(letters))
    );
}

#[test]
fn seam_takes_marks_from_the_second_look_after_letters() {
    let cases = [
        (
            "meow.\"",
            "Next",
            "said hello meow,\" next left",
            "meow,\"",
            "next",
        ),
        (
            "meow.\"",
            "She",
            "said hello meow\" she left",
            "meow\"",
            "she",
        ),
        (
            "meow.\"",
            "She",
            "said hello meow she left",
            "meow\"",
            "she",
        ),
        (
            "meow—",
            "Next",
            "said hello meow, next left",
            "meow,",
            "next",
        ),
        ("meow.”", "She", "said hello meow” she left", "meow”", "she"),
        ("50%.", "Next", "said hello 50%, next left", "50%,", "next"),
        ("C#.", "Next", "said hello C. next left", "C#.", "next"),
        ("C++", "Next", "said hello C next left", "C++", "next"),
        ("C.", "Next", "said hello C++ next left", "C++", "next"),
        ("so.", "Next", "said (hello so) next left", "so", "next"),
        ("50%,", "Next", "said hello 50% next left", "50%", "next"),
    ];
    for (left_word, right_word, context, expected_left, expected_right) in cases {
        let mut left = [word("hello", 0, 100), word(left_word, 120, 240)];
        let mut right = vec![word(right_word, 300, 400), word("left.", 440, 500)];
        seam::repair(&mut left, &mut right, &timed(context));
        assert_eq!(left[1].text, expected_left, "{left_word:?} in {context:?}");
        assert_eq!(
            right[0].text, expected_right,
            "{left_word:?} in {context:?}"
        );
    }
}

#[test]
fn ambiguous_or_unrelated_context_changes_nothing() {
    for context in ["yes yes. Yes yes", "not even close"] {
        let mut left = [word("Yes.", 0, 1)];
        let mut right = vec![word("Yes", 2, 3)];
        seam::repair(&mut left, &mut right, &timed(context));
        assert_eq!(
            (left, right),
            ([word("Yes.", 0, 1)], vec![word("Yes", 2, 3)])
        );
    }
}

#[test]
fn incomplete_pieces_fail_but_an_incomplete_second_look_keeps_both_pieces() {
    let recording = Recording::trim(vec![0.0; 40 * SECOND], &[0..640_000]);
    let answer = || Transcript {
        text: "Word.".into(),
        ..Transcript::default()
    };
    for failure in [
        NativeError::OutputTruncated {
            message: "private".into(),
            partial: Some(Box::new(answer())),
        },
        NativeError::OutputRepetition {
            message: "private".into(),
            partial: Some(Box::new(answer())),
        },
    ] {
        let mut replies = [Ok(answer()), Ok(answer()), Err(failure)].into_iter();
        let result = hear(&recording, || replies.next().unwrap()).unwrap();
        assert_eq!(
            result.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
            ["Word.", "Word."]
        );
    }
    for failure in [
        NativeError::OutputTruncated {
            message: "private".into(),
            partial: Some(Box::new(answer())),
        },
        NativeError::OutputRepetition {
            message: "private".into(),
            partial: Some(Box::new(answer())),
        },
        NativeError::Backend("private".into()),
    ] {
        let mut replies = [Ok(answer()), Err(failure)].into_iter();
        assert_eq!(
            hear(&recording, || replies.next().unwrap()),
            Err(Error::Engine)
        );
    }
}

#[test]
fn diagnostics_omit_audio_and_text() {
    let sound = Sound {
        samples: &[0.8125],
        rate: 16_000,
        channels: 1,
    };
    let heard = Heard {
        text: "private".into(),
        words: vec![word("private", 0, 1)],
        speech: true,
    };
    let debug = format!("{sound:?} {heard:?} {:?}", heard.words);
    assert!(!debug.contains("0.8125") && !debug.contains("private"));
}

fn timed(text: &str) -> Vec<Word> {
    text.split(' ')
        .enumerate()
        .map(|(i, text)| word(text, 200 * i as u64, 200 * i as u64 + 100))
        .collect()
}

#[test]
fn seam_inserts_words_heard_between_the_cut_anchors() {
    let recording = Recording::trim(vec![0.0; 40 * SECOND], &[0..640_000]);
    assert_eq!(recording.cuts(), [0, 242_400, 640_000]);
    let timed_transcript = |text: &str, parts: &[(&str, i64, i64)]| Transcript {
        text: text.into(),
        words: parts
            .iter()
            .map(|&(text, t0_ms, t1_ms)| Part {
                text: text.into(),
                t0_ms,
                t1_ms,
                ..Part::default()
            })
            .collect(),
        ..Transcript::default()
    };
    let replies = [
        timed_transcript(
            "one two three four five.",
            &[
                ("one", 0, 1000),
                ("two", 1000, 3000),
                ("three", 3000, 6000),
                ("four", 6000, 10000),
                ("five", 10000, 14000),
            ],
        ),
        timed_transcript(
            "Six seven eight nine ten.",
            &[
                ("Six", 0, 1000),
                ("seven", 1000, 2500),
                ("eight", 2500, 4000),
                ("nine", 4000, 5500),
                ("ten", 5500, 6500),
            ],
        ),
        timed_transcript(
            "three four five. nine hundred six seven eight",
            &[
                ("three", 0, 1000),
                ("four", 1000, 3000),
                ("five", 3000, 6000),
                ("nine", 7150, 7350),
                ("hundred", 7350, 7550),
                ("six", 8000, 8200),
                ("seven", 8200, 8400),
                ("eight", 8400, 8600),
            ],
        ),
    ];
    let mut replies = replies.into_iter();
    let words = hear(&recording, || Ok(replies.next().expect("reply"))).expect("answers");
    assert_eq!(
        words,
        [
            word("one", 0, 1000),
            word("two", 1000, 3000),
            word("three", 3000, 6000),
            word("four", 6000, 10000),
            word("five.", 10000, 14000),
            word("nine", 14_300, 14_500),
            word("hundred", 14_500, 14_700),
            word("six", 15_150, 16_150),
            word("seven", 16_150, 17_650),
            word("eight", 17_650, 19_150),
            word("nine", 19_150, 20_650),
            word("ten.", 20_650, 21_650),
        ]
    );
    assert!(
        words
            .windows(2)
            .all(|pair| pair[0].end_ms <= pair[1].start_ms)
    );
}

#[test]
fn seam_insertion_keeps_times_monotone_and_refuses_a_far_time() {
    let heard = |words: &[(&str, u64, u64)]| -> Vec<Word> {
        words
            .iter()
            .map(|&(text, start_ms, end_ms)| word(text, start_ms, end_ms))
            .collect()
    };
    let left_words = [
        word("three", 100, 200),
        word("four", 300, 400),
        word("five", 500, 600),
    ];
    let right_words = [
        word("six", 1000, 1100),
        word("seven", 1200, 1300),
        word("eight", 1400, 1500),
    ];
    let mut left = left_words.clone();
    let mut right = right_words.to_vec();
    seam::repair(
        &mut left,
        &mut right,
        &heard(&[
            ("three", 100, 200),
            ("four", 300, 400),
            ("five", 500, 600),
            ("bonus", 450, 550),
            ("six", 1000, 1100),
            ("seven", 1200, 1300),
            ("eight", 1400, 1500),
        ]),
    );
    assert_eq!(left, left_words);
    assert_eq!(
        right,
        [
            word("bonus", 600, 600),
            word("six", 1000, 1100),
            word("seven", 1200, 1300),
            word("eight", 1400, 1500),
        ]
    );
    let mut left = left_words;
    let mut right = right_words.to_vec();
    seam::repair(
        &mut left,
        &mut right,
        &heard(&[
            ("three", 100, 200),
            ("four", 300, 400),
            ("five", 500, 600),
            ("bonus", 399, 450),
            ("six", 1000, 1100),
            ("seven", 1200, 1300),
            ("eight", 1400, 1500),
        ]),
    );
    assert_eq!(right, right_words);
}
