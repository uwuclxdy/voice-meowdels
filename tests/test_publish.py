"""publish.py refuses unsafe states and rolls back a failed release.

It runs real git commands and the tool as programs.
Their start takes most of a second: some tests here last longer.
"""

from __future__ import annotations

import fcntl
import json
import os
import re
import signal
import subprocess
import sys
import time
from pathlib import Path

from conftest import run_tool, sha256

FAKE_GH = r"""#!/usr/bin/env python3
import hashlib
import json
import os
import re
import signal
import sys
import time

# Like the real gh: an ignored SIGHUP or SIGINT stays ignored, SIGTERM always kills.
for sig in (signal.SIGHUP, signal.SIGINT):
    if signal.getsignal(sig) is not signal.SIG_IGN:
        signal.signal(sig, signal.SIG_DFL)
signal.signal(signal.SIGTERM, signal.SIG_DFL)
signal.pthread_sigmask(signal.SIG_UNBLOCK, {signal.SIGHUP, signal.SIGINT, signal.SIGTERM})

state_path = os.environ["FAKE_GH_STATE"]
log_path = os.environ["FAKE_GH_LOG"]
args = sys.argv[1:]
with open(log_path, "a", encoding="utf-8") as log:
    log.write(json.dumps(args) + "\n")
with open(state_path, encoding="utf-8") as f:
    state = json.load(f)


def save():
    with open(state_path, "w", encoding="utf-8") as f:
        json.dump(state, f)


def die(message, code=1):
    print(message, file=sys.stderr)
    sys.exit(code)


def release_for(tag):
    for release in state["releases"]:
        if release["tag_name"] == tag:
            return release
    return None


def release_by_id(rid):
    for release in state["releases"]:
        if release["id"] == rid:
            return release
    return None


def inject_other(tag, draft=True):
    other = {"id": state["next_id"], "tag_name": tag, "draft": draft, "assets": [], "other": True}
    state["next_id"] += 1
    state["releases"].append(other)
    if state.get("share_tag") and tag not in state["tags"]:
        state["tags"].append(tag)
    save()


def upload(rid, path):
    release = release_by_id(rid)
    if release is None:
        die("Not Found")
    name = os.path.basename(path)
    if state.get("tag_on_upload") and release["tag_name"] not in state["tags"]:
        state["tags"].append(release["tag_name"])
        save()
    if state.get("hang_upload") == name:
        time.sleep(state.get("hang_seconds", 30))
    if state.get("fail_upload") == name:
        die("upload failed")
    data = open(path, "rb").read()
    digest = "sha256:" + hashlib.sha256(data).hexdigest()
    if state.get("bad_digest") == name:
        digest = "sha256:" + "0" * 64
    asset = {"name": name, "size": len(data), "digest": digest}
    if state.get("no_digest") == name:
        asset["digest"] = None
    if state.get("bad_size") == name:
        asset["size"] += 1
    release["assets"].append(asset)
    save()
    print("uploaded " + name)


def publish_release(release):
    time.sleep(state.get("publish_delay", 0))
    release["draft"] = False
    if release["tag_name"] not in state["tags"]:
        state["tags"].append(release["tag_name"])
    state.setdefault("shas", {})[release["tag_name"]] = release.get("target_commitish")
    save()
    if state.get("publish_error"):
        die("error publishing")
    print("published")


if state.get("check_lock") and args[0] == "api":
    import fcntl

    with open(os.environ["FAKE_GH_LOCK"], "a+") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            pass
        else:
            die("lock was not held")

if args[0] == "release":
    command = args[1]
    tag = args[2]
    if command == "create":
        if state.pop("create_other_first", None):
            inject_other(tag)
        elif release_for(tag) is not None or tag in state["tags"]:
            die("release already exists")
        release = {"id": state["next_id"], "tag_name": tag, "draft": True, "assets": []}
        state["next_id"] += 1
        state["releases"].append(release)
        if state.get("create_delay"):
            time.sleep(state["create_delay"])
        save()
        print("https://github.com/release/" + tag)
        sys.exit(0)
    if command == "upload":
        release = release_for(tag)
        if release is None:
            die("release not found")
        upload(release["id"], args[3])
        sys.exit(0)
    if command == "edit":
        release = release_for(tag)
        if release is None:
            die("release not found")
        if "--draft=false" in args:
            publish_release(release)
        save()
        print("edited")
        sys.exit(0)
    if command == "delete":
        release = release_for(tag)
        if release is None:
            die("Not Found")
        state["releases"].remove(release)
        save()
        print("deleted")
        sys.exit(0)
    die("unknown release command")

if args[0] == "api":
    rest = args[1:]
    method = "GET"
    fields = {}
    input_path = None
    endpoint = None
    i = 0
    while i < len(rest):
        arg = rest[i]
        if arg == "--method":
            method = rest[i + 1]
            i += 2
        elif arg in ("-H", "--header"):
            i += 2
        elif arg == "--input":
            input_path = rest[i + 1]
            i += 2
        elif arg in ("-f", "-F"):
            key, _, value = rest[i + 1].partition("=")
            if arg == "-F":
                if value == "true":
                    value = True
                elif value == "false":
                    value = False
                else:
                    try:
                        value = int(value)
                    except ValueError:
                        pass
            fields[key] = value
            i += 2
        elif arg.startswith("-"):
            die("unknown flag " + arg)
        else:
            endpoint = arg
            i += 1
    if endpoint is None:
        die("no endpoint")
    if "uploads.github.com" in endpoint:
        match = re.search(r"/releases/(\d+)/assets\?name=([^&]+)", endpoint)
        if not match or method != "POST" or input_path is None:
            die("bad upload")
        upload(int(match.group(1)), input_path)
        sys.exit(0)
    if endpoint.endswith("/releases") and method == "POST":
        if "tag_name" not in fields:
            die("missing tag_name")
        if state.pop("create_other_first", None):
            inject_other(fields["tag_name"], draft=not state.get("other_is_public"))
        release = {
            "id": state["next_id"],
            "tag_name": fields["tag_name"],
            "draft": bool(fields.get("draft", False)),
            "assets": [],
        }
        for key in ("name", "body", "target_commitish"):
            if key in fields:
                release[key] = fields[key]
        state["next_id"] += 1
        state["releases"].append(release)
        save()
        if state.get("create_delay"):
            time.sleep(state["create_delay"])
        if state.get("create_error"):
            die("connection reset")
        print(json.dumps(release))
        sys.exit(0)
    if "/releases?per_page=100" in endpoint and method == "GET":
        match = re.search(r"[?&]page=(\d+)", endpoint)
        page = int(match.group(1)) if match else 1
        start = (page - 1) * 100
        print(json.dumps(state["releases"][start : start + 100]))
        sys.exit(0)
    match = re.fullmatch(r"repos/[^/]+/[^/]+/releases/(\d+)", endpoint)
    if match:
        rid = int(match.group(1))
        release = release_by_id(rid)
        if method == "GET":
            if release is None or state.get("hide_release"):
                die("Not Found")
            time.sleep(state.get("get_delay", 0))
            print(json.dumps(release))
            sys.exit(0)
        if method == "PATCH":
            if release is None:
                die("Not Found")
            if fields.get("draft") is False:
                publish_release(release)
            else:
                die("bad patch")
            sys.exit(0)
        if method == "DELETE":
            if release is None:
                die("Not Found")
            if state.get("delete_error"):
                die("delete failed")
            state["releases"].remove(release)
            save()
            print("{}")
            sys.exit(0)
    match = re.fullmatch(r"repos/[^/]+/[^/]+/releases/(\d+)/assets\?per_page=100", endpoint)
    if match and method == "GET":
        release = release_by_id(int(match.group(1)))
        if release is None:
            die("Not Found")
        assets = list(release["assets"])
        if state.get("extra_asset"):
            assets.append({"name": "extra.bin", "size": 1, "digest": "sha256:" + "0" * 64})
        if state.get("omit_asset"):
            assets = [a for a in assets if a["name"] != state["omit_asset"]]
        print(json.dumps(assets))
        sys.exit(0)
    if "/git/matching-refs/tags/" in endpoint and method == "GET":
        tag = endpoint.split("/git/matching-refs/tags/", 1)[1]
        sha = state.get("shas", {}).get(tag, "other")
        refs = [{"ref": "refs/tags/" + tag, "object": {"sha": sha}}] if tag in state["tags"] else []
        print(json.dumps(refs))
        sys.exit(0)
    if "/git/refs/tags/" in endpoint and method == "DELETE":
        tag = endpoint.split("/git/refs/tags/", 1)[1]
        if tag in state["tags"]:
            state["tags"].remove(tag)
            save()
            print("{}")
            sys.exit(0)
        die("Not Found")
    die("unknown api call " + method + " " + endpoint)

die("unknown command")
"""

