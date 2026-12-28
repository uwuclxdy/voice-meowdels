"""Tiny made-up model sources and helpers for the tool tests."""

from __future__ import annotations

import hashlib
import shutil
import subprocess
import sys
import tarfile
from pathlib import Path

import numpy as np
import onnx
import pytest
from onnx import StringStringEntryProto, TensorProto, helper, numpy_helper

REPO = Path(__file__).resolve().parent.parent
TOOL_FILES = (
    "common.py",
    "build.py",
    "check.py",
    "try.py",
    "publish.py",
    "make_lexicon.py",
    "shrink_parakeet.py",
    "shrink_kokoro.py",
)


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def run_tool(
    root: Path, tool: str, *args: str, env: dict | None = None
) -> subprocess.CompletedProcess:
    return subprocess.run(
        [sys.executable, str(root / "tools" / tool), *args],
        cwd=root,
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )


def tiny_matmul_model(path: Path) -> None:
    weight = np.arange(64, dtype=np.float32).reshape(8, 8) / 64
    graph = helper.make_graph(
        [
            helper.make_node(
                "MatMul", ["x", "w"], ["y"], name="/layers.0/feed_forward1/linear/MatMul"
            )
        ],
        "tiny",
        [helper.make_tensor_value_info("x", TensorProto.FLOAT, [1, 8])],
        [helper.make_tensor_value_info("y", TensorProto.FLOAT, [1, 8])],
        [numpy_helper.from_array(weight, "w")],
    )
    model = helper.make_model(graph, opset_imports=[helper.make_opsetid("", 17)])
    onnx.save_model(model, str(path))


def tiny_kokoro_model(path: Path) -> None:
    duration = numpy_helper.from_array(np.array([1.0], dtype=np.float32), "dur")
    wave = numpy_helper.from_array(np.array([0.0, 0.1, -0.1], dtype=np.float32), "wave")
    nodes = [
        helper.make_node("Round", ["dur"], ["r"], name="r"),
        helper.make_node("Clip", ["r"], ["c"], name="c"),
        helper.make_node("Cast", ["c"], ["/Cast_output_0"], name="cast", to=TensorProto.INT64),
        helper.make_node("Identity", ["wave"], ["audio"], name="audio_node"),
    ]
    graph = helper.make_graph(
        nodes,
        "kokoro",
        [],
        [helper.make_tensor_value_info("audio", TensorProto.FLOAT, [3])],
        [duration, wave],
    )
    model = helper.make_model(graph, opset_imports=[helper.make_opsetid("", 17)])
    model.metadata_props.append(StringStringEntryProto(key="speaker_names", value="af,bella"))
    model.metadata_props.append(StringStringEntryProto(key="sample_rate", value="24000"))
    onnx.save_model(model, str(path))


def _sources_table(sources: list[tuple[str, str, str]]) -> str:
    return "".join(
        f'\n[[model.sources]]\nfile = "{name}"\nurl = "{url}"\nsha256 = "{digest}"\n'
        for name, url, digest in sources
    )


