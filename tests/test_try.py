"""try.py refuses timed and bad usage, names missing files, and writes valid WAV."""

from __future__ import annotations

import struct
import subprocess
import sys
from pathlib import Path

from conftest import run_tool

WAV_SCRIPT = r"""
import importlib.util
import sys
import wave
from pathlib import Path

root = sys.argv[1]
out = Path(sys.argv[2])
sys.path.insert(0, root + "/tools")
spec = importlib.util.spec_from_file_location("try_tool", root + "/tools/try.py")
try_tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(try_tool)

try_tool.write_wav(out, 24000, [0.0, 0.5, -0.5, 2.0])
sr, data = try_tool.read_wav(out)
with wave.open(str(out), "rb") as w:
    assert w.getnchannels() == 1
    assert w.getsampwidth() == 2
    assert w.getframerate() == 24000
assert sr == 24000
assert len(data) == 4
assert abs(data[0]) < 1e-4
assert abs(data[1] - 0.5) < 1e-3
assert abs(data[2] + 0.5) < 1e-3
assert 0.99 <= data[3] <= 1.0
print("wav ok")
"""


def test_timed_is_refused(built_repo: Path, tmp_path: Path) -> None:
    result = run_tool(
        built_repo, "try.py", "tiny-timed", "--say", "hi", "--out", str(tmp_path / "x.wav")
    )
    assert result.returncode == 2
    assert "tiny-timed" in result.stderr
    assert "refused" in result.stderr
    assert not (tmp_path / "x.wav").exists()


def test_bad_usage_and_unknown_model(built_repo: Path, tmp_path: Path) -> None:
    result = run_tool(built_repo, "try.py", "ghost", str(tmp_path / "x.wav"))
    assert result.returncode == 1
    assert "ghost" in result.stderr
    result = run_tool(built_repo, "try.py", "tiny-listen")
    assert result.returncode == 2
    result = run_tool(
        built_repo, "try.py", "tiny-listen", "--say", "hi", "--out", str(tmp_path / "x.wav")
    )
    assert result.returncode == 2
    result = run_tool(built_repo, "try.py", "tiny-speak", str(tmp_path / "x.wav"))
    assert result.returncode == 2
    result = run_tool(built_repo, "try.py", "tiny-speak", "--say", "hi")
    assert result.returncode == 2
    result = run_tool(
        built_repo,
        "try.py",
        "tiny-speak",
        "--say",
        "hi",
        "--out",
        str(tmp_path / "x.wav"),
        "--voice",
        "nope",
    )
    assert result.returncode == 2
    assert "nope" in result.stderr


def test_missing_wav_and_dist_file_are_named(built_repo: Path, tmp_path: Path) -> None:
    missing_wav = tmp_path / "missing.wav"
    result = run_tool(built_repo, "try.py", "tiny-listen", str(missing_wav))
    assert result.returncode == 1
    assert str(missing_wav) in result.stderr
    (built_repo / "dist" / "tiny-speak" / "model.w8.onnx").unlink()
    out = tmp_path / "out.wav"
    result = run_tool(built_repo, "try.py", "tiny-speak", "--say", "hi", "--out", str(out))
    assert result.returncode == 1
    assert "model.w8.onnx" in result.stderr
    assert not out.exists()


def test_wav_helpers_write_24k_mono_and_clip(built_repo: Path, tmp_path: Path) -> None:
    # Subprocess import avoids adding helper attributes to a module named try.
    out = tmp_path / "x.wav"
    result = subprocess.run(
        [sys.executable, "-c", WAV_SCRIPT, str(built_repo), str(out)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    assert "wav ok" in result.stdout


def test_speak_refuses_text_with_no_lexicon_word(built_repo: Path, tmp_path: Path) -> None:
    out = tmp_path / "existing.wav"
    out.write_bytes(b"keep me")
    for text in ("", "123", "!!!", "hello123"):
        result = run_tool(built_repo, "try.py", "tiny-speak", "--say", text, "--out", str(out))
        assert result.returncode == 1, (text, result.stderr)
        assert "lexicon" in result.stderr, (text, result.stderr)
        assert out.read_bytes() == b"keep me"


def test_speak_passes_text_with_a_lexicon_word(built_repo: Path, tmp_path: Path) -> None:
    out = tmp_path / "x.wav"
    result = run_tool(built_repo, "try.py", "tiny-speak", "--say", "Cat!", "--out", str(out))
    assert result.returncode == 1
    assert "lexicon" not in result.stderr
    assert not out.exists()


def _wav_header(data: bytes, declared: int | None = None) -> bytes:
    size = len(data) if declared is None else declared
    return (
        b"RIFF"
        + struct.pack("<I", 36 + size)
        + b"WAVEfmt "
        + struct.pack("<IHHIIHH", 16, 1, 1, 16000, 32000, 2, 16)
        + b"data"
        + struct.pack("<I", size)
        + data
    )


def test_listen_refuses_empty_and_cut_wavs(built_repo: Path, tmp_path: Path) -> None:
    cases = [
        ("zero", b"", "empty"),
        ("header-only", _wav_header(b""), "empty"),
        ("cut", _wav_header(b"\x01\x02", declared=8), "cut short"),
        ("not-wav", b"keep me", "not a WAV file"),
    ]
    for label, raw, expected in cases:
        path = tmp_path / f"{label}.wav"
        path.write_bytes(raw)
        result = run_tool(built_repo, "try.py", "tiny-listen", str(path))
        assert result.returncode == 1, label
        assert str(path) in result.stderr, (label, result.stderr)
        assert expected in result.stderr, (label, result.stderr)
        assert "Traceback" not in result.stderr, (label, result.stderr)


WRITE_MISSING_SCRIPT = r"""
import importlib.util
import sys
from pathlib import Path

root = sys.argv[1]
missing = Path(sys.argv[2])
sys.path.insert(0, root + "/tools")
spec = importlib.util.spec_from_file_location("try_tool", root + "/tools/try.py")
try_tool = importlib.util.module_from_spec(spec)
spec.loader.exec_module(try_tool)
try:
    try_tool.write_wav(missing / "out.wav", 24000, [0.0])
except try_tool.ToolError as e:
    print(str(e))
else:
    sys.exit(1)
"""


def test_write_wav_names_missing_folder(built_repo: Path, tmp_path: Path) -> None:
    missing = tmp_path / "no-such-dir"
    result = subprocess.run(
        [sys.executable, "-c", WRITE_MISSING_SCRIPT, str(built_repo), str(missing)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    assert str(missing) in result.stdout
    assert ".out.wav." not in result.stdout
    assert not missing.exists()
