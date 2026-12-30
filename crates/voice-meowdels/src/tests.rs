#![expect(
    clippy::single_range_in_vec_init,
    reason = "somebody speaks in one stretch"
)]

use std::f64::consts::TAU;
use std::fs;
use std::io::Write as _;
use std::ops::Range;
use std::{env, iter};

use transcribe_cpp::{
    Error as NativeError, RunOptions, TimestampKind, Transcript, TranscriptStyle, Word as Part,
};

use crate::audio::Recording;
use crate::hearing::{Model, Pieces};
use crate::rules::is_filler;
use crate::stretches::SECOND;
use crate::words::{printed, rows, timed as timed_words};
use crate::{
    Cancel, Device, Error, Heard, Listener, ModelFiles, RemoveUh, Settings, Sound, Word, seam,
};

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
        hesitation_ms: None,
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
        ("uh", "Next", "said hello uh, next left", "uh,", "next"),
    ];
    for (left_word, right_word, context, expected_left, expected_right) in cases {
        let mut left = [word("hello", 0, 100), word(left_word, 120, 240)];
        let mut right = vec![word(right_word, 300, 400), word("left.", 440, 500)];
        left[1].hesitation_ms = Some(300);
        seam::repair(&mut left, &mut right, &timed(context));
        assert_eq!(left[1].text, expected_left, "{left_word:?} in {context:?}");
        assert_eq!(
            right[0].text, expected_right,
            "{left_word:?} in {context:?}"
        );
        // Re-spelled at the seam, the word keeps the length it had.
        assert_eq!(left[1].hesitation_ms, Some(300));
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

#[test]
fn seam_inserted_hesitation_keeps_its_measured_length() {
    let mut left = vec![
        word("three", 100, 200),
        word("four", 300, 400),
        word("five", 500, 600),
    ];
    let mut right = vec![
        word("six", 1000, 1100),
        word("seven", 1200, 1300),
        word("eight", 1400, 1500),
    ];
    let mut window = timed("three four five uh six seven eight");
    window[3].hesitation_ms = Some(700);
    seam::repair(&mut left, &mut right, &window);
    assert_eq!(right[0].text, "uh");
    assert_eq!(right[0].hesitation_ms, Some(700));
    assert_eq!(right[1].text, "six");
}

#[test]
fn hesitation_length_is_the_loud_stretch_around_its_peak() {
    const AMP: f32 = 0.5;
    let tone = |ms: usize, amp: f32| -> Vec<f32> {
        (0..ms * 16)
            .map(|i| ((TAU * i as f64 * 440.0 / 16_000.0).sin() * f64::from(amp)) as f32)
            .collect()
    };
    let noise = |ms: usize, rms: f32| -> Vec<f32> {
        let mut state = 0x9e37_79b9_u32;
        (0..ms * 16)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let unit = state as f32 / u32::MAX as f32;
                unit.mul_add(2.0, -1.0) * rms * 3_f32.sqrt()
            })
            .collect()
    };
    let silence = |ms: usize| vec![0.0; ms * 16];
    let measure = |samples: Vec<f32>, text: &str, parts: &[(&str, i64, i64)]| -> Option<u64> {
        let len = samples.len();
        let recording = Recording::trim(samples, &[0..len]);
        let answer = Transcript {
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
        let words = timed_words(&answer, &recording, 0..len);
        let uh = words.iter().find(|word| word.text == "uh").expect("uh");
        uh.hesitation_ms
    };
    let rms = AMP / 2_f32.sqrt() * 10_f32.powf(-30.0 / 20.0);
    for (ms, short) in [(300, true), (430, true), (470, false), (700, false)] {
        for noisy in [false, true] {
            let mut samples = if noisy { noise(300, rms) } else { silence(300) };
            let mut middle = tone(ms, AMP);
            if noisy {
                for (sample, extra) in middle.iter_mut().zip(noise(ms, rms)) {
                    *sample += extra;
                }
            }
            samples.extend(middle);
            samples.extend(if noisy { noise(400, rms) } else { silence(400) });
            let end = 300 + ms as i64;
            let found = measure(
                samples,
                "go uh stop",
                &[("go", 0, 300), ("uh", 300, end), ("stop", end, end + 100)],
            );
            assert_eq!(found, Some(ms as u64), "tone {ms} ms, noise {noisy}");
            assert_eq!(found.is_some_and(|length| length < 450), short);
        }
    }
    for (ms, short) in [(440, true), (450, false)] {
        let mut samples = silence(300);
        samples.extend(tone(ms, AMP));
        samples.extend(silence(400));
        let end = 300 + ms as i64;
        let found = measure(
            samples,
            "go uh stop",
            &[("go", 0, 300), ("uh", 300, end), ("stop", end, end + 100)],
        );
        assert_eq!(found, Some(ms as u64));
        assert_eq!(found.is_some_and(|length| length < 450), short);
    }
    let halves = |gap: usize, second: f32, end: i64| {
        let mut samples = silence(300);
        samples.extend(tone(300, AMP));
        samples.extend(silence(gap));
        samples.extend(tone(300, second));
        samples.extend(silence(400));
        measure(
            samples,
            "go uh stop",
            &[("go", 0, 300), ("uh", 300, end), ("stop", end, end + 100)],
        )
    };
    // Two equal halves 70 ms apart are one long hesitation; 100 ms apart, only the louder half
    // counts.
    assert_eq!(halves(70, AMP, 970), Some(670));
    let louder = halves(100, AMP * 2.0, 1000);
    assert_eq!(louder, Some(320));
    assert!(louder.is_some_and(|length| length < 330));

    // The word's own 310 ms time does not cut the 1,100 ms tone when a pause lies behind it.
    let mut samples = silence(300);
    samples.extend(tone(1100, AMP));
    samples.extend(silence(700));
    assert_eq!(
        measure(
            samples,
            "go uh stop",
            &[("go", 0, 300), ("uh", 300, 610), ("stop", 1900, 2000)]
        ),
        Some(1100)
    );

    // A word the model gave no time is measured at the middle of `timed`'s gap.
    let mut samples = silence(300);
    samples.extend(tone(300, AMP));
    samples.extend(silence(400));
    assert_eq!(
        measure(samples, "go uh stop", &[("go", 0, 300), ("stop", 600, 700)]),
        Some(300)
    );
}

