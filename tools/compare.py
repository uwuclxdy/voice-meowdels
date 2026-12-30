#!/usr/bin/env python3
"""Count the words a speech server gets wrong on Artificial Analysis's public sets."""

from __future__ import annotations

import argparse
import contextlib
import http.client
import io
import json
import os
import re
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import wave
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import soundfile as sf
import soxr
from common import CACHE, ToolError, acquire_lock
from rapidfuzz.distance import Levenshtein
from whisper_normalizer.english import EnglishTextNormalizer

HF = "https://huggingface.co/datasets"
SETS = {
    "voxpopuli": ("VoxPopuli-Cleaned-AA", "07adf4a242e2e5dd955a230909c177573c978ee3", 628),
    "earnings22": ("Earnings22-Cleaned-AA", "5999936ee3d8d3cde160e3c65a8cc6ff5b7c5276", 6),
}
PUBLISHED = [
    ("Soniox v6 Async", {"voxpopuli": 2.15, "earnings22": 4.05}),
    ("ElevenLabs Scribe v3", {"voxpopuli": 1.44, "earnings22": 3.29}),
    ("Cohere Transcribe 2 Nano (full size)", {"voxpopuli": 1.66, "earnings22": 4.75}),
    ("Whisper large v3 (fal.ai)", {"voxpopuli": 2.32, "earnings22": 6.89}),
    ("Parakeet TDT 0.6B V3", {"voxpopuli": 3.31, "earnings22": 6.25}),
]
SOURCE = "Artificial Analysis AA-WER v2.2, artificialanalysis.ai, read on 30 December 2026"
HEARING = ("spoken_quotes", "remove_uh", "remove_stutters", "software_words", "own_words")
FIELDS = {"language": "en", **dict.fromkeys(HEARING, "false")}
AUDIO = re.compile(r"audio/[A-Za-z0-9][A-Za-z0-9._-]*")
EXPECTED_SECONDS = 7200
LOCAL = ("127.0.0.1", "localhost", "::1")
RANGE = re.compile(r"bytes (?:\d+-\d+|\*)/(\d+)")
NUMBER = re.compile(r"[-+]?[$\u20ac\u00a3]?\d")
# British spellings Whisper's map lacks and the one name AA mentions. Nothing is added because a
# model wrote it: that would favour the model it was found with.
SAME = dict(equalled="equaled", fuelled="fueled", totalled="totaled")
SAME |= dict(securitisation="securitization", mateo="matteo")
PLUS = " qxplus "
MINUS = " qxminus "
DIRECT = urllib.request.build_opener(urllib.request.ProxyHandler({}))
BASE = EnglishTextNormalizer()


def normalize(text: str) -> list[str]:
    text = re.sub(r"(?<=\d):00(?![\d:])", "", text)
    text = re.sub(r"(?<![\w])[-\u2212](?=[$\u20ac\u00a3]?\.?\d)", MINUS, text)
    text = text.replace("+", PLUS).replace("_", " underscore ").replace("&", " and ")
    text = re.sub(r"\bplus\b", PLUS, text, flags=re.IGNORECASE)
    base = BASE(text).replace("qxplus", "plus").replace("qxminus", "minus")
    tokens = re.sub(r"\d+", lambda m: " ".join(m.group()), base).split()
    words = []
    for i, token in enumerate(tokens):
        if token in ("minus", "negative") and i + 1 < len(tokens) and NUMBER.match(tokens[i + 1]):
            token = "minus"
        elif token.startswith("-") and len(token) > 1 and (token[1].isdigit() or token[1] == "."):
            words.append("minus")
            token = token[1:]
        if token.strip("."):
            words.append(SAME.get(token, token))
    return words


def open_url(request: urllib.request.Request, timeout: float) -> http.client.HTTPResponse:
    if urllib.parse.urlsplit(request.full_url).hostname in LOCAL:
        return DIRECT.open(request, timeout=timeout)
    return urllib.request.urlopen(request, timeout=timeout)