UNUSED_GH = """#!/usr/bin/env python3
import json
import os
import sys

with open(os.environ["FAKE_GH_LOG"], "a", encoding="utf-8") as log:
    log.write(json.dumps(sys.argv[1:]) + "\\n")
print("gh must not be called", file=sys.stderr)
sys.exit(1)
"""

PUBLISH_SCRIPT = r"""
import sys
from pathlib import Path

root = Path(sys.argv[1])
sys.path.insert(0, str(root / "tools"))
import common
import publish

recipe = next(r for r in common.load_recipes() if r["id"] == "tiny-listen")
doc = common.load_models()
entry = next(e for e in doc["models"] if e["id"] == "tiny-listen")
files = [common.DIST / "tiny-listen" / item["name"] for item in entry["files"]]
try:
    publish.publish("tiny-listen", recipe, entry, files)
except common.ToolError as e:
    print(e, file=sys.stderr)
    sys.exit(1)
sys.exit(0)
"""


def empty_state() -> dict:
    return {"releases": [], "tags": [], "next_id": 1}


def fake_gh(tmp_path: Path, state: dict, script: str = FAKE_GH) -> tuple[dict, Path, Path]:
    bindir = tmp_path / "bin"
    bindir.mkdir(parents=True, exist_ok=True)
    gh = bindir / "gh"
    gh.write_text(script, encoding="utf-8")
    gh.chmod(0o755)
    state_path = tmp_path / "gh_state.json"
    state_path.write_text(json.dumps(state), encoding="utf-8")
    log_path = tmp_path / "gh_log.jsonl"
    env = dict(os.environ)
    env["PATH"] = str(bindir) + os.pathsep + env.get("PATH", "")
    env["FAKE_GH_STATE"] = str(state_path)
    env["FAKE_GH_LOG"] = str(log_path)
    return env, state_path, log_path


