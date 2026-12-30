//! What a live call has to do, on real models. Run them alone, built with `--release`:
//!
//! `cargo test --release --features vulkan --lib live::tests -- --ignored --test-threads 1`
//!
//! `NANO_MODEL`, `ULTRA_MODEL` and `SPEECH_FINDER` name the models, `WORDS_DATA` the folder of
//! word files, and `CLIPS_JSONL` a list of recordings of people, one JSON object with `wav` on
//! each line. `LIVE_WAVS` is a folder of 16 kHz recordings of a computer voice, named as below,
//! and `LONG_UH_WAV` one 16 kHz recording with a long and a short hesitation.

use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use super::*;
use crate::rules::is_filler;
use crate::words::{joined, letters};
use crate::{Device, ModelFiles, OwnWord, Software, Sound, WordList, Words};

/// She said quote hello there
const OPENS: &str = "she1.wav";
/// unquote and left early today.
const CLOSES: &str = "she2.wav";
/// She said quote, 40 words, unquote and left early today.
const QUOTE_OF_40: &str = "q40.wav";
/// The same with 60 words.
const QUOTE_OF_60: &str = "q60.wav";
/// I wrote the whole plan down and gave it to the woman at the desk.
const ONE_SENTENCE: &str = "down.wav";
/// 20 s or more with quotes, stutters and hesitations.
const MIXED: &str = "mixed.wav";

const LOOK: usize = SECOND * 3 / 4;

fn path(name: &str) -> PathBuf {
    env::var_os(name)
        .unwrap_or_else(|| panic!("set {name}"))
        .into()
}

fn load(model: &str) -> Listener {
    let files = ModelFiles::new(path(model), path("SPEECH_FINDER"));
    Listener::load(&files, Device::Auto).unwrap()
}

fn wav(path: &Path) -> Vec<f32> {
    let reader = hound::WavReader::open(path).unwrap();
    let samples = reader.into_samples::<i16>();
    samples.map(|s| f32::from(s.unwrap()) / 32_768.0).collect()
}

fn voice(name: &str) -> Vec<f32> {
    wav(&path("LIVE_WAVS").join(name))
}

fn clips(count: usize) -> Vec<Vec<f32>> {
    let list = fs::read_to_string(path("CLIPS_JSONL")).unwrap();
    let rows = list.lines().take(count);
    let rows = rows.map(|row| serde_json::from_str::<serde_json::Value>(row).unwrap());
    rows.map(|row| wav(Path::new(row["wav"].as_str().unwrap())))
        .collect()
}

/// Recordings one behind the other, with 0.6 s between them.
fn joined_clips(clips: &[Vec<f32>]) -> Vec<f32> {
    clips.join(&vec![0.0; SECOND * 6 / 10][..])
}

fn silence(seconds: usize) -> Vec<f32> {
    vec![0.0; seconds * SECOND]
}

/// White noise of a loudness between 0 and 1.
fn noise(seconds: usize, loudness: f32) -> Vec<f32> {
    let mut state = 0x9e37_79b9_u32;
    let next = |_| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        (state as f32 / u32::MAX as f32).mul_add(2.0, -1.0) * loudness * 3_f32.sqrt()
    };
    (0..seconds * SECOND).map(next).collect()
}

fn english() -> Settings {
    Settings {
        language: Some("en".into()),
        ..Settings::default()
    }
}

fn own_words() -> WordList {
    let own = [
        OwnWord::said_like("clauth", "cloth"),
        OwnWord::said_like("clauth", "clowth"),
        OwnWord::said_like("DeepSeek", "deep seek"),
    ];
    let words = Words::open(path("WORDS_DATA")).unwrap();
    words.list(&own, Software::On).unwrap()
}

fn listen(listener: &mut Listener, samples: &[f32], settings: &Settings) -> Heard {
    let sound = Sound {
        samples,
        rate: 16_000,
        channels: 1,
    };
    listener.listen(sound, settings, &Cancel::new()).unwrap()
}

fn whole(text: &LiveText) -> String {
    joined(
        [&*text.fixed, &*text.open]
            .into_iter()
            .filter(|part| !part.is_empty()),
    )
}

fn words(text: &str) -> Vec<String> {
    let words = text.split_whitespace().map(letters);
    words.filter(|word| !word.is_empty()).collect()
}

