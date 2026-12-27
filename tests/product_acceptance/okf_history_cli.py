"""History and Storage regressions through the real Omni CLI and disposable Git histories."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from okf_shared_publication import BUNDLE, RULE, SCHEMA, propose, publish_schema, shared_notebook

LIBRARY = "018fd2fb-90e5-7000-8000-000000000321"
PAGE = "rules/calibration"
EDITS = 4100
ORIGINAL = (BUNDLE / RULE).read_text()


def edited(number):
    """Give every edit a distinct body and a mark newer than the restored baseline."""
    return ORIGINAL.replace("2026-01-02", "2026-01-03").replace("each batch", f"batch {number}")


def long_baseline(j):
    """Adopt the original rule after 4,100 changes and a restore using one Git import."""
    j.git("init", "--bare", "--quiet", "--template=", "--object-format=sha1")
    j.repo.chmod(0o700)
    stream = bytearray()

    def commit(number):
        """Start a first-parent commit with a fixed date and no external identity."""
        stream.extend(f"commit refs/heads/main\ncommitter Fixture <> {1767500000 + number} +0000\n"
                      "data 4\nedit\n".encode())

    def put(path, content):
        """Write one regular file to the current import commit."""
        stream.extend(f"M 100644 inline {path}\ndata {len(content)}\n".encode() + content + b"\n")

    commit(0)
    put("omni-knowledge.json", (j.home / "omni-knowledge.json").read_bytes())
    for path in sorted((j.home / "pages").rglob("*.md")):
        put(path.relative_to(j.home), path.read_bytes())
    for number in range(1, EDITS + 1):
        commit(number)
        put(RULE, edited(number).encode())
    commit(EDITS + 1)
    put(RULE, (BUNDLE / RULE).read_bytes())
    subprocess.run(["git", "--git-dir", str(j.repo), "fast-import", "--quiet"],
                   env=j.env, input=stream, check=True, timeout=60)
    head = "refs/heads/main"
    assert int(j.git("rev-list", "--count", "--first-parent", head, "--", RULE)) == EDITS + 2
    base = j.approve("bind", "history-bind", "--baseline", head, "--unsigned",
                     "--name", j.env["GIT_AUTHOR_NAME"], "--email", j.env["GIT_AUTHOR_EMAIL"])["base"]
    assert base == j.git("rev-parse", head)
    return j.publish(j.draft("scope", base, SCHEMA, (BUNDLE / SCHEMA).read_bytes()), "publish-scope")


def read(j, revision):
    """Read the exact accepted page through its pinned notebook revision."""
    return j.call("read", PAGE, "--revision", revision)["content"]


def history(j):
    """History requires byte-exact recent and distant restores and fresh attribution on edits."""
    base = long_baseline(j)
    assert read(j, base) == ORIGINAL
    fresh = ORIGINAL.replace("each batch", "each new batch").replace(
        "review-state: accepted", "review-state: user-authored")
    failures = {}
    for name, text in [("previous", edited(EDITS)), ("first", edited(1)), ("ordinary", fresh)]:
        result = propose(j, base, name, text)
        if result.returncode:
            failures[name] = result.stderr
            continue
        diff = j.call("proposal-diff", name)
        assert diff["candidate"] == json.loads(result.stdout)["candidate"]
        base = j.publish(diff, "publish-" + name)
        actual = read(j, base)
        if name == "ordinary":
            assert "each new batch" in actual
            sys.stdout.buffer.write(actual.encode())
        else:
            assert actual.encode() == text.encode(), name
    assert not failures, failures


def retry(j):
    """History recovery keeps preparation private and resumes the same operation exactly once."""
    base = publish_schema(j)
    original = read(j, base)
    text = original.replace("each batch", "each locked batch")
    name = "paused"
    lock = j.repo / f"refs/heads/omni-proposals/{name}.lock"
    lock.parent.mkdir(parents=True, exist_ok=True)
    lock.touch(exist_ok=False)
    try:
        stopped = propose(j, base, name, text)
        assert stopped.returncode == 1, stopped.stderr
        # Only the unpublished commit is outside the accepted ancestry in this fresh repository.
        prepared, = j.git("rev-list", "--all", "^" + base).splitlines()
        assert j.call("proposals")["entries"] == []
        for args in [("proposal-diff", name), ("read", PAGE, "--revision", prepared)]:
            hidden = j.ordinary(*args)
            assert hidden.returncode == 1, args
            assert b"locked batch" not in hidden.stdout + hidden.stderr
        assert read(j, base) == original
    finally:
        lock.unlink()

    # An altered owner mark can yield the same stamped bytes, but it is a different request.
    changed = text.replace("2026-01-02", "2026-01-04")
    assert changed != text and propose(j, base, name, changed).returncode == 1
    assert j.call("proposals")["entries"] == []
    time.sleep(1.01)
    resumed = propose(j, base, name, text)
    assert resumed.returncode == 0, resumed.stderr
    assert json.loads(resumed.stdout)["candidate"] == prepared
    diff = j.call("proposal-diff", name)
    assert diff["candidate"] == prepared and "locked batch" in diff["patch"]

    time.sleep(1.01)
    replay = propose(j, base, name, text)
    assert replay.returncode == 0, replay.stderr
    assert json.loads(replay.stdout) == json.loads(resumed.stdout)
    assert propose(j, base, name, text + "Changed.\n").returncode == 1
    assert propose(j, base, name, text, agent="agent:other").returncode == 1
    assert j.call("proposal-diff", name) == diff
    entry, = j.call("proposals")["entries"]
    assert entry["proposal_id"] == name and entry["candidate"] == prepared
    assert j.call("list", "--pages")["notebook_revision"] == base
    assert read(j, base) == original


if __name__ == "__main__":
    binary, action = sys.argv[1:]
    with tempfile.TemporaryDirectory(dir=Path.cwd()) as scratch:
        notebook = shared_notebook(Path(binary), Path(scratch), LIBRARY)
        {"history": history, "retry": retry}[action](notebook)