def read_state(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def read_log(path: Path) -> list[list[str]]:
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]


def api_call(args: list[str]) -> tuple[str, str | None, list[str]]:
    method = "GET"
    endpoint = None
    fields: list[str] = []
    i = 1
    while i < len(args):
        arg = args[i]
        if arg == "--method":
            method = args[i + 1]
            i += 2
        elif arg in ("-H", "--input"):
            i += 2
        elif arg in ("-f", "-F"):
            fields.append(args[i + 1])
            i += 2
        else:
            endpoint = arg
            i += 1
    return method, endpoint, fields


def git(root: Path, *args: str) -> subprocess.CompletedProcess:
    env = dict(os.environ)
    email = "test" + chr(64) + "example.invalid"
    env.update(
        GIT_AUTHOR_NAME="Test",
        GIT_AUTHOR_EMAIL=email,
        GIT_COMMITTER_NAME="Test",
        GIT_COMMITTER_EMAIL=email,
    )
    return subprocess.run(
        ["git", "-C", str(root), *args], capture_output=True, text=True, env=env, check=False
    )


def git_setup(root: Path, tmp_path: Path) -> None:
    assert git(root, "init", "-b", "mommy").returncode == 0
    assert git(root, "add", "models.json", "recipes.toml").returncode == 0
    assert git(root, "commit", "--no-verify", "-m", "test: fixture").returncode == 0
    bare = tmp_path / "origin.git"
    assert subprocess.run(["git", "init", "--bare", str(bare)], capture_output=True).returncode == 0
    assert git(root, "remote", "add", "origin", str(bare)).returncode == 0
    assert git(root, "push", "-u", "origin", "mommy").returncode == 0


def test_dry_run_prints_tag_and_files_without_gh(built_repo: Path, tmp_path: Path) -> None:
    env, _, log_path = fake_gh(tmp_path, empty_state(), UNUSED_GH)
    result = run_tool(built_repo, "publish.py", "tiny-listen", env=env)
    assert result.returncode == 0, result.stderr
    assert "tiny-listen-r1" in result.stdout
    for path in sorted((built_repo / "dist" / "tiny-listen").iterdir()):
        assert f"dist/tiny-listen/{path.name}" in result.stdout
    result = run_tool(built_repo, "publish.py", "tiny-speak", env=env)
    assert result.returncode == 0, result.stderr
    assert "tiny-speak-r1" in result.stdout
    assert "dist/tiny-speak/lexicon.txt" in result.stdout
    assert read_log(log_path) == []