def fetch(url: str, path: Path) -> None:
    if path.is_file():
        return
    part = path.with_name(path.name + ".part")
    path.parent.mkdir(parents=True, exist_ok=True)
    offset = part.stat().st_size if part.is_file() else 0
    request = urllib.request.Request(url, headers={"Range": f"bytes={offset}-"} if offset else {})
    total = None
    try:
        with open_url(request, 60) as response, open(part, "ab") as f:
            if offset and response.status != 206:
                f.truncate(0)
            named = RANGE.fullmatch(response.headers.get("Content-Range", ""))
            if named:
                total = int(named.group(1))
            elif response.status == 200 and "Content-Length" in response.headers:
                total = int(response.headers["Content-Length"])
            while chunk := response.read(1 << 20):
                f.write(chunk)
            if response.length:
                raise ToolError(f"{url}: download stopped {response.length} bytes short.")
    except urllib.error.HTTPError as e:
        named = RANGE.fullmatch(e.headers.get("Content-Range", "")) if e.code == 416 else None
        if not (e.code == 416 and offset and named):
            raise ToolError(f"{url}: {e}.") from None
        total = int(named.group(1))
    except (OSError, http.client.HTTPException) as e:
        raise ToolError(f"{url}: {e}.") from None
    size = part.stat().st_size
    if total is not None and size != total:
        part.unlink(missing_ok=True)
        raise ToolError(f"{url}: downloaded {size} bytes, the server named {total}.")
    part.replace(path)


def load_set(name: str) -> list[dict]:
    dataset, rev, clips = SETS[name]
    folder = CACHE / "compare" / name
    manifest = folder / f"{name}_cleaned_aa_v1.jsonl"
    base = f"{HF}/ArtificialAnalysis/{dataset}/resolve/{rev}/"
    if not manifest.is_file():
        with contextlib.closing(acquire_lock("compare.py")):
            fetch(base + manifest.name, manifest)
    try:
        rows = [json.loads(line) for line in manifest.read_text(encoding="utf-8").splitlines()]
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as e:
        raise ToolError(f"{manifest}: {e}.") from None
    ids, seconds = set(), 0.0
    for row in rows:
        if not isinstance(row, dict):
            raise ToolError(f"{manifest}: a line is not an object.")
        rid, rel, duration, text = (row.get(k) for k in ("id", "url", "duration", "transcript"))
        if not isinstance(rid, str) or not rid or rid in ids or not isinstance(text, str):
            raise ToolError(f"{manifest}: bad or repeated id {rid!r}.")
        if not text.strip():
            raise ToolError(f"{manifest}: {rid}: empty transcript.")
        if not isinstance(rel, str) or not AUDIO.fullmatch(rel) or ".." in rel:
            raise ToolError(f"{manifest}: {rid}: bad audio path {rel!r}.")
        if isinstance(duration, bool) or not isinstance(duration, int | float) or duration <= 0:
            raise ToolError(f"{manifest}: {rid}: bad duration {duration!r}.")
        ids.add(rid)
        seconds += duration
        row["path"] = folder / rel
    if len(rows) != clips:
        raise ToolError(f"{manifest}: {len(rows)} clips, expected {clips}.")
    if not 0.9 <= seconds / EXPECTED_SECONDS <= 1.1:
        raise ToolError(f"{manifest}: {seconds / 3600:.1f} h, expected about 2 h.")
    todo = [row for row in rows if not row["path"].is_file()]
    if todo:
        with (
            contextlib.closing(acquire_lock("compare.py")),
            ThreadPoolExecutor(max_workers=8) as pool,
        ):
            list(pool.map(lambda row: fetch(base + row["url"], row["path"]), todo))
    return rows


