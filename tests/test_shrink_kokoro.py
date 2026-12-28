"""--plain keeps the source audio output; without it the timing prefix is added."""

from __future__ import annotations

from pathlib import Path

from conftest import run_tool, tiny_kokoro_model


def test_plain_and_timed_outputs(tmp_path: Path, fixture_repo: Path) -> None:
    source = tmp_path / "model.onnx"
    tiny_kokoro_model(source)
    plain = tmp_path / "plain.onnx"
    timed = tmp_path / "timed.onnx"
    result = run_tool(fixture_repo, "shrink_kokoro.py", "--plain", str(source), str(plain))
    assert result.returncode == 0, result.stderr
    result = run_tool(fixture_repo, "shrink_kokoro.py", str(source), str(timed))
    assert result.returncode == 0, result.stderr
    plain_data = plain.read_bytes()
    timed_data = timed.read_bytes()
    assert plain_data != timed_data
    assert b"times_concat" not in plain_data
    assert b"audio_samples" not in plain_data
    assert b"times_concat" in timed_data
    assert b"audio_samples" in timed_data
    again = tmp_path / "plain_again.onnx"
    result = run_tool(fixture_repo, "shrink_kokoro.py", "--plain", str(source), str(again))
    assert result.returncode == 0
    assert again.read_bytes() == plain_data
    result = run_tool(fixture_repo, "shrink_kokoro.py", str(source), str(timed))
    assert result.returncode == 0
    assert timed.read_bytes() == timed_data


def test_bad_input_keeps_exit_three(tmp_path: Path, fixture_repo: Path) -> None:
    bad = tmp_path / "bad.onnx"
    bad.write_bytes(b"")
    out = tmp_path / "out.onnx"
    result = run_tool(fixture_repo, "shrink_kokoro.py", "--plain", str(bad), str(out))
    assert result.returncode == 3
    assert str(bad) in result.stderr
    assert not out.exists()
    usage = run_tool(fixture_repo, "shrink_kokoro.py", "--plain", str(bad))
    assert usage.returncode != 0
    assert "usage:" in usage.stderr
