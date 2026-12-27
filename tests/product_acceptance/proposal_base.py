"""History and Storage proposal checks through a disposable notebook and curator terminal."""

import hashlib
import json
from pathlib import Path
import shlex
import subprocess
import sys

from okf_shared_publication import BUNDLE, RULE, publish_schema, shared_notebook

BASIS = "pages/basis.md"


def state(j):
    """Capture installed files, journal evidence and Git references around a confirmation."""
    files = {}
    for directory in ("pages", "journal"):
        for path in (j.home / directory).rglob("*"):
            if path.is_file():
                stat = path.stat()
                files[path.relative_to(j.home)] = (stat.st_ino, stat.st_mtime_ns, path.read_bytes())
    return files, j.git("show-ref")


def displayed(j, candidate, original, current):
    """List and diff must identify the original parent even after another page changes."""
    entry, = j.call("proposals")["entries"]
    diff = j.call("proposal-diff", "pending")
    for view in (entry, diff):
        assert view["proposal_id"] == "pending"
        assert view["candidate"] == candidate
        assert view["original_base"] == original
        assert view["outdated"] is (original != current)
    assert diff["base"] == current and "pending edit" in diff["patch"]
    assert hashlib.sha256(diff["patch"].encode()).hexdigest() == diff["diff_digest"]


def refuse(j, refreshed):
    """A complete, freshly inspected diff cannot authorize an obsolete candidate."""
    args = j.argv("publish", "pending", "--base", refreshed["base"], "--candidate",
                  refreshed["candidate"], "--diff-digest", refreshed["diff_digest"],
                  "--operation-id", "publish-pending")
    before = state(j)
    result = subprocess.run(["script", "-qec", shlex.join(args), "/dev/null"],
                            input=b"", env=j.env, capture_output=True, timeout=45)
    assert state(j) == before, "refused approval changed a file, journal or ref"
    assert b"to confirm." not in result.stdout, "obsolete draft reached the curator prompt"
    assert result.returncode == 1 and b"Conflict" in result.stdout, result.stdout
    assert b"made for an older state, draft it again" in result.stdout, result.stdout


def exercise(j, action):
    """Start two independent drafts, then advance the accepted tip with only the basis edit."""
    original = publish_schema(j)
    pending = j.draft("pending", original, RULE, (BUNDLE / RULE).read_bytes() + b"\nA pending edit.\n")
    if action == "display":
        displayed(j, pending["candidate"], original, original)
    winner = j.draft("winner", original, BASIS, (BUNDLE / BASIS).read_bytes() + b"\nKeep this change.\n")
    current = j.publish(winner, "publish-winner")
    assert current != original and b"Keep this change." in (j.home / BASIS).read_bytes()
    refreshed = j.call("proposal-diff", "pending")
    assert refreshed["candidate"] == pending["candidate"]
    assert refreshed["base"] == current and refreshed["diff_digest"] != pending["diff_digest"]
    assert set(refreshed["affected_paths"]) == {BASIS, RULE}
    if action == "display":
        displayed(j, pending["candidate"], original, current)
    elif action == "publish":
        before = state(j)
        assert j.publish(winner, "publish-winner") == current
        assert state(j) == before, "completed approval ran twice"
        refuse(j, refreshed)
        assert j.call("proposal-diff", "pending") == refreshed
    else:
        assert action == "native"
        print(json.dumps({"winner": winner, "head": current}))


if __name__ == "__main__":
    binary, root, library, case = sys.argv[1:]
    exercise(shared_notebook(Path(binary), Path(root), library), case)
