//! Model-dependent checks use local model files and public, 16 kHz mono WAVs.

use std::env;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use voice_meowdels::{
    Cancel, Device, Error, Heard, Listener, ModelFiles, OwnWord, RemoveUh, Settings, Software,
    Sound, Words,
};

fn files() -> ModelFiles {
    ModelFiles::new(
        env::var_os("NANO_MODEL").expect("set NANO_MODEL"),
        env::var_os("SPEECH_FINDER").expect("set SPEECH_FINDER"),
    )
}

fn clip(name: &str) -> Vec<f32> {
    let file = PathBuf::from(env::var_os(name).expect("set a public clip path"));
    let reader = hound::WavReader::open(file).expect("public WAV");
    assert_eq!(
        (reader.spec().channels, reader.spec().sample_rate),
        (1, 16_000)
    );
    reader
        .into_samples::<i16>()
        .map(|s| f32::from(s.expect("PCM sample")) / 32_768.0)
        .collect()
}

fn sound(samples: &[f32]) -> Sound<'_> {
    Sound {
        samples,
        rate: 16_000,
        channels: 1,
    }
}

fn spoken_in(language: &str) -> Settings {
    let mut settings = Settings::default();
    settings.language = Some(language.into());
    settings
}

fn english() -> Settings {
    spoken_in("en")
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, CLIP_A and CLIP_B; decodes four recordings"]
fn long_silence_preserves_sentences_and_word_times() {
    let mut listener = Listener::load(&files(), Device::Auto).unwrap();
    let mut hear = |pcm: &[f32]| {
        listener
            .listen(sound(pcm), &english(), &Cancel::new())
            .unwrap()
    };
    let a = clip("CLIP_A");
    let b = clip("CLIP_B");
    let first = hear(&a);
    let second = hear(&b);
    assert!(first.speech && second.speech && !first.words.is_empty() && !second.words.is_empty());
    let both = hear(&[&a[..], &vec![0.0; 80 * 16_000], &b].concat());
    let silence = vec![0.0; 60 * 16_000];
    let padded = hear(&[&silence[..], &a, &silence].concat());
    let mut expected = first.words.clone();
    expected.extend(second.words.iter().cloned());
    for (answer, reference, shift) in [
        (&both, expected.as_slice(), 0),
        (&padded, &first.words, 60_000),
    ] {
        assert_eq!(answer.words.len(), reference.len());
        assert!(
            answer
                .words
                .iter()
                .map(|w| w.text.as_str())
                .eq(answer.text.split(' '))
        );
        for (i, (got, original)) in answer.words.iter().zip(reference).enumerate() {
            let offset = if i < first.words.len() {
                shift
            } else {
                80_000 + a.len() as u64 / 16
            };
            assert!(got.text == original.text, "different word at {i}");
            assert!(
                got.start_ms.abs_diff(original.start_ms + offset) <= 1000,
                "start at {i}: {got:?}"
            );
            assert!(
                got.end_ms.abs_diff(original.end_ms + offset) <= 1000,
                "end at {i}: {got:?}"
            );
        }
    }
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER and CLIP_A; loads the models in both roles"]
fn errors_and_a_set_token_do_not_poison_the_next_call() {
    let files = files();
    let invalid = ModelFiles::new(files.speech_finder.clone(), files.speech_finder.clone());
    assert_eq!(
        Listener::load(&invalid, Device::Auto).unwrap_err(),
        Error::InvalidModel(invalid.model)
    );
    let invalid = ModelFiles::new(files.model.clone(), files.model.clone());
    assert_eq!(
        Listener::load(&invalid, Device::Auto).unwrap_err(),
        Error::InvalidSpeechFinder(invalid.speech_finder)
    );
    let mut listener = Listener::load(&files, Device::Auto).unwrap();
    let clip = clip("CLIP_A");
    let reference = listener
        .listen(sound(&clip), &english(), &Cancel::new())
        .unwrap();
    assert!(reference.speech && !reference.words.is_empty());
    let bad = sound(&[f32::NAN]);
    let cancel = Cancel::new();
    cancel.clone().cancel();
    assert_eq!(
        listener.listen(bad, &english(), &cancel),
        Err(Error::Stopped)
    );
    assert_eq!(
        listener.listen(bad, &spoken_in(""), &Cancel::new()),
        Err(Error::UnknownLanguage {
            code: String::new(),
            known: listener.languages().to_owned()
        })
    );
    assert!(matches!(
        listener.listen(bad, &english(), &Cancel::new()),
        Err(Error::UnusableSound(_))
    ));
    assert_eq!(
        listener.listen(sound(&[]), &english(), &Cancel::new()),
        Ok(Heard::default())
    );
    assert_eq!(
        listener.listen(sound(&clip), &english(), &Cancel::new()),
        Ok(reference)
    );
}

#[test]
fn missing_model_is_not_an_engine_failure() {
    let files = ModelFiles::new(PathBuf::new(), PathBuf::new());
    assert_eq!(
        Listener::load(&files, Device::Auto).unwrap_err(),
        Error::Unreadable(files.model)
    );
}

#[test]
#[ignore = "needs Vulkan, NANO_MODEL, SPEECH_FINDER and CLIP_A; stops a ten-minute decode"]
fn stopping_a_long_recording_releases_the_listener() {
    let mut listener = Listener::load(&files(), Device::Vulkan).unwrap();
    let clip = clip("CLIP_A");
    let long: Vec<_> = clip.iter().copied().cycle().take(600 * 16_000).collect();
    let reference = listener
        .listen(sound(&clip), &english(), &Cancel::new())
        .unwrap();
    assert!(reference.speech && !reference.words.is_empty());
    let signal = Cancel::new();
    let stop = signal.clone();
    let worker = thread::spawn(move || {
        let result = listener.listen(sound(&long), &english(), &signal);
        (listener, result)
    });
    // Give the real finder and decoder time to start; the deadline is measured from cancel().
    thread::sleep(Duration::from_secs(3));
    assert!(!worker.is_finished());
    let now = Instant::now();
    stop.cancel();
    let (mut listener, result) = worker.join().unwrap();
    let elapsed = now.elapsed();
    println!("cancel to return: {} ms", elapsed.as_millis());
    assert_eq!(result, Err(Error::Stopped));
    assert!(elapsed < Duration::from_secs(2));
    assert_eq!(
        listener.listen(sound(&clip), &english(), &Cancel::new()),
        Ok(reference)
    );
}

fn voice(name: &str) -> (Vec<f32>, u32) {
    let file = PathBuf::from(env::var_os(name).expect("set a computer-voice clip path"));
    let reader = hound::WavReader::open(file).expect("computer-voice WAV");
    let spec = reader.spec();
    assert_eq!((spec.channels, spec.bits_per_sample), (1, 16));
    let samples = reader
        .into_samples::<i16>()
        .map(|s| f32::from(s.expect("PCM sample")) / 32_768.0)
        .collect();
    (samples, spec.sample_rate)
}

fn hear(listener: &mut Listener, clip: &(Vec<f32>, u32), settings: &Settings) -> Heard {
    listener
        .listen(
            Sound {
                samples: &clip.0,
                rate: clip.1,
                channels: 1,
            },
            settings,
            &Cancel::new(),
        )
        .expect("listening succeeds")
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, WORDS_DATA and CLOUTH_CLIP, a computer voice that says Clouth"]
fn own_words_are_repaired_in_english_alone() {
    let mut listener = Listener::load(&files(), Device::Auto).unwrap();
    let words = Words::open(env::var_os("WORDS_DATA").expect("set WORDS_DATA")).unwrap();
    let own = [OwnWord::said_like("clauth", "clowth")];
    let list = words.list(&own, Software::Off).unwrap();
    let clip = voice("CLOUTH_CLIP");
    for (settings, repairs) in [
        (english(), true),
        (spoken_in("de"), false),
        (Settings::default(), false),
    ] {
        let mut repaired = settings.clone();
        repaired.repair = Some(list.clone());
        let before = hear(&mut listener, &clip, &settings);
        let after = hear(&mut listener, &clip, &repaired);
        println!("{} -> {}", before.text, after.text);
        assert_eq!(after.text.contains("clauth"), repairs);
        assert_eq!(after != before, repairs);
    }
}

fn bare(word: &str) -> String {
    word.to_lowercase()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_owned()
}

#[test]
#[ignore = "needs NANO_MODEL, SPEECH_FINDER, QUOTES_CLIP, STUTTERS_CLIP and UM_CLIP; decodes several recordings"]
fn english_rules_change_speech_as_configured() {
    let mut listener = Listener::load(&files(), Device::Auto).unwrap();
    let quotes = voice("QUOTES_CLIP");
    let quoted = hear(&mut listener, &quotes, &english());
    println!("quoted: {}", quoted.text);
    let mut unpunctuated = english();
    unpunctuated.punctuation = false;
    let lower = hear(&mut listener, &quotes, &unpunctuated);
    println!("unpunctuated: {}", lower.text);
    assert!(
        lower.text.contains("\"hello there\""),
        "lower: {}",
        lower.text
    );
    assert!(
        quoted.text.to_lowercase().contains("\"hello there\""),
        "quoted: {}",
        quoted.text
    );
    let auto = hear(&mut listener, &quotes, &Settings::default());
    println!("auto: {}", auto.text);
    let german = hear(&mut listener, &quotes, &spoken_in("de"));
    println!("german: {}", german.text);
    for answer in [&auto, &german] {
        for wanted in ["quote", "unquote"] {
            assert!(
                answer.words.iter().any(|word| bare(&word.text) == wanted),
                "missing {wanted}: {}",
                answer.text
            );
        }
    }

    let stutters = voice("STUTTERS_CLIP");
    let plain = hear(&mut listener, &stutters, &english());
    println!("plain: {}", plain.text);
    assert!(
        plain.words.iter().any(|word| bare(&word.text) == "for"),
        "stutter clip: {}",
        plain.text
    );
    assert_eq!(
        plain
            .words
            .iter()
            .filter(|word| bare(&word.text) == "for")
            .count(),
        2,
        "plain: {}",
        plain.text
    );
    let mut no_stutters = english();
    no_stutters.remove_stutters = true;
    let cleaned = hear(&mut listener, &stutters, &no_stutters);
    println!("cleaned: {}", cleaned.text);
    assert!(
        cleaned
            .words
            .iter()
            .filter(|word| bare(&word.text) == "for")
            .count()
            == 1,
        "cleaned: {}",
        cleaned.text
    );
    assert!(
        cleaned
            .text
            .to_lowercase()
            .contains("for the local changes"),
        "cleaned: {}",
        cleaned.text
    );
    let mut no_uh = english();
    no_uh.remove_uh = RemoveUh::All;
    let uh_only = hear(&mut listener, &stutters, &no_uh);
    println!("uh only: {}", uh_only.text);
    assert!(
        uh_only
            .words
            .iter()
            .filter(|word| bare(&word.text) == "for")
            .count()
            == 2,
        "uh only: {}",
        uh_only.text
    );

    let um = voice("UM_CLIP");
    let verbatim = hear(&mut listener, &um, &english());
    println!("verbatim: {}", verbatim.text);
    assert!(
        verbatim.words.iter().any(|word| bare(&word.text) == "um"),
        "verbatim: {}",
        verbatim.text
    );
    let clean = hear(&mut listener, &um, &no_uh);
    println!("clean: {}", clean.text);
    assert!(
        !clean.words.iter().any(|word| bare(&word.text) == "um"),
        "clean: {}",
        clean.text
    );
}
