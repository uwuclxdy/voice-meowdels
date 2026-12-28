# Kokoro 82M

English text to speech, 11 voices, 24 kHz.

| | sherpa-onnx's 8-bit file | this one |
|---|---|---|
| model on disk | 134 MB | 83 MB |
| distance from the full model's spectrum | 2.6 to 3.6 dB | 0.13 to 0.21 dB |

The weights are stored in 8 bits and turned back into full numbers before every calculation. Rounding the numbers in between as well, as small files usually do, is where their hiss comes from.

## Two versions

| id | what comes out |
|---|---|
| `kokoro-82m` | audio. Take this one |
| `kokoro-82m-timed` | the length of every sound, then the audio, for an app that lights up each word as it is said |

### `kokoro-82m`

It brings `lexicon.txt`, a list of how English words sound. sherpa-onnx skips what the list lacks: digits, and words such as new product names. A text with no word left still gives half a second of noise or nothing at all. Quotation marks and brackets count as part of a word, so `"hello"` is skipped too. Before you hand it a text, take them out and write numbers as words, or hand sherpa-onnx the sounds yourself.

### `kokoro-82m-timed`

It has no word list: the app turns text into sounds itself. Write them with the symbols of `tokens.txt`, spaces between words and punctuation included, and hand sherpa-onnx their code points as `phoneme_codepoints` in the settings of the call, with an empty text. The output is one or more parts, joined end to end. sherpa-onnx makes a new part for every pass, and splits a long one, so read parts until the output ends. Each part is:

1. `-1000000`
2. the number of tokens
3. for each token, its length in frames of 600 samples
4. the audio of the part, as many samples as those frames add up to

Ask sherpa-onnx not to shorten pauses (`silence_scale` 1), or the lengths no longer fit.

## Source

- Model: [Kokoro-82M v0.19](https://huggingface.co/hexgrad/kLegacy/tree/main/v0.19) by hexgrad, Apache-2.0.
- Made from sherpa-onnx's full-precision export, [`kokoro-en-v0_19`](https://github.com/k2-fsa/sherpa-onnx/releases/tag/tts-models).
- `lexicon.txt` is made from the [CMU Pronouncing Dictionary](https://github.com/cmusphinx/cmudict), BSD-2-Clause.

## What was changed

- Weights of layers with output channels are stored in 8 bits with one scale per channel, other large ones as half floats.
- A 20 MB table that repeats itself is stored once and rebuilt exactly.
- Two small convolutions stay in full precision: in 8 bits they made a 4,800 Hz tone louder.
- `kokoro-82m-timed` puts the lengths in front of the audio.
- No training. Nothing here comes from espeak-ng.

Rebuild them with `uv run tools/build.py kokoro-82m kokoro-82m-timed`.
