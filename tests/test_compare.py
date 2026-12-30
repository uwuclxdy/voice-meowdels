"""compare.py fetches the sets, sends them to a speech server, and counts wrong words.

It runs the tool as a program.
Its start takes most of a second: some tests here last longer.
"""

from __future__ import annotations

import io
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import wave
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import numpy as np
import soundfile as sf
from conftest import REPO

RUNNER = r"""
import importlib.util
import sys

root, hf, clips_a, clips_b = sys.argv[1:5]
sys.path.insert(0, root + "/tools")
spec = importlib.util.spec_from_file_location("compare_tool", root + "/tools/compare.py")
compare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compare)
compare.HF = hf
compare.SETS["voxpopuli"] = ("VoxPopuli-Cleaned-AA", "testrev", int(clips_a))
compare.SETS["earnings22"] = ("Earnings22-Cleaned-AA", "testrev", int(clips_b))
compare.EXPECTED_SECONDS = 0.75
sys.exit(compare.main(sys.argv[5:]))
"""

NORMALIZE_SCRIPT = r"""
import importlib.util
import json
import sys

root = sys.argv[1]
sys.path.insert(0, root + "/tools")
spec = importlib.util.spec_from_file_location("compare_tool", root + "/tools/compare.py")
compare = importlib.util.module_from_spec(spec)
spec.loader.exec_module(compare)
print(json.dumps([compare.normalize(text) for text in json.loads(sys.argv[2])]))
"""

HF_PATH = "/datasets"
VOX = f"{HF_PATH}/ArtificialAnalysis/VoxPopuli-Cleaned-AA/resolve/testrev"
E22 = f"{HF_PATH}/ArtificialAnalysis/Earnings22-Cleaned-AA/resolve/testrev"
FIELDS = {
    "language": "en",
    "spoken_quotes": "false",
    "remove_uh": "false",
    "remove_stutters": "false",
    "software_words": "false",
    "own_words": "false",
}


class Server:
    def __init__(self, handler: type[BaseHTTPRequestHandler]) -> None:
        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()
        self.url = f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def close(self) -> None:
        self.httpd.shutdown()
        self.httpd.server_close()


class FakeHF:
    def __init__(
        self,
        files: dict[str, bytes],
        truncate: dict[str, int] | None = None,
        gate: threading.Event | None = None,
    ) -> None:
        self.files = files
        self.truncate = dict(truncate or {})
        self.gate = gate
        self.started = threading.Event()
        self.requests: list[tuple[str, str | None]] = []
        state = self
        lock = threading.Lock()

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args: object) -> None:
                pass

            def do_GET(self) -> None:
                rng = self.headers.get("Range")
                with lock:
                    state.requests.append((self.path, rng))
                    data = state.files.get(self.path)
                    cut = state.truncate.pop(self.path, None)
                if data is None:
                    self.send_response(404)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                start = int(rng.removeprefix("bytes=").split("-")[0]) if rng else 0
                if rng and start >= len(data):
                    self.send_response(416)
                    self.send_header("Content-Range", f"bytes */{len(data)}")
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                state.started.set()
                if state.gate is not None:
                    state.gate.wait(timeout=8)
                self.send_response(206 if rng else 200)
                if rng:
                    self.send_header("Content-Range", f"bytes {start}-{len(data) - 1}/{len(data)}")
                payload = data[start:]
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload if cut is None else payload[:cut])
                if cut is not None:
                    self.close_connection = True

        self.server = Server(Handler)


