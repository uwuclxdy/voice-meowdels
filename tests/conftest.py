"""Tiny made-up model sources and helpers for the tool tests."""

from __future__ import annotations

import hashlib
import shutil
import struct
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


def _copy_sources_table(sources: list[tuple[str, str, str, str]]) -> str:
    return "".join(
        f'\n[[model.sources]]\nfile = "{name}"\nto = "{to}"\nurl = "{url}"\nsha256 = "{digest}"\n'
        for name, to, url, digest in sources
    )


GGUF_SCALARS = {
    0: "B",
    1: "b",
    2: "H",
    3: "h",
    4: "I",
    5: "i",
    6: "f",
    7: "?",
    10: "Q",
    11: "q",
    12: "d",
}


def _gguf_string(text: str) -> bytes:
    data = text.encode("utf-8")
    return struct.pack("<Q", len(data)) + data


def _gguf_value(kind: int, value: object) -> bytes:
    if kind == 8:
        return _gguf_string(str(value))
    if kind == 9:
        element, items = value  # type: ignore[misc]
        return struct.pack("<IQ", element, len(items)) + b"".join(
            _gguf_value(element, item) for item in items
        )
    return struct.pack("<" + GGUF_SCALARS[kind], value)


def tiny_gguf_model(
    path: Path,
    architecture: str,
    languages: list[str] | None,
    licence: str,
    skip: bool = False,
) -> None:
    entries: list[tuple[str, int, object]] = [("general.name", 8, "Tiny")]
    if skip:
        entries.append(("tiny.flag", 7, True))
    entries += [
        ("general.architecture", 8, architecture),
        ("general.license", 8, licence),
    ]
    if languages is not None:
        entries.append(("general.languages", 9, (8, languages)))
    if skip:
        entries += [
            ("tiny.count", 4, 7),
            ("tiny.words", 9, (4, [1, 2, 3])),
        ]
    header = struct.pack("<4sIQQ", b"GGUF", 3, 0, len(entries))
    body = b"".join(
        _gguf_string(key) + struct.pack("<I", kind) + _gguf_value(kind, value)
        for key, kind, value in entries
    )
    path.write_bytes(header + body)


def make_copy_repo(root: Path) -> Path:
    tools = root / "tools"
    tools.mkdir(parents=True)
    for name in TOOL_FILES:
        shutil.copyfile(REPO / "tools" / name, tools / name)
    licences = root / "licences"
    licences.mkdir()
    for name in ("CC-BY-4.0.txt", "Apache-2.0.txt", "MIT-Silero.txt"):
        shutil.copyfile(REPO / "licences" / name, licences / name)
    src = root / "src"
    src.mkdir()
    tiny_gguf_model(src / "nano-Q4.gguf", "cohere_v2", ["en", "fr", "de"], "apache-2.0", skip=True)
    tiny_gguf_model(src / "ultra-Q4.gguf", "parakeet", ["en", "de", "sl"], "cc-by-4.0")
    tiny_gguf_model(src / "vad-F32.gguf", "silero_vad", [], "mit")

    def sources(model_file: str) -> str:
        return _copy_sources_table(
            [
                (
                    model_file,
                    "model.gguf",
                    (src / model_file).as_uri(),
                    sha256(src / model_file),
                ),
                (
                    "vad-F32.gguf",
                    "speech-finder.gguf",
                    (src / "vad-F32.gguf").as_uri(),
                    sha256(src / "vad-F32.gguf"),
                ),
            ]
        )

    recipes = f"""# Copy test recipes.
[[model]]
id = "tiny-nano"
revision = 1
name = "Tiny Nano"
author = "Tiny Cohere"
job = "listen"
languages = ["en", "fr", "de"]
licence = "Apache-2.0"
source = "https://example.invalid/tiny-nano"
origin = "https://example.invalid/tiny-nano/gguf"
changes = "4-bit test file; shipped as it is."
extra_licences = {{ "LICENSE-Silero" = "MIT-Silero" }}

[model.engine]
name = "transcribe.cpp"
min_version = "0.6.0"
type = "cohere_v2"
files = {{ model = "model.gguf", speech_finder = "speech-finder.gguf" }}

[model.make]
kind = "copy"
{sources("nano-Q4.gguf")}
[[model]]
id = "tiny-ultra"
revision = 1
name = "Tiny Ultra"
author = "Tiny Moondream"
job = "listen"
languages = ["en", "de", "sl"]
licence = "CC-BY-4.0"
source = "https://example.invalid/tiny-ultra"
origin = "https://example.invalid/tiny-ultra/gguf"
changes = "4-bit test file; shipped as it is."
extra_licences = {{ "LICENSE-Silero" = "MIT-Silero" }}

[model.engine]
name = "transcribe.cpp"
min_version = "0.6.0"
type = "parakeet"
files = {{ model = "model.gguf", speech_finder = "speech-finder.gguf" }}

[model.make]
kind = "copy"
{sources("ultra-Q4.gguf")}
"""
    (root / "recipes.toml").write_text(recipes, encoding="utf-8")
    return root


