# Parakeet 0.6B

English speech to text with capitals and punctuation. The accurate one of the two: it wants about 540 MB of memory on a phone.

| | sherpa-onnx's 8-bit file | this one |
|---|---|---|
| on disk | 661 MB | 338 MB |
| wrong words of 4,959, unseen speech | 363 | 353 |
| loading, Galaxy A72 | 5.2 s | 4.5 s |
| 10.6 s of speech, Galaxy A72, 4 threads | 1.8 s | 1.7 s |
| the same, 2 threads | 1.6 s | 1.8 s |
| peak memory, Galaxy A72 | 818 MiB | 537 MiB |

The difference in wrong words is within chance. The speech is 160 clips of read books (LibriSpeech test-other) and 160 clips of meetings (AMI), none of them used to choose the settings.

## Know before you use it

- A short click with no speech around it can come back as `Yeah.` Drop recordings without speech before they reach the model.
- Cut long recordings at pauses, into pieces of 15 to 20 seconds.
- On casual speech it leaves out some commas and full stops.

## Source

- Model: [nvidia/parakeet-tdt-0.6b-v2](https://huggingface.co/nvidia/parakeet-tdt-0.6b-v2) by NVIDIA, CC-BY-4.0.
- Made from sherpa-onnx's full-precision export, [csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2](https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2/tree/4d6040312214e0d95a267604214e60aac73c4f08), at revision `4d60403`.

## What was changed

- The encoder's matrix weights, its 1x1 convolutions included, are stored in 4 bits, in blocks of 128 with a scale and a zero point each.
- The table of positions (41 MB) is calculated when it is needed.
- Decoder and joiner are in 8 bits, the same bytes as in sherpa-onnx's 8-bit file.
- No training, no new vocabulary.

Rebuild it with `uv run tools/build.py parakeet-0.6b`. It downloads 2.5 GB and gives the same bytes.
