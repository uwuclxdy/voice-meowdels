<div align="center">

# tts_meowdels

**On device text-to-speech with 11 English voices of Kokoro-82M and sherpa-onnx.**

[Usage](#usage) · [Setup](#setup) · [Errors](#errors) · [Licence](#licence)

</div>

It can also read numbers, versions, paths, code. Output is a WAV file with data about which part of the text is said when and its volume.

## Usage

```dart
import 'package:tts_meowdels/tts_meowdels.dart';

final speaker = await Speaker.spawn();
final speech = await speaker.speak(
  'Version 3.5 is in src/main.rs.',
  model: '/path/kokoro-82m-timed',
  words: '/path/words',
  voiceId: 0,
  speed: 1,
  out: '/path/speech.wav',
);
speech.length; // Duration

final track = await speech.track;
track.stretchAt(position); // part of the text being said: start and end
track.loudnessAt(position); // 0 to 1

await speaker.close();
```

- WAV file comes first, track a moment later.
- One text at a time, the next one waits.
- Model stays in memory until `close`.

## Setup

```yaml
dependencies:
  tts_meowdels:
    git:
      url: https://github.com/uwuclxdy/voice-meowdels.git
      path: packages/tts_meowdels
```

Needs the Flutter SDK, because sherpa-onnx is a Flutter plugin. Two folders have to be on the device:

| folder | size | files |
|---|---|---|
| `model` | 89 MB | everything `kokoro-82m-timed` lists in [`models.json`](../../models.json), voice ids and checksums included |
| `words` | 4.8 MB | `lexicon.bin`, `g2p.bin`, `names.tsv`, `shapes.txt` from [`data/`](data), or `english-words` in [`models.json`](../../models.json) |

Own names go into the copied `names.tsv`, one line each. Its first lines say how.

## Errors

`speak` throws a `SpeakException`. Its message never contains the text.

| `kind` | reason |
|---|---|
| `nothingToSay` | text is empty or has no words |
| `model` | model file is missing or damaged |
| `words` | word file is missing or damaged |
| `output` | WAV file can't be written |
| `engine` | sherpa-onnx failed |
| `closed` | speaker was closed |

## Smaller parts

- `Voice`: text to Kokoro's sounds, no model needed.
- `package:tts_meowdels/kokoro.dart`: calls with sherpa-onnx's own types.

## Licence

[AGPL-3.0](../../LICENSE). Apps that ship it also have to show these licences:

- word data: [CMUDict](licences/CMUDict.txt) and [SCOWL](licences/SCOWL.txt)
- model: the files that come with it
- engine: [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)