/// The number of words of `expected` that `actual` lacks, in order.
fn missing(expected: &[String], actual: &[String]) -> usize {
    let mut most = vec![0; actual.len() + 1];
    for word in expected {
        let mut before = 0;
        for (i, other) in actual.iter().enumerate() {
            let with = if word == other { before + 1 } else { 0 };
            before = most[i + 1];
            most[i + 1] = with.max(before).max(most[i]);
        }
    }
    expected.len() - most[actual.len()]
}

/// A live call that is looked at again and again, with what holds for each look.
struct Watched<'a> {
    microphone: Microphone,
    live: Live<'a>,
    last: LiveText,
    asked: usize,
}

impl<'a> Watched<'a> {
    fn new(listener: &'a mut Listener, settings: &Settings) -> Self {
        let (microphone, live) = listener.live(16_000, 1, settings).unwrap();
        Self {
            microphone,
            live,
            last: LiveText::default(),
            asked: 0,
        }
    }

    fn look(&mut self, sound: &[f32]) -> LiveText {
        self.microphone.push(sound).unwrap();
        let before = self.live.call.asked.as_ref().map(|asked| asked.end);
        let text = self.live.look(&Cancel::new()).unwrap();
        assert!(text.fixed.starts_with(&self.last.fixed));
        assert!(text.speech || !self.last.speech);
        if self.live.call.asked.as_ref().map(|asked| asked.end) != before {
            self.asked += 1;
            assert!(self.live.call.open.len() <= 30 * SECOND);
        }
        self.last = text.clone();
        text
    }

    /// Look every 0.75 s, and give each text with the place in `sound` where it was made.
    fn looks(&mut self, sound: &[f32]) -> Vec<(usize, LiveText)> {
        let mut end = 0;
        let look = |sound: &[f32]| {
            end += sound.len();
            (end, self.look(sound))
        };
        sound.chunks(LOOK).map(look).collect()
    }

