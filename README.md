# voice-meowdels

**Small speech models for phones: speech to text and text to speech, offline, for sherpa-onnx.**

Shrunk versions of open models, measured against the files they replace, with one list an app can read to offer them for download.

| model | does | original | shrunk |
|---|---|---|---|
| [Parakeet 0.6B](models/parakeet-0.6b.md) | speech to text, accurate | 2513 MB | 338 MB |
| [Parakeet 110M](models/parakeet-110m.md) | speech to text, fast | 477 MB | 66 MB |
| [Kokoro 82M](models/kokoro-82m.md) | text to speech, 11 voices | 351 MB | 93 MB |

They are as good as their originals: on the same recordings, both Parakeets get as many words wrong, within chance, and Kokoro's sound stays within 0.21 dB. sherpa-onnx's own 8-bit files are larger: twice the size for both Parakeets, and Kokoro's sounds less like the original.

All of them speak English only.

## Use a model in an app

[`models.json`](models.json) lists every model with its size, licence, files, checksums and the settings sherpa-onnx needs. Read it at:

```
https://raw.githubusercontent.com/uwuclxdy/voice-meowdels/mommy/models.json
```

1. Read the list only when its `schema` is 1. A higher number means that these rules no longer hold: keep the models you have and ask for an update of the app.
2. Keep the entries whose `job` you need: `listen` or `speak`.
3. Skip an entry when you do not know its `engine.name` or `engine.type`, or when its `engine.min_version` is newer than your sherpa-onnx. Compare the numbers between the dots one by one: 2.0.10 is newer than 2.0.4. Ignore fields you do not know.
4. Make a folder for that `id` and `revision`. Copy the `files` whose `sha256` you already have, download the others and compare their `sha256`. There is no archive to unpack.
5. Give sherpa-onnx the paths under `engine.files`. A `nemo_transducer` also needs its `engine.type` as sherpa-onnx's `model_type`. The `id` of a voice is sherpa-onnx's `sid`.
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

`build.py` downloads the original model, shrinks it and checks that the result is the released one.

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

The models are not part of that. Each keeps its own licence, which comes with its files: CC-BY-4.0 for Parakeet (NVIDIA), Apache-2.0 for Kokoro (hexgrad), BSD-2-Clause for the word list beside it (Carnegie Mellon University).
