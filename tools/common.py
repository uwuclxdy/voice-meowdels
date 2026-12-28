"""Shared helpers for the voice-meowdels tools."""

from __future__ import annotations

import contextlib
import fcntl
import hashlib
import json
import os
import re
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLS = ROOT / "tools"
RECIPES = ROOT / "recipes.toml"
MODELS = ROOT / "models.json"
DIST = ROOT / "dist"
CACHE = ROOT / ".cache"
LICENCES = ROOT / "licences"
RELEASES = "https://github.com/uwuclxdy/voice-meowdels/releases/download"
PAGES = "https://github.com/uwuclxdy/voice-meowdels/blob/mommy/models"
RAW_LIST = "https://raw.githubusercontent.com/uwuclxdy/voice-meowdels/mommy/models.json"
SCHEMA = 1
ENGINE_FILES = {
    "nemo_transducer": {"encoder", "decoder", "joiner", "tokens"},
    "kokoro": {"model", "voices", "tokens", "lexicon"},
    "kokoro-timed": {"model", "voices", "tokens"},
}
ID_RE = re.compile(r"[a-z0-9.-]+")


class ToolError(Exception):
    pass


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def acquire_lock(name: str = "build.py") -> object:
    CACHE.mkdir(exist_ok=True)
    lock = open(CACHE / "build.lock", "a+")  # noqa: SIM115 - held for the whole run
    try:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        lock.close()
        raise ToolError(f"another {name} is running.") from None
    return lock


def _good_id(value: object) -> bool:
    return (
        isinstance(value, str) and ID_RE.fullmatch(value) is not None and value not in (".", "..")
    )


def _strings(value: object) -> bool:
    return isinstance(value, list) and bool(value) and all(isinstance(v, str) and v for v in value)


def _plain(value: str) -> bool:
    return bool(value) and "/" not in value and "\\" not in value


def validate_recipe(recipe: dict) -> None:
    if not isinstance(recipe, dict):
        raise ToolError(f"{RECIPES}: a model must be a table")
    rid = recipe.get("id", "?")
    required = "id revision name author job languages licence source origin changes engine make"
    required += " sources"
    for key in required.split():
        if key not in recipe:
            raise ToolError(f"{RECIPES}: {rid}: missing {key}")
    if not _good_id(recipe["id"]):
        raise ToolError(f"{RECIPES}: bad id {recipe['id']!r}")
    for key in ("name", "author", "source", "origin", "changes", "licence"):
        if not isinstance(recipe[key], str) or not recipe[key]:
            raise ToolError(f"{RECIPES}: {rid}: {key} must be a non-empty string")
    if "page" in recipe and (not isinstance(recipe["page"], str) or not recipe["page"]):
        raise ToolError(f"{RECIPES}: {rid}: page must be a non-empty string")
    if type(recipe["revision"]) is not int or recipe["revision"] < 1:
        raise ToolError(f"{RECIPES}: {rid}: revision must be a positive integer")
    if recipe["job"] not in ("listen", "speak"):
        raise ToolError(f"{RECIPES}: {rid}: unknown job {recipe['job']!r}")
    if not _strings(recipe["languages"]):
        raise ToolError(f"{RECIPES}: {rid}: languages must be a non-empty list of strings")
    if recipe["job"] == "speak":
        if type(recipe.get("sample_rate")) is not int or recipe["sample_rate"] < 1:
            raise ToolError(f"{RECIPES}: {rid}: speak model needs sample_rate")
        if not _strings(recipe.get("voices")):
            raise ToolError(f"{RECIPES}: {rid}: speak model needs voices")
    elif "sample_rate" in recipe or "voices" in recipe:
        raise ToolError(f"{RECIPES}: {rid}: only a speak model has sample_rate and voices")
    engine = recipe["engine"]
    if not isinstance(engine, dict):
        raise ToolError(f"{RECIPES}: {rid}: engine must be a table")
    for key in ("name", "min_version", "type", "files"):
        if key not in engine:
            raise ToolError(f"{RECIPES}: {rid}: engine missing {key}")
    for key in ("name", "min_version", "type"):
        if not isinstance(engine[key], str) or not engine[key]:
            raise ToolError(f"{RECIPES}: {rid}: engine.{key} must be a non-empty string")
    keys = ENGINE_FILES.get(engine["type"])
    if keys is None:
        raise ToolError(f"{RECIPES}: {rid}: unknown engine.type {engine['type']!r}")
    files = engine["files"]
    if not isinstance(files, dict) or not all(isinstance(v, str) and v for v in files.values()):
        raise ToolError(f"{RECIPES}: {rid}: engine.files must map names to file names")
    if set(files) != keys:
        raise ToolError(
            f"{RECIPES}: {rid}: engine.files for {engine['type']} must have keys {sorted(keys)}"
        )
    extra = recipe.get("extra_licences", {})
    if not isinstance(extra, dict) or not all(
        isinstance(k, str)
        and _plain(k)
        and k not in ("LICENSE", "NOTICE", ".", "..")
        and isinstance(v, str)
        and _plain(v)
        for k, v in extra.items()
    ):
        raise ToolError(f"{RECIPES}: {rid}: extra_licences must map names to licence names")
    if set(extra) & set(files.values()):
        raise ToolError(f"{RECIPES}: {rid}: extra_licences clashes with engine.files")
    if not isinstance(recipe["sources"], list) or not recipe["sources"]:
        raise ToolError(f"{RECIPES}: {rid}: missing sources")
    for source in recipe["sources"]:
        if not isinstance(source, dict):
            raise ToolError(f"{RECIPES}: {rid}: source must be a table")
        for key in ("file", "url", "sha256"):
            if key not in source or not isinstance(source[key], str) or not source[key]:
                raise ToolError(f"{RECIPES}: {rid}: source missing {key}")
    make = recipe["make"]
    if not isinstance(make, dict):
        raise ToolError(f"{RECIPES}: {rid}: make must be a table")
    if make.get("kind") not in ("parakeet", "kokoro"):
        raise ToolError(f"{RECIPES}: {rid}: unknown make kind {make.get('kind')!r}")
    if set(make) != {"kind"}:
        raise ToolError(f"{RECIPES}: {rid}: make takes no options besides kind")