def transcribe(url: str, file_name: str, wav: bytes) -> str:
    boundary = uuid.uuid4().hex
    prefix = f"--{boundary}\r\nContent-Disposition: form-data; name="
    body = "".join(f'{prefix}"{k}"\r\n\r\n{v}\r\n' for k, v in FIELDS.items())
    body += f'{prefix}"file"; filename="{file_name}"\r\nContent-Type: audio/wav\r\n\r\n'
    try:
        request = urllib.request.Request(
            url,
            data=body.encode() + wav + f"\r\n--{boundary}--\r\n".encode(),
            headers={"Content-Type": f"multipart/form-data; boundary={boundary}"},
        )
        with open_url(request, 3600) as response:
            raw = response.read()
    except urllib.error.HTTPError as e:
        detail = e.read().decode("utf-8", "replace")
        refused = [name for name in HEARING if name in detail]
        if e.code in (400, 422) and refused:
            raise ToolError(
                f"{url}: refused the field {refused[0]!r}, which it does not know. "
                "Use voice-meowdels-server or whisper.cpp's server, which accept these fields."
            ) from None
        raise ToolError(f"{url}: server answered {e.code}: {detail.strip()[:200]}") from None
    except (OSError, http.client.HTTPException, ValueError):
        raise ToolError(
            f"{url}: cannot connect. Start voice-meowdels-server or whisper.cpp's server, or "
            f"pass its address with --url."
        ) from None
    try:
        text = json.loads(raw)["text"]
    except (ValueError, TypeError, KeyError):
        text = None
    if not isinstance(text, str):
        raise ToolError(f"{url}: answer is not JSON with a text field: {raw[:120]!r}.")
    return text


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Count wrong words on AA's public speech sets.")
    parser.add_argument("--url", default="http://127.0.0.1:18200/inference", help="speech server")
    parser.add_argument("--sets", default="voxpopuli,earnings22", help="comma-separated sets")
    parser.add_argument("--out", metavar="FILE", help="write one JSON line per recording")
    args = parser.parse_args(argv)
    names = list(dict.fromkeys(n.strip() for n in args.sets.split(",") if n.strip()))
    out = tmp = target = None
    try:
        if not names or any(n not in SETS for n in names):
            raise ToolError(f"sets must come from {', '.join(SETS)}; got {args.sets!r}.")
        if args.out:
            target = Path(args.out)
            fd, tmp = tempfile.mkstemp(dir=target.parent, prefix=f".{target.name}.")
            out = os.fdopen(fd, "w", encoding="utf-8")
        for name in names:
            rows = load_set(name)
            wrongs, counts, spans, seconds, elapsed = [], [], [], 0.0, 0.0
            for row in rows:
                path = row["path"]
                try:
                    data, rate = sf.read(path, dtype="float32", always_2d=True)
                except (OSError, RuntimeError) as e:
                    raise ToolError(f"{path}: {e}.") from None
                samples = data.mean(axis=1)
                if rate != 16000:
                    samples = soxr.resample(samples, rate, 16000)
                pcm = np.round(np.clip(samples, -1.0, 1.0) * 32767.0).astype("<i2")
                wav = io.BytesIO()
                with wave.open(wav, "wb") as writer:
                    writer.setnchannels(1)
                    writer.setsampwidth(2)
                    writer.setframerate(16000)
                    writer.writeframes(pcm.tobytes())
                duration = len(pcm) / 16000
                if abs(duration - row["duration"]) > 0.02 * row["duration"]:
                    raise ToolError(
                        f"{path}: decoded {duration:.1f} s, the manifest says "
                        f"{row['duration']:.1f} s. Delete it and run again."
                    )
                started = time.perf_counter()
                heard = transcribe(args.url, path.stem + ".wav", wav.getvalue())
                elapsed += time.perf_counter() - started
                seconds += duration
                spans.append(row["duration"])
                truth, hyp = normalize(row["transcript"]), normalize(heard)
                wrong = Levenshtein.distance(truth, hyp)
                wrongs.append(wrong)
                counts.append(len(truth))
                if out:
                    line = {"id": row["id"], "true": " ".join(truth), "heard": " ".join(hyp)}
                    out.write(json.dumps(line | {"wrong": wrong, "words": len(truth)}) + "\n")
            w, n, d = np.array(wrongs), np.array(counts), np.array(spans)
            clip = w / np.maximum(n, 1)
            pick = np.random.default_rng(0).integers(0, len(w), (2000, len(w)))
            rates = 100 * (d[pick] * clip[pick]).sum(axis=1) / d[pick].sum(axis=1)
            low, high = np.percentile(rates, [2.5, 97.5])
            print(
                f"{name}: {100 * (d * clip).sum() / d.sum():.2f}% wrong words ({w.sum()} wrong of "
                f"{n.sum()} words), 95% interval {low:.2f}% to {high:.2f}%, "
                f"{seconds / elapsed:.1f}x faster than the recording",
                flush=True,
            )
        if out:
            out.close()
            os.chmod(tmp, 0o644)
            os.replace(tmp, target)
        print(f"\nPublished WER, {SOURCE}:")
        print("  " + "model".ljust(38) + "".join(f"{n:>12}" for n in names))
        for label, scores in PUBLISHED:
            print("  " + label.ljust(38) + "".join(f"{scores[n]:>11.2f}%" for n in names))
        return 0
    except (ToolError, OSError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    finally:
        if out:
            out.close()
        if tmp:
            Path(tmp).unlink(missing_ok=True)


if __name__ == "__main__":
    sys.exit(main())
