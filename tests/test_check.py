"""check.py refuses every broken list, recipe and file, and passes the built tree."""

from __future__ import annotations

import hashlib
import json
import shutil
import subprocess
import sys
from pathlib import Path

from conftest import copy_built_repo, run_tool, tiny_gguf_model


def load_doc(root: Path) -> dict:
    return json.loads((root / "models.json").read_text(encoding="utf-8"))


def save_doc(root: Path, doc: dict) -> None:
    (root / "models.json").write_text(
        json.dumps(doc, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


def update_file_entry(root: Path, model_id: str, name: str) -> None:
    doc = load_doc(root)
    entry = next(m for m in doc["models"] if m["id"] == model_id)
    data = (root / "dist" / model_id / name).read_bytes()
    item = next(f for f in entry["files"] if f["name"] == name)
    item["bytes"] = len(data)
    item["sha256"] = hashlib.sha256(data).hexdigest()
    entry["bytes"] = sum(f["bytes"] for f in entry["files"])
    save_doc(root, doc)


def test_check_passes_built_tree(built_repo: Path) -> None:
    result = run_tool(built_repo, "check.py")
    assert result.returncode == 0, result.stderr
    result = run_tool(built_repo, "check.py", "tiny-speak")
    assert result.returncode == 0, result.stderr


def test_check_refuses_file_and_bytes_tamper(built_template: Path, tmp_path: Path) -> None:
    # Each case spawns check.py on a fresh copy of the built tree.
    cases = []

    def flip(root: Path) -> None:
        path = root / "dist" / "tiny-listen" / "decoder.onnx"
        data = bytearray(path.read_bytes())
        data[0] ^= 1
        path.write_bytes(bytes(data))

    cases.append(("flip", flip, "tiny-listen: decoder.onnx: sha256"))

    def missing(root: Path) -> None:
        (root / "dist" / "tiny-speak" / "lexicon.txt").unlink()

    cases.append(("missing", missing, "tiny-speak: lexicon.txt: missing"))

    def extra_file(root: Path) -> None:
        (root / "dist" / "tiny-listen" / "extra.bin").write_bytes(b"x")

    cases.append(("extra-file", extra_file, "tiny-listen: extra.bin: file not named"))

    def extra_folder(root: Path) -> None:
        (root / "dist" / "tiny-listen" / "sub").mkdir()

    cases.append(("extra-folder", extra_folder, "tiny-listen: sub: folder not named"))

    def extra_top(root: Path) -> None:
        (root / "dist" / "other").mkdir()

    cases.append(("extra-top", extra_top, "dist/other: not a model"))

    def moved_bytes(root: Path) -> None:
        doc = load_doc(root)
        entry = next(m for m in doc["models"] if m["id"] == "tiny-listen")
        decoder = next(f for f in entry["files"] if f["name"] == "decoder.onnx")
        encoder = next(f for f in entry["files"] if f["name"] == "encoder.onnx")
        decoder["bytes"] += 1
        encoder["bytes"] -= 1
        save_doc(root, doc)

    cases.append(("moved-bytes", moved_bytes, "tiny-listen: decoder.onnx: size"))

    def wrong_sum(root: Path) -> None:
        doc = load_doc(root)
        entry = next(m for m in doc["models"] if m["id"] == "tiny-listen")
        entry["bytes"] += 1
        save_doc(root, doc)

    cases.append(("wrong-sum", wrong_sum, "tiny-listen: bytes: models.json says"))

    def wrong_url(root: Path) -> None:
        doc = load_doc(root)
        entry = next(m for m in doc["models"] if m["id"] == "tiny-listen")
        entry["files"][1]["url"] = "https://example.invalid/wrong.onnx"
        save_doc(root, doc)

    cases.append(
        (
            "wrong-url",
            wrong_url,
            "tiny-listen: decoder.onnx: url is not "
            "https://github.com/uwuclxdy/voice-meowdels/releases/download/tiny-listen-r1/decoder.onnx",
        )
    )

    for name, mutate, expected in cases:
        root = copy_built_repo(built_template, tmp_path / name)
        mutate(root)
        result = run_tool(root, "check.py")
        assert result.returncode == 1, name
        assert expected in result.stderr, (name, result.stderr)


def test_check_refuses_content_tamper(built_template: Path, tmp_path: Path) -> None:
    cases = []

    def bad_licence(root: Path) -> None:
        path = root / "dist" / "tiny-listen" / "LICENSE"
        path.write_bytes(path.read_bytes() + b"extra")

    cases.append(("licence", bad_licence, "tiny-listen: LICENSE: differs"))

    def bad_extra_licence(root: Path) -> None:
        path = root / "dist" / "tiny-speak" / "LICENSE-CMUDict"
        path.write_bytes(path.read_bytes() + b"extra")

    cases.append(
        (
            "extra-licence",
            bad_extra_licence,
            "tiny-speak: LICENSE-CMUDict: differs from licences/BSD-2-Clause-CMUDict.txt",
        )
    )

    notice_lines = {
        "name": "Tiny Speak",
        "author": "Author: Tiny Hex",
        "source": "Source: https://example.invalid/tiny-speak",
        "made from": "Made from: https://example.invalid/tiny-speak/export",
        "licence": "Licence: Apache-2.0",
        "changes": "Changes: Tiny kokoro test change.",
    }
    for label, line in notice_lines.items():

        def remove(root: Path, line: str = line) -> None:
            path = root / "dist" / "tiny-speak" / "NOTICE"
            kept = [x for x in path.read_text(encoding="utf-8").splitlines() if x != line]
            path.write_text("\n".join(kept) + "\n", encoding="utf-8")

        cases.append((f"notice-{label}", remove, f"tiny-speak: NOTICE: missing {label}"))

    def bad_lexicon(root: Path) -> None:
        path = root / "dist" / "tiny-speak" / "lexicon.txt"
        path.write_text(path.read_text(encoding="utf-8") + "cat q\n", encoding="utf-8")
        update_file_entry(root, "tiny-speak", "lexicon.txt")

    cases.append(("lexicon", bad_lexicon, "tiny-speak: lexicon.txt: cat: symbol 'q'"))

    for name, mutate, expected in cases:
        root = copy_built_repo(built_template, tmp_path / name)
        mutate(root)
        result = run_tool(root, "check.py")
        assert result.returncode == 1, name
        assert expected in result.stderr, (name, result.stderr)


def test_check_refuses_non_canonical_list_bytes(built_template: Path, tmp_path: Path) -> None:
    cases = []

    def replace_text(root: Path, old: str, new: str) -> None:
        path = root / "models.json"
        text = path.read_text(encoding="utf-8")
        assert old in text
        path.write_text(text.replace(old, new, 1), encoding="utf-8")

    def revision_float(root: Path) -> None:
        replace_text(root, '"revision": 1,', '"revision": 1.0,')

    cases.append(("revision-float", revision_float, "models.json entry is not what build.py"))

    def revision_bool(root: Path) -> None:
        replace_text(root, '"revision": 1,', '"revision": true,')

    cases.append(("revision-bool", revision_bool, "models.json entry is not what build.py"))

    def entry_bytes_float(root: Path) -> None:
        entry = next(m for m in load_doc(root)["models"] if m["id"] == "tiny-listen")
        replace_text(
            root,
            f'\n      "bytes": {entry["bytes"]},',
            f'\n      "bytes": {float(entry["bytes"])},',
        )

    cases.append(("entry-bytes-float", entry_bytes_float, "models.json entry is not what build.py"))

    def sample_rate_float(root: Path) -> None:
        replace_text(root, '"sample_rate": 24000,', '"sample_rate": 24000.0,')

    cases.append(("sample-rate-float", sample_rate_float, "models.json entry is not what build.py"))

    def voice_id_bool(root: Path) -> None:
        doc = load_doc(root)
        next(m for m in doc["models"] if m["id"] == "tiny-speak")["voices"][0]["id"] = False
        save_doc(root, doc)

    cases.append(("voice-id-bool", voice_id_bool, "models.json entry is not what build.py"))

    def unknown_field(root: Path) -> None:
        doc = load_doc(root)
        doc["models"][0]["extra"] = 1
        save_doc(root, doc)

    cases.append(("unknown-field", unknown_field, "models.json entry is not what build.py"))

    def doubled_key(root: Path) -> None:
        replace_text(root, '"revision": 1,\n', '"revision": 1,\n      "revision": 1,\n')

    cases.append(("doubled-key", doubled_key, "bytes are not what build.py writes"))

    def one_line(root: Path) -> None:
        (root / "models.json").write_text(
            json.dumps(load_doc(root), ensure_ascii=False) + "\n", encoding="utf-8"
        )

    cases.append(("one-line", one_line, "bytes are not what build.py writes"))

    def schema_float(root: Path) -> None:
        replace_text(root, '"schema": 1', '"schema": 1.0')

    cases.append(("schema-float", schema_float, "schema is 1.0"))

    def schema_bool(root: Path) -> None:
        replace_text(root, '"schema": 1', '"schema": true')

    cases.append(("schema-bool", schema_bool, "schema is True"))

    def top_extra(root: Path) -> None:
        doc = load_doc(root)
        doc["extra"] = 1
        save_doc(root, doc)

    cases.append(("top-extra", top_extra, "top-level keys must be schema then models"))

    def top_order(root: Path) -> None:
        doc = load_doc(root)
        (root / "models.json").write_text(
            json.dumps({"models": doc["models"], "schema": 1}, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )

    cases.append(("top-order", top_order, "top-level keys must be schema then models"))

    for name, mutate, expected in cases:
        root = copy_built_repo(built_template, tmp_path / name)
        mutate(root)
        result = run_tool(root, "check.py")
        assert result.returncode == 1, name
        assert expected in result.stderr, (name, result.stderr)


def test_check_one_model_compares_that_entry(built_template: Path, tmp_path: Path) -> None:
    root = copy_built_repo(built_template, tmp_path / "one")
    path = root / "models.json"
    path.write_text(
        path.read_text(encoding="utf-8").replace('"revision": 1,', '"revision": 1.0,', 1),
        encoding="utf-8",
    )
    result = run_tool(root, "check.py", "tiny-speak")
    assert result.returncode == 0, result.stderr
    result = run_tool(root, "check.py", "tiny-listen")
    assert result.returncode == 1
    assert "tiny-listen: models.json entry is not what build.py writes." in result.stderr


def test_check_refuses_recipe_and_list_tamper(built_template: Path, tmp_path: Path) -> None:
    cases = []

    def wrong_name(root: Path) -> None:
        doc = load_doc(root)
        doc["models"][0]["name"] = "Other"
        save_doc(root, doc)

    cases.append(
        ("name", wrong_name, "tiny-listen: models.json entry differs from recipes.toml (name)")
    )

    def list_without_recipe(root: Path) -> None:
        doc = load_doc(root)
        ghost = json.loads(json.dumps(doc["models"][0]))
        ghost["id"] = "ghost"
        doc["models"].append(ghost)
        save_doc(root, doc)

    cases.append(("list-no-recipe", list_without_recipe, "ghost: models.json entry has no recipe"))

    def recipe_without_list(root: Path) -> None:
        doc = load_doc(root)
        doc["models"] = [m for m in doc["models"] if m["id"] != "tiny-timed"]
        save_doc(root, doc)
        shutil.rmtree(root / "dist" / "tiny-timed")

    cases.append(("recipe-no-list", recipe_without_list, "tiny-timed: recipes.toml has no entry"))

    def wrong_order(root: Path) -> None:
        doc = load_doc(root)
        doc["models"][0], doc["models"][1] = doc["models"][1], doc["models"][0]
        save_doc(root, doc)

    cases.append(("order", wrong_order, "models.json: models are not in recipes.toml order"))

    def engine_file(root: Path) -> None:
        doc = load_doc(root)
        doc["models"][0]["engine"]["files"]["encoder"] = "nope.onnx"
        save_doc(root, doc)

    cases.append(("engine-file", engine_file, "engine.files: nope.onnx is not a file of the model"))

    def engine_file_list(root: Path) -> None:
        doc = load_doc(root)
        doc["models"][0]["engine"]["files"]["encoder"] = ["encoder.onnx"]
        save_doc(root, doc)

    cases.append(
        ("engine-file-list", engine_file_list, "engine.files: ['encoder.onnx'] is not a file")
    )

    def lone_surrogate(root: Path) -> None:
        path = root / "models.json"
        text = path.read_text(encoding="utf-8")
        path.write_text(text.replace('"Tiny Author"', json.dumps(chr(0xD800))), encoding="utf-8")

    cases.append(
        (
            "lone-surrogate",
            lone_surrogate,
            "tiny-listen: models.json entry differs from recipes.toml (author)",
        )
    )

    def espeak(root: Path) -> None:
        (root / "dist" / "tiny-listen" / "espeak-ng.bin").write_bytes(b"x")

    cases.append(("espeak", espeak, "tiny-listen: espeak-ng.bin: path contains espeak"))

    for name, mutate, expected in cases:
        root = copy_built_repo(built_template, tmp_path / name)
        mutate(root)
        result = run_tool(root, "check.py")
        assert result.returncode == 1, name
        assert expected in result.stderr, (name, result.stderr)


ONLINE_SCRIPT = r"""
import io
import json
import sys
import urllib.request

root = sys.argv[1]
mode = sys.argv[2]
sys.path.insert(0, root + "/tools")
import check

check.RAW_LIST = "https://list.example/models.json"
seen = []


def fake(url, **kwargs):
    seen.append(url)
    if url == check.RAW_LIST:
        data = open(root + "/models.json", "rb").read()
        if mode == "layout":
            data = json.dumps(json.loads(data)).encode("utf-8")
        elif mode == "float":
            data = data.replace(b'"revision": 1,', b'"revision": 1.0,', 1)
    else:
        if "/releases/download/" not in url:
            raise OSError("unexpected url " + url)
        parts = url.split("/")
        model_id = parts[-2].rsplit("-r", 1)[0]
        name = parts[-1]
        data = open(root + "/dist/" + model_id + "/" + name, "rb").read()
        if mode == "flip" and model_id == "tiny-listen" and name == "decoder.onnx":
            data = bytes([data[0] ^ 1]) + data[1:]
    return io.BytesIO(data)


urllib.request.urlopen = fake
rc = check.main(["--online"])
print("seen", len(seen), file=sys.stderr)
sys.exit(rc)
"""


def test_check_online_uses_the_list_address_and_downloads_files(built_repo: Path) -> None:
    doc = load_doc(built_repo)
    expected_files = sum(len(m["files"]) for m in doc["models"]) + 1
    ok = subprocess.run(
        [sys.executable, "-c", ONLINE_SCRIPT, str(built_repo), "ok"],
        capture_output=True,
        text=True,
        check=False,
    )
    assert ok.returncode == 0, ok.stderr
    assert f"seen {expected_files}" in ok.stderr
    bad = subprocess.run(
        [sys.executable, "-c", ONLINE_SCRIPT, str(built_repo), "flip"],
        capture_output=True,
        text=True,
        check=False,
    )
    assert bad.returncode == 1
    assert "tiny-listen: decoder.onnx: sha256" in bad.stderr
    for mode, expected in (
        ("layout", "bytes are not what build.py writes"),
        ("float", "tiny-listen: models.json entry is not what build.py writes"),
    ):
        result = subprocess.run(
            [sys.executable, "-c", ONLINE_SCRIPT, str(built_repo), mode],
            capture_output=True,
            text=True,
            check=False,
        )
        assert result.returncode == 1, mode
        assert expected in result.stderr, (mode, result.stderr)


def test_check_compares_listening_entry_with_gguf_metadata(
    built_copy_template: Path, tmp_path: Path
) -> None:
    root = copy_built_repo(built_copy_template, tmp_path / "ok")
    result = run_tool(root, "check.py")
    assert result.returncode == 0, result.stderr

    def replace_recipe(root: Path, old: str, new: str) -> None:
        path = root / "recipes.toml"
        text = path.read_text(encoding="utf-8")
        assert old in text, old
        path.write_text(text.replace(old, new, 1), encoding="utf-8")

    def set_type(root: Path) -> None:
        replace_recipe(root, 'type = "cohere_v2"', 'type = "parakeet"')
        doc = load_doc(root)
        next(m for m in doc["models"] if m["id"] == "tiny-nano")["engine"]["type"] = "parakeet"
        save_doc(root, doc)

    def set_languages(root: Path) -> None:
        replace_recipe(root, 'languages = ["en", "fr", "de"]', 'languages = ["en", "fr"]')
        doc = load_doc(root)
        next(m for m in doc["models"] if m["id"] == "tiny-nano")["languages"] = ["en", "fr"]
        save_doc(root, doc)

    def set_licence(root: Path) -> None:
        replace_recipe(root, 'licence = "Apache-2.0"', 'licence = "CC-BY-4.0"')
        doc = load_doc(root)
        next(m for m in doc["models"] if m["id"] == "tiny-nano")["licence"] = "CC-BY-4.0"
        save_doc(root, doc)

    def break_gguf(root: Path) -> None:
        (root / "dist" / "tiny-nano" / "model.gguf").write_bytes(b"not a GGUF file")
        update_file_entry(root, "tiny-nano", "model.gguf")

    def missing_key(root: Path) -> None:
        tiny_gguf_model(root / "dist" / "tiny-nano" / "model.gguf", "cohere_v2", None, "apache-2.0")
        update_file_entry(root, "tiny-nano", "model.gguf")

    cases = [
        (
            "architecture",
            set_type,
            "tiny-nano: model.gguf: general.architecture is 'cohere_v2', "
            "recipe engine.type is 'parakeet'.",
        ),
        (
            "languages",
            set_languages,
            "tiny-nano: model.gguf: general.languages is ['en', 'fr', 'de'], "
            "recipe languages is ['en', 'fr'].",
        ),
        (
            "licence",
            set_licence,
            "tiny-nano: model.gguf: general.license is 'apache-2.0', "
            "recipe licence is 'CC-BY-4.0'.",
        ),
        ("not-gguf", break_gguf, "tiny-nano: model.gguf: not a GGUF file."),
        (
            "missing-key",
            missing_key,
            "tiny-nano: model.gguf: GGUF file has no general.languages.",
        ),
    ]
    for label, mutate, expected in cases:
        root = copy_built_repo(built_copy_template, tmp_path / label)
        mutate(root)
        result = run_tool(root, "check.py")
        assert result.returncode == 1, label
        assert expected in result.stderr, (label, result.stderr)


ONLINE_COPY_SCRIPT = r"""
import io
import sys
import urllib.request

root = sys.argv[1]
sys.path.insert(0, root + "/tools")
import check

check.RAW_LIST = "https://list.example/models.json"


def fake(url, **kwargs):
    if url == check.RAW_LIST:
        return io.BytesIO(open(root + "/models.json", "rb").read())
    if "/releases/download/" not in url:
        raise OSError("unexpected url " + url)
    parts = url.split("/")
    model_id = parts[-2].rsplit("-r", 1)[0]
    name = parts[-1]
    return io.BytesIO(open(root + "/dist/" + model_id + "/" + name, "rb").read())


urllib.request.urlopen = fake
sys.exit(check.main(["--online"]))
"""


def test_check_online_reads_gguf_metadata(built_copy_template: Path, tmp_path: Path) -> None:
    root = copy_built_repo(built_copy_template, tmp_path / "online")
    ok = subprocess.run(
        [sys.executable, "-c", ONLINE_COPY_SCRIPT, str(root)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert ok.returncode == 0, ok.stderr
    recipes = root / "recipes.toml"
    text = recipes.read_text(encoding="utf-8")
    recipes.write_text(text.replace('type = "cohere_v2"', 'type = "parakeet"', 1), encoding="utf-8")
    doc = load_doc(root)
    next(m for m in doc["models"] if m["id"] == "tiny-nano")["engine"]["type"] = "parakeet"
    save_doc(root, doc)
    bad = subprocess.run(
        [sys.executable, "-c", ONLINE_COPY_SCRIPT, str(root)],
        capture_output=True,
        text=True,
        check=False,
    )
    assert bad.returncode == 1
    assert "tiny-nano: model.gguf: general.architecture" in bad.stderr
