# voice-meowdels

**On device speech-to-text that trails the big closed labs. 336 MB, offline, on phones too.**

Wrong words in 2 hours of European Parliament, in percent:

```
ElevenLabs Scribe v3    ██████████████            1.44   cloud
voice-meowdels          █████████████████         1.73   your machine
Soniox v6 Async         ██████████████████████    2.15   cloud
Whisper large v3        ███████████████████████   2.32   cloud
```

- An hour of speech in about a minute on an RX 7900 XTX.
- 14 languages, or 25 European ones with a second model.
- Knows `clauth`, `kubectl` and your own words.
- Leaves out the short "uh", keeps the long one.
- No account, no key. Sound never leaves the device.
- Speaks too: 11 voices, 93 MB.

Small open models, one list of them for apps to download from, a Rust library that turns a recording into finished text, and a Dart package that speaks.

| model | does | languages | original | this one |
|---|---|---|---|---|
| [Cohere Transcribe 2 Nano](models/cohere-transcribe-2-nano.md) | speech to text, the one to start with | 14 | 912 MB | 336 MB |
| [Parakeet Ultra](models/parakeet-ultra.md) | speech to text for more of Europe | 25 | 1255 MB | 488 MB |
| [Parakeet 0.6B](models/parakeet-0.6b.md) | speech to text, for sherpa-onnx | English | 2513 MB | 338 MB |
| [Parakeet 110M](models/parakeet-110m.md) | speech to text, the smallest | English | 477 MB | 66 MB |
| [Kokoro 82M](models/kokoro-82m.md) | text to speech, 11 voices | English | 351 MB | 93 MB |

The first two run in [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp), the others in [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx).

The last three were shrunk here and are as good as their originals: on the same recordings both Parakeets get as many words wrong, within chance, and Kokoro's sound stays within 0.21 dB. handy-computer shrank the first two.

## How good it is

Wrong words on public recordings, in percent:

| | European Parliament, 2 hours | company calls, 2 hours |
|---|---|---|
| Cohere Transcribe 2 Nano in this library | 1.73 | 4.55 |
| Soniox v6 Async | 2.15 | 4.05 |
| ElevenLabs Scribe v3 | 1.44 | 3.29 |
| Whisper large v3 | 2.32 | 6.89 |

