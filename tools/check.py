#!/usr/bin/env python3
"""Check models.json, recipes.toml and the model files against each other."""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import sys
import urllib.request
from pathlib import Path

from common import (
    DIST,
    GGUF_KEYS,
    MODELS,
    RAW_LIST,
    SCHEMA,
    ToolError,
    gguf_metadata,
    licence_bytes,
    licence_file_bytes,
    load_recipes,
    make_entry,
    models_bytes,
    notice_fields,
    output_names,
    recipe_meta,
    release_url,
    sha256_file,
    token_symbols,
)

GGUF_HEAD = 1 << 20


def fetch_list() -> tuple[dict, bytes]:
    url = RAW_LIST
    options = {"timeout": 60} if url.startswith(("http://", "https://")) else {}
    try:
        with urllib.request.urlopen(url, **options) as response:
            raw = response.read()
        doc = json.loads(raw.decode("utf-8"))
    except Exception as e:
        raise ToolError(f"{url}: {e}") from None
    return parse_doc(doc, url), raw


def parse_doc(doc: object, label: str) -> dict:
    if not isinstance(doc, dict) or not isinstance(doc.get("models"), list):
        raise ToolError(f"{label}: no models list.")
    if list(doc) != ["schema", "models"]:
        raise ToolError(f"{label}: top-level keys must be schema then models.")
    if type(doc.get("schema")) is not int or doc["schema"] != SCHEMA:
        raise ToolError(f"{label}: schema is {doc.get('schema')!r}, expected {SCHEMA}.")
    return doc


def fetch_model_file(
    model_id: str, name: str, url: str, keep: bool, head: int = 0
) -> tuple[int, str, bytes | None, bytes]:
    options = {"timeout": 60} if url.startswith(("http://", "https://")) else {}
    digest = hashlib.sha256()
    size = 0
    chunks = []
    prefix = bytearray()
    try:
        with urllib.request.urlopen(url, **options) as response:
            while True:
                chunk = response.read(1 << 20)
                if not chunk:
                    break
                digest.update(chunk)
                size += len(chunk)
                if keep:
                    chunks.append(chunk)
                if len(prefix) < head:
                    prefix += chunk[: head - len(prefix)]
    except Exception as e:
        raise ToolError(f"{model_id}: {name}: download from {url} failed: {e}") from None
    data = b"".join(chunks) if keep else None
    return size, digest.hexdigest(), data, bytes(prefix)


def check_gguf_fields(
    model_id: str, name: str, recipe: dict, meta: dict, errors: list[str]
) -> None:
    fields = (
        ("engine.type", "general.architecture", recipe["engine"]["type"]),
        ("languages", "general.languages", recipe["languages"]),
        ("licence", "general.license", recipe["licence"]),
    )
    for label, key, want in fields:
        got = meta[key]
        if key == "general.license" and isinstance(got, str):
            same = got.lower() == want.lower()
        else:
            same = got == want
        if not same:
            errors.append(f"{model_id}: {name}: {key} is {got!r}, recipe {label} is {want!r}.")


def check_espeak(model_id: str, path: str, seen: set[str], errors: list[str]) -> None:
    if isinstance(path, str) and "espeak" in path.lower() and path not in seen:
        seen.add(path)
        errors.append(f"{model_id}: {path}: path contains espeak.")


