#!/usr/bin/env python3
"""Download pinned sources, make the requested models, write dist/ and models.json."""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
from pathlib import Path

from common import (
    CACHE,
    DIST,
    MODELS,
    SCHEMA,
    TOOLS,
    ToolError,
    acquire_lock,
    licence_bytes,
    licence_file_bytes,
    load_models,
    load_recipes,
    make_entry,
    notice_text,
    output_names,
    sha256_file,
    write_models,
)


def fetch_source(cache: Path, model_id: str, source: dict) -> Path:
    name, url, want = source["file"], source["url"], source["sha256"]
    if "/" in name or "\\" in name or name in ("", ".", ".."):
        raise ToolError(f"{model_id}: bad source file name {name!r}.")
    path = cache / name
    if path.is_file() and sha256_file(path) == want:
        print(f"{model_id}: using cached {name}", flush=True)
        return path
    part = cache / (name + ".part")
    print(f"{model_id}: downloading {name} from {url}", flush=True)
    digest = hashlib.sha256()
    got = 0
    report = 100 << 20
    options = {"timeout": 60} if url.startswith(("http://", "https://")) else {}
    try:
        with urllib.request.urlopen(url, **options) as response, open(part, "wb") as out:
            while True:
                chunk = response.read(1 << 20)
                if not chunk:
                    break
                out.write(chunk)
                digest.update(chunk)
                got += len(chunk)
                if got >= report:
                    print(f"{model_id}: {name}: {got >> 20} MiB", flush=True)
                    report += 100 << 20
    except Exception as e:
        part.unlink(missing_ok=True)
        raise ToolError(f"{model_id}: {name}: download from {url} failed: {e}") from None
    actual = digest.hexdigest()
    if actual != want:
        part.unlink(missing_ok=True)
        raise ToolError(f"{model_id}: {name}: sha256 {actual}, expected {want}.")
    os.replace(part, path)
    return path


def run_tool(model_id: str, script: str, args: list[str]) -> None:
    command = [sys.executable, "-I", str(TOOLS / script), *args]
    result = subprocess.run(command, check=False)
    if result.returncode != 0:
        raise ToolError(f"{model_id}: {script} failed (exit {result.returncode}).")


def build_parakeet(recipe: dict, cache: Path, out: Path) -> None:
    run_tool(recipe["id"], "shrink_parakeet.py", [str(cache), str(out)])


def build_copy(recipe: dict, cache: Path, out: Path) -> None:
    for source in recipe["sources"]:
        shutil.copyfile(cache / source["file"], out / source["to"])


def check_kokoro_metadata(recipe: dict, path: Path) -> None:
    import onnx

    model_id = recipe["id"]
    try:
        model = onnx.load(str(path), load_external_data=False)
    except Exception as e:
        raise ToolError(f"{model_id}: {path.name}: {e}") from None
    meta = {p.key: p.value for p in model.metadata_props}
    names = [v for v in meta.get("speaker_names", "").split(",") if v]
    if names != recipe["voices"]:
        raise ToolError(f"{model_id}: voices differ from the model's speaker_names {names}.")
    sample_rate = meta.get("sample_rate", "")
    if sample_rate != str(recipe["sample_rate"]):
        raise ToolError(f"{model_id}: sample_rate {recipe['sample_rate']} != model {sample_rate}.")


def build_kokoro(recipe: dict, cache: Path, out: Path, work: Path) -> None:
    model_id = recipe["id"]
    plain = recipe["engine"]["type"] == "kokoro"
    archives = [s for s in recipe["sources"] if s["file"].endswith(".tar.bz2")]
    if len(archives) != 1:
        raise ToolError(f"{model_id}: recipe needs exactly one .tar.bz2 source.")
    archive = cache / archives[0]["file"]
    top = archive.name[: -len(".tar.bz2")]
    unpacked = work / "unpacked"
    unpacked.mkdir(parents=True, exist_ok=True)
    wanted = {f"{top}/{name}" for name in ("model.onnx", "tokens.txt", "voices.bin")}
    found = set()
    try:
        with tarfile.open(archive, "r:bz2") as tar:
            for member in tar:
                if member.name in wanted and member.isfile():
                    tar.extract(member, path=unpacked, filter="data")
                    found.add(member.name)
    except (OSError, tarfile.TarError) as e:
        raise ToolError(f"{model_id}: {archive.name}: {e}.") from None
    missing = sorted(wanted - found)
    if missing:
        raise ToolError(f"{model_id}: {archive.name}: missing {', '.join(missing)}.")
    source_dir = unpacked / top
    check_kokoro_metadata(recipe, source_dir / "model.onnx")
    args = ["--plain"] if plain else []
    args += [str(source_dir / "model.onnx"), str(out / "model.w8.onnx")]
    run_tool(model_id, "shrink_kokoro.py", args)
    for name in ("tokens.txt", "voices.bin"):
        shutil.copyfile(source_dir / name, out / name)
    if plain:
        cmudict = cache / "cmudict.dict"
        if not cmudict.is_file():
            raise ToolError(f"{model_id}: no cmudict.dict source for the lexicon.")
        run_tool(model_id, "make_lexicon.py", [str(cmudict), str(out / "lexicon.txt")])


