# Cohere Transcribe 2 Nano

Speech to text in 14 languages, with capitals and punctuation. The one to start with.

Languages: Arabic, Chinese, Dutch, English, French, German, Greek, Italian, Japanese, Korean, Polish, Portuguese, Spanish, Vietnamese.

| | original | this one |
|---|---|---|
| on disk | 912 MB | 336 MB |
| 10 s of speech, Galaxy A72, 4 threads | | 2.9 s |
| memory, Galaxy A72 | | 321 to 521 MiB |

Wrong words out of 100, on 100 public recordings per language (FLEURS):

| en | de | fr | es | it | pt | pl | vi |
|---|---|---|---|---|---|---|---|
| 3.2 | 4.9 | 5.1 | 2.9 | 1.3 | 3.7 | 7.5 | 5.5 |

Wrong characters out of 100: Chinese 5.9, Japanese 4.5, Korean 2.0. English with noise in the background: 2.6 wrong words. English meetings (AMI): 9.6. Arabic, Dutch and Greek are not measured.

## Know before you use it

- Silence comes out as sentences nobody said. Give it only the parts in which `speech-finder.gguf` hears someone. The Rust library in this repo does that.
- A language it does not know comes out as made-up words, without an error. [Parakeet Ultra](parakeet-ultra.md) knows Slovenian and 15 other European languages.

## Source

- Model: [CohereLabs/cohere-transcribe-2.0-nano](https://huggingface.co/CohereLabs/cohere-transcribe-2.0-nano) by Cohere, Apache-2.0.
- 4-bit file: [handy-computer/cohere-transcribe-2.0-nano-gguf](https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/tree/e964315c3683c5c767418452ccce0819f455ac11), `cohere-transcribe-2.0-nano-Q4_K_M.gguf`, at revision `e964315`.
- Speech finder: [handy-computer/silero-vad-v6.2-gguf](https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/tree/a9b2d61c20ae4ddf3644edb34969e8185a485448), at revision `a9b2d61`, from [Silero VAD](https://github.com/snakers4/silero-vad) by the Silero Team, MIT.

Both files are unchanged.

Fetch and check them with `uv run tools/build.py cohere-transcribe-2-nano`.