def test_refuses_when_check_fails(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    path = built_repo / "dist" / "tiny-listen" / "decoder.onnx"
    data = bytearray(path.read_bytes())
    data[0] ^= 1
    path.write_bytes(bytes(data))
    env, _, log_path = fake_gh(tmp_path, empty_state())
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "check.py failed" in result.stderr
    assert read_log(log_path) == []


def test_refuses_list_broken_by_hand_before_any_gh_call(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    env, _, log_path = fake_gh(tmp_path, empty_state(), UNUSED_GH)
    path = built_repo / "models.json"
    good = path.read_text(encoding="utf-8")

    def no_revision_elsewhere(models: list[dict]) -> None:
        del models[1]["revision"]

    def no_files(models: list[dict]) -> None:
        models[0]["files"] = None

    for mutate, model_id, field in (
        (no_revision_elsewhere, "tiny-speak", "revision"),
        (no_files, "tiny-listen", "files"),
    ):
        doc = json.loads(good)
        mutate(doc["models"])
        text = json.dumps(doc, ensure_ascii=False, indent=2) + "\n"
        path.write_text(text, encoding="utf-8")
        result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
        assert result.returncode == 1
        assert len(result.stderr.splitlines()) == 1, result.stderr
        assert f"{model_id}: " in result.stderr
        assert field in result.stderr
        assert read_log(log_path) == []


def test_refuses_untracked_or_changed_recipes(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    env, _, log_path = fake_gh(tmp_path, empty_state())
    assert git(built_repo, "rm", "--cached", "recipes.toml").returncode == 0
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "recipes.toml" in result.stderr
    assert "untracked" in result.stderr
    assert read_log(log_path) == []
    assert git(built_repo, "add", "recipes.toml").returncode == 0
    with open(built_repo / "recipes.toml", "a", encoding="utf-8") as f:
        f.write("\n")
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "recipes.toml" in result.stderr
    assert "origin/mommy" in result.stderr
    assert read_log(log_path) == []


def test_publish_allows_unpushed_list_and_says_next_step(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    assert git(built_repo, "rm", "--cached", "models.json").returncode == 0
    state = empty_state()
    state["next_id"] = 2
    state["releases"] = [{"id": 1, "tag_name": "tiny-speak-r1", "draft": True, "assets": []}]
    env, state_path, _ = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 0, result.stderr
    lines = [line for line in result.stdout.splitlines() if line]
    assert set(re.findall(r"tiny-\w+", lines[-1])) == {"tiny-speak", "tiny-timed"}
    assert "models.json" in lines[-1]
    assert len(read_state(state_path)["releases"]) == 2
    state = empty_state()
    state["next_id"] = 3
    state["releases"] = [
        {"id": 1, "tag_name": "tiny-speak-r1", "draft": False, "assets": []},
        {"id": 2, "tag_name": "tiny-timed-r1", "draft": False, "assets": []},
    ]
    env, _, _ = fake_gh(tmp_path / "all", state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 0, result.stderr
    lines = [line for line in result.stdout.splitlines() if line]
    assert "models.json" in lines[-1]
    assert re.findall(r"tiny-\w+", lines[-1]) == []


def test_publish_fetches_origin_and_builds_draft_on_its_commit(
    built_repo: Path, tmp_path: Path
) -> None:
    git_setup(built_repo, tmp_path)
    old_sha = git(built_repo, "rev-parse", "HEAD").stdout.strip()
    with open(built_repo / "recipes.toml", "a", encoding="utf-8") as f:
        f.write("\n# second commit\n")
    assert git(built_repo, "add", "recipes.toml").returncode == 0
    assert git(built_repo, "commit", "--no-verify", "-m", "test: recipes").returncode == 0
    new_sha = git(built_repo, "rev-parse", "HEAD").stdout.strip()
    assert git(built_repo, "push", "origin", "mommy").returncode == 0
    assert git(built_repo, "update-ref", "refs/remotes/origin/mommy", old_sha).returncode == 0
    env, state_path, _ = fake_gh(tmp_path, empty_state())
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 0, result.stderr
    assert read_state(state_path)["releases"][0]["target_commitish"] == new_sha


def test_publish_takes_and_holds_build_lock(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    env, state_path, log_path = fake_gh(tmp_path, empty_state())
    cache = built_repo / ".cache"
    cache.mkdir(exist_ok=True)
    with open(cache / "build.lock", "a+") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "running" in result.stderr
    assert read_log(log_path) == []
    state = empty_state()
    state["check_lock"] = True
    env, state_path, _ = fake_gh(tmp_path / "held", state)
    env["FAKE_GH_LOCK"] = str(cache / "build.lock")
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 0, result.stderr
    assert len(read_state(state_path)["releases"]) == 1


def test_refuses_existing_tag_or_release(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["tags"] = ["tiny-listen-r1"]
    env, state_path, log_path = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "tiny-listen-r1" in result.stderr
    assert not any("--method" in call for call in read_log(log_path))
    assert read_state(state_path)["releases"] == []
    draft = empty_state()
    draft["releases"] = [{"id": 1, "tag_name": "tiny-listen-r1", "draft": True, "assets": []}]
    env, state_path, log_path = fake_gh(tmp_path / "draft", draft)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "draft release already exists" in result.stderr
    assert "gh api --method DELETE repos/uwuclxdy/voice-meowdels/releases/1" in result.stderr
    assert not any("--method" in call for call in read_log(log_path))
    public = empty_state()
    public["releases"] = [{"id": 1, "tag_name": "tiny-listen-r1", "draft": False, "assets": []}]
    env, state_path, log_path = fake_gh(tmp_path / "public", public)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "public release already exists" in result.stderr
    assert not any("--method" in call for call in read_log(log_path))


def test_release_list_reads_every_page(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["releases"] = [
        {"id": i, "tag_name": "other-r1", "draft": False, "assets": []} for i in range(100)
    ]
    state["releases"].append({"id": 101, "tag_name": "tiny-listen-r1", "draft": True, "assets": []})
    env, state_path, log_path = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "draft release already exists" in result.stderr
    assert "releases/101" in result.stderr
    assert not any("--method" in call for call in read_log(log_path))


def test_publish_creates_draft_uploads_verifies_and_publishes(
    built_repo: Path, tmp_path: Path
) -> None:
    git_setup(built_repo, tmp_path)
    sha = git(built_repo, "rev-parse", "origin/mommy").stdout.strip()
    env, state_path, log_path = fake_gh(tmp_path, empty_state())
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 0, result.stderr
    assert "tiny-listen-r1" in result.stdout
    state = read_state(state_path)
    assert state["tags"] == ["tiny-listen-r1"]
    assert len(state["releases"]) == 1
    release = state["releases"][0]
    assert release["tag_name"] == "tiny-listen-r1"
    assert release["draft"] is False
    assert release["target_commitish"] == sha
    files = sorted((built_repo / "dist" / "tiny-listen").iterdir())
    assets = {a["name"]: a for a in release["assets"]}
    assert set(assets) == {p.name for p in files}
    for path in files:
        assert assets[path.name]["size"] == path.stat().st_size
        assert assets[path.name]["digest"] == "sha256:" + sha256(path)
    log = read_log(log_path)
    assert all(call[0] == "api" for call in log)
    calls = [api_call(call) for call in log]
    create = next(i for i, (m, e, _) in enumerate(calls) if m == "POST" and e.endswith("/releases"))
    assert f"target_commitish={sha}" in calls[create][2]
    assert "draft=true" in calls[create][2]
    uploads = [i for i, (m, e, _) in enumerate(calls) if m == "POST" and "uploads" in e]
    edit = next(i for i, (m, _, _) in enumerate(calls) if m == "PATCH")
    assert len(uploads) == len(files)
    assert create < min(uploads) < max(uploads) < edit
    assert calls[edit][1].endswith("/releases/1")


def test_failed_upload_and_bad_digest_leave_no_release_or_tag(
    built_repo: Path, tmp_path: Path
) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["fail_upload"] = "joiner.onnx"
    env, state_path, log_path = fake_gh(tmp_path / "upload", state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "joiner.onnx" in result.stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []
    calls = [api_call(call) for call in read_log(log_path)]
    assert any(m == "DELETE" and e.endswith("/releases/1") for m, e, _ in calls)
    state = empty_state()
    state["bad_digest"] = "tokens.txt"
    env, state_path, log_path = fake_gh(tmp_path / "digest", state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "tokens.txt" in result.stderr
    assert "sha256" in result.stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []


def test_create_race_leaves_other_release_untouched(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["create_other_first"] = True
    state["fail_upload"] = "joiner.onnx"
    env, state_path, log_path = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    releases = read_state(state_path)["releases"]
    assert len(releases) == 1
    assert releases[0].get("other") is True
    calls = [api_call(call) for call in read_log(log_path)]
    deletes = [e for m, e, _ in calls if m == "DELETE"]
    assert all(e != "/releases/1" and not e.endswith("/releases/1") for e in deletes)


def test_rollback_leaves_foreign_tag_alone(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["tag_on_upload"] = True
    state["fail_upload"] = "joiner.onnx"
    env, state_path, _ = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == ["tiny-listen-r1"]


def test_foreign_tag_before_publish_stops_release(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["tag_on_upload"] = True
    env, state_path, _ = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "somebody made the tag on another commit" in result.stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == ["tiny-listen-r1"]


def test_create_failure_without_id_names_every_draft(built_repo: Path, tmp_path: Path) -> None:
    # Release 1 is somebody else's, release 2 is the one this run made.
    git_setup(built_repo, tmp_path)
    command = r"gh api --method DELETE repos/uwuclxdy/voice-meowdels/releases/(\d+)"
    for label, other_is_public, named in (("draft", False, ["1", "2"]), ("public", True, ["2"])):
        state = empty_state()
        state["create_other_first"] = True
        state["other_is_public"] = other_is_public
        state["create_error"] = True
        env, state_path, _ = fake_gh(tmp_path / label, state)
        result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
        assert result.returncode == 1, label
        assert re.findall(command, result.stderr) == named, label
        assert [r["id"] for r in read_state(state_path)["releases"]] == [1, 2], label


def test_release_check_404_names_leftover(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["fail_upload"] = "joiner.onnx"
    state["hide_release"] = True
    env, state_path, _ = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "release 1 not found; if it is still there, delete with:" in result.stderr
    assert "gh api --method DELETE repos/uwuclxdy/voice-meowdels/releases/1" in result.stderr
    assert len(read_state(state_path)["releases"]) == 1


def test_bad_asset_size_leaves_no_release_or_tag(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["bad_size"] = "tokens.txt"
    env, state_path, _ = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "tokens.txt" in result.stderr
    assert "uploaded size" in result.stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []


def test_extra_or_missing_asset_leaves_no_release_or_tag(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    for label, flag in (("extra", "extra_asset"), ("missing", "omit_asset")):
        state = empty_state()
        if label == "extra":
            state[flag] = True
        else:
            state[flag] = "tokens.txt"
        env, state_path, _ = fake_gh(tmp_path / label, state)
        result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
        assert result.returncode == 1, label
        assert "asset list does not match" in result.stderr, label
        assert label in result.stderr, (label, result.stderr)
        final = read_state(state_path)
        assert final["releases"] == [], label
        assert final["tags"] == [], label


def test_asset_without_digest_leaves_no_release_or_tag(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["no_digest"] = "tokens.txt"
    env, state_path, _ = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "tokens.txt" in result.stderr
    assert "no digest" in result.stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []


def test_rollback_keeps_tag_used_by_other_release(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["create_other_first"] = True
    state["share_tag"] = True
    state["fail_upload"] = "joiner.onnx"
    env, state_path, _ = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    final = read_state(state_path)
    assert len(final["releases"]) == 1
    assert final["releases"][0].get("other") is True
    assert final["tags"] == ["tiny-listen-r1"]


def test_rollback_names_leftover_with_delete_command(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["fail_upload"] = "joiner.onnx"
    state["delete_error"] = True
    env, state_path, _ = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert len(read_state(state_path)["releases"]) == 1
    assert "gh api --method DELETE repos/uwuclxdy/voice-meowdels/releases/1" in result.stderr


def test_public_release_after_reported_error_is_left_alone(
    built_repo: Path, tmp_path: Path
) -> None:
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["publish_error"] = True
    env, state_path, log_path = fake_gh(tmp_path, state)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    final = read_state(state_path)
    assert len(final["releases"]) == 1
    assert final["releases"][0]["draft"] is False
    assert final["tags"] == ["tiny-listen-r1"]
    assert "public" in result.stderr
    calls = [api_call(call) for call in read_log(log_path)]
    assert not any(m == "DELETE" for m, _, _ in calls)


def test_publish_verifies_against_models_entry_not_dist_bytes(
    built_repo: Path, tmp_path: Path
) -> None:
    git_setup(built_repo, tmp_path)
    path = built_repo / "dist" / "tiny-listen" / "tokens.txt"
    data = bytearray(path.read_bytes())
    data[0] ^= 1
    path.write_bytes(bytes(data))
    env, state_path, _ = fake_gh(tmp_path, empty_state())
    result = subprocess.run(
        [sys.executable, "-c", PUBLISH_SCRIPT, str(built_repo)],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    assert result.returncode == 1
    assert "uploaded sha256" in result.stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []


def _hear_signals() -> None:
    # A test run under nohup or in the background hands its ignored signals down.
    for sig in (signal.SIGHUP, signal.SIGINT):
        signal.signal(sig, signal.SIG_DFL)


def _start_publish(built_repo: Path, env: dict, *wrapper: str) -> subprocess.Popen:
    tool = str(built_repo / "tools" / "publish.py")
    return subprocess.Popen(
        [*wrapper, sys.executable, tool, "tiny-listen", "--yes"],
        cwd=built_repo,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        start_new_session=True,
        preexec_fn=_hear_signals,
    )


def _wait_for(log_path: Path, needle: str, proc: subprocess.Popen) -> None:
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        for call in read_log(log_path):
            if any(needle in arg for arg in call):
                return
        if proc.poll() is not None:
            return
        time.sleep(0.05)
    raise AssertionError(f"never saw {needle} in gh log")


def test_ctrl_c_during_upload_removes_draft_and_tag(built_repo: Path, tmp_path: Path) -> None:
    # Takes over a second because it signals a waiting subprocess.
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["hang_upload"] = "joiner.onnx"
    env, state_path, log_path = fake_gh(tmp_path, state)
    proc = _start_publish(built_repo, env)
    try:
        _wait_for(log_path, "joiner.onnx", proc)
        assert proc.poll() is None
        os.killpg(proc.pid, signal.SIGINT)
        stdout, stderr = proc.communicate(timeout=15)
    finally:
        if proc.poll() is None:
            proc.kill()
    assert proc.returncode == 1, (stdout, stderr)
    assert "Traceback" not in stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []


def test_ctrl_c_does_not_cut_cleanup_of_a_failure_short(built_repo: Path, tmp_path: Path) -> None:
    # Takes over a second because it signals a delayed fake read of the release.
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["fail_upload"] = "joiner.onnx"
    state["get_delay"] = 0.5
    env, state_path, log_path = fake_gh(tmp_path, state)
    proc = _start_publish(built_repo, env)
    try:
        deadline = time.monotonic() + 15
        read = ["api", "repos/uwuclxdy/voice-meowdels/releases/1"]
        while read not in read_log(log_path) and time.monotonic() < deadline:
            time.sleep(0.02)
        assert proc.poll() is None
        os.killpg(proc.pid, signal.SIGINT)
        stdout, stderr = proc.communicate(timeout=15)
    finally:
        if proc.poll() is None:
            proc.kill()
    assert proc.returncode == 1, (stdout, stderr)
    assert "Traceback" not in stderr
    assert read_state(state_path)["releases"] == []


def test_two_signals_during_create_still_clean_up_draft(built_repo: Path, tmp_path: Path) -> None:
    # Takes over a second because it signals a delayed fake create call.
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["create_delay"] = 0.5
    env, state_path, log_path = fake_gh(tmp_path, state)
    proc = _start_publish(built_repo, env)
    try:
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            if read_state(state_path)["releases"]:
                break
            time.sleep(0.02)
        assert read_state(state_path)["releases"]
        assert proc.poll() is None
        os.killpg(proc.pid, signal.SIGINT)
        os.killpg(proc.pid, signal.SIGTERM)
        stdout, stderr = proc.communicate(timeout=15)
    finally:
        if proc.poll() is None:
            proc.kill()
    assert proc.returncode == 1, (stdout, stderr)
    assert "Traceback" not in stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []


def test_two_signals_while_publishing_leave_a_public_release(
    built_repo: Path, tmp_path: Path
) -> None:
    # Takes over a second because it signals a delayed fake publishing call.
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["publish_delay"] = 0.5
    env, state_path, log_path = fake_gh(tmp_path, state)
    proc = _start_publish(built_repo, env)
    try:
        _wait_for(log_path, "draft=false", proc)
        assert proc.poll() is None
        os.killpg(proc.pid, signal.SIGINT)
        os.killpg(proc.pid, signal.SIGTERM)
        stdout, stderr = proc.communicate(timeout=15)
    finally:
        if proc.poll() is None:
            proc.kill()
    assert proc.returncode == 1, (stdout, stderr)
    assert "tiny-listen-r1: the release is public" in stderr
    assert "Traceback" not in stderr
    assert [r["draft"] for r in read_state(state_path)["releases"]] == [False]


def test_hangup_ignored_by_nohup_does_not_stop_the_release(
    built_repo: Path, tmp_path: Path
) -> None:
    # Takes over a second because it signals a waiting subprocess.
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["hang_upload"] = "joiner.onnx"
    state["hang_seconds"] = 1
    env, state_path, log_path = fake_gh(tmp_path, state)
    proc = _start_publish(built_repo, env, "nohup")
    try:
        _wait_for(log_path, "joiner.onnx", proc)
        assert proc.poll() is None
        os.killpg(proc.pid, signal.SIGHUP)
        stdout, stderr = proc.communicate(timeout=15)
    finally:
        if proc.poll() is None:
            proc.kill()
    assert proc.returncode == 0, (stdout, stderr)
    assert [r["draft"] for r in read_state(state_path)["releases"]] == [False]


def test_sighup_during_upload_removes_draft(built_repo: Path, tmp_path: Path) -> None:
    # Takes over a second because it signals a waiting subprocess.
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["hang_upload"] = "joiner.onnx"
    env, state_path, log_path = fake_gh(tmp_path, state)
    proc = _start_publish(built_repo, env)
    try:
        _wait_for(log_path, "joiner.onnx", proc)
        os.killpg(proc.pid, signal.SIGHUP)
        stdout, stderr = proc.communicate(timeout=15)
    finally:
        if proc.poll() is None:
            proc.kill()
    assert proc.returncode == 1, (stdout, stderr)
    assert "Traceback" not in stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []


def test_missing_git_or_gh_is_one_error_line(built_repo: Path, tmp_path: Path) -> None:
    git_setup(built_repo, tmp_path)
    empty = tmp_path / "no-bin"
    empty.mkdir()
    env = dict(os.environ)
    env["PATH"] = str(empty)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "Traceback" not in result.stderr
    assert len(result.stderr.splitlines()) == 1
    assert "git" in result.stderr
    bindir = tmp_path / "git-only-bin"
    bindir.mkdir()
    git_path = os.environ.get("PATH", "").split(os.pathsep)
    git_exe = next(
        (Path(p) / "git" for p in git_path if (Path(p) / "git").is_file()),
        None,
    )
    assert git_exe is not None
    (bindir / "git").symlink_to(git_exe)
    env["PATH"] = str(bindir)
    result = run_tool(built_repo, "publish.py", "tiny-listen", "--yes", env=env)
    assert result.returncode == 1
    assert "Traceback" not in result.stderr
    assert len(result.stderr.splitlines()) == 1
    assert "gh" in result.stderr


def test_sigterm_during_upload_removes_draft(built_repo: Path, tmp_path: Path) -> None:
    # Takes over a second because it signals a waiting subprocess.
    git_setup(built_repo, tmp_path)
    state = empty_state()
    state["hang_upload"] = "joiner.onnx"
    env, state_path, log_path = fake_gh(tmp_path, state)
    proc = _start_publish(built_repo, env)
    try:
        _wait_for(log_path, "joiner.onnx", proc)
        proc.send_signal(signal.SIGTERM)
        stdout, stderr = proc.communicate(timeout=15)
    finally:
        if proc.poll() is None:
            proc.kill()
    assert proc.returncode == 1, (stdout, stderr)
    assert "Traceback" not in stderr
    final = read_state(state_path)
    assert final["releases"] == []
    assert final["tags"] == []
