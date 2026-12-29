"""The words entry builds, checks, and is refused where a model is expected."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

from conftest import REPO, make_words_repo, run_tool, sha256

WORDS_NAMES = [
    "lexicon.bin",
    "g2p.bin",
    "names.tsv",
    "shapes.txt",
    "LICENSE",
    "LICENSE-SCOWL",
    "NOTICE",
]


def test_words_recipe_builds_entry_and_files(built_words_repo: Path) -> None:
    doc = json.loads((built_words_repo / "models.json").read_text(encoding="utf-8"))
    assert [m["id"] for m in doc["models"]] == ["tiny-words"]
    entry = doc["models"][0]
    assert entry["job"] == "words"
    assert entry["engine"]["name"] == "tts_meowdels"
    assert entry["engine"]["type"] == "english-words"
    assert entry["engine"]["min_version"] == "0.1.0"
    assert entry["engine"]["files"] == {
        "lexicon": "lexicon.bin",
        "g2p": "g2p.bin",
        "names": "names.tsv",
        "shapes": "shapes.txt",
    }
    assert "sample_rate" not in entry
    assert "voices" not in entry
    assert [f["name"] for f in entry["files"]] == WORDS_NAMES
    model_dir = built_words_repo / "dist" / "tiny-words"
    assert sorted(p.name for p in model_dir.iterdir()) == sorted(WORDS_NAMES)
    total = 0
    for item in entry["files"]:
        path = model_dir / item["name"]
        assert item["bytes"] == path.stat().st_size
        assert item["sha256"] == sha256(path)
        assert item["url"] == (
            "https://github.com/uwuclxdy/voice-meowdels/releases/download/"
            f"tiny-words-r1/{item['name']}"
        )
        total += item["bytes"]
    assert entry["bytes"] == total
    for name in ("lexicon.bin", "g2p.bin", "names.tsv", "shapes.txt"):
        assert (model_dir / name).read_bytes() == (built_words_repo / "src" / name).read_bytes()
    assert (model_dir / "LICENSE").read_bytes() == (
        built_words_repo / "licences" / "BSD-2-Clause-CMUDict.txt"
    ).read_bytes()
    assert (model_dir / "LICENSE-SCOWL").read_bytes() == (
        built_words_repo / "licences" / "SCOWL.txt"
    ).read_bytes()
    notice = (model_dir / "NOTICE").read_text(encoding="utf-8")
    for value in (
        "Tiny Words",
        "Author: Tiny Author",
        "Source: https://example.invalid/tiny-words",
        "Made from: https://example.invalid/tiny-words/tree",
        "Licence: BSD-2-Clause-CMUDict",
        "Changes: The package's own word files; shipped unchanged.",
    ):
        assert value in notice
    result = run_tool(built_words_repo, "check.py")
    assert result.returncode == 0, result.stderr
    result = run_tool(built_words_repo, "check.py", "tiny-words")
    assert result.returncode == 0, result.stderr


def test_words_recipe_validation_refuses_bad_fields(tmp_path: Path) -> None:
    cases = [
        (
            "sample-rate",
            'languages = ["en"]\n',
            'languages = ["en"]\nsample_rate = 24000\n',
            "only a speak model has sample_rate and voices",
        ),
        (
            "voices",
            'languages = ["en"]\n',
            'languages = ["en"]\nvoices = ["af"]\n',
            "only a speak model has sample_rate and voices",
        ),
        (
            "missing-key",
            ', shapes = "shapes.txt"',
            "",
            "engine.files for english-words must have keys",
        ),
        (
            "extra-key",
            ', shapes = "shapes.txt" }',
            ', shapes = "shapes.txt", model = "model.gguf" }',
            "engine.files for english-words must have keys",
        ),
        (
            "engine-name",
            'name = "tts_meowdels"',
            'name = "sherpa-onnx"',
            "engine.name for english-words must be tts_meowdels",
        ),
    ]
    for label, old, new, expected in cases:
        root = make_words_repo(tmp_path / label)
        recipes = root / "recipes.toml"
        text = recipes.read_text(encoding="utf-8")
        assert old in text, label
        recipes.write_text(text.replace(old, new, 1), encoding="utf-8")
        result = run_tool(root, "check.py", "tiny-words")
        assert result.returncode == 1, (label, result.stdout, result.stderr)
        assert expected in result.stderr, (label, result.stderr)
        assert not (root / "dist").exists()


def test_try_refuses_words_entry(built_words_repo: Path, tmp_path: Path) -> None:
    result = run_tool(built_words_repo, "try.py", "tiny-words")
    assert result.returncode == 2
    assert "tiny-words" in result.stderr
    assert "refused" in result.stderr
    assert "no model" in result.stderr
    assert "usage:" not in result.stderr
    wav = tmp_path / "clip.wav"
    wav.write_bytes(b"")
    result = run_tool(built_words_repo, "try.py", "tiny-words", str(wav))
    assert result.returncode == 2
    assert "refused" in result.stderr
    assert "no model" in result.stderr


RECIPE_SCRIPT = r"""
import json
import sys
from pathlib import Path

root = Path(sys.argv[1])
sys.path.insert(0, str(root / "tools"))
import common

recipes = common.load_recipes()
words = next(r for r in recipes if r["id"] == "english-words")
common.licence_bytes(words)
for licence in words.get("extra_licences", {}).values():
    common.licence_file_bytes(licence)
print(
    json.dumps(
        {
            "ids": [r["id"] for r in recipes],
            "words": words,
            "page": (root / "models" / "english-words.md").is_file(),
        }
    )
)
"""


def test_repo_words_recipe_follows_ultra_and_has_its_licences() -> None:
    result = subprocess.run(
        [sys.executable, "-c", RECIPE_SCRIPT, str(REPO)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    data = json.loads(result.stdout)
    assert data["ids"] == [
        "parakeet-0.6b",
        "parakeet-110m",
        "kokoro-82m",
        "kokoro-82m-timed",
        "cohere-transcribe-2-nano",
        "parakeet-ultra",
        "english-words",
    ]
    words = data["words"]
    assert words["job"] == "words"
    assert words["name"] == "English words"
    assert words["author"] == "cloudy"
    assert words["languages"] == ["en"]
    assert words["licence"] == "BSD-2-Clause-CMUDict"
    assert words["extra_licences"] == {"LICENSE-SCOWL": "SCOWL"}
    assert words["engine"]["name"] == "tts_meowdels"
    assert words["engine"]["min_version"] == "0.1.0"
    assert words["engine"]["type"] == "english-words"
    assert words["engine"]["files"] == {
        "lexicon": "lexicon.bin",
        "g2p": "g2p.bin",
        "names": "names.tsv",
        "shapes": "shapes.txt",
    }
    assert words["make"] == {"kind": "copy"}
    assert data["page"]