def check_model(
    model_id: str,
    recipe: dict,
    entry: dict,
    online: bool,
    errors: list[str],
) -> None:
    meta = recipe_meta(recipe)
    for key, want in meta.items():
        if entry.get(key) != want:
            errors.append(f"{model_id}: models.json entry differs from recipes.toml ({key}).")
    for key in ("sample_rate", "voices"):
        if key not in meta and key in entry:
            errors.append(f"{model_id}: models.json entry differs from recipes.toml ({key}).")

    engine = entry.get("engine")
    eng_files = engine.get("files") if isinstance(engine, dict) else None
    if not isinstance(eng_files, dict):
        eng_files = {}
    gguf_name = recipe["engine"]["files"].get("model")
    if (
        recipe["engine"]["name"] != "transcribe.cpp"
        or recipe["job"] != "listen"
        or not isinstance(gguf_name, str)
    ):
        gguf_name = None
    files = entry.get("files")
    if not isinstance(files, list) or not files:
        errors.append(f"{model_id}: files missing or empty in models.json.")
        files = []
    listed: dict[str, dict] = {}
    for f in files:
        if not isinstance(f, dict) or not isinstance(f.get("name"), str):
            errors.append(f"{model_id}: file entry has no name.")
            continue
        name = f["name"]
        if name in listed:
            errors.append(f"{model_id}: {name}: listed twice in models.json.")
        listed[name] = f

    expected = output_names(recipe)
    for name in expected:
        if name not in listed:
            errors.append(f"{model_id}: {name}: missing from models.json files.")
    for name in sorted(set(listed) - set(expected)):
        errors.append(f"{model_id}: {name}: not a file of the model.")

    seen_paths: set[str] = set()
    for name, f in listed.items():
        check_espeak(model_id, name, seen_paths, errors)
        want_url = release_url(model_id, recipe["revision"], name)
        if f.get("url") != want_url:
            errors.append(f"{model_id}: {name}: url is not {want_url}.")
        if not isinstance(f.get("bytes"), int) or not isinstance(f.get("sha256"), str):
            errors.append(f"{model_id}: {name}: files entry needs bytes and sha256.")
    for value in eng_files.values():
        check_espeak(model_id, str(value), seen_paths, errors)
        if not isinstance(value, str) or value not in listed:
            errors.append(f"{model_id}: engine.files: {value} is not a file of the model.")
    for source in recipe["sources"]:
        check_espeak(model_id, source["file"], seen_paths, errors)

    file_bytes = sum(f["bytes"] for f in listed.values() if isinstance(f.get("bytes"), int))
    if entry.get("bytes") != file_bytes:
        errors.append(
            f"{model_id}: bytes: models.json says {entry.get('bytes')}, files sum to {file_bytes}."
        )

    tokens_name = eng_files.get("tokens")
    lexicon_name = eng_files.get("lexicon") if isinstance(tokens_name, str) else None
    extra = recipe.get("extra_licences", {})
    needed = {"LICENSE", "NOTICE", *extra}
    for name in (tokens_name, lexicon_name):
        if isinstance(name, str):
            needed.add(name)
    contents: dict[str, bytes] = {}
    actual: dict[str, Path] = {}
    real: dict[str, tuple[int, str]] = {}
    heads: dict[str, bytes] = {}

    if online:
        for name, f in listed.items():
            url = f.get("url")
            if not isinstance(url, str):
                continue
            keep = name in needed or (isinstance(f.get("bytes"), int) and f["bytes"] < (8 << 20))
            try:
                size, digest, data, head = fetch_model_file(
                    model_id, name, url, keep, GGUF_HEAD if name == gguf_name else 0
                )
            except ToolError as e:
                errors.append(str(e))
                continue
            if name == gguf_name:
                heads[name] = head
            real[name] = (size, digest)
            if size != f.get("bytes"):
                errors.append(
                    f"{model_id}: {name}: size {size} bytes, models.json says {f.get('bytes')}."
                )
            if digest != f.get("sha256"):
                errors.append(
                    f"{model_id}: {name}: sha256 {digest}, models.json says {f.get('sha256')}."
                )
            if data is not None:
                contents[name] = data
    else:
        model_dir = DIST / model_id
        if not model_dir.is_dir():
            errors.append(f"{model_id}: dist/{model_id}: missing directory.")
        else:
            for path in sorted(model_dir.rglob("*")):
                rel = path.relative_to(model_dir).as_posix()
                check_espeak(model_id, rel, seen_paths, errors)
                if path.is_dir():
                    errors.append(f"{model_id}: {rel}: folder not named in models.json.")
                elif rel not in listed:
                    errors.append(f"{model_id}: {rel}: file not named in models.json.")
                else:
                    actual[rel] = path
        for name, f in listed.items():
            path = actual.get(name)
            if path is None:
                if model_dir.is_dir():
                    errors.append(f"{model_id}: {name}: missing from dist/{model_id}.")
                continue
            size = path.stat().st_size
            if size != f.get("bytes"):
                errors.append(
                    f"{model_id}: {name}: size {size} bytes, models.json says {f.get('bytes')}."
                )
            digest = sha256_file(path)
            if digest != f.get("sha256"):
                errors.append(
                    f"{model_id}: {name}: sha256 {digest}, models.json says {f.get('sha256')}."
                )
            real[name] = (size, digest)
            if name in needed:
                contents[name] = path.read_bytes()

    if all(name in real for name in expected):
        made = [{"name": n, "bytes": real[n][0], "sha256": real[n][1]} for n in expected]
        if json.dumps(entry) != json.dumps(make_entry(recipe, made)):
            errors.append(f"{model_id}: models.json entry is not what build.py writes.")

    try:
        wanted_licence = licence_bytes(recipe)
    except ToolError as e:
        errors.append(str(e))
    else:
        if "LICENSE" in contents and contents["LICENSE"] != wanted_licence:
            errors.append(f"{model_id}: LICENSE: differs from licences/{recipe['licence']}.txt.")
    for name, licence in extra.items():
        if name in contents:
            try:
                want = licence_file_bytes(licence)
            except ToolError as e:
                errors.append(str(e))
                continue
            if contents[name] != want:
                errors.append(f"{model_id}: {name}: differs from licences/{licence}.txt.")
    if "NOTICE" in contents:
        text = contents["NOTICE"].decode("utf-8", errors="replace")
        lines = set(text.splitlines())
        missing = [label for label, line in notice_fields(recipe).items() if line not in lines]
        if missing:
            errors.append(f"{model_id}: NOTICE: missing {', '.join(missing)}.")
    if gguf_name is not None:
        try:
            if online:
                prefix = heads.get(gguf_name)
                meta = gguf_metadata(io.BytesIO(prefix), GGUF_KEYS) if prefix is not None else None
            elif gguf_name in actual:
                with actual[gguf_name].open("rb") as f:
                    meta = gguf_metadata(f, GGUF_KEYS)
            else:
                meta = None
        except (OSError, ToolError) as e:
            errors.append(f"{model_id}: {gguf_name}: {e}")
        else:
            if meta is not None:
                check_gguf_fields(model_id, gguf_name, recipe, meta, errors)
    if isinstance(lexicon_name, str) and lexicon_name in contents and isinstance(tokens_name, str):
        tokens_text = contents.get(tokens_name, b"").decode("utf-8", errors="replace")
        symbols = token_symbols(tokens_text)
        lex_text = contents[lexicon_name].decode("utf-8", errors="replace")
        for line in lex_text.splitlines():
            parts = line.split()
            if len(parts) < 2:
                continue
            bad = next((sym for sym in parts[1:] if sym not in symbols), None)
            if bad is not None:
                errors.append(
                    f"{model_id}: {lexicon_name}: {parts[0]}: "
                    f"symbol {bad!r} is not in {tokens_name}."
                )
                break