fn env_text(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("set {name}"))
}

fn load_model(name: &str) -> Listener {
    let files = ModelFiles::new(env_text(name), env_text("SPEECH_FINDER"));
    Listener::load(&files, Device::Vulkan).expect("model")
}

fn wav_16k(path: &str) -> Vec<f32> {
    let reader = hound::WavReader::open(path).expect("wav");
    let spec = reader.spec();
    assert_eq!(
        (spec.channels, spec.sample_rate, spec.bits_per_sample),
        (1, 16_000, 16)
    );
    reader
        .into_samples::<i16>()
        .map(|sample| f32::from(sample.expect("pcm")) / 32_768.0)
        .collect()
}

/// Public clips as (set, id, lang, wav path), in file order.
fn public_clips() -> Vec<(String, String, String, String)> {
    let dir = env_text("UH_CLIPS_DIR");
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .expect("clips folder")
        .map(|entry| entry.expect("entry").path())
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            continue;
        }
        let set = path
            .file_stem()
            .expect("set")
            .to_string_lossy()
            .into_owned();
        let text = fs::read_to_string(&path).expect("clip list");
        for line in text.lines() {
            let row: serde_json::Value = serde_json::from_str(line).expect("clip");
            let field = |key: &str| row[key].as_str().expect(key).to_owned();
            out.push((set.clone(), field("id"), field("lang"), field("wav")));
        }
    }
    out
}

fn letters_of(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || "_'".contains(*c))
        .collect()
}

fn ends_sentence(text: &str) -> bool {
    text.trim_end_matches(['"', '\'', ')', ']', '}', '»', '”', '’'])
        .ends_with(['.', '!', '?', '…'])
}

fn closes_apostrophe(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    chars.iter().enumerate().any(|(i, &c)| {
        matches!(c, '\'' | '’') && chars.get(i + 1).is_none_or(|next| !next.is_alphanumeric())
    })
}

