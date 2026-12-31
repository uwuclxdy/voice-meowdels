# The voice's data

Kokoro reads phonemes, not letters. `lib/src/voice/` turns a text into them with the files in `data/`. Everything those files are made from is in this directory.

## What ships

| File | Made from | By |
|---|---|---|
| `data/lexicon.bin` | CMUDict's first reading of each word, SCOWL's sizes as how common it is | `build_lexicon.py` |
| `data/shapes.txt` | how CMUDict's words open and close | `build_lexicon.py` |
| `data/g2p.bin` | a letter-to-sound model trained on CMUDict's training words alone | `train.py`, then `export.py` |
| `data/names.tsv` | written by hand for this package | an editor |
| `packages/tts_meowdels/licences/CMUDict.txt`, `packages/tts_meowdels/licences/SCOWL.txt` | the licence of each source below, as its project publishes it | copied |

| Source | Where it comes from | Licence |
|---|---|---|
| `sources/cmudict.dict` | [cmusphinx/cmudict](https://github.com/cmusphinx/cmudict) at commit `74790861f652b15e4ac49015a90074ad62a27690`, unchanged | BSD-2-Clause, `packages/tts_meowdels/licences/CMUDict.txt` |
| `sources/scowl/` | `final/` of [SCOWL 2020.12.07](https://sourceforge.net/projects/wordlist/files/SCOWL/2020.12.07/), the English and American words and contractions up to size 60, unchanged | `packages/tts_meowdels/licences/SCOWL.txt` |

Nothing here is the output of espeak-ng, and nothing may be: it is GPL, and a word list or a model made with it may be too. That rules out the `misaki` dictionaries, sherpa-onnx's `lexicon-en-us.txt` and every model trained on them.

## Add a name

1. Add a line to `data/names.tsv`: the word, a tab, its reading. The file's head says how to write one.
2. From the package root, hear it: `echo kubectl | dart run tool/speak.dart --wav=build/name.wav`, then play that file. Without `--wav` the same command prints where the reading comes from, its phones and its IPA. The command needs a model: set `TTS_MEOWDELS_MODEL` or put it in `dist/kokoro-82m-timed/` at the repository root.
3. Run `dart test test/voice_test.dart`: it reads every entry of the list and names one it cannot read.
4. After an edit, any digest that pins these files changes.

## Rebuild the rest

`python3 tool/build_lexicon.py` writes the same `lexicon.bin` and `shapes.txt`, byte for byte, from the sources.

A new model needs `requirements.txt` and about 45 minutes on four cores. Two runs give similar models, not the same bytes:

```sh
python3 -m venv build/voice-env
build/voice-env/bin/pip install -r tool/requirements.txt
build/voice-env/bin/python tool/train.py
build/voice-env/bin/python tool/export.py build/voice/g2p.ckpt data/g2p.bin
```

## Measure

`python3 tool/measure.py dev` scores a change on 1,500 dictionary words the model never trained on, taken out of the lexicon first. Use it while working. `test` does the same on 3,500 others and `agent` on 319 words developers write, whose right readings in `agent_words.txt` were written before any system's were seen. Both say something only as long as nobody tunes on them: `agent` is already kind, because its wrong words gave the names below the mark in `names.tsv` and a few rules of `words.dart`. `dart test` runs the last two and fails below the scores the voice was accepted with.

| Words | Right | Phones wrong |
|---|---|---|
| `dev` | 70.1 % | 7.8 % |
| `test` | 68.6 % | 8.7 % |
| `agent` | 98.7 % | 0.4 % |
| `agent --before-scoring`, without the names added since | 93.7 % | 2.3 % |
