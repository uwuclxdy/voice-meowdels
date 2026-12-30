"""build.py keeps dist/ and models.json whole through failures and revisions.

It runs the tool and its shrink scripts as programs.
Their start takes most of a second: some tests here last longer.
"""

from __future__ import annotations

import fcntl
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

from conftest import make_copy_repo, make_fixture_repo, run_tool, sha256


def snapshot(root: Path) -> dict[str, str]:
    result = {}
    for sub in ("dist", "models.json"):
        path = root / sub
        if path.is_file():
            result[sub] = sha256(path)
        elif path.is_dir():
            for item in sorted(path.rglob("*")):
                if item.is_file():
                    result[item.relative_to(root).as_posix()] = sha256(item)
    return result


def test_build_writes_list_entries_and_files(fixture_repo: Path) -> None:
    result = run_tool(fixture_repo, "build.py", "all")
    assert result.returncode == 0, result.stdout + result.stderr
    doc = json.loads((fixture_repo / "models.json").read_text(encoding="utf-8"))
    assert doc["schema"] == 1
    assert [m["id"] for m in doc["models"]] == ["tiny-listen", "tiny-speak", "tiny-timed"]
    for entry in doc["models"]:
        model_dir = fixture_repo / "dist" / entry["id"]
        names = {f["name"] for f in entry["files"]}
        assert names == {p.name for p in model_dir.iterdir()}
        total = 0
        for item in entry["files"]:
            path = model_dir / item["name"]
            assert item["bytes"] == path.stat().st_size
            assert item["sha256"] == sha256(path)
            assert item["url"] == (
                "https://github.com/uwuclxdy/voice-meowdels/releases/download/"
                f"{entry['id']}-r1/{item['name']}"
            )
            total += item["bytes"]
        assert entry["bytes"] == total
        for value in entry["engine"]["files"].values():
            assert value in names
        assert (model_dir / "LICENSE").read_bytes() == (
            fixture_repo / "licences" / f"{entry['licence']}.txt"
        ).read_bytes()
        notice = (model_dir / "NOTICE").read_text(encoding="utf-8")
        for value in (entry["name"], entry["author"], entry["licence"]):
            assert value in notice
    speak_dir = fixture_repo / "dist" / "tiny-speak"
    assert (speak_dir / "LICENSE-CMUDict").read_bytes() == (
        fixture_repo / "licences" / "BSD-2-Clause-CMUDict.txt"
    ).read_bytes()


def test_rebuild_is_stable_and_one_model_keeps_other_entries(built_repo: Path) -> None:
    before = snapshot(built_repo)
    models = (built_repo / "models.json").read_bytes()
    result = run_tool(built_repo, "build.py", "tiny-listen")
    assert result.returncode == 0, result.stderr
    assert snapshot(built_repo) == before
    assert (built_repo / "models.json").read_bytes() == models
    result = run_tool(built_repo, "build.py", "all")
    assert result.returncode == 0, result.stderr
    assert snapshot(built_repo) == before
    assert (built_repo / "models.json").read_bytes() == models


def test_failed_last_source_changes_nothing(fixture_repo: Path) -> None:
    result = run_tool(fixture_repo, "build.py", "tiny-listen", "tiny-speak")
    assert result.returncode == 0, result.stderr
    before = snapshot(fixture_repo)
    archive = fixture_repo / "src" / "kokoro-en-v0_19.tar.bz2"
    archive.write_bytes(b"not the pinned archive")
    result = run_tool(fixture_repo, "build.py", "all")
    assert result.returncode == 1
    assert "tiny-timed" in result.stderr
    assert "kokoro-en-v0_19.tar.bz2" in result.stderr
    assert snapshot(fixture_repo) == before
    assert not (fixture_repo / ".cache" / "tiny-timed" / "kokoro-en-v0_19.tar.bz2.part").exists()
    assert not list((fixture_repo / ".cache").glob("build-*"))


def test_fresh_mismatch_stops_and_names_file(fixture_repo: Path) -> None:
    tokens = fixture_repo / "src" / "parakeet" / "tokens.txt"
    tokens.write_text("a 0\nb 1\nc 2\n", encoding="utf-8")
    result = run_tool(fixture_repo, "build.py", "tiny-listen")
    assert result.returncode == 1
    assert "tiny-listen" in result.stderr
    assert "tokens.txt" in result.stderr
    assert not (fixture_repo / "dist").exists()
    assert not (fixture_repo / "models.json").exists()