    fn finish(&mut self) -> Heard {
        self.live.finish(&Cancel::new()).unwrap()
    }
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, WORDS_DATA and CLIPS_JSONL"]
fn finish_gives_what_listen_gives() {
    let mut listener = load("NANO_MODEL");
    let variants = [
        english(),
        Settings {
            punctuation: false,
            ..english()
        },
        Settings {
            spoken_quotes: false,
            ..english()
        },
        Settings {
            remove_uh: crate::RemoveUh::All,
            ..english()
        },
        Settings {
            remove_uh: crate::RemoveUh::Short,
            ..english()
        },
        Settings {
            remove_stutters: true,
            ..english()
        },
        Settings {
            live_dots: true,
            ..english()
        },
        Settings {
            repair: Some(own_words()),
            ..english()
        },
        Settings::default(),
    ];
    let clips = clips(20);
    let mut long = joined_clips(&clips);
    long.truncate(180 * SECOND);
    let short = clips.iter().zip(variants.iter().cycle());
    let long_ones = variants.iter().map(|settings| (&long, settings));
    let mut check = |clip: &Vec<f32>, settings: &Settings, size: usize| {
        let expected = listen(&mut listener, clip, settings);
        assert_ne!(expected.text, "");
        let (microphone, mut live) = listener.live(16_000, 1, settings).unwrap();
        for sound in clip.chunks(size) {
            microphone.push(sound).unwrap();
        }
        live.look(&Cancel::new()).unwrap();
        assert!(live.finish(&Cancel::new()).unwrap() == expected, "{size}");
    };
    for (clip, settings) in short.chain(long_ones) {
        check(clip, settings, 160);
    }
    for size in [1, 100_000] {
        check(&clips[2], &variants[0], size);
    }

    // At another rate the converter works in pieces here and in one go there.
    let samples: Vec<f32> = long[..90 * SECOND]
        .iter()
        .flat_map(|&sample| [sample; 6])
        .collect();
    let sound = Sound {
        samples: &samples,
        rate: 48_000,
        channels: 2,
    };
    let expected = listener.listen(sound, &english(), &Cancel::new()).unwrap();
    let (microphone, mut live) = listener.live(48_000, 2, &english()).unwrap();
    for sound in samples.chunks(9_600) {
        microphone.push(sound).unwrap();
    }
    let finished = live.finish(&Cancel::new()).unwrap();
    let (expected, finished) = (words(&expected.text), words(&finished.text));
    println!("48 kHz: {} words", expected.len());
    let differ = missing(&expected, &finished).max(missing(&finished, &expected));
    assert!(differ * 100 <= expected.len(), "{differ} words differ");
}

#[test]
#[ignore = "needs NANO_MODEL, ULTRA_MODEL, SPEECH_FINDER, WORDS_DATA and LIVE_WAVS"]
fn most_text_is_fixed_while_three_minutes_are_spoken() {
    let settings = Settings {
        remove_uh: crate::RemoveUh::All,
        remove_stutters: true,
        repair: Some(own_words()),
        ..english()
    };
    let mixed = voice(MIXED);
    let sound: Vec<f32> = mixed.iter().copied().cycle().take(180 * SECOND).collect();
    for model in ["NANO_MODEL", "ULTRA_MODEL"] {
        let mut listener = load(model);
        let mut watched = Watched::new(&mut listener, &settings);
        for sound in sound.chunks(LOOK) {
            watched.look(sound);
            watched.live.call.words.assert_whole(&settings);
        }
        let live = watched.last.clone();
        let finished = watched.finish().text;
        println!("{model}: {}\n{finished}", live.fixed);
        let (fixed, finished) = (words(&live.fixed), words(&finished));
        println!(
            "{model}: fixed {}, finished {}, not in it {}",
            fixed.len(),
            finished.len(),
            missing(&fixed, &finished)
        );
        assert!(fixed.len() * 10 >= finished.len() * 8);
    }
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, LIVE_WAVS and LONG_UH_WAV"]
fn short_keeps_a_long_hesitation_and_leaves_a_short_one_out() {
    let mut listener = load("NANO_MODEL");
    let settings = Settings {
        remove_uh: crate::RemoveUh::Short,
        ..english()
    };
    for name in [OPENS, CLOSES, QUOTE_OF_40, QUOTE_OF_60, ONE_SENTENCE, MIXED] {
        let mut watched = Watched::new(&mut listener, &settings);
        watched.looks(&[voice(name), silence(1)].concat());
        assert!(!watched.last.fixed.is_empty(), "{name}");
    }
    let sound = wav(Path::new(
        &env::var_os("LONG_UH_WAV").expect("set LONG_UH_WAV"),
    ));
    let plain = Settings {
        remove_uh: crate::RemoveUh::No,
        spoken_quotes: false,
        ..english()
    };
    let heard = listen(&mut listener, &sound, &plain);
    let hesitations: Vec<_> = heard
        .words
        .iter()
        .filter(|word| is_filler(&word.text))
        .collect();
    let long = hesitations
        .iter()
        .find(|word| word.hesitation_ms.is_some_and(|ms| ms >= 450))
        .expect("a long hesitation");
    let short = hesitations
        .iter()
        .find(|word| word.hesitation_ms.is_some_and(|ms| ms < 450))
        .expect("a short hesitation");
    let (long_letters, short_letters) = (letters(&long.text), letters(&short.text));
    assert_ne!(
        long_letters, short_letters,
        "long and short need different words"
    );
    let long_ms = long.hesitation_ms.expect("long length");
    let short_ms = short.hesitation_ms.expect("short length");
    println!(
        "long {} at {}..{} ms, {long_ms} ms; short {} at {}..{} ms, {short_ms} ms",
        long.text, long.start_ms, long.end_ms, short.text, short.start_ms, short.end_ms
    );
    let mut watched = Watched::new(&mut listener, &settings);
    let mut entered = None;
    for (at, chunk) in sound.chunks(SECOND / 10).enumerate() {
        let text = watched.look(chunk);
        let fixed = words(&text.fixed);
        assert!(
            !fixed.contains(&short_letters),
            "short in fixed at {} ms",
            at * 100
        );
        assert!(
            !words(&text.open).contains(&short_letters),
            "short in open at {} ms",
            at * 100
        );
        if fixed.contains(&long_letters) {
            entered.get_or_insert(at);
        }
    }
    let last = watched.last.clone();
    let entered = entered.expect("long hesitation fixed before finish");
    assert!(words(&last.fixed).contains(&long_letters));
    assert!(!words(&last.open).contains(&short_letters));
    let finished = watched.finish();
    let finish_words = words(&finished.text);
    assert!(finish_words.contains(&long_letters), "{}", finished.text);
    assert!(!finish_words.contains(&short_letters), "{}", finished.text);
    println!(
        "long in fixed from look {entered} ({} ms), last fixed `{}`, finish `{}`",
        entered * 100,
        last.fixed,
        finished.text
    );
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and LIVE_WAVS"]
fn an_open_quote_holds_the_text_back() {
    let mut listener = load("NANO_MODEL");
    let mut watched = Watched::new(&mut listener, &english());
    let opened = [voice(OPENS), silence(3)].concat();
    watched.looks(&opened);
    let text = watched.last.clone();
    assert_eq!(words(&text.fixed), ["she", "said"]);
    assert_eq!(words(&text.open), ["quote", "hello", "there"]);
    watched.looks(&[voice(CLOSES), silence(3)].concat());
    let fixed = watched.last.fixed.to_lowercase();
    assert!(fixed.contains("\"hello there"), "{fixed}");
    drop(watched);

    for (name, closed) in [(QUOTE_OF_40, true), (QUOTE_OF_60, false)] {
        let mut watched = Watched::new(&mut listener, &english());
        watched.looks(&[voice(name), silence(3)].concat());
        let finished = watched.finish().text.to_lowercase();
        let fixed = watched.last.fixed.to_lowercase();
        println!("{fixed}\n{finished}");
        assert!(finished.contains("\"the small") && !finished.contains("quote"));
        assert_eq!(fixed.contains("\"the small"), closed);
        assert_eq!(fixed.contains("quote"), !closed);
        // Each word stands there once, also behind a quotation that was given up.
        let mut spoken = words(&finished);
        if !closed {
            spoken.insert(2, "quote".into());
        }
        assert_eq!(words(&whole(&watched.last)), spoken);
    }
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and LIVE_WAVS"]
fn a_pause_inside_a_sentence_fixes_no_full_stop() {
    let mut listener = load("NANO_MODEL");
    let sound = voice(ONE_SENTENCE);
    let heard = listen(&mut listener, &sound, &english()).words;
    let down = heard.iter().position(|word| letters(&word.text) == "down");
    let down = down.expect("the word is heard");
    let middle = heard[down].end_ms.midpoint(heard[down + 1].start_ms) as usize * 16;
    let (first, second) = sound.split_at(middle);
    let mut watched = Watched::new(&mut listener, &english());
    for (_, text) in watched.looks(&[first, &silence(3), second].concat()) {
        assert!(!text.fixed.contains(['.', '!', '?']), "{}", text.fixed);
    }
    assert!(watched.last.fixed.contains("down"));
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and CLIPS_JSONL"]
fn nobody_is_heard_in_silence_and_a_quiet_voice_is() {
    let mut listener = load("NANO_MODEL");
    let clips = clips(2);
    let mut known = words(&listen(&mut listener, &clips[0], &english()).text);
    known.extend(words(&listen(&mut listener, &clips[1], &english()).text));
    for pause in [silence(60), noise(60, 0.001), noise(60, 0.0056)] {
        let mut watched = Watched::new(&mut listener, &english());
        watched.looks(&pause);
        assert_eq!(watched.last, LiveText::default());
        for clip in &clips {
            watched.looks(clip);
            watched.looks(&pause);
            let heard = words(&whole(&watched.last));
            let strange = missing(&heard, &known);
            assert!(strange * 20 <= heard.len(), "{strange} of {heard:?}");
        }
    }

    let quiet: Vec<f32> = clips[1].iter().map(|sample| sample / 500.0).collect();
    let mut later = quiet.clone();
    for _ in 0..3 {
        later.extend(&clips[0]);
    }
    for quiet in [quiet, later] {
        let sound = [&clips[0], &silence(6), &quiet]
            .map(|part| &part[..])
            .concat();
        let mut watched = Watched::new(&mut listener, &english());
        watched.looks(&sound);
        let live = words(&whole(&watched.last));
        drop(watched);
        let heard = words(&listen(&mut listener, &sound, &english()).text);
        let lost = missing(&heard, &live);
        println!("quiet voice: {} words, {lost} missing", heard.len());
        assert!(lost * 20 <= heard.len());
    }
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and LIVE_WAVS"]
fn dots_stand_in_a_pause_alone() {
    let mut listener = load("NANO_MODEL");
    for live_dots in [true, false] {
        let settings = Settings {
            live_dots,
            ..english()
        };
        let mut watched = Watched::new(&mut listener, &settings);
        for (_, text) in watched.looks(&silence(2)) {
            assert_eq!(whole(&text), "");
        }
        for (part, pause) in [
            (voice(OPENS), silence(10)),
            (voice(CLOSES), noise(4, 0.001)),
        ] {
            for (end, text) in watched.looks(&part) {
                // What was said before has to be over, and the clip itself ends in a pause.
                let speaks = end > SECOND && end + SECOND / 2 < part.len();
                assert!(!(speaks && text.open.ends_with("...")), "{}", text.open);
            }
            for (end, text) in watched.looks(&pause) {
                assert!(!text.fixed.contains("..."));
                if end >= SECOND {
                    assert_eq!(text.open.ends_with("..."), live_dots, "{}", text.open);
                }
            }
        }
        assert!(!watched.finish().text.contains("..."));
    }
}

#[test]
#[expect(
    clippy::single_range_in_vec_init,
    reason = "the speaker is heard in one stretch"
)]
fn a_cut_keeps_the_time_of_the_last_speech_for_the_dots() {
    let mut open = Stretches::whole(SECOND * 7 / 2);
    let speech = [SECOND..3 * SECOND];
    let spoken_to = last_speech(&open, &speech, 0);
    assert_eq!(spoken_to, 3 * SECOND);
    // A cut into the pause moves the speech out of the open sound.
    open.start_from(3 * SECOND + SECOND / 10);
    let spoken_to = last_speech(&open, &[], spoken_to);
    assert_eq!(spoken_to, 3 * SECOND);
    assert!(spoken_to + PAUSE > open.end());
    open.extend_to(4 * SECOND);
    assert!(last_speech(&open, &[], spoken_to) + PAUSE <= open.end());
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and CLIPS_JSONL"]
fn rare_looks_lose_and_repeat_nothing() {
    let mut listener = load("NANO_MODEL");
    let sound = joined_clips(&clips(14));
    let often = |seconds: usize| vec![LOOK; seconds * SECOND / LOOK];
    for (name, looks) in [
        ("one look after 60 s", vec![60 * SECOND]),
        ("looks 20 s apart", vec![20 * SECOND; 5]),
        ("24 s, then 32 s without", {
            [often(24), vec![32 * SECOND]].concat()
        }),
    ] {
        let mut watched = Watched::new(&mut listener, &english());
        let mut end = 0;
        for look in looks {
            watched.look(&sound[end..end + look]);
            end += look;
        }
        let live = words(&whole(&watched.last));
        drop(watched);
        let heard = words(&listen(&mut listener, &sound[..end], &english()).text);
        let (lost, more) = (missing(&heard, &live), missing(&live, &heard));
        println!("{name}: {} words, {lost} missing, {more} more", heard.len());
        assert!(lost * 100 <= heard.len() * 2);
        assert!(live.len() <= heard.len() + lost);
    }
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and CLIPS_JSONL"]
fn sound_is_taken_while_the_model_works() {
    let mut listener = load("NANO_MODEL");
    let clips = clips(2);
    let expected = listen(&mut listener, &clips.concat(), &english());
    let (microphone, mut live) = listener.live(16_000, 1, &english()).unwrap();
    microphone.push(&clips[0]).unwrap();
    let start = Barrier::new(2);
    thread::scope(|scope| {
        let looking = scope.spawn(|| {
            start.wait();
            live.look(&Cancel::new()).unwrap()
        });
        start.wait();
        microphone.push(&clips[1]).unwrap();
        assert!(!looking.is_finished());
        looking.join().unwrap()
    });
    let text = live.look(&Cancel::new()).unwrap();
    assert_eq!(words(&whole(&text)).last(), words(&expected.text).last());
    assert_eq!(live.finish(&Cancel::new()).unwrap(), expected);

    let (microphone, _live) = listener.live(48_000, 2, &english()).unwrap();
    let sound = vec![0.001; 9_600];
    let mut times: Vec<_> = (0..100)
        .map(|_| {
            let start = Instant::now();
            microphone.push(&sound).unwrap();
            start.elapsed().as_micros()
        })
        .collect();
    times.sort_unstable();
    println!(
        "a push of 100 ms: median {} us, 9 of 10 {} us",
        times[50], times[90]
    );
    assert!(times[50] < 1000);
}

/// Cancel a call after `wait`, and give the time that it takes to come back.
fn stopped<T: Send + fmt::Debug>(
    wait: Duration,
    call: impl FnOnce(&Cancel) -> Result<T, Error> + Send,
) -> Duration {
    let cancel = Cancel::new();
    thread::scope(|scope| {
        let call = scope.spawn(|| call(&cancel));
        thread::sleep(wait);
        let start = Instant::now();
        cancel.cancel();
        assert_eq!(call.join().unwrap().err(), Some(Error::Stopped));
        start.elapsed()
    })
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and CLIPS_JSONL"]
fn a_stopped_call_goes_on_and_a_finished_one_is_closed() {
    let mut listener = load("NANO_MODEL");
    let clips = clips(20);
    let long = [clips.concat(), clips.concat()].concat();
    let long = &long[..180 * SECOND];
    let (microphone, mut live) = listener.live(16_000, 1, &english()).unwrap();
    microphone.push(&clips[0]).unwrap();
    let expected = live.look(&Cancel::new()).unwrap();
    drop(live);

    let (microphone, mut live) = listener.live(16_000, 1, &english()).unwrap();
    microphone.push(&clips[0]).unwrap();
    let time = stopped(Duration::from_millis(20), |cancel| live.look(cancel));
    println!("a look stops after {} ms", time.as_millis());
    assert!(time < Duration::from_secs(1));
    assert_eq!(live.look(&Cancel::new()).unwrap(), expected);
    microphone.push(&long[clips[0].len()..]).unwrap();
    let wait = Duration::from_millis(300);
    let time = stopped(wait, |cancel| {
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(wait / 2);
                assert_eq!(microphone.push(&[0.0]), Err(Error::Closed));
            });
            live.finish(cancel)
        })
    });
    println!("finish stops after {} ms", time.as_millis());
    assert!(time < Duration::from_secs(2));
    microphone.push(&clips[1]).unwrap();
    let finished = live.finish(&Cancel::new()).unwrap();
    assert_eq!(live.look(&Cancel::new()).err(), Some(Error::Closed));
    assert_eq!(live.finish(&Cancel::new()).err(), Some(Error::Closed));
    assert_eq!(microphone.push(&[0.0]), Err(Error::Closed));
    drop(live);
    let expected = listen(&mut listener, &[long, &clips[1]].concat(), &english());
    assert_eq!(finished, expected);

    let (microphone, live) = listener.live(16_000, 1, &english()).unwrap();
    drop(live);
    assert_eq!(microphone.push(&[0.0]), Err(Error::Closed));
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, WORDS_DATA and LIVE_WAVS; hears ten minutes"]
fn looks_take_no_longer_after_ten_minutes() {
    let mut listener = load("NANO_MODEL");
    let settings = Settings {
        remove_stutters: true,
        repair: Some(own_words()),
        ..english()
    };
    let speech = voice(MIXED);
    let speech: Vec<f32> = speech.iter().copied().cycle().take(600 * SECOND).collect();
    let mut watched = Watched::new(&mut listener, &settings);
    let mut times = Vec::new();
    for sound in speech.chunks(LOOK) {
        let start = Instant::now();
        watched.look(sound);
        times.push(start.elapsed());
    }
    // A single look says little on a computer that does other things too.
    let median = |times: &[Duration]| {
        let mut times = times.to_vec();
        times.sort_unstable();
        times[times.len() / 2].as_millis()
    };
    let (early, late) = (median(&times[60..100]), median(&times[760..]));
    let asked = watched.asked;
    let mut quiet = Vec::new();
    for sound in silence(600).chunks(LOOK) {
        let start = Instant::now();
        watched.look(sound);
        quiet.push(start.elapsed());
    }
    let quiet = median(&quiet[760..]);
    let more = watched.asked - asked;
    println!("a look after a minute {early} ms, after ten {late} ms, in silence {quiet} ms");
    println!("asked {asked} times, and {more} times in silence");
    assert!(more <= 2 && quiet <= early);
    assert!(late <= early * 5 / 4);
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and CLIPS_JSONL"]
fn bad_sound_gets_the_errors_of_listen() {
    let mut listener = load("NANO_MODEL");
    let clip = clips(1).remove(0);
    let odd = [&clip[..], &[0.0; 1][clip.len() % 2..]].concat();
    let mut broken = [&odd[..], &[0.0]].concat();
    *broken.last_mut().unwrap() = f32::NAN;
    let unknown = Settings {
        language: Some("zz".into()),
        ..english()
    };
    for (samples, rate, channels, settings) in [
        (&[][..], 16_000, 1, &unknown),
        (&[], 5_000, 1, &english()),
        (&[], 16_000, 0, &english()),
        (&odd, 16_000, 2, &english()),
        (&broken, 16_000, 2, &english()),
    ] {
        let sound = Sound {
            samples,
            rate,
            channels,
        };
        let error = listener.listen(sound, settings, &Cancel::new());
        let error = error.unwrap_err();
        match listener.live(rate, channels, settings) {
            Err(refused) => assert_eq!(refused, error),
            Ok((microphone, mut live)) => {
                assert_eq!(microphone.push(samples), Err(error));
                assert_eq!(live.finish(&Cancel::new()).unwrap(), Heard::default());
            }
        }
    }
}

fn megabytes(of: &str) -> usize {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find_map(|line| line.strip_prefix(of));
    let number = line.and_then(|line| line.split_whitespace().next());
    number.unwrap().parse::<usize>().unwrap() / 1024
}

#[test]
#[ignore = "needs NANO_MODEL and SPEECH_FINDER; looks 4,800 times"]
fn an_hour_fits_into_memory() {
    let mut listener = load("NANO_MODEL");
    let sound = vec![0.0; LOOK];
    for looks in [4800, 1] {
        let before = megabytes("VmRSS:");
        let mut watched = Watched::new(&mut listener, &english());
        for _ in 0..looks {
            for _ in 0..4800 / looks {
                watched.microphone.push(&sound).unwrap();
            }
            watched.look(&[]);
        }
        let more = megabytes("VmRSS:") - before;
        println!(
            "{looks} looks in an hour: {more} MB, {} MB at most in the process",
            megabytes("VmHWM:")
        );
        assert!(more <= 150);
    }
}

#[test]
#[ignore = "needs NANO_MODEL, ULTRA_MODEL, SPEECH_FINDER, WORDS_DATA and LIVE_WAVS"]
fn own_words_are_right_in_the_live_text() {
    let settings = Settings {
        repair: Some(own_words()),
        ..english()
    };
    for model in ["NANO_MODEL", "ULTRA_MODEL"] {
        let mut listener = load(model);
        for (name, spoken, written) in [
            ("clouth.wav", "clouth", "clauth"),
            ("deepseek2.wav", "deep seek", "DeepSeek"),
            ("cloud.wav", "cloud", "cloud"),
        ] {
            let sound = [voice(name), silence(1), voice(MIXED)].concat();
            let plain = listen(&mut listener, &sound, &english()).text;
            let mut watched = Watched::new(&mut listener, &settings);
            let looks = watched.looks(&sound);
            let first = looks.iter().find(|(_, text)| text.fixed.contains(written));
            let first = first.unwrap_or_else(|| panic!("{}", watched.last.fixed)).0;
            println!(
                "{model} {name}: without the list `{}`, live `{}`, fixed after {} ms",
                plain.split_inclusive('.').next().unwrap_or_default(),
                watched
                    .last
                    .fixed
                    .split_inclusive('.')
                    .next()
                    .unwrap_or_default(),
                first / 16
            );
            assert!(plain.to_lowercase().contains(spoken), "{plain}");
            assert!(looks.iter().all(|(_, text)| !text.fixed.contains("Clouth")));
            let finished = watched.finish();
            assert!(finished.text.contains(written));
            drop(watched);
            assert_eq!(finished, listen(&mut listener, &sound, &settings));
        }
    }
}

#[test]
fn a_live_call_can_move_to_another_thread_and_shows_no_text() {
    fn sent<T: Send>() {}
    sent::<Live<'_>>();
    sent::<Microphone>();
    let text = LiveText {
        fixed: "private".into(),
        open: "secret".into(),
        speech: true,
    };
    assert_eq!(format!("{text:?}"), "LiveText { speech: true, .. }");
}