def add_legal(recipe: dict, out: Path) -> None:
    (out / "LICENSE").write_bytes(licence_bytes(recipe))
    for name, licence in recipe.get("extra_licences", {}).items():
        (out / name).write_bytes(licence_file_bytes(licence))
    (out / "NOTICE").write_text(notice_text(recipe), encoding="utf-8")


def build_one(recipe: dict, cache: Path, out: Path, work: Path) -> dict:
    model_id = recipe["id"]
    out.mkdir(parents=True, exist_ok=True)
    work.mkdir(parents=True, exist_ok=True)
    kind = recipe["make"]["kind"]
    if kind == "parakeet":
        build_parakeet(recipe, cache, out)
    elif kind == "copy":
        build_copy(recipe, cache, out)
    else:
        build_kokoro(recipe, cache, out, work)
    add_legal(recipe, out)
    expected = sorted(output_names(recipe))
    actual = sorted(p.name for p in out.iterdir())
    if actual != expected or any(not (out / name).is_file() for name in actual):
        missing = sorted(set(expected) - set(actual))
        extra = sorted(set(actual) - set(expected))
        detail = []
        if missing:
            detail.append(f"missing {', '.join(missing)}")
        if extra:
            detail.append(f"unexpected {', '.join(extra)}")
        raise ToolError(f"{model_id}: made files do not match engine.files ({'; '.join(detail)}).")
    files = [
        {"name": name, "bytes": (out / name).stat().st_size, "sha256": sha256_file(out / name)}
        for name in output_names(recipe)
    ]
    return make_entry(recipe, files)


def check_revision(recipe: dict, entry: dict, old: dict | None, unpublished: bool) -> None:
    if old is None:
        return
    old_rev = old.get("revision")
    if isinstance(old_rev, int) and recipe["revision"] < old_rev:
        raise ToolError(
            f"{recipe['id']}: revision {recipe['revision']} is lower than models.json's {old_rev}."
        )
    if old_rev != recipe["revision"] or unpublished:
        return
    old_files = {
        f.get("name"): (f.get("bytes"), f.get("sha256"))
        for f in old.get("files", [])
        if isinstance(f, dict)
    }
    new_files = {f["name"]: (f["bytes"], f["sha256"]) for f in entry["files"]}
    if old_files != new_files:
        raise ToolError(
            f"{recipe['id']}: built bytes differ from models.json for revision "
            f"{recipe['revision']}; raise revision in recipes.toml (or pass --unpublished "
            "for an unreleased revision)."
        )


def remove_path(path: Path) -> None:
    if path.is_dir() and not path.is_symlink():
        shutil.rmtree(path)
    elif path.exists() or path.is_symlink():
        path.unlink()


def dist_matches_entry(model_id: str, entry: dict) -> bool:
    target = DIST / model_id
    files = entry.get("files")
    if not target.is_dir() or not isinstance(files, list):
        return False
    listed: dict[str, tuple[Path, object]] = {}
    for item in files:
        if not isinstance(item, dict) or not isinstance(item.get("name"), str):
            return False
        name = item["name"]
        path = target / name
        if not path.is_file() or path.stat().st_size != item.get("bytes"):
            return False
        listed[name] = (path, item.get("sha256"))
    if {p.name for p in target.iterdir()} != set(listed):
        return False
    return all(
        isinstance(digest, str) and sha256_file(path) == digest for path, digest in listed.values()
    )


def recover_backups() -> None:
    if not CACHE.is_dir():
        return
    backups = sorted(p for p in CACHE.glob("backup-*") if p.is_dir())
    if not backups:
        return
    try:
        old_doc = load_models() if MODELS.exists() else None
    except ToolError:
        old_doc = None
    by_id = {}
    if old_doc:
        by_id = {e.get("id"): e for e in old_doc.get("models", []) if isinstance(e, dict)}
    DIST.mkdir(exist_ok=True)
    for backup in backups:
        model_id = backup.name[len("backup-") :]
        if not model_id:
            continue
        entry = by_id.get(model_id)
        if old_doc is not None and (entry is None or dist_matches_entry(model_id, entry)):
            remove_path(backup)
            continue
        target = DIST / model_id
        if target.exists() or target.is_symlink():
            remove_path(target)
        os.replace(backup, target)


