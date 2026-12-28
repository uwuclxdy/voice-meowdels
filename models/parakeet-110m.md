# Parakeet 110M

English speech to text with capitals and punctuation. The small one of the two: fast enough to show words while someone is still speaking.

| | sherpa-onnx's 8-bit file | this one |
|---|---|---|
| on disk | 136 MB | 66 MB |
| wrong words of 4,959, unseen speech | 545 | 529 |
| loading, Galaxy A72 | 2.4 s | 1.9 s |
| 10.6 s of speech, Galaxy A72, 4 threads | 0.6 s | 0.6 s |
| peak memory, Galaxy A72 | 270 MiB | 204 MiB |

The difference in wrong words is within chance. On the same speech [Parakeet 0.6B](parakeet-0.6b.md) gets 353 wrong. The speech is 160 clips of read books (LibriSpeech test-other) and 160 clips of meetings (AMI), none of them used to choose the settings.

## Source

- Model: [nvidia/parakeet-tdt_ctc-110m](https://huggingface.co/nvidia/parakeet-tdt_ctc-110m) by NVIDIA, CC-BY-4.0.
- Made from sherpa-onnx's full-precision export of its transducer half, [csukuangfj/sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000](https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000/tree/e9bea5a06247dc3f55319ff23d34b0328f2f5ddf), at revision `e9bea5a`.

## What was changed

- The encoder's matrix weights, its 1x1 convolutions included, are stored in 4 bits, in blocks of 128 with a scale and a zero point each.
- The table of positions (20 MB) is calculated when it is needed.
- Decoder and joiner are in 8 bits.
- No training, no new vocabulary.

Rebuild it with `uv run tools/build.py parakeet-110m`. It downloads 480 MB and gives the same bytes.