class FakeWhisper:
    def __init__(
        self, answers: dict[str, str] | None = None, status: int = 200, error: str = ""
    ) -> None:
        self.answers = answers or {}
        self.status = status
        self.error = error
        self.calls: list[dict] = []
        state = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args: object) -> None:
                pass

            def do_POST(self) -> None:
                raw = self.rfile.read(int(self.headers["Content-Length"]))
                boundary = self.headers["Content-Type"].split("boundary=")[1].encode()
                fields: dict[str, str] = {}
                file_name = None
                file_data = b""
                for part in raw.split(b"--" + boundary)[1:]:
                    if not part.startswith(b"\r\n"):
                        continue
                    head, body = part[2:].split(b"\r\n\r\n", 1)
                    body = body.removesuffix(b"\r\n")
                    text = head.decode("utf-8")
                    name = text.split('name="')[1].split('"')[0]
                    if 'filename="' in text:
                        file_name = text.split('filename="')[1].split('"')[0]
                        file_data = body
                    else:
                        fields[name] = body.decode("utf-8")
                state.calls.append({"fields": fields, "file_name": file_name, "file": file_data})
                if state.status == 200:
                    payload = json.dumps({"text": state.answers.get(file_name or "", "")})
                else:
                    payload = json.dumps({"error": state.error})
                data = payload.encode()
                self.send_response(state.status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        self.server = Server(Handler)


class FakeProxy:
    def __init__(self) -> None:
        self.requests: list[str] = []
        state = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args: object) -> None:
                pass

            def do_GET(self) -> None:
                self.answer()

            def do_POST(self) -> None:
                self.rfile.read(int(self.headers.get("Content-Length", 0)))
                self.answer()

            def answer(self) -> None:
                state.requests.append(self.path)
                data = b'{"error":"proxy"}'
                self.send_response(400)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

        self.server = Server(Handler)


def make_root(folder: Path) -> Path:
    root = folder / "repo"
    (root / "tools").mkdir(parents=True)
    for name in ("common.py", "compare.py"):
        shutil.copyfile(REPO / "tools" / name, root / "tools" / name)
    return root


def wav_bytes(samples: np.ndarray, rate: int, subtype: str) -> bytes:
    buffer = io.BytesIO()
    sf.write(buffer, samples, rate, format="WAV", subtype=subtype)
    return buffer.getvalue()


def manifest(rows: list[dict]) -> bytes:
    return "".join(json.dumps(row) + "\n" for row in rows).encode()


def fixture(tmp_path: Path) -> tuple[Path, dict[str, bytes], dict[str, str]]:
    root = make_root(tmp_path)
    a = wav_bytes(np.zeros(4000, dtype=np.float32), 16000, "FLOAT")
    b = wav_bytes(np.zeros((11025, 2), dtype=np.float32), 22050, "FLOAT")
    c = wav_bytes(np.zeros(12000, dtype=np.float32), 16000, "FLOAT")
    vox = [
        {"id": "v1", "transcript": "The cat sat on the mat.", "duration": 0.25},
        {"id": "v2", "transcript": "Hello world, forty percent.", "duration": 0.5},
    ]
    vox[0]["url"] = "audio/a.wav"
    vox[1]["url"] = "audio/b.wav"
    e22 = [{"id": "e1", "transcript": "Good morning.", "duration": 0.75, "url": "audio/c.wav"}]
    files = {
        f"{VOX}/voxpopuli_cleaned_aa_v1.jsonl": manifest(vox),
        f"{VOX}/audio/a.wav": a,
        f"{VOX}/audio/b.wav": b,
        f"{E22}/earnings22_cleaned_aa_v1.jsonl": manifest(e22),
        f"{E22}/audio/c.wav": c,
    }
    answers = {
        "a.wav": "The cat sat on a mat.",
        "b.wav": "Hello world, 40 percent.",
        "c.wav": "Good morning.",
    }
    return root, files, answers


def run_compare(
    root: Path, hf: str, *args: str, vox: int = 2, e22: int = 1, env: dict | None = None
) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, "-c", RUNNER, str(root), hf, str(vox), str(e22), *args],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