def load_recipes() -> list[dict]:
    path = RECIPES
    try:
        with open(path, "rb") as f:
            doc = tomllib.load(f)
    except (OSError, tomllib.TOMLDecodeError) as e:
        raise ToolError(f"{path}: {e}") from None
    recipes = doc.get("model")
    if not isinstance(recipes, list) or not recipes:
        raise ToolError(f"{path}: no [[model]] entries")
    seen = set()
    for recipe in recipes:
        validate_recipe(recipe)
        if recipe["id"] in seen:
            raise ToolError(f"{path}: duplicate id {recipe['id']}")
        seen.add(recipe["id"])
    return recipes


def load_models() -> dict:
    path = MODELS
    try:
        doc = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as e:
        raise ToolError(f"{path}: {e}") from None
    if not isinstance(doc, dict) or not isinstance(doc.get("models"), list):
        raise ToolError(f"{path}: no models list")
    if doc.get("schema") != SCHEMA:
        raise ToolError(f"{path}: schema is {doc.get('schema')!r}, expected {SCHEMA}")
    return doc


def page_url(recipe: dict) -> str:
    page = recipe.get("page", f"{recipe['id']}.md")
    return f"{PAGES}/{page}"


def release_url(model_id: str, revision: int, name: str) -> str:
    return f"{RELEASES}/{model_id}-r{revision}/{name}"


def voices_of(recipe: dict) -> list[dict]:
    return [{"id": i, "name": name} for i, name in enumerate(recipe["voices"])]


def recipe_meta(recipe: dict) -> dict:
    meta = {
        key: recipe[key]
        for key in (
            "id",
            "revision",
            "name",
            "author",
            "job",
            "languages",
            "licence",
        )
    }
    meta["page"] = page_url(recipe)
    if recipe["job"] == "speak":
        meta["sample_rate"] = recipe["sample_rate"]
        meta["voices"] = voices_of(recipe)
    meta["engine"] = recipe["engine"]
    return meta


def make_entry(recipe: dict, files: list[dict]) -> dict:
    entry = {
        key: recipe[key]
        for key in (
            "id",
            "revision",
            "name",
            "author",
            "job",
            "languages",
            "licence",
        )
    }
    entry["page"] = page_url(recipe)
    entry["bytes"] = sum(f["bytes"] for f in files)
    if recipe["job"] == "speak":
        entry["sample_rate"] = recipe["sample_rate"]
        entry["voices"] = voices_of(recipe)
    entry["engine"] = recipe["engine"]
    entry["files"] = [
        {
            "name": f["name"],
            "bytes": f["bytes"],
            "sha256": f["sha256"],
            "url": release_url(recipe["id"], recipe["revision"], f["name"]),
        }
        for f in files
    ]
    return entry


def output_names(recipe: dict) -> list[str]:
    extra = list(recipe.get("extra_licences", {}))
    return [*recipe["engine"]["files"].values(), "LICENSE", *extra, "NOTICE"]


def notice_text(recipe: dict) -> str:
    return (
        f"{recipe['name']}\n"
        f"Author: {recipe['author']}\n"
        f"Source: {recipe['source']}\n"
        f"Made from: {recipe['origin']}\n"
        f"Licence: {recipe['licence']}\n"
        f"Changes: {recipe['changes']}\n"
    )


def notice_fields(recipe: dict) -> dict[str, str]:
    return {
        "name": recipe["name"],
        "author": f"Author: {recipe['author']}",
        "source": f"Source: {recipe['source']}",
        "made from": f"Made from: {recipe['origin']}",
        "licence": f"Licence: {recipe['licence']}",
        "changes": f"Changes: {recipe['changes']}",
    }


def licence_file_bytes(name: str) -> bytes:
    path = LICENCES / f"{name}.txt"
    try:
        return path.read_bytes()
    except OSError as e:
        raise ToolError(f"{path}: {e}") from None


def licence_bytes(recipe: dict) -> bytes:
    return licence_file_bytes(recipe["licence"])


def models_bytes(doc: dict) -> bytes:
    return (json.dumps(doc, ensure_ascii=False, indent=2) + "\n").encode("utf-8")


def write_models(doc: dict) -> None:
    path = MODELS
    data = models_bytes(doc)
    fd, tmp = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(fd, "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.chmod(tmp, 0o644)
        os.replace(tmp, path)
    except BaseException:
        with contextlib.suppress(OSError):
            os.unlink(tmp)
        raise


def token_symbols(text: str) -> set[str]:
    symbols = set()
    for line in text.splitlines():
        fields = line.split()
        if len(fields) == 1:
            symbols.add(" ")
        elif len(fields) >= 2:
            symbols.add(fields[0])
    return symbols
