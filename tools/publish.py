#!/usr/bin/env python3
"""Print, or publish, the GitHub release for one model."""

from __future__ import annotations

import argparse
import json
import signal
import subprocess
import sys
from pathlib import Path

from common import (
    DIST,
    ROOT,
    TOOLS,
    ToolError,
    acquire_lock,
    load_models,
    load_recipes,
    output_names,
)

REPO = "uwuclxdy/voice-meowdels"
STOP_SIGNALS = (signal.SIGHUP, signal.SIGINT, signal.SIGTERM)
stops: list[int] = []
running: list[subprocess.Popen] = []


class Stopped(Exception):
    pass


def stop(signum: int, frame: object) -> None:
    # Raising here could cut a cleanup short, or hang subprocess: run() raises instead.
    stops.append(signum)
    for process in running:
        process.kill()


def run(
    command: list[str], *, text: bool = True, detached: bool = False
) -> subprocess.CompletedProcess:
    if stops:
        raise Stopped
    options = {"cwd": str(ROOT), "stdout": subprocess.PIPE, "stderr": subprocess.PIPE, "text": text}
    try:
        with subprocess.Popen(command, start_new_session=detached, **options) as process:
            if not detached:
                running.append(process)
                if stops:
                    process.kill()
            out, err = process.communicate()
    except OSError as e:
        raise ToolError(f"{command[0]}: {e.strerror or e}.") from None
    finally:
        running.clear()
    if stops and not detached:
        raise Stopped
    return subprocess.CompletedProcess(command, process.returncode, out, err)


def gh(args: list[str]) -> subprocess.CompletedProcess:
    # A request that changes a release runs to its end, out of Ctrl-C's reach.
    return run(["gh", *args], detached="--method" in args and "--input" not in args)


def detail(result: subprocess.CompletedProcess) -> str:
    lines = [line for line in (result.stderr or result.stdout or "").strip().splitlines() if line]
    return lines[-1] if lines else f"exit {result.returncode}"


def gh_ok(args: list[str], action: str) -> subprocess.CompletedProcess:
    result = gh(args)
    if result.returncode != 0:
        raise ToolError(f"{action}: {detail(result)}")
    return result


def gh_json(args: list[str], action: str) -> object:
    result = gh_ok(args, action)
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError:
        raise ToolError(f"{action}: gh returned invalid JSON.") from None


def list_releases() -> list[dict]:
    releases, page = [], 1
    while True:
        endpoint = f"repos/{REPO}/releases?per_page=100&page={page}"
        data = gh_json(["api", endpoint], "reading releases")
        if not isinstance(data, list):
            raise ToolError("reading releases: gh returned no list.")
        releases += [r for r in data if isinstance(r, dict)]
        if len(data) < 100:
            return releases
        page += 1


def tag_refs(tag: str) -> dict[str, str]:
    data = gh_json(["api", f"repos/{REPO}/git/matching-refs/tags/{tag}"], "reading tags")
    if not isinstance(data, list):
        raise ToolError("reading tags: gh returned no list.")
    return {r["ref"]: r["object"]["sha"] for r in data if isinstance(r, dict)}


def fetch_origin() -> None:
    result = run(["git", "fetch", "origin"])
    if result.returncode != 0:
        raise ToolError(f"git fetch origin failed: {detail(result)}")


def check_repo_state() -> None:
    tracked = run(["git", "ls-files", "--error-unmatch", "--", "recipes.toml"])
    if tracked.returncode != 0:
        raise ToolError("recipes.toml: untracked in git.")
    pushed = run(["git", "show", "origin/mommy:recipes.toml"], text=False)
    if pushed.returncode != 0:
        raise ToolError("recipes.toml: cannot read origin/mommy.")
    if pushed.stdout != (ROOT / "recipes.toml").read_bytes():
        raise ToolError("recipes.toml: differs from origin/mommy; commit and push it first.")


def origin_commit() -> str:
    commit = run(["git", "rev-parse", "--verify", "origin/mommy"])
    if commit.returncode != 0:
        raise ToolError("cannot read origin/mommy.")
    return commit.stdout.strip()