def closed_port() -> int:
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def test_normalize_follows_aa_rules(tmp_path: Path) -> None:
    root = make_root(tmp_path)
    cases = [
        (("1405 553 272", "1405553272"), ["1", "4", "0", "5", "5", "5", "3", "2", "7", "2"]),
        (("twenty two", "22"), ["2", "2"]),
        (("0042", "zero zero four two"), ["0", "0", "4", "2"]),
        (("account 0042",), ["account", "0", "0", "4", "2"]),
        (("42", "forty two"), ["4", "2"]),
        (("C++", "C plus plus"), ["c", "plus", "plus"]),
        (("snake_case", "snake underscore case"), ["snake", "underscore", "case"]),
        (("R&D", "R and D"), ["r", "and", "d"]),
        (("7:00pm", "7pm"), ["7", "pm"]),
        (("at 8:00", "at 8"), ["at", "8"]),
        (("totalled", "totaled"), ["totaled"]),
        (("securitisation", "securitization"), ["securitization"]),
        (("colour", "color"), ["color"]),
        (("Matteo", "Mateo"), ["matteo"]),
        (("Arcit",), ["arcit"]),
        (("1.5", "one point five"), ["1.5"]),
        (("15", "fifteen"), ["1", "5"]),
        (("during...", "during"), ["during"]),
        (("the\u2026 end", "the end"), ["the", "end"]),
        (("the cat\u2026", "the cat"), ["the", "cat"]),
        (("-4.0%", "\u22124.0%", "minus 4.0%", "negative 4.0%"), ["minus", "4.0%"]),
        (("4.0%",), ["4.0%"]),
        (("-4%", "negative four percent"), ["minus", "4%"]),
        (("-64 million", "negative 64 million"), ["minus", "6", "4", "0", "0", "0", "0", "0", "0"]),
        (("-$5", "\u2212$5", "negative $5"), ["minus", "$5"]),
        (("-5", "negative five", "\u22125"), ["minus", "5"]),
        (("-.5", "negative point five", "minus point five"), ["minus", ".5"]),
        (("35-40",), ["3", "5", "4", "0"]),
        (("Q3-21",), ["q", "3", "2", "1"]),
        (("well-known",), ["well", "known"]),
        (("a negative result",), ["a", "negative", "result"]),
    ]
    inputs = [text for texts, _ in cases for text in texts]
    result = subprocess.run(
        [sys.executable, "-c", NORMALIZE_SCRIPT, str(root), json.dumps(inputs)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    got = json.loads(result.stdout)
    offset = 0
    for texts, expected in cases:
        assert got[offset : offset + len(texts)] == [expected for _ in texts], texts
        offset += len(texts)


def test_compare_run_counts_words_and_writes_out(tmp_path: Path) -> None:
    root, files, answers = fixture(tmp_path)
    hf, whisper = FakeHF(files), FakeWhisper(answers)
    out = tmp_path / "out.jsonl"
    try:
        result = run_compare(
            root,
            f"{hf.server.url}{HF_PATH}",
            "--url",
            f"{whisper.server.url}/inference",
            "--out",
            str(out),
        )
    finally:
        hf.server.close()
        whisper.server.close()
    assert result.returncode == 0, result.stderr
    lines = [json.loads(line) for line in out.read_text(encoding="utf-8").splitlines()]
    assert lines == [
        {
            "id": "v1",
            "true": "the cat sat on the mat",
            "heard": "the cat sat on a mat",
            "wrong": 1,
            "words": 6,
        },
        {
            "id": "v2",
            "true": "hello world 4 0%",
            "heard": "hello world 4 0%",
            "wrong": 0,
            "words": 4,
        },
        {"id": "e1", "true": "good morning", "heard": "good morning", "wrong": 0, "words": 2},
    ]
    assert "voxpopuli: 5.56% wrong words (1 wrong of 10 words), 95% interval 0.00% to 16.67%" in (
        result.stdout
    )
    assert "earnings22: 0.00% wrong words (0 wrong of 2 words), 95% interval 0.00% to 0.00%" in (
        result.stdout
    )
    assert re.search(r"\d+\.\dx faster than the recording", result.stdout)
    for value in (
        "2.15%",
        "4.05%",
        "1.44%",
        "3.29%",
        "1.66%",
        "4.75%",
        "2.32%",
        "6.89%",
        "3.31%",
        "6.25%",
        "AA-WER v2.2",
        "read on 30 December 2026",
    ):
        assert value in result.stdout, value
    assert len(whisper.calls) == len(lines)
    for call in whisper.calls:
        assert call["fields"] == FIELDS
        with wave.open(io.BytesIO(call["file"]), "rb") as wav:
            assert (wav.getnchannels(), wav.getsampwidth(), wav.getframerate()) == (1, 2, 16000)
    assert sorted(call["file_name"] for call in whisper.calls) == ["a.wav", "b.wav", "c.wav"]
    b = next(call for call in whisper.calls if call["file_name"] == "b.wav")
    with wave.open(io.BytesIO(b["file"]), "rb") as wav:
        assert wav.getnframes() == 8000


def test_download_resumes_after_a_stop_and_runs_once(tmp_path: Path) -> None:
    root, files, answers = fixture(tmp_path)
    cut = 100
    hf = FakeHF(files, truncate={f"{VOX}/audio/b.wav": cut})
    whisper = FakeWhisper(answers)
    args = (f"{hf.server.url}{HF_PATH}", "--url", f"{whisper.server.url}/inference")
    part = root / ".cache" / "compare" / "voxpopuli" / "audio" / "b.wav.part"
    cached = root / ".cache" / "compare" / "voxpopuli" / "audio" / "b.wav"
    try:
        first = run_compare(root, *args)
        assert first.returncode == 1
        assert "b.wav" in first.stderr
        assert part.read_bytes() == files[f"{VOX}/audio/b.wav"][:cut]
        second = run_compare(root, *args)
        assert second.returncode == 0, second.stderr
        assert (f"{VOX}/audio/b.wav", f"bytes={cut}-") in hf.requests
        assert cached.read_bytes() == files[f"{VOX}/audio/b.wav"]
        assert not part.exists()
        seen = len(hf.requests)
        third = run_compare(root, *args)
        assert third.returncode == 0, third.stderr
        assert len(hf.requests) == seen
    finally:
        hf.server.close()
        whisper.server.close()


def test_refused_field_and_missing_server_say_what_to_do(tmp_path: Path) -> None:
    root, files, _ = fixture(tmp_path)
    hf = FakeHF(files)
    try:
        for field in ("spoken_quotes", "own_words"):
            whisper = FakeWhisper(status=400, error=f"unknown field: {field}")
            try:
                refused = run_compare(
                    root,
                    f"{hf.server.url}{HF_PATH}",
                    "--url",
                    f"{whisper.server.url}/inference",
                    "--sets",
                    "voxpopuli",
                )
            finally:
                whisper.server.close()
            assert refused.returncode == 1
            assert field in refused.stderr
            assert "whisper.cpp" in refused.stderr
            assert "voice-meowdels-server" in refused.stderr
    finally:
        hf.server.close()
    url = f"http://127.0.0.1:{closed_port()}/inference"
    missing = run_compare(root, "http://127.0.0.1:1/datasets", "--url", url, "--sets", "voxpopuli")
    assert missing.returncode == 1
    assert url in missing.stderr
    assert "cannot connect" in missing.stderr
    assert "voice-meowdels-server" in missing.stderr
    assert "--url" in missing.stderr


def test_load_set_refuses_bad_manifests(tmp_path: Path) -> None:
    good = {"id": "v1", "transcript": "Hello.", "duration": 3600.0, "url": "audio/a.wav"}
    audio = wav_bytes(np.zeros(160, dtype=np.float32), 16000, "FLOAT")
    cases = [
        ("short", manifest([{**good, "duration": 7200.0}]), "1 clips, expected 2"),
        ("time", manifest([good, {**good, "id": "v2", "duration": 60.0}]), "expected about 2 h"),
        (
            "escape",
            manifest([good, {**good, "id": "v2", "url": "audio/../x.wav"}]),
            "bad audio path",
        ),
        ("dupe", manifest([good, good]), "bad or repeated id"),
        ("json", b"{oops\n", "voxpopuli_cleaned_aa_v1.jsonl"),
    ]
    for label, data, expected in cases:
        root = make_root(tmp_path / label)
        files = {f"{VOX}/voxpopuli_cleaned_aa_v1.jsonl": data, f"{VOX}/audio/a.wav": audio}
        hf = FakeHF(files)
        try:
            result = run_compare(
                root,
                f"{hf.server.url}{HF_PATH}",
                "--url",
                "http://127.0.0.1:1/inference",
                "--sets",
                "voxpopuli",
            )
        finally:
            hf.server.close()
        assert result.returncode == 1, label
        assert expected in result.stderr, (label, result.stderr)
        assert hf.requests == [(f"{VOX}/voxpopuli_cleaned_aa_v1.jsonl", None)], label


def test_unknown_set_is_refused(tmp_path: Path) -> None:
    root = make_root(tmp_path)
    result = run_compare(root, "http://127.0.0.1:1/datasets", "--sets", "ghost")
    assert result.returncode == 1
    assert "voxpopuli, earnings22" in result.stderr
    assert "ghost" in result.stderr


# Each case starts the tool as a program, whose imports take most of the second.
def test_two_runs_at_once_download_once(tmp_path: Path) -> None:
    root, files, answers = fixture(tmp_path)
    gate = threading.Event()
    hf, whisper = FakeHF(files, gate=gate), FakeWhisper(answers)
    args = ("--url", f"{whisper.server.url}/inference")
    first = subprocess.Popen(
        [sys.executable, "-c", RUNNER, str(root), f"{hf.server.url}{HF_PATH}", "2", "1", *args],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    try:
        assert hf.started.wait(15)
        second = run_compare(root, f"{hf.server.url}{HF_PATH}", *args)
        assert second.returncode == 1
        assert "another compare.py is running." in second.stderr
        gate.set()
        _, first_err = first.communicate(timeout=30)
        assert first.returncode == 0, first_err
    finally:
        gate.set()
        if first.poll() is None:
            first.kill()
            first.communicate()
        hf.server.close()
        whisper.server.close()
    folder = root / ".cache" / "compare" / "voxpopuli"
    for rel in ("audio/a.wav", "audio/b.wav"):
        assert (folder / rel).read_bytes() == files[f"{VOX}/{rel}"]


def seed_cache(root: Path, files: dict[str, bytes]) -> Path:
    audio = root / ".cache" / "compare" / "voxpopuli" / "audio"
    audio.mkdir(parents=True)
    (audio.parent / "voxpopuli_cleaned_aa_v1.jsonl").write_bytes(
        files[f"{VOX}/voxpopuli_cleaned_aa_v1.jsonl"]
    )
    (audio / "a.wav").write_bytes(files[f"{VOX}/audio/a.wav"])
    return audio / "b.wav"


# Each case starts the tool as a program, whose imports take most of the second.
def test_416_part_must_have_the_length_the_server_names(tmp_path: Path) -> None:
    root, files, answers = fixture(tmp_path / "exact")
    cached = seed_cache(root, files)
    part = cached.with_name("b.wav.part")
    part.write_bytes(files[f"{VOX}/audio/b.wav"])
    hf, whisper = FakeHF(files), FakeWhisper(answers)
    try:
        ok = run_compare(
            root,
            f"{hf.server.url}{HF_PATH}",
            "--url",
            f"{whisper.server.url}/inference",
            "--sets",
            "voxpopuli",
        )
    finally:
        hf.server.close()
        whisper.server.close()
    assert ok.returncode == 0, ok.stderr
    assert cached.read_bytes() == files[f"{VOX}/audio/b.wav"]
    assert not part.exists()
    assert hf.requests == [(f"{VOX}/audio/b.wav", f"bytes={len(files[f'{VOX}/audio/b.wav'])}-")]

    root, files, answers = fixture(tmp_path / "double")
    cached = seed_cache(root, files)
    part = cached.with_name("b.wav.part")
    part.write_bytes(files[f"{VOX}/audio/b.wav"] * 2)
    hf, whisper = FakeHF(files), FakeWhisper(answers)
    try:
        bad = run_compare(
            root,
            f"{hf.server.url}{HF_PATH}",
            "--url",
            f"{whisper.server.url}/inference",
            "--sets",
            "voxpopuli",
        )
        assert bad.returncode == 1
        assert f"{VOX}/audio/b.wav" in bad.stderr
        size = len(files[f"{VOX}/audio/b.wav"])
        assert str(2 * size) in bad.stderr
        assert str(size) in bad.stderr
        assert not cached.exists()
        assert not part.exists()
        retry = run_compare(
            root,
            f"{hf.server.url}{HF_PATH}",
            "--url",
            f"{whisper.server.url}/inference",
            "--sets",
            "voxpopuli",
        )
    finally:
        hf.server.close()
        whisper.server.close()
    assert retry.returncode == 0, retry.stderr
    assert cached.read_bytes() == files[f"{VOX}/audio/b.wav"]
    assert hf.requests[0][1] is not None
    assert hf.requests[-1][1] is None


# Each case starts the tool as a program, whose imports take most of the second.
def test_decoded_length_must_match_the_manifest(tmp_path: Path) -> None:
    root, files, answers = fixture(tmp_path / "half")
    files[f"{VOX}/audio/a.wav"] = wav_bytes(np.zeros(2000, dtype=np.float32), 16000, "FLOAT")
    hf, whisper = FakeHF(files), FakeWhisper(answers)
    try:
        bad = run_compare(
            root,
            f"{hf.server.url}{HF_PATH}",
            "--url",
            f"{whisper.server.url}/inference",
            "--sets",
            "voxpopuli",
        )
    finally:
        hf.server.close()
        whisper.server.close()
    assert bad.returncode == 1
    cached = root / ".cache" / "compare" / "voxpopuli" / "audio" / "a.wav"
    assert str(cached) in bad.stderr
    assert "delete" in bad.stderr.lower()

    root, files, answers = fixture(tmp_path / "near")
    files[f"{VOX}/audio/a.wav"] = wav_bytes(np.zeros(4040, dtype=np.float32), 16000, "FLOAT")
    hf, whisper = FakeHF(files), FakeWhisper(answers)
    try:
        ok = run_compare(
            root,
            f"{hf.server.url}{HF_PATH}",
            "--url",
            f"{whisper.server.url}/inference",
            "--sets",
            "voxpopuli",
        )
    finally:
        hf.server.close()
        whisper.server.close()
    assert ok.returncode == 0, ok.stderr


# Each case starts the tool as a program, whose imports take most of the second.
def test_out_is_replaced_only_by_a_finished_run(tmp_path: Path) -> None:
    root, files, answers = fixture(tmp_path)
    hf = FakeHF(files)
    out = tmp_path / "out.jsonl"
    out.write_text("old\n", encoding="utf-8")
    try:
        failed = run_compare(
            root,
            f"{hf.server.url}{HF_PATH}",
            "--url",
            f"http://127.0.0.1:{closed_port()}/inference",
            "--sets",
            "voxpopuli",
            "--out",
            str(out),
        )
    finally:
        hf.server.close()
    assert failed.returncode == 1
    assert out.read_text(encoding="utf-8") == "old\n"
    assert [p.name for p in tmp_path.iterdir() if p.name.startswith(".out.jsonl.")] == []
    whisper = FakeWhisper(answers)
    try:
        ok = run_compare(
            root,
            "http://127.0.0.1:1/datasets",
            "--url",
            f"{whisper.server.url}/inference",
            "--sets",
            "voxpopuli",
            "--out",
            str(out),
        )
    finally:
        whisper.server.close()
    assert ok.returncode == 0, ok.stderr
    assert [json.loads(line)["id"] for line in out.read_text(encoding="utf-8").splitlines()] == [
        "v1",
        "v2",
    ]


# Each case starts the tool as a program, whose imports take most of the second.
def test_local_server_ignores_proxy_environment(tmp_path: Path) -> None:
    root, files, answers = fixture(tmp_path)
    hf, whisper, proxy = FakeHF(files), FakeWhisper(answers), FakeProxy()
    env = {
        k: v
        for k, v in os.environ.items()
        if k.lower() not in ("no_proxy", "http_proxy", "https_proxy", "all_proxy")
    }
    env["http_proxy"] = env["all_proxy"] = proxy.server.url
    port = whisper.server.httpd.server_address[1]
    try:
        for url in (
            f"{whisper.server.url}/inference",
            f"http://localhost:{port}/inference",
        ):
            result = run_compare(
                root,
                f"{hf.server.url}{HF_PATH}",
                "--url",
                url,
                "--sets",
                "voxpopuli",
                env=env,
            )
            assert result.returncode == 0, (url, result.stderr)
        missing = run_compare(
            root,
            "http://127.0.0.1:1/datasets",
            "--url",
            f"http://[::1]:{closed_port()}/inference",
            "--sets",
            "voxpopuli",
            env=env,
        )
        assert missing.returncode == 1
        assert "cannot connect" in missing.stderr
        assert proxy.requests == []
    finally:
        hf.server.close()
        whisper.server.close()
        proxy.server.close()