def make_words_repo(root: Path) -> Path:
    tools = root / "tools"
    tools.mkdir(parents=True)
    for name in TOOL_FILES:
        shutil.copyfile(REPO / "tools" / name, tools / name)
    licences = root / "licences"
    licences.mkdir()
    for name in ("BSD-2-Clause-CMUDict.txt", "SCOWL.txt"):
        shutil.copyfile(REPO / "licences" / name, licences / name)
    src = root / "src"
    src.mkdir()
    files = {
        "lexicon.bin": b"lexicon bytes\x00\x01",
        "g2p.bin": b"g2p bytes\x00\x02",
        "names.tsv": b"# names\ntestname\n",
        "shapes.txt": b"b br\n",
    }
    for name, data in files.items():
        (src / name).write_bytes(data)
    sources = _copy_sources_table(
        [(name, name, (src / name).as_uri(), sha256(src / name)) for name in files]
    )
    recipes = f"""# Words test recipe.
[[model]]
id = "tiny-words"
revision = 1
name = "Tiny Words"
author = "Tiny Author"
job = "words"
languages = ["en"]
licence = "BSD-2-Clause-CMUDict"
source = "https://example.invalid/tiny-words"
origin = "https://example.invalid/tiny-words/tree"
changes = "The package's own word files; shipped unchanged."
extra_licences = {{ "LICENSE-SCOWL" = "SCOWL" }}

[model.engine]
name = "tts_meowdels"
min_version = "0.1.0"
type = "english-words"
files = {{ lexicon = "lexicon.bin", g2p = "g2p.bin", names = "names.tsv", shapes = "shapes.txt" }}

[model.make]
kind = "copy"
{sources}"""
    (root / "recipes.toml").write_text(recipes, encoding="utf-8")
    return root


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


@pytest.fixture(scope="module")
def built_copy_template(tmp_path_factory: pytest.TempPathFactory) -> Path:
    root = make_copy_repo(tmp_path_factory.mktemp("copy-template") / "repo")
    result = run_tool(root, "build.py", "all")
    assert result.returncode == 0, result.stdout + result.stderr
    return root


@pytest.fixture
def built_copy_repo(built_copy_template: Path, tmp_path: Path) -> Path:
    return copy_built_repo(built_copy_template, tmp_path / "repo")


@pytest.fixture(scope="module")
def built_words_template(tmp_path_factory: pytest.TempPathFactory) -> Path:
    root = make_words_repo(tmp_path_factory.mktemp("words-template") / "repo")
    result = run_tool(root, "build.py", "all")
    assert result.returncode == 0, result.stdout + result.stderr
    return root


@pytest.fixture
def built_words_repo(built_words_template: Path, tmp_path: Path) -> Path:
    return copy_built_repo(built_words_template, tmp_path / "repo")