def test_cached_mismatch_is_downloaded_again(fixture_repo: Path) -> None:
    result = run_tool(fixture_repo, "build.py", "tiny-listen")
    assert result.returncode == 0, result.stderr
    before = snapshot(fixture_repo)
    cached = fixture_repo / ".cache" / "tiny-listen" / "decoder.onnx"
    cached.write_bytes(b"wrong cached bytes")
    result = run_tool(fixture_repo, "build.py", "tiny-listen")
    assert result.returncode == 0, result.stderr
    assert "downloading decoder.onnx" in result.stdout
    assert snapshot(fixture_repo) == before


def test_changed_recipe_needs_new_revision_and_unpublished_override(built_repo: Path) -> None:
    before = snapshot(built_repo)
    recipes = built_repo / "recipes.toml"
    text = recipes.read_text(encoding="utf-8")
    recipes.write_text(
        text.replace("Tiny parakeet test change.", "Tiny parakeet change.", 1),
        encoding="utf-8",
    )
    result = run_tool(built_repo, "build.py", "tiny-listen")
    assert result.returncode == 1
    assert "revision" in result.stderr
    assert "recipes.toml" in result.stderr
    assert snapshot(built_repo) == before
    recipes.write_text(
        recipes.read_text(encoding="utf-8").replace("revision = 1", "revision = 2", 1),
        encoding="utf-8",
    )
    result = run_tool(built_repo, "build.py", "tiny-listen")
    assert result.returncode == 0, result.stderr
    doc = json.loads((built_repo / "models.json").read_text(encoding="utf-8"))
    entry = next(m for m in doc["models"] if m["id"] == "tiny-listen")
    assert entry["revision"] == 2
    assert all("/tiny-listen-r2/" in f["url"] for f in entry["files"])
    others = [m for m in doc["models"] if m["id"] != "tiny-listen"]
    assert all(m["revision"] == 1 for m in others)


def test_unpublished_allows_same_revision_change(built_repo: Path) -> None:
    recipes = built_repo / "recipes.toml"
    text = recipes.read_text(encoding="utf-8")
    recipes.write_text(
        text.replace("Tiny parakeet test change.", "Tiny parakeet change.", 1),
        encoding="utf-8",
    )
    old = json.loads((built_repo / "models.json").read_text(encoding="utf-8"))
    old_entry = next(m for m in old["models"] if m["id"] == "tiny-listen")
    old_hash = next(f for f in old_entry["files"] if f["name"] == "NOTICE")["sha256"]
    result = run_tool(built_repo, "build.py", "tiny-listen", "--unpublished")
    assert result.returncode == 0, result.stderr
    new = json.loads((built_repo / "models.json").read_text(encoding="utf-8"))
    entry = next(m for m in new["models"] if m["id"] == "tiny-listen")
    assert entry["revision"] == 1
    assert next(f for f in entry["files"] if f["name"] == "NOTICE")["sha256"] != old_hash
    assert all(
        f["sha256"] == sha256(built_repo / "dist" / "tiny-listen" / f["name"])
        for f in entry["files"]
    )


def test_second_build_is_refused_by_lock(fixture_repo: Path) -> None:
    cache = fixture_repo / ".cache"
    cache.mkdir(exist_ok=True)
    with open(cache / "build.lock", "a+") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        result = run_tool(fixture_repo, "build.py", "tiny-listen")
    assert result.returncode == 1
    assert "another build.py is running" in result.stderr
    assert not (fixture_repo / "dist").exists()


