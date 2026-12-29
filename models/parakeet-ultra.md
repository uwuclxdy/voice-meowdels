# Parakeet Ultra

Speech to text in 25 European languages, with capitals and punctuation. For the languages that [Cohere Transcribe 2 Nano](cohere-transcribe-2-nano.md) does not know.

Languages: Bulgarian, Croatian, Czech, Danish, Dutch, English, Estonian, Finnish, French, German, Greek, Hungarian, Italian, Latvian, Lithuanian, Maltese, Polish, Portuguese, Romanian, Russian, Slovak, Slovenian, Spanish, Swedish, Ukrainian.

| | original | this one |
|---|---|---|
| on disk | 1255 MB | 488 MB |

Wrong words out of 100, on 100 public recordings per language (FLEURS):

| en | de | fr | es | it | pt | pl | sl |
|---|---|---|---|---|---|---|---|
| 3.4 | 4.9 | 5.2 | 2.9 | 1.7 | 3.9 | 6.8 | 18.3 |

English with noise in the background: 3.3. English meetings (AMI): 10.1. The other 17 languages are not measured.

## Know before you use it

- Slovenian is its weak spot: about one word in five or six is wrong.
- Give it only the parts of a recording in which `speech-finder.gguf` hears someone. The Rust library in this repo does that.

## Source

- Model: [moondream/parakeet-ultra](https://huggingface.co/moondream/parakeet-ultra) by Moondream, CC-BY-4.0.
- 4-bit file: [handy-computer/parakeet-ultra-gguf](https://huggingface.co/handy-computer/parakeet-ultra-gguf/tree/a1539be1b849ea7463b88343e5277b373d0c4ea9), `parakeet-ultra-Q4_K_M.gguf`, at revision `a1539be`.
- Speech finder: [handy-computer/silero-vad-v6.2-gguf](https://huggingface.co/handy-computer/silero-vad-v6.2-gguf/tree/a9b2d61c20ae4ddf3644edb34969e8185a485448), at revision `a9b2d61`, from [Silero VAD](https://github.com/snakers4/silero-vad) by the Silero Team, MIT.

Both files are unchanged.

Fetch and check them with `uv run tools/build.py parakeet-ultra`.