def check_model(model_id: str) -> None:
    result = run([sys.executable, str(TOOLS / "check.py"), model_id])
    if result.returncode != 0:
        lines = [line for line in (result.stderr or result.stdout or "").splitlines() if line]
        message = lines[-1] if lines else f"exit {result.returncode}"
        raise ToolError(f"{model_id}: check.py failed: {message}")


def rollback(release_id: int, tag: str) -> list[str]:
    delete_cmd = f"gh api --method DELETE repos/{REPO}/releases/{release_id}"
    result = gh(["api", f"repos/{REPO}/releases/{release_id}"])
    if result.returncode != 0:
        message = detail(result)
        if "not found" not in message.lower():
            return [f"could not check release {release_id} ({message}); delete with: {delete_cmd}"]
        return [f"release {release_id} not found; if it is still there, delete with: {delete_cmd}"]
    try:
        release = json.loads(result.stdout)
    except json.JSONDecodeError:
        release = None
    if not isinstance(release, dict) or not isinstance(release.get("draft"), bool):
        return [f"could not read release {release_id}; delete it with: {delete_cmd}"]
    if not release["draft"]:
        print(f"{tag}: the release is public; nothing was deleted.", file=sys.stderr)
        return []
    result = gh(["api", "--method", "DELETE", f"repos/{REPO}/releases/{release_id}"])
    if result.returncode != 0:
        return [f"release {release_id} not deleted ({detail(result)}); delete with: {delete_cmd}"]
    return []


def leftover(tag: str) -> list[str]:
    api = f"repos/{REPO}/releases"
    try:
        drafts = [
            r["id"] for r in list_releases() if r.get("tag_name") == tag and r.get("draft") is True
        ]
    except ToolError:
        return [f"a draft may be left; look with: gh api {api}"]
    return [
        f"release {i} is there; if this run made it, delete with: gh api --method DELETE {api}/{i}"
        for i in drafts
    ]


def unreleased(doc: dict) -> list[str]:
    public = {r.get("tag_name") for r in list_releases() if r.get("draft") is False}
    return [e["id"] for e in doc["models"] if f"{e['id']}-r{e['revision']}" not in public]