def run_checks(
    recipes: list[dict], doc: dict, ids: list[str], online: bool, raw: bytes
) -> list[str]:
    errors: list[str] = []
    try:
        as_built = raw == models_bytes(doc)
    except UnicodeEncodeError:
        as_built = False
    if not as_built:
        label = RAW_LIST if online else str(MODELS)
        errors.append(f"{label}: bytes are not what build.py writes.")
    recipe_by = {r["id"]: r for r in recipes}
    recipe_ids = [r["id"] for r in recipes]
    entries = doc["models"]
    entry_by: dict[str, dict] = {}
    entry_ids: list[str] = []
    for entry in entries:
        if not isinstance(entry, dict) or not isinstance(entry.get("id"), str):
            errors.append("models.json: entry has no id.")
            continue
        model_id = entry["id"]
        if model_id in entry_by:
            errors.append(f"{model_id}: listed twice in models.json.")
            continue
        entry_by[model_id] = entry
        entry_ids.append(model_id)

    if ids:
        selected = list(dict.fromkeys(ids))
        for model_id in selected:
            if model_id not in recipe_by and model_id not in entry_by:
                errors.append(f"unknown model {model_id}.")
            elif model_id not in recipe_by:
                errors.append(f"{model_id}: models.json entry has no recipe in recipes.toml.")
            elif model_id not in entry_by:
                errors.append(f"{model_id}: recipes.toml has no entry in models.json.")
    else:
        selected = recipe_ids + [i for i in entry_ids if i not in recipe_by]
        for model_id in entry_ids:
            if model_id not in recipe_by:
                errors.append(f"{model_id}: models.json entry has no recipe in recipes.toml.")
        for model_id in recipe_ids:
            if model_id not in entry_by:
                errors.append(f"{model_id}: recipes.toml has no entry in models.json.")
        common_entries = [i for i in entry_ids if i in recipe_by]
        common_recipes = [i for i in recipe_ids if i in entry_by]
        if common_entries != common_recipes:
            errors.append("models.json: models are not in recipes.toml order.")

    if not online and DIST.exists():
        for path in sorted(DIST.iterdir()):
            if path.name not in entry_by:
                errors.append(f"dist/{path.name}: not a model in models.json.")
            elif not path.is_dir():
                errors.append(f"dist/{path.name}: not a directory.")

    for model_id in selected:
        recipe = recipe_by.get(model_id)
        entry = entry_by.get(model_id)
        if recipe is None or entry is None:
            continue
        check_model(model_id, recipe, entry, online, errors)
    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check models.json, recipes.toml and model files.")
    parser.add_argument("models", nargs="*", help="model ids to check (default: all)")
    parser.add_argument("--online", action="store_true", help="check the published list and files")
    args = parser.parse_args(argv)
    try:
        recipes = load_recipes()
        if args.online:
            doc, raw = fetch_list()
        else:
            raw = MODELS.read_bytes()
            doc = parse_doc(json.loads(raw.decode("utf-8")), str(MODELS))
    except ToolError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    except (OSError, UnicodeDecodeError, json.JSONDecodeError) as e:
        print(f"error: {MODELS}: {e}", file=sys.stderr)
        return 1
    errors = run_checks(recipes, doc, args.models, args.online, raw)
    if errors:
        for error in errors:
            print(f"error: {error}", file=sys.stderr)
        return 1
    count = len(dict.fromkeys(args.models)) if args.models else len(doc["models"])
    print(f"checked {count} model(s).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