def test_killed_build_leaves_tree_for_next_run(built_repo: Path) -> None:
    # Takes over a second because it kills a real build waiting on a FIFO download.
    before = snapshot(built_repo)
    shutil.rmtree(built_repo / ".cache" / "tiny-listen")
    real_uri = (built_repo / "src" / "parakeet" / "encoder.onnx").as_uri()
    fifo = built_repo / "src" / "parakeet" / "encoder.fifo"
    os.mkfifo(fifo)
    recipes = built_repo / "recipes.toml"
    original = recipes.read_text(encoding="utf-8")
    recipes.write_text(original.replace(real_uri, fifo.as_uri(), 1), encoding="utf-8")
    proc = subprocess.Popen(
        [sys.executable, str(built_repo / "tools" / "build.py"), "tiny-listen"],
        cwd=built_repo,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    writer = None
    try:
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            try:
                writer = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
                break
            except OSError:
                time.sleep(0.05)
        assert writer is not None
        proc.kill()
        proc.wait(timeout=10)
    finally:
        if writer is not None:
            os.close(writer)
        if proc.poll() is None:
            proc.kill()
        fifo.unlink(missing_ok=True)
    assert snapshot(built_repo) == before
    recipes.write_text(original, encoding="utf-8")
    result = run_tool(built_repo, "build.py", "tiny-listen")
    assert result.returncode == 0, result.stderr
    assert snapshot(built_repo) == before


def test_engine_type_decides_kokoro_output_and_lexicon(built_repo: Path) -> None:
    speak = (built_repo / "dist" / "tiny-speak" / "model.w8.onnx").read_bytes()
    timed = (built_repo / "dist" / "tiny-timed" / "model.w8.onnx").read_bytes()
    assert b"times_concat" not in speak
    assert b"times_concat" in timed
    assert (built_repo / "dist" / "tiny-speak" / "lexicon.txt").is_file()
    assert not (built_repo / "dist" / "tiny-timed" / "lexicon.txt").exists()


def test_crash_backup_is_restored_before_cleanup(built_repo: Path) -> None:
    dist_dir = built_repo / "dist" / "tiny-listen"
    old_bytes = {p.name: p.read_bytes() for p in dist_dir.iterdir()}
    backup = built_repo / ".cache" / "backup-tiny-listen"
    shutil.move(str(dist_dir), str(backup))
    dist_dir.mkdir()
    (dist_dir / "encoder.onnx").write_bytes(b"new bytes")
    stale = built_repo / ".cache" / "build-stale"
    stale.mkdir()
    (stale / "junk").write_text("x", encoding="utf-8")
    result = run_tool(built_repo, "build.py", "tiny-speak")
    assert result.returncode == 0, result.stderr
    assert {p.name: p.read_bytes() for p in dist_dir.iterdir()} == old_bytes
    assert not backup.exists()
    assert not stale.exists()
    result = run_tool(built_repo, "check.py")
    assert result.returncode == 0, result.stderr


def test_recovery_drops_backup_when_list_already_matches(built_repo: Path) -> None:
    dist_dir = built_repo / "dist" / "tiny-listen"
    backup = built_repo / ".cache" / "backup-tiny-listen"
    shutil.copytree(dist_dir, backup)
    (backup / "extra").write_bytes(b"old")
    result = run_tool(built_repo, "build.py", "tiny-speak")
    assert result.returncode == 0, result.stderr
    assert not backup.exists()
    assert not (dist_dir / "extra").exists()
    result = run_tool(built_repo, "check.py")
    assert result.returncode == 0, result.stderr


def test_build_drops_model_whose_recipe_is_gone(built_repo: Path) -> None:
    recipes = built_repo / "recipes.toml"
    text = recipes.read_text(encoding="utf-8")
    head, *blocks = text.split("[[model]]")
    kept = [head]
    for block in blocks:
        if 'id = "tiny-timed"' not in block:
            kept.append("[[model]]" + block)
    recipes.write_text("".join(kept), encoding="utf-8")
    result = run_tool(built_repo, "build.py", "tiny-listen")
    assert result.returncode == 0, result.stderr
    doc = json.loads((built_repo / "models.json").read_text(encoding="utf-8"))
    assert [m["id"] for m in doc["models"]] == ["tiny-listen", "tiny-speak"]
    assert not (built_repo / "dist" / "tiny-timed").exists()
    result = run_tool(built_repo, "check.py")
    assert result.returncode == 0, result.stderr


def test_refuses_revision_lower_than_list(built_repo: Path) -> None:
    recipes = built_repo / "recipes.toml"
    original = recipes.read_text(encoding="utf-8")
    recipes.write_text(original.replace("revision = 1", "revision = 2", 1), encoding="utf-8")
    result = run_tool(built_repo, "build.py", "tiny-listen")
    assert result.returncode == 0, result.stderr
    before = snapshot(built_repo)
    recipes.write_text(original, encoding="utf-8")
    result = run_tool(built_repo, "build.py", "tiny-listen")
    assert result.returncode == 1
    assert "revision" in result.stderr
    assert snapshot(built_repo) == before
    result = run_tool(built_repo, "build.py", "tiny-listen", "--unpublished")
    assert result.returncode == 1
    assert snapshot(built_repo) == before


def _mutate_fixture(tmp_path: Path, name: str, old: str, new: str) -> Path:
    root = make_fixture_repo(tmp_path / name)
    recipes = root / "recipes.toml"
    text = recipes.read_text(encoding="utf-8")
    assert old in text, old
    recipes.write_text(text.replace(old, new, 1), encoding="utf-8")
    return root


def test_recipe_validation_refuses_bad_fields(tmp_path: Path) -> None:
    cases = [
        ("id-space", 'id = "tiny-listen"', 'id = "tiny listen"', ["all"], "bad id"),
        ("name-type", 'name = "Tiny Listen"', "name = 123", ["tiny-listen"], "name must be"),
        (
            "languages-type",
            'languages = ["en"]',
            'languages = "en"',
            ["tiny-listen"],
            "languages must be",
        ),
        (
            "engine-keys",
            'joiner = "joiner.onnx"',
            'joiner = "joiner.onnx"\nextra = "extra.onnx"',
            ["tiny-listen"],
            "must have keys",
        ),
        (
            "make-option",
            'kind = "parakeet"',
            'kind = "parakeet"\nbits = 4',
            ["tiny-listen"],
            "make takes no options",
        ),
        (
            "source-to",
            'file = "encoder.onnx"',
            'file = "encoder.onnx"\nto = "encoder.onnx"',
            ["tiny-listen"],
            "only a copy source has to",
        ),
    ]
    for label, old, new, argv, expected in cases:
        root = _mutate_fixture(tmp_path, label, old, new)
        result = run_tool(root, "build.py", *argv)
        assert result.returncode == 1, (label, result.stdout, result.stderr)
        assert expected in result.stderr, (label, result.stderr)
        assert not (root / "dist").exists()
        assert not (root / "models.json").exists()


def test_check_refuses_bad_recipe_field(built_repo: Path) -> None:
    recipes = built_repo / "recipes.toml"
    text = recipes.read_text(encoding="utf-8")
    recipes.write_text(
        text.replace('id = "tiny-listen"', 'id = "tiny listen"', 1),
        encoding="utf-8",
    )
    result = run_tool(built_repo, "check.py")
    assert result.returncode == 1
    assert "bad id" in result.stderr


def test_kokoro_metadata_must_match_recipe(tmp_path: Path) -> None:
    cases = [
        ("voices-name", 'voices = ["af", "bella"]', 'voices = ["af", "other"]', "voices"),
        ("voices-order", 'voices = ["af", "bella"]', 'voices = ["bella", "af"]', "voices"),
        ("sample-rate", "sample_rate = 24000", "sample_rate = 16000", "sample_rate"),
    ]
    for label, old, new, expected in cases:
        root = _mutate_fixture(tmp_path, label, old, new)
        result = run_tool(root, "build.py", "tiny-speak")
        assert result.returncode == 1, (label, result.stdout)
        assert expected in result.stderr, (label, result.stderr)
        assert not (root / "dist").exists()
        assert not (root / "models.json").exists()


def test_interrupted_build_exits_clean_and_leaves_tree(built_repo: Path) -> None:
    # Takes over a second because it interrupts a real build waiting on a FIFO download.
    before = snapshot(built_repo)
    shutil.rmtree(built_repo / ".cache" / "tiny-listen")
    real_uri = (built_repo / "src" / "parakeet" / "encoder.onnx").as_uri()
    fifo = built_repo / "src" / "parakeet" / "encoder.fifo"
    os.mkfifo(fifo)
    recipes = built_repo / "recipes.toml"
    original = recipes.read_text(encoding="utf-8")
    recipes.write_text(original.replace(real_uri, fifo.as_uri(), 1), encoding="utf-8")
    proc = subprocess.Popen(
        [sys.executable, str(built_repo / "tools" / "build.py"), "tiny-listen"],
        cwd=built_repo,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    writer = None
    try:
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            try:
                writer = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
                break
            except OSError:
                time.sleep(0.05)
        assert writer is not None
        proc.send_signal(signal.SIGINT)
        stdout, stderr = proc.communicate(timeout=10)
    finally:
        if writer is not None:
            os.close(writer)
        if proc.poll() is None:
            proc.kill()
        fifo.unlink(missing_ok=True)
    assert proc.returncode == 1, (stdout, stderr)
    assert "Traceback" not in stderr
    assert "error:" in stderr
    assert snapshot(built_repo) == before


def test_copy_recipe_ships_sources_under_new_names(tmp_path: Path) -> None:
    root = make_copy_repo(tmp_path / "copy")
    result = run_tool(root, "build.py", "all")
    assert result.returncode == 0, result.stdout + result.stderr
    doc = json.loads((root / "models.json").read_text(encoding="utf-8"))
    assert [m["id"] for m in doc["models"]] == ["tiny-nano", "tiny-ultra"]
    cases = (
        ("tiny-nano", "cohere_v2", "nano-Q4.gguf"),
        ("tiny-ultra", "parakeet", "ultra-Q4.gguf"),
    )
    for model_id, engine_type, source_name in cases:
        entry = next(m for m in doc["models"] if m["id"] == model_id)
        assert entry["job"] == "listen"
        assert entry["engine"]["name"] == "transcribe.cpp"
        assert entry["engine"]["type"] == engine_type
        assert entry["engine"]["files"] == {
            "model": "model.gguf",
            "speech_finder": "speech-finder.gguf",
        }
        model_dir = root / "dist" / model_id
        assert (model_dir / "model.gguf").read_bytes() == (root / "src" / source_name).read_bytes()
        assert (model_dir / "speech-finder.gguf").read_bytes() == (
            root / "src" / "vad-F32.gguf"
        ).read_bytes()
        assert (model_dir / "LICENSE").read_bytes() == (
            root / "licences" / f"{entry['licence']}.txt"
        ).read_bytes()
        assert (model_dir / "LICENSE-Silero").read_bytes() == (
            root / "licences" / "MIT-Silero.txt"
        ).read_bytes()
        names = [f["name"] for f in entry["files"]]
        assert names == ["model.gguf", "speech-finder.gguf", "LICENSE", "LICENSE-Silero", "NOTICE"]
        assert entry["bytes"] == sum(f["bytes"] for f in entry["files"])
        assert all(f["sha256"] == sha256(model_dir / f["name"]) for f in entry["files"])


def test_copy_recipe_validation_refuses_bad_mapping(tmp_path: Path) -> None:
    cases = [
        ("no-to", 'to = "model.gguf"\n', "", "copy source missing to"),
        (
            "wrong-to",
            'to = "model.gguf"',
            'to = "other.gguf"',
            "copy destinations must be engine.files",
        ),
        (
            "repeat-to",
            'to = "model.gguf"',
            'to = "speech-finder.gguf"',
            "copy destinations repeat",
        ),
        ("slash-to", 'to = "model.gguf"', 'to = "../model.gguf"', "source to must be a file name"),
        (
            "engine-name",
            'name = "transcribe.cpp"',
            'name = "sherpa-onnx"',
            "engine.name for cohere_v2 must be",
        ),
        (
            "type-keys",
            'files = { model = "model.gguf", speech_finder = "speech-finder.gguf" }',
            'files = { model = "model.gguf" }',
            "must have keys",
        ),
    ]
    for label, old, new, expected in cases:
        root = make_copy_repo(tmp_path / label)
        recipes = root / "recipes.toml"
        text = recipes.read_text(encoding="utf-8")
        assert old in text, label
        recipes.write_text(text.replace(old, new, 1), encoding="utf-8")
        result = run_tool(root, "build.py", "tiny-nano")
        assert result.returncode == 1, (label, result.stdout, result.stderr)
        assert expected in result.stderr, (label, result.stderr)
        assert not (root / "dist").exists()
