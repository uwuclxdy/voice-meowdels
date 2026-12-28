"""Measures how near the package lights each word to when it is said.

    python3 tool/align.py <dir> [<fixture.json>]

<dir> is what `dart run tool/word_times.dart <dir>` wrote: the sample texts
rendered by Kokoro on this machine at each speed, and for each word said its
start by the model's own durations (what the package lights) and by an estimate
that spreads each part's audio evenly over its phonemes. This script finds when
each word starts in the audio itself, by forced alignment with wav2vec2 (the
LibriSpeech CTC model torchaudio publishes, which knows neither), and prints
how far each of the two is from it: the median and the 95th percentile of the
distance, per speed. With <fixture.json> it also writes the aligned starts for
`test/word_times_test.dart`.

Needs torch and torchaudio (`requirements.txt` names torch), and downloads the
wav2vec2 weights (360 MB) into torch's cache once.
"""

import json
import statistics
import sys
from pathlib import Path

import numpy as np
import soundfile
import torch
import torchaudio

BUNDLE = torchaudio.pipelines.WAV2VEC2_ASR_BASE_960H
# wav2vec2 emits one frame per 320 samples at 16 kHz.
FRAME_MS = 20


def ctc_align(log_probs, targets, blank=0):
    """The frame each target token starts at, by the most likely CTC path."""
    frames, tokens = log_probs.shape[0], len(targets)
    states = 2 * tokens + 1
    labels = [blank if s % 2 == 0 else targets[s // 2] for s in range(states)]
    score = np.full((frames, states), -np.inf)
    back = np.zeros((frames, states), dtype=np.int64)
    score[0, 0] = log_probs[0, labels[0]]
    if states > 1:
        score[0, 1] = log_probs[0, labels[1]]
    for t in range(1, frames):
        for s in range(states):
            options = [(score[t - 1, s], s)]
            if s >= 1:
                options.append((score[t - 1, s - 1], s - 1))
            if s >= 2 and labels[s] != blank and labels[s] != labels[s - 2]:
                options.append((score[t - 1, s - 2], s - 2))
            best, came = max(options)
            score[t, s] = best + log_probs[t, labels[s]]
            back[t, s] = came
    s = states - 1 if states == 1 or score[-1, -1] >= score[-1, -2] else states - 2
    starts = [None] * tokens
    for t in range(frames - 1, -1, -1):
        if s % 2 == 1:
            starts[s // 2] = t
        s = back[t, s]
    return starts


def aligned_starts(model, labels, wav, words):
    """The ms each of `words` starts at in `wav`, None for a word without a letter."""
    audio, rate = soundfile.read(wav, dtype="float32")
    wave = torchaudio.functional.resample(torch.from_numpy(audio)[None], rate, BUNDLE.sample_rate)
    with torch.inference_mode():
        emission, _ = model(wave)
    log_probs = torch.log_softmax(emission[0], dim=-1).numpy()
    index = {label: i for i, label in enumerate(labels)}
    targets, first = [], []
    for word in words:
        letters = [c for c in word.upper() if c in index and c not in "-|"]
        if not letters:
            first.append(None)
            continue
        if targets:
            targets.append(index["|"])
        first.append(len(targets))
        targets.extend(index[c] for c in letters)
    starts = ctc_align(log_probs, targets)
    return [None if f is None else starts[f] * FRAME_MS for f in first]


def fingerprint(text):
    """FNV-1a over the text's UTF-16 units, as `word_times_test.dart` takes it."""
    value = 0x811C9DC5
    data = text.encode("utf-16-le")
    for i in range(0, len(data), 2):
        value ^= data[i] | data[i + 1] << 8
        value = (value * 0x01000193) & 0xFFFFFFFF
    return f"{value:08x}"


def percentile(values, share):
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(share * len(ordered)))]


def main(argv):
    if len(argv) not in (2, 3):
        sys.exit("usage: python3 tool/align.py <dir> [<fixture.json>]")
    rows = json.loads((Path(argv[1]) / "times.json").read_text())
    model = BUNDLE.get_model().eval()
    labels = BUNDLE.get_labels()
    errors = {}
    fixture = []
    for row in rows:
        aligned = aligned_starts(model, labels, row["wav"], row["words"])
        fixture.append(
            {
                "text": row["text"],
                "speed": row["speed"],
                "phonemes": fingerprint(row["phonemes"]),
                "aligned": aligned,
            }
        )
        for way in ("model", "estimate"):
            for at, guess in zip(aligned, row[way], strict=True):
                if at is not None:
                    errors.setdefault((way, row["speed"]), []).append(guess - at)
    texts = len({row["text"] for row in rows})
    print(f"{texts} texts, wav2vec2 forced alignment, |lit - said| in ms")
    for (way, speed), found in sorted(errors.items()):
        distance = [abs(e) for e in found]
        print(
            f"{way:8} {speed:3}x: {len(found)} words, median {statistics.median(distance):.0f}, "
            f"95% {percentile(distance, 0.95):.0f}, signed median {statistics.median(found):+.0f}"
        )
    if len(argv) == 3:
        Path(argv[2]).write_text("[\n" + ",\n".join(json.dumps(row) for row in fixture) + "\n]\n")


if __name__ == "__main__":
    main(sys.argv)