def publish(model_id: str, recipe: dict, entry: dict, files: list[Path]) -> None:
    tag = f"{model_id}-r{recipe['revision']}"
    releases = list_releases()
    existing = next((r for r in releases if r.get("tag_name") == tag), None)
    if existing is not None:
        if existing.get("draft") is True:
            cmd = f"gh api --method DELETE repos/{REPO}/releases/{existing.get('id')}"
            raise ToolError(f"{tag}: a draft release already exists; delete it with: {cmd}")
        raise ToolError(f"{tag}: a public release already exists.")
    if f"refs/tags/{tag}" in tag_refs(tag):
        raise ToolError(f"{tag}: the tag already exists.")
    target = origin_commit()
    expected: dict[str, tuple[int, str]] = {}
    for item in entry.get("files", []):
        if not isinstance(item, dict) or not isinstance(item.get("name"), str):
            raise ToolError(f"{model_id}: file entry has no name.")
        name = item["name"]
        size = item.get("bytes")
        digest = item.get("sha256")
        if not isinstance(size, int) or not isinstance(digest, str):
            raise ToolError(f"{model_id}: {name}: models.json entry needs bytes and sha256.")
        expected[name] = (size, digest)
    for path in files:
        if not path.is_file():
            raise ToolError(f"{path}: missing.")
    release_id = None
    try:
        args = ["api", "--method", "POST", f"repos/{REPO}/releases"]
        for key, value in {
            "tag_name": tag,
            "name": tag,
            "body": f"{recipe['name']} revision {recipe['revision']}",
            "target_commitish": target,
        }.items():
            args += ["-f", f"{key}={value}"]
        args += ["-F", "draft=true"]
        created = gh_json(args, f"creating release {tag}")
        if not isinstance(created, dict) or not isinstance(created.get("id"), int):
            raise ToolError(f"{tag}: the draft release was not created.")
        release_id = created["id"]
        upload_base = f"https://uploads.github.com/repos/{REPO}/releases/{release_id}/assets"
        for path in files:
            url = f"{upload_base}?name={path.name}"
            result = gh(
                ["api", "--method", "POST", "-H", "Content-Type: application/octet-stream"]
                + ["--input", str(path), url]
            )
            if result.returncode != 0:
                raise ToolError(f"{tag}: upload of {path.name} failed: {detail(result)}")
        assets = gh_json(
            ["api", f"repos/{REPO}/releases/{release_id}/assets?per_page=100"],
            f"reading assets of {tag}",
        )
        if not isinstance(assets, list):
            raise ToolError(f"{tag}: gh returned no asset list.")
        found = {}
        for asset in assets:
            if not isinstance(asset, dict) or not isinstance(asset.get("name"), str):
                raise ToolError(f"{tag}: an asset has no name.")
            found[asset["name"]] = asset
        if set(found) != set(expected):
            missing = sorted(set(expected) - set(found))
            extra = sorted(set(found) - set(expected))
            raise ToolError(f"{tag}: asset list does not match (missing {missing}, extra {extra}).")
        for name, (size, digest) in expected.items():
            asset = found[name]
            if asset.get("size") != size:
                raise ToolError(
                    f"{tag}: {name}: uploaded size {asset.get('size')}, expected {size}."
                )
            given = asset.get("digest")
            if not isinstance(given, str):
                raise ToolError(f"{tag}: {name}: uploaded asset has no digest.")
            sha = given.split(":", 1)[1] if ":" in given else given
            if sha.lower() != digest:
                raise ToolError(f"{tag}: {name}: uploaded sha256 {sha}, expected {digest}.")
        if tag_refs(tag).get(f"refs/tags/{tag}", target) != target:
            raise ToolError(f"{tag}: somebody made the tag on another commit.")
        patch = ["api", "--method", "PATCH", f"repos/{REPO}/releases/{release_id}"]
        patch += ["-F", "draft=false"]
        gh_ok(patch, f"publishing {tag}")
        if stops:
            raise Stopped
    except BaseException:
        for sig in STOP_SIGNALS:
            signal.signal(sig, signal.SIG_IGN)
        stops.clear()
        problems = leftover(tag) if release_id is None else rollback(release_id, tag)
        for problem in problems:
            print(f"error: {tag}: {problem}.", file=sys.stderr)
        raise


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Publish a model's GitHub release.")
    parser.add_argument("model")
    parser.add_argument("--yes", action="store_true", help="create and publish the release")
    args = parser.parse_args(argv)
    try:
        recipes = load_recipes()
        recipe = next((r for r in recipes if r["id"] == args.model), None)
        if recipe is None:
            raise ToolError(f"unknown model {args.model}.")
        doc = load_models()
        for e in doc["models"]:
            if not isinstance(e, dict) or not isinstance(e.get("id"), str):
                raise ToolError("models.json: entry has no id.")
            if type(e.get("revision")) is not int:
                raise ToolError(f"{e['id']}: models.json entry needs a whole number as revision.")
        entry = next((e for e in doc["models"] if e["id"] == args.model), None)
        if entry is None:
            raise ToolError(f"{args.model}: not in models.json.")
        names = output_names(recipe)
        items = entry.get("files")
        if not isinstance(items, list) or names != [
            item.get("name") if isinstance(item, dict) else None for item in items
        ]:
            raise ToolError(f"{args.model}: models.json entry differs from recipes.toml (files).")
        files = [DIST / args.model / name for name in names]
        tag = f"{args.model}-r{recipe['revision']}"
        if not args.yes:
            print(f"tag: {tag}")
            print("files:")
            for path in files:
                print(f"  {path.relative_to(ROOT).as_posix()}")
            return 0
        lock = acquire_lock("build.py or publish.py")
        # nohup starts a program with SIGHUP ignored, and it stays so.
        heard = [sig for sig in STOP_SIGNALS if signal.getsignal(sig) is not signal.SIG_IGN]
        previous = {sig: signal.signal(sig, stop) for sig in heard}
        try:
            fetch_origin()
            check_model(args.model)
            check_repo_state()
            publish(args.model, recipe, entry, files)
            print(f"published {tag}")
            waiting = unreleased(doc)
        finally:
            for sig, handler in previous.items():
                signal.signal(sig, handler)
            lock.close()
        if waiting:
            print(f"publish {', '.join(waiting)}, then commit and push models.json.")
        else:
            print("commit and push models.json now.")
        return 0
    except ToolError as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    except (KeyboardInterrupt, Stopped):
        print("error: interrupted.", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