def make_fixture_repo(root: Path) -> Path:
    tools = root / "tools"
    tools.mkdir(parents=True)
    for name in TOOL_FILES:
        shutil.copyfile(REPO / "tools" / name, tools / name)
    licences = root / "licences"
    licences.mkdir()
    for name in ("CC-BY-4.0.txt", "Apache-2.0.txt", "BSD-2-Clause-CMUDict.txt"):
        shutil.copyfile(REPO / "licences" / name, licences / name)

    para = root / "src" / "parakeet"
    para.mkdir(parents=True)
    for name in ("encoder.onnx", "decoder.onnx", "joiner.onnx"):
        tiny_matmul_model(para / name)
    (para / "tokens.txt").write_text("a 0\nb 1\n", encoding="utf-8")

    unpacked = root / "src" / "kokoro" / "kokoro-en-v0_19"
    unpacked.mkdir(parents=True)
    tiny_kokoro_model(unpacked / "model.onnx")
    (unpacked / "tokens.txt").write_text("k 0\n\u02c8 1\n\u00e6 2\nt 3\n", encoding="utf-8")
    (unpacked / "voices.bin").write_bytes(b"voices")
    archive = root / "src" / "kokoro-en-v0_19.tar.bz2"
    with tarfile.open(archive, "w:bz2") as tar:
        tar.add(unpacked, arcname="kokoro-en-v0_19")

    cmudict = root / "src" / "cmudict.dict"
    cmudict.write_text("cat K AE1 T\n", encoding="utf-8")

    para_sources = [
        (n, (para / n).as_uri(), sha256(para / n))
        for n in (
            "encoder.onnx",
            "decoder.onnx",
            "joiner.onnx",
            "tokens.txt",
        )
    ]
    archive_sources = [(archive.name, archive.as_uri(), sha256(archive))]
    speak_sources = [*archive_sources, (cmudict.name, cmudict.as_uri(), sha256(cmudict))]

    recipes = f"""# Test recipes.
[[model]]
id = "tiny-listen"
revision = 1
name = "Tiny Listen"
author = "Tiny Author"
job = "listen"
languages = ["en"]
licence = "CC-BY-4.0"
source = "https://example.invalid/tiny-listen"
origin = "https://example.invalid/tiny-listen/export"
changes = "Tiny parakeet test change."

[model.engine]
name = "sherpa-onnx"
min_version = "2.0.4"
type = "nemo_transducer"

[model.engine.files]
encoder = "encoder.onnx"
decoder = "decoder.onnx"
joiner = "joiner.onnx"
tokens = "tokens.txt"

[model.make]
kind = "parakeet"
{_sources_table(para_sources)}
[[model]]
id = "tiny-speak"
revision = 1
name = "Tiny Speak"
author = "Tiny Hex"
job = "speak"
languages = ["en"]
licence = "Apache-2.0"
sample_rate = 24000
voices = ["af", "bella"]
source = "https://example.invalid/tiny-speak"
origin = "https://example.invalid/tiny-speak/export"
changes = "Tiny kokoro test change."
extra_licences = {{ "LICENSE-CMUDict" = "BSD-2-Clause-CMUDict" }}

[model.engine]
name = "sherpa-onnx"
min_version = "2.0.4"
type = "kokoro"

[model.engine.files]
model = "model.w8.onnx"
voices = "voices.bin"
tokens = "tokens.txt"
lexicon = "lexicon.txt"

[model.make]
kind = "kokoro"
{_sources_table(speak_sources)}
[[model]]
id = "tiny-timed"
revision = 1
name = "Tiny Timed"
author = "Tiny Hex"
job = "speak"
languages = ["en"]
licence = "Apache-2.0"
sample_rate = 24000
voices = ["af", "bella"]
source = "https://example.invalid/tiny-speak"
origin = "https://example.invalid/tiny-speak/export"
changes = "Tiny timed test change."

[model.engine]
name = "sherpa-onnx"
min_version = "2.0.3"
type = "kokoro-timed"

[model.engine.files]
model = "model.w8.onnx"
voices = "voices.bin"
tokens = "tokens.txt"

[model.make]
kind = "kokoro"
{_sources_table(archive_sources)}
"""
    (root / "recipes.toml").write_text(recipes, encoding="utf-8")
    return root


@pytest.fixture
def fixture_repo(tmp_path: Path) -> Path:
    return make_fixture_repo(tmp_path / "repo")


@pytest.fixture(scope="module")
def built_template(tmp_path_factory: pytest.TempPathFactory) -> Path:
    root = make_fixture_repo(tmp_path_factory.mktemp("template") / "repo")
    result = run_tool(root, "build.py", "all")
    assert result.returncode == 0, result.stdout + result.stderr
    return root


def copy_built_repo(source: Path, target: Path) -> Path:
    shutil.copytree(source, target)
    recipes = target / "recipes.toml"
    text = recipes.read_text(encoding="utf-8")
    recipes.write_text(text.replace(source.as_uri(), target.as_uri()), encoding="utf-8")
    return target


@pytest.fixture
def built_repo(built_template: Path, tmp_path: Path) -> Path:
    return copy_built_repo(built_template, tmp_path / "repo")
