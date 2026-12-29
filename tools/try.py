#!/usr/bin/env python3
"""Hear a model listen to a WAV file, or make a model say some text."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
import wave
from pathlib import Path

import numpy as np
from common import DIST, ROOT, ToolError, load_models


def find_entry(model_id: str) -> dict:
    doc = load_models()
    for entry in doc["models"]:
        if isinstance(entry, dict) and entry.get("id") == model_id:
            return entry
    raise ToolError(f"{model_id}: not in models.json.")


def engine_paths(entry: dict, required: tuple[str, ...]) -> dict[str, Path]:
    model_id = entry["id"]
    engine = entry.get("engine")
    files = engine.get("files") if isinstance(engine, dict) else None
    if not isinstance(files, dict):
        raise ToolError(f"{model_id}: models.json entry has no engine.files.")
    paths = {}
    for key in required:
        name = files.get(key)
        if not isinstance(name, str):
            raise ToolError(f"{model_id}: engine.files.{key} is missing.")
        path = DIST / model_id / name
        if not path.is_file():
            raise ToolError(f"{path}: missing.")
        paths[key] = path
    return paths


def read_wav(path: Path) -> tuple[int, np.ndarray]:
    try:
        with wave.open(str(path), "rb") as w:
            channels = w.getnchannels()
            width = w.getsampwidth()
            sample_rate = w.getframerate()
            nframes = w.getnframes()
            frames = w.readframes(nframes)
    except (EOFError, wave.Error):
        if path.stat().st_size == 0:
            raise ToolError(f"{path}: empty WAV.") from None
        raise ToolError(f"{path}: not a WAV file with whole-number samples (PCM).") from None
    except (OSError, ValueError) as e:
        raise ToolError(f"{path}: {e}.") from None
    if nframes == 0:
        raise ToolError(f"{path}: empty WAV.")
    expected = nframes * width * channels
    if len(frames) != expected:
        raise ToolError(f"{path}: cut short: got {len(frames)} of {expected} bytes.")
    if width == 1:
        data = (np.frombuffer(frames, dtype=np.uint8).astype(np.float32) - 128.0) / 128.0
    elif width == 2:
        data = np.frombuffer(frames, dtype="<i2").astype(np.float32) / 32768.0
    elif width == 4:
        data = np.frombuffer(frames, dtype="<i4").astype(np.float32) / 2147483648.0
    else:
        raise ToolError(f"{path}: unsupported sample width {width}.")
    if channels > 1:
        data = data.reshape(-1, channels).mean(axis=1)
    return sample_rate, data


def write_wav(path: Path, sample_rate: int, samples: object) -> None:
    if not path.parent.is_dir():
        raise ToolError(f"{path.parent}: no such directory.")
    data = np.clip(np.asarray(samples, dtype=np.float32), -1.0, 1.0)
    pcm = np.round(data * 32767.0).astype("<i2")
    tmp = None
    try:
        fd, name = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
        os.close(fd)
        tmp = Path(name)
        with wave.open(str(tmp), "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(int(sample_rate))
            w.writeframes(pcm.tobytes())
        os.chmod(tmp, 0o644)
        os.replace(tmp, path)
    except (OSError, wave.Error, ValueError) as e:
        message = e.strerror if isinstance(e, OSError) else e
        raise ToolError(f"{path}: {message}.") from None
    finally:
        if tmp is not None and tmp.exists():
            tmp.unlink(missing_ok=True)


def listen_transcribe(entry: dict, wav: str, language: str | None) -> str:
    model_id = entry["id"]
    path = Path(wav)
    if not path.is_file():
        raise ToolError(f"{wav}: missing.")
    paths = engine_paths(entry, ("model", "speech_finder"))
    command = [
        "cargo",
        "run",
        "--release",
        "--example",
        "listen",
        "--",
        str(paths["model"]),
        str(paths["speech_finder"]),
        str(path.resolve()),
    ]
    if language is not None:
        command.append(language)
    try:
        result = subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, check=False)
    except OSError as e:
        raise ToolError(f"{model_id}: cargo: {e.strerror or e}.") from None
    if result.returncode != 0:
        raise ToolError(
            f"{model_id}: cargo run --release --example listen failed (exit {result.returncode})."
        )
    return result.stdout.strip()


def listen(entry: dict, wav: str, language: str | None = None) -> str:
    model_id = entry["id"]
    if entry["engine"].get("name") == "transcribe.cpp":
        return listen_transcribe(entry, wav, language)
    sample_rate, samples = read_wav(Path(wav))
    paths = engine_paths(entry, ("encoder", "decoder", "joiner", "tokens"))
    import sherpa_onnx

    try:
        recognizer = sherpa_onnx.OfflineRecognizer.from_transducer(
            encoder=str(paths["encoder"]),
            decoder=str(paths["decoder"]),
            joiner=str(paths["joiner"]),
            tokens=str(paths["tokens"]),
            num_threads=4,
            sample_rate=16000,
            feature_dim=80,
            model_type=entry["engine"]["type"],
        )
        stream = recognizer.create_stream()
        stream.accept_waveform(sample_rate, samples)
        recognizer.decode_stream(stream)
    except Exception as e:
        raise ToolError(f"{model_id}: {e}") from None
    return stream.result.text


def voice_id(voices: list, name: str | None, model_id: str) -> int:
    if not isinstance(voices, list) or not voices:
        raise ToolError(f"{model_id}: models.json entry has no voices.")
    names = []
    for i, voice in enumerate(voices):
        if not isinstance(voice, dict):
            raise ToolError(f"{model_id}: bad voice entry {voice!r}.")
        sid = voice.get("id", i)
        voice_name = voice.get("name")
        if not isinstance(sid, int) or not isinstance(voice_name, str):
            raise ToolError(f"{model_id}: bad voice entry {voice!r}.")
        names.append((sid, voice_name))
    if name is not None:
        for sid, voice_name in names:
            if voice_name == name:
                return sid
        print(f"error: {model_id}: unknown voice {name}.", file=sys.stderr)
        raise SystemExit(2)
    return names[0][0]


WORD = re.compile(r"[\w'\u2019]+")


def lexicon_words(path: Path) -> set[str]:
    try:
        text = path.read_text(encoding="utf-8")
    except (OSError, UnicodeDecodeError) as e:
        raise ToolError(f"{path}: {e}") from None
    return {line.split(" ", 1)[0] for line in text.splitlines() if line}


def speak(entry: dict, text: str, out: str, voice: str | None) -> None:
    model_id = entry["id"]
    if entry["engine"]["type"] != "kokoro":
        raise ToolError(f"{model_id}: unsupported engine type {entry['engine']['type']}.")
    sid = voice_id(entry.get("voices"), voice, model_id)
    paths = engine_paths(entry, ("model", "voices", "tokens", "lexicon"))
    words = lexicon_words(paths["lexicon"])
    if not any(token.lower() in words for token in WORD.findall(text)):
        raise ToolError(f"{model_id}: the text has no word the lexicon can say.")
    import sherpa_onnx

    try:
        kokoro = sherpa_onnx.OfflineTtsKokoroModelConfig(
            model=str(paths["model"]),
            voices=str(paths["voices"]),
            tokens=str(paths["tokens"]),
            lexicon=str(paths["lexicon"]),
        )
        config = sherpa_onnx.OfflineTtsConfig(
            model=sherpa_onnx.OfflineTtsModelConfig(kokoro=kokoro, num_threads=4)
        )
        tts = sherpa_onnx.OfflineTts(config)
        audio = tts.generate(text, sid=sid, speed=1.0)
    except Exception as e:
        raise ToolError(f"{model_id}: {e}") from None
    samples = np.asarray(audio.samples, dtype=np.float32)
    if samples.size == 0 or int(audio.sample_rate) <= 0:
        raise ToolError(f"{model_id}: the model made no sound for the text.")
    write_wav(Path(out), int(audio.sample_rate), samples)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Listen with, or speak with, a model.")
    parser.add_argument("model")
    parser.add_argument("file", nargs="?", help="WAV file to listen to")
    parser.add_argument("--say", metavar="TEXT", help="text to speak")
    parser.add_argument("--out", metavar="FILE", help="WAV file to write")
    parser.add_argument("--voice", metavar="NAME", help="voice name to speak with")
    parser.add_argument("--language", metavar="CODE", help="language of a WAV file")
    args = parser.parse_args(argv)
    try:
        entry = find_entry(args.model)
    except ToolError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    if entry["engine"].get("type") == "kokoro-timed":
        print(f"error: {args.model}: refused; its text reader lives in the app.", file=sys.stderr)
        return 2
    if entry.get("job") not in ("listen", "speak"):
        print(f"error: {args.model}: refused; the entry is no model.", file=sys.stderr)
        return 2
    if args.file is not None and args.say is not None:
        parser.error("give a WAV file or --say, not both")
    if args.say is None:
        if args.file is None:
            parser.error("give a WAV file or --say TEXT --out FILE")
        if args.out is not None or args.voice is not None:
            parser.error("--out and --voice need --say")
        if args.language is not None and entry["engine"].get("name") != "transcribe.cpp":
            parser.error("--language is for a transcribe.cpp model")
        if entry.get("job") != "listen":
            parser.error(f"model {args.model} speaks; give --say TEXT --out FILE")
        try:
            print(listen(entry, args.file, args.language))
        except ToolError as e:
            print(f"error: {e}", file=sys.stderr)
            return 1
        return 0
    if args.out is None:
        parser.error("--say needs --out FILE")
    if args.language is not None:
        parser.error("--language needs a WAV file")
    if entry.get("job") != "speak":
        parser.error(f"model {args.model} listens; give a WAV file")
    try:
        speak(entry, args.say, args.out, args.voice)
    except ToolError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