[Artificial Analysis](https://artificialanalysis.ai/speech-to-text) measured the other three (read on 30 December 2026) and published the recordings. The calls are only six: ours lies between 3.05 and 6.21 there, 19 times out of 20.

Measure any server that answers like a whisper server:

```sh
uv run tools/compare.py --url http://127.0.0.1:18200/inference
```

## Speech to text

The Rust library [`crates/voice-meowdels`](crates/voice-meowdels) reads the list, installs a model and listens. Only the list and the download of a model go online.

| setting | from the start | what happens |
|---|---|---|
| `punctuation` | on | full stops, commas, question marks, capitals |
| `spoken_quotes` | on | `quote hello unquote` becomes `"hello"`, English only |
| `remove_uh` | off | `Short` leaves out the "uh" and "um" under 0.45 s, in English. `All` leaves out every one, and with Nano also phrases such as "you know"; with Ultra in English only |
| `remove_stutters` | off | `for the, for the local changes` becomes `for the local changes`, English only |
| `repair` | off | misheard words from your own list are repaired, `Clouth` becomes `clauth`, English only |
| `live_dots` | off | live text ends in `...` during a pause |

```rust
use voice_meowdels::{Cancel, Device, Listener, ModelList, Settings, Sound, Store};

let cancel = Cancel::new();
let list = ModelList::fetch(&cancel)?;
let model = list.listening(Some("en")).next().expect("a model for English");
let files = Store::new("models").install(model, &cancel, |p| eprintln!("{}/{}", p.done, p.total))?;

let mut listener = Listener::load(&files, Device::Auto)?;
// samples: &[f32], as recorded
let sound = Sound { samples, rate: 16_000, channels: 1 };
println!("{}", listener.listen(sound, &Settings::default(), &cancel)?.text);
```

### Live text

`Listener::live` gives text while somebody speaks: `fixed` no longer changes, `open` still can. `finish` gives the same text as a finished recording.

```rust
let (microphone, mut live) = listener.live(48_000, 2, &settings)?;
microphone.push(samples)?;       // on the recording thread
let text = live.look(&cancel)?;  // as often as the app likes
let heard = live.finish(&cancel)?;
```

### Own words

```rust
let words = Words::open("english-words")?;
let own = [OwnWord::new("psps"), OwnWord::said_like("clauth", "cloth")];
settings.repair = Some(words.list(&own, Software::On)?);
```

`Software::On` adds 168 software words, such as `DeepSeek`, `YAML` and `worktree`. `Store::install_words` installs the word files.

### Server

`voice-meowdels-server` is a local server with that library. It answers like a whisper server, at `/inference` and `/v1/audio/transcriptions`. Own words go into its configuration:

```toml
language = "en"
words = "/path/english-words"

[settings]
own_words = ["psps", { word = "clauth", sounds_like = "cloth" }]
software_words = true
```

## Text to speech

The Dart package [`packages/tts_meowdels`](packages/tts_meowdels) speaks with [`kokoro-82m-timed`](models/kokoro-82m.md). It can also read numbers, versions, paths, code.

## Use a model in an app

[`models.json`](models.json) lists every model with its size, licence, files, checksums and the settings its engine needs. The Rust library reads it by itself. Other apps read it at:

```
https://raw.githubusercontent.com/uwuclxdy/voice-meowdels/mommy/models.json
```

1. Read the list only when its `schema` is 1. A higher number means that these rules no longer hold: keep the models you have and ask for an update of the app.
2. Keep the entries whose `job` you need: `listen`, `speak` or `words`.
3. Skip an entry when you do not know its `engine.name` or `engine.type`, or when its `engine.min_version` is newer than your copy of that engine. Compare the numbers between the dots one by one: 2.0.10 is newer than 2.0.4. Ignore fields you do not know.
4. Make a folder for that `id` and `revision`. Copy the `files` whose `sha256` you already have, download the others and compare their `sha256`. There is no archive to unpack.
5. Give the engine the paths under `engine.files`:
   - transcribe.cpp: `model`, and `speech_finder` as its voice activity model. Give the model only the parts with speech in them, it writes made-up text on silence.
   - sherpa-onnx: a `nemo_transducer` also needs its `engine.type` as `model_type`. The `id` of a voice is the `sid`.
   - `tts_meowdels`: the folder with the four files is `words`.
6. Keep the entry, `NOTICE` and the `LICENSE` files beside the model, and show its `name`, `author`, `licence` and `page`.

The settings of an entry can change without a new `revision`: take them from the list while it has the model in that `revision`, and from the entry you kept when it does not or cannot be read.

A new model shows up in the list and needs no update of your app. `revision` goes up when a model's files change. A released file is never replaced, and a model that leaves the list keeps working.

## Try one

Needs [uv](https://docs.astral.sh/uv/).

```sh
uv run tools/build.py parakeet-110m
uv run tools/try.py parakeet-110m recording.wav
```

```sh
uv run tools/build.py kokoro-82m
uv run tools/try.py kokoro-82m --say "Hello there." --out hello.wav
```

A model for transcribe.cpp also needs Rust 1.98, a C++ compiler and CMake, and takes `--language`.

`build.py` downloads the original model, shrinks it where that is our part, and checks that the result is the released one.

## Add a model

1. Describe it in `recipes.toml`: sources with their checksums, licence, author, engine settings.
2. `uv run tools/build.py <id>`, then `uv run tools/check.py <id>`.
3. Write `models/<id>.md`: source, changes, measured results.
4. Commit and push all but `models.json`, then `uv run tools/publish.py <id> --yes`.
5. Once every model in the list has its release, commit and push `models.json`. Apps see the model from then on.
6. Five minutes later, `uv run tools/check.py --online` downloads everything the way an app does and checks it.

An `id` that left the list is never used again.

## Licence

The code is Copyright (c) 2026 cloudy, under the [AGPL-3.0](LICENSE): use it for anything, and publish the source of what you build with it, also when it only runs on your server.

The models are not part of that. Each keeps its own licence, which comes with its files: Apache-2.0 for Cohere Transcribe (Cohere), CC-BY-4.0 for Parakeet (NVIDIA) and Parakeet Ultra (Moondream), MIT for the speech finder beside them (Silero Team), Apache-2.0 for Kokoro (hexgrad), BSD-2-Clause for the word lists (Carnegie Mellon University), SCOWL's own licence for how common a word is (Kevin Atkinson).