/// Whether the filler rule removes this heard word under `Short`.
fn removed_by_short(words: &[Word], at: usize) -> bool {
    if !is_filler(&words[at].text) || !words[at].hesitation_ms.is_some_and(|ms| ms < 450) {
        return false;
    }
    let core = |text: &str| {
        text.trim_matches(|c: char| !c.is_ascii_alphabetic())
            .to_ascii_lowercase()
    };
    let mut next = at + 1;
    while words
        .get(next)
        .is_some_and(|word| !word.text.is_empty() && word.text.chars().all(|c| c == ','))
    {
        next += 1;
    }
    if words
        .get(next)
        .is_some_and(|word| matches!(core(&word.text).as_str(), "oh" | "huh" | "hum"))
    {
        return false;
    }
    if core(&words[at].text) == "er"
        && words[at].text.contains('\'')
        && !closes_apostrophe(
            words[at]
                .text
                .split_once("er")
                .map_or("", |(_, after)| after),
        )
    {
        let later = &words[at + 1..];
        let until = later.iter().take_while(|w| !ends_sentence(&w.text));
        if !until.into_iter().any(|w| closes_apostrophe(&w.text)) {
            return false;
        }
    }
    true
}

/// The piece-clock times of the printed words of one model run, as `timed` measures them.
fn piece_clocks(answer: &Transcript, piece: Range<usize>) -> Vec<(i64, i64)> {
    let piece_end = (piece.len() / 16) as i64;
    let mut spans = rows(answer)
        .map(|(span, row)| (span, row.t0_ms, row.t1_ms))
        .peekable();
    let mut previous = 0;
    let mut out = Vec::new();
    for place in printed(&answer.text) {
        let (mut first, mut last) = (None, previous);
        while let Some((span, t0, t1)) = spans.peek()
            && span.start < place.end
        {
            first.get_or_insert_with(|| (*t0).max(previous));
            last = last.max(*t1);
            if span.end > place.end {
                break;
            }
            spans.next();
        }
        let start = first.unwrap_or_else(|| {
            let next = spans.peek().map_or(piece_end, |(_, t0, _)| *t0);
            previous.midpoint(next.max(previous))
        });
        previous = last.max(start);
        out.push((start, previous));
    }
    out
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and UH_CLIPS_DIR; transcribes the English clips twice"]
fn model_check_short_leaves_only_short_hesitations_out_of_public_clips() {
    let mut listener = load_model("NANO_MODEL");
    let settings = |remove_uh| Settings {
        language: Some("en".into()),
        spoken_quotes: false,
        remove_uh,
        ..Settings::default()
    };
    let (mut clips, mut removed, mut differing, mut know) = (0, 0, 0, 0);
    for (set, id, lang, wav) in public_clips() {
        if lang != "en" {
            continue;
        }
        clips += 1;
        let samples = wav_16k(&wav);
        let sound = Sound {
            samples: &samples,
            rate: 16_000,
            channels: 1,
        };
        let no = listener
            .listen(sound, &settings(RemoveUh::No), &Cancel::new())
            .expect("listen");
        let short = listener
            .listen(sound, &settings(RemoveUh::Short), &Cancel::new())
            .expect("listen");
        let mut expected = Vec::new();
        let mut here = 0;
        for at in 0..no.words.len() {
            let letters = letters_of(&no.words[at].text);
            if letters.is_empty() {
                continue;
            }
            if removed_by_short(&no.words, at) {
                here += 1;
                continue;
            }
            expected.push(letters);
        }
        let short_words: Vec<String> = short
            .words
            .iter()
            .map(|word| letters_of(&word.text))
            .filter(|letters| !letters.is_empty())
            .collect();
        assert_eq!(short_words, expected, "{set}/{id}: {}", no.text);
        removed += here;
        if no.text != short.text {
            differing += 1;
            println!("{set}/{id}: {here} short hesitations out: {}", short.text);
        }
        let has_know = |words: &[String]| {
            words
                .windows(2)
                .any(|pair| pair[0] == "you" && pair[1] == "know")
        };
        if has_know(&expected) {
            know += 1;
            assert!(has_know(&short_words), "{set}/{id}: you know lost");
        }
    }
    assert!(clips > 0);
    println!(
        "clips {clips}, differ {differing}, short hesitations removed {removed}, clips keeping you know {know}"
    );
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, UH_CLIPS_DIR and UH_OUT_DIR; transcribes the English clips"]
fn model_check_hesitation_lengths_on_english_clips() {
    let mut listener = load_model("NANO_MODEL");
    let out = env_text("UH_OUT_DIR");
    fs::create_dir_all(&out).expect("out folder");
    let mut file = fs::File::create(format!("{out}/clips.jsonl")).expect("clips output");
    let mut fillers = 0;
    for (set, id, lang, wav) in public_clips() {
        if lang != "en" {
            continue;
        }
        let samples = wav_16k(&wav);
        let sound = Sound {
            samples: &samples,
            rate: 16_000,
            channels: 1,
        };
        let heard = listener
            .listen(sound, &Settings::default(), &Cancel::new())
            .expect("listen");
        fillers += heard
            .words
            .iter()
            .filter(|word| word.hesitation_ms.is_some())
            .count();
        let words: Vec<serde_json::Value> = heard
            .words
            .iter()
            .map(|word| {
                serde_json::json!([word.text, word.start_ms, word.end_ms, word.hesitation_ms])
            })
            .collect();
        let row = serde_json::json!({"set": set, "id": id, "wav": wav, "words": words});
        writeln!(file, "{row}").expect("clips line");
    }
    println!("English clips written, {fillers} hesitations");
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, UH_CLIPS_DIR and UH_OUT_DIR; transcribes a joined recording"]
fn model_check_hesitation_lengths_on_joined_recording() {
    let mut listener = load_model("NANO_MODEL");
    let out = env_text("UH_OUT_DIR");
    let dump = fs::read_to_string(format!("{out}/clips.jsonl"))
        .expect("run model_check_hesitation_lengths_on_english_clips first");
    let mut with_hesitations = Vec::new();
    for line in dump.lines() {
        let row: serde_json::Value = serde_json::from_str(line).expect("clip row");
        let has = row["words"]
            .as_array()
            .expect("words")
            .iter()
            .any(|word| !word[3].is_null());
        if has {
            with_hesitations.push(wav_16k(row["wav"].as_str().expect("wav")));
        }
    }
    assert!(
        !with_hesitations.is_empty(),
        "no English clip with a hesitation"
    );
    let mut joined = Vec::new();
    let (mut paused, mut at) = (false, 0);
    while joined.len() < 75 * SECOND {
        if at > 0 {
            joined.extend(iter::repeat_n(0.0, SECOND * 6 / 10));
        }
        if !paused && joined.len() >= 20 * SECOND {
            joined.extend(iter::repeat_n(0.0, 10 * SECOND));
            paused = true;
        }
        joined.extend(&with_hesitations[at % with_hesitations.len()]);
        at += 1;
    }
    assert!(paused && joined.len() >= 70 * SECOND);
    let total = joined.len() as f64 / SECOND as f64;
    let cancel = Cancel::new();
    let settings = Settings::default();
    let speech = listener.find_speech(&joined, &cancel).expect("speech");
    let recording = Recording::trim(joined, &speech);
    let heard = listener.hear(&recording, &settings, &cancel).expect("hear");
    let cuts = recording.cuts();
    let options = RunOptions {
        language: settings.language.clone(),
        timestamps: TimestampKind::Word,
        transcript_style: if listener.clean_style {
            TranscriptStyle::Verbatim
        } else {
            TranscriptStyle::Default
        },
        ..RunOptions::default()
    };
    let mut meta = String::new();
    let mut piece_fillers = Vec::new();
    for (index, piece) in cuts.windows(2).enumerate() {
        let range = piece[0]..piece[1];
        let answer = listener
            .recognizer
            .run(&recording.samples[range.clone()], &options)
            .expect("run");
        let words = timed_words(&answer, &recording, range.clone());
        let clocks = piece_clocks(&answer, range.clone());
        assert_eq!(words.len(), clocks.len());
        let samples = format!("{out}/piece{index}.f32");
        let bytes: Vec<u8> = recording.samples[range]
            .iter()
            .flat_map(|sample| sample.to_le_bytes())
            .collect();
        fs::write(&samples, bytes).expect("piece samples");
        let list: Vec<serde_json::Value> = words
            .iter()
            .zip(&clocks)
            .map(|(word, &(start, end))| {
                if word.hesitation_ms.is_some() {
                    piece_fillers.push((word.start_ms, word.end_ms, word.hesitation_ms));
                }
                serde_json::json!([
                    word.text,
                    start,
                    end,
                    word.start_ms,
                    word.end_ms,
                    word.hesitation_ms
                ])
            })
            .collect();
        let line = serde_json::json!({"samples": samples, "words": list});
        meta.push_str(&line.to_string());
        meta.push('\n');
    }
    fs::write(format!("{out}/joined.jsonl"), meta).expect("joined output");
    let (mut matched, mut different) = (0, 0);
    for word in &heard.spoken.words {
        if let Some(ms) = word.hesitation_ms {
            let found = piece_fillers
                .iter()
                .find(|&&(start, end, _)| start == word.start_ms && end == word.end_ms);
            if let Some(&(_, _, piece_ms)) = found {
                matched += 1;
                different += usize::from(piece_ms != Some(ms));
            }
        }
    }
    println!(
        "joined {total:.1} s, {} pieces, {} hesitations in pieces, {matched} carried, {different} differ",
        cuts.len() - 1,
        piece_fillers.len()
    );
    assert!(matched > 0 && different == 0);
}

#[test]
#[ignore = "needs UH_MODEL, SPEECH_FINDER, UH_CLIPS_DIR and UH_OUT; transcribes the model's clips"]
fn model_check_dump_clip_words_for_compare() {
    let mut listener = load_model("UH_MODEL");
    let mode = env_text("UH_MODE");
    let remove_uh = match mode.as_str() {
        "no" => RemoveUh::No,
        "all" => RemoveUh::All,
        _ => panic!("UH_MODE is no or all"),
    };
    let languages = listener.languages().to_vec();
    let mut out = String::new();
    let mut count = 0;
    for (set, id, lang, wav) in public_clips() {
        if !languages.contains(&lang) {
            continue;
        }
        let samples = wav_16k(&wav);
        let settings = Settings {
            language: Some(lang.clone()),
            remove_uh,
            ..Settings::default()
        };
        let sound = Sound {
            samples: &samples,
            rate: 16_000,
            channels: 1,
        };
        let heard = listener
            .listen(sound, &settings, &Cancel::new())
            .expect("listen");
        let words: Vec<(String, u64, u64)> = heard
            .words
            .iter()
            .map(|word| (word.text.clone(), word.start_ms, word.end_ms))
            .collect();
        let row = serde_json::json!({
            "set": set,
            "id": id,
            "lang": lang,
            "mode": mode,
            "text": heard.text,
            "speech": heard.speech,
            "words": words,
        });
        out.push_str(&row.to_string());
        out.push('\n');
        count += 1;
    }
    let path = env_text("UH_OUT");
    fs::write(&path, out).expect("dump output");
    println!("{mode}: {count} clips written to {path}");
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, UH_CLIPS_DIR and maybe LONG_UH_WAV; transcribes a few clips"]
fn model_check_short_does_nothing_without_english() {
    let mut listener = load_model("NANO_MODEL");
    let make = |language: Option<&str>, remove_uh| Settings {
        language: language.map(str::to_owned),
        remove_uh,
        ..Settings::default()
    };
    let mut candidates = Vec::new();
    if let Some(path) = env::var_os("LONG_UH_WAV") {
        candidates.push(("long_uh".to_owned(), path.to_string_lossy().into_owned()));
    }
    for (set, id, lang, wav) in public_clips() {
        if lang == "en" {
            candidates.push((format!("{set}/{id}"), wav));
        }
    }
    let mut checked = 0;
    for (name, wav) in candidates {
        let samples = wav_16k(&wav);
        let sound = || Sound {
            samples: &samples,
            rate: 16_000,
            channels: 1,
        };
        let short_en = listener
            .listen(sound(), &make(Some("en"), RemoveUh::Short), &Cancel::new())
            .expect("listen");
        let no_en = listener
            .listen(sound(), &make(Some("en"), RemoveUh::No), &Cancel::new())
            .expect("listen");
        if short_en.text == no_en.text {
            continue;
        }
        for language in [Some("de"), None] {
            let short = listener
                .listen(sound(), &make(language, RemoveUh::Short), &Cancel::new())
                .expect("listen");
            let no = listener
                .listen(sound(), &make(language, RemoveUh::No), &Cancel::new())
                .expect("listen");
            assert_eq!(short.text, no.text, "{name} {language:?}");
            assert_eq!(short.words, no.words, "{name} {language:?}");
        }
        println!(
            "{name}: English Short `{}` vs No `{}`; de and None equal No",
            short_en.text, no_en.text
        );
        checked += 1;
        if checked == 3 {
            break;
        }
    }
    assert!(checked > 0, "no clip with a short hesitation found");
}