def commit(ids: list[str], dropped: list[str], tmp: Path, doc: dict) -> None:
    DIST.mkdir(exist_ok=True)
    old_models = MODELS.read_bytes() if MODELS.exists() else None
    backups: list[tuple[Path, Path]] = []
    placed: list[Path] = []
    try:
        for model_id in [*ids, *dropped]:
            target = DIST / model_id
            backup = CACHE / f"backup-{model_id}"
            if target.exists() or target.is_symlink():
                os.replace(target, backup)
                backups.append((target, backup))
            if model_id not in dropped:
                os.replace(tmp / model_id, target)
                placed.append(target)
        write_models(doc)
    except BaseException:
        for target in placed:
            if target.exists() or target.is_symlink():
                os.replace(target, tmp / f"failed-{target.name}")
        for target, backup in reversed(backups):
            if not target.exists() and not target.is_symlink() and backup.exists():
                os.replace(backup, target)
        if old_models is not None:
            fd, name = tempfile.mkstemp(dir=MODELS.parent, prefix=".models.json.")
            with os.fdopen(fd, "wb") as f:
                f.write(old_models)
            os.replace(name, MODELS)
        elif MODELS.exists():
            MODELS.unlink()
        raise
    for _, backup in backups:
        with contextlib.suppress(OSError):
            remove_path(backup)


def merge_models(recipes: list[dict], built: dict[str, dict], old_doc: dict | None) -> dict:
    old_models = old_doc.get("models", []) if old_doc else []
    existing = {e.get("id"): e for e in old_models if isinstance(e, dict)}
    models = []
    for recipe in recipes:
        model_id = recipe["id"]
        if model_id in built:
            models.append(built[model_id])
        elif model_id in existing:
            models.append(existing[model_id])
    return {"schema": SCHEMA, "models": models}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Make models and write dist/ and models.json.")
    parser.add_argument("models", nargs="+", help="model ids, or all")
    parser.add_argument(
        "--unpublished", action="store_true", help="allow other bytes for an unreleased revision"
    )
    args = parser.parse_args(argv)
    if "all" in args.models and args.models != ["all"]:
        parser.error("give all alone or model ids")
    try:
        recipes = load_recipes()
        by_id = {r["id"]: r for r in recipes}
        if args.models == ["all"]:
            ids = [r["id"] for r in recipes]
        else:
            for model_id in args.models:
                if model_id not in by_id:
                    raise ToolError(f"unknown model {model_id}.")
            wanted = set(args.models)
            ids = [r["id"] for r in recipes if r["id"] in wanted]
    except ToolError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    try:
        lock = acquire_lock()
    except ToolError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    tmp = None
    current = None
    try:
        recover_backups()
        for stale in CACHE.glob("build-*"):
            if stale.is_dir():
                shutil.rmtree(stale, ignore_errors=True)
        tmp = Path(tempfile.mkdtemp(dir=CACHE, prefix="build-"))
        built: dict[str, dict] = {}
        for model_id in ids:
            current = model_id
            recipe = by_id[model_id]
            cache = CACHE / model_id
            cache.mkdir(parents=True, exist_ok=True)
            for source in recipe["sources"]:
                fetch_source(cache, model_id, source)
            out = tmp / "out" / model_id
            work = tmp / "work" / model_id
            built[model_id] = build_one(recipe, cache, out, work)
        current = None
        old_doc = load_models() if MODELS.exists() else None
        existing = {}
        if old_doc:
            existing = {e.get("id"): e for e in old_doc.get("models", []) if isinstance(e, dict)}
        for model_id in ids:
            check_revision(
                by_id[model_id], built[model_id], existing.get(model_id), args.unpublished
            )
        doc = merge_models(recipes, built, old_doc)
        recipe_ids = {r["id"] for r in recipes}
        dropped = [
            e["id"]
            for e in (old_doc.get("models", []) if old_doc else [])
            if isinstance(e, dict) and isinstance(e.get("id"), str) and e["id"] not in recipe_ids
        ]
        built_dir = tmp / "built"
        built_dir.mkdir()
        for model_id in ids:
            os.replace(tmp / "out" / model_id, built_dir / model_id)
        commit(ids, dropped, built_dir, doc)
        print(f"built {', '.join(ids)}", flush=True)
        return 0
    except ToolError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        where = f"{current}: " if current else ""
        print(f"error: {where}interrupted.", file=sys.stderr)
        return 1
    finally:
        if tmp is not None:
            shutil.rmtree(tmp, ignore_errors=True)
        lock.close()


if __name__ == "__main__":
    sys.exit(main())
