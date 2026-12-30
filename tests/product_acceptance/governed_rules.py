#!/usr/bin/env python3
"""Exercise rule push and health against an actual, disposable publication."""

import hashlib
import json
import os
from pathlib import Path
import selectors
import shlex
import subprocess
import sys
import tempfile
import time
import uuid

SUBJECT = "v021:swe-review"
SCHEMA = "schema/scope-schema.yaml"


def exercise(journey, ruling, text_root="pages"):
    """Prove the CLI contract using a journey that owns only disposable state."""
    pin = "2001-01-01T00:00:00Z"
    scope = (f"openkit:page/workspace/{journey.workspace}/"
             "kb_018fd2fb-90e5-7000-8000-000000000001")
    rule = f"{text_root}/eng-reviewer-1204.md"
    second = f"{text_root}/second-rule.md"

    def write(path, body, **overrides):
        """Write one fixture page with the specified governed facts."""
        fields = {
            "type": "Rule", "title": path, "openkit_status": "active",
            "schema_version": "openkit-scope-knowledge-schema-v1",
            "scope": {"kind": "workspace", "workspaceId": journey.workspace},
            "required_features": ["openkit.knowledge-owner-scope.v1",
                                  "openkit.knowledge-git-notebook.v1"],
            "source_refs": [], "review_state": "user-authored",
            "sensitivity": "normal", "freshness": "current",
            "created_at": pin, "updated_at": pin, "applies_to": [SUBJECT],
        }
        fields.update(overrides)
        yaml = "\n".join(f"{key}: {json.dumps(value)}" for key, value in fields.items())
        target = journey.home / text_root / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(f"---\n{yaml}\n---\n\n{body}\n")

    # An adopted baseline alone is insufficient. A real Storage publication provides the receipt.
    assert journey.ordinary("rules", "--applies-to", SUBJECT).returncode != 0
    write("eng-reviewer-1204.md", ruling + "\n\n[Broken](./absent.md) and [Present](./second-rule.md).",
          enforced_by=["none"], review_by=pin,
          supersedes=["u4-probe/retired", "u4-probe/missing", "absent"])
    write("second-rule.md", "Additional review rule. 東京", applies_to=[SUBJECT, "second-subject"],
          enforced_by=["check:review"], source_refs=[f"{scope}/eng-reviewer-1204"])
    # Match the exemplar three ways. Its body must not consume the derive budget.
    write("a-example.md", "Example only. repo · src/a/example.rs · " + "a" * 40,
          type="Lesson", tags=["exemplar"], applies_to=["global", "role:builder", "path:src/a", SUBJECT])
    write("b-global.md", "Always check. repo · GUIDE.md · " + "b" * 40,
          applies_to=["global"], enforced_by=["check:guide"])
    write("c-lesson.md", "Repair lesson. 東京 · repo · src/a/main.rs · " + "c" * 40,
          type="Lesson", applies_to=["type:repair", "path:src/a", "role:builder", SUBJECT])
    write("d-move.md", "At the destination.", type="Lesson", applies_to=["path:dst/new.rs"])
    write("e-prefix.md", "Not a component ancestor.", type="Lesson", applies_to=["path:src/ab"])
    write("f-case.md", "Not an exact match.", type="Lesson", applies_to=["role:Builder", "type:Repair"])
    write("g-pending.md", "Not reviewed.", type="Lesson", applies_to=["global"], review_state="unreviewed")
    write("u4-probe/retired.md", "Retired rule.", openkit_status="superseded", status="deprecated")
    write("draft.md", "Draft rule.", openkit_status="draft", status="draft")
    write("restricted.md", "Restricted rule.", sensitivity="restricted", applies_to=[SUBJECT, "global"])
    write("expired.md", "Expired rule.", stale_after=pin, applies_to=[SUBJECT, "global"])
    write("event.md", "Event-expired rule.", valid_until_event="fixture:closed")
    write("held.md", "Conflicted rule.", applies_to=[SUBJECT, "global"])
    write("unrelated.md", "Rule for a different task.", applies_to=["unrelated"])
    write("conflict.md", "An unresolved observation.", type="Observation",
          conflict_status="unresolved", subject_refs=[f"{scope}/held"])
    (journey.home / text_root / "invalid.md").write_text("# Invalid rule")
    base = journey.baseline()
    assert journey.ordinary("rules", "--applies-to", SUBJECT).returncode != 0
    schema = (
        "schema_version: openkit-scope-knowledge-schema-v1\n"
        "allowed_types: [Rule, Observation, Lesson]\n"
        "allowed_statuses: [draft, active, archived, superseded, invalid, deleted]\n"
        "allowed_review_states: [unreviewed, user-authored, delegated, accepted, rejected, deferred, needs-review]\n"
        "allowed_sensitivities: [public, normal, internal, confidential]\n"
        "allowed_freshness: [evergreen, time-bound, stale, expired, unknown, current]\n"
        "fired_events: [fixture:closed]\n"
    ).encode()
    revision = journey.publish(journey.draft("scope", base, SCHEMA, schema), "publish-scope")
    pending = journey.draft("pending", revision, SCHEMA, schema.replace(b"[fixture:closed]", b"[]"))

    def rules(*extra):
        """Request the same subject union, with optional budget flags."""
        return journey.call("rules", "--applies-to", SUBJECT, "second-subject",
                            "--applies-to", SUBJECT, *extra)

    rules_view_selects_reviewed_scope_at_one_revision(journey, revision)
    complete = rules()
    assert complete["complete"] and complete["omitted_rule_ids"] == []
    assert [rule["id"] for rule in complete["rules"]] == [rule, second]
    assert ruling in complete["rules"][0]["content"]
    journey.call("index", "--force")
    assert rules() == complete
    (journey.home / rule).write_text("Unpublished live edit.")
    assert rules() == complete
    assert rules("--budget-bytes", "0") == {
        "rules": [], "complete": False, "omitted_rule_ids": [rule, second],
    }
    size = len(json.dumps(complete["rules"], ensure_ascii=False, separators=(",", ":")).encode())
    assert rules("--budget-bytes", str(size)) == complete
    tight = rules("--budget-bytes", str(size - 1))
    assert tight["complete"] is False
    assert tight["rules"] == complete["rules"][:1] and tight["omitted_rule_ids"] == [second]
    assert journey.call("rules", "--applies-to", SUBJECT.upper()) == {
        "rules": [], "complete": True, "omitted_rule_ids": [],
    }
    health = journey.call("health")
    assert health["unbacked_active_rules"] == 1 and health["overdue_reviews"] == 1
    assert health["unresolved_conflicts"] == 1
    # The Markdown and supersession references to absent.md share one broken pair.
    assert health["broken_links"] == 2, health
    marker = journey.home / "omni-knowledge.json"
    marker_bytes = marker.read_bytes()
    config = json.loads(marker_bytes)
    try:
        config["exposure"].setdefault("excluded_paths", []).extend([
            f"{text_root}/u4-probe/missing.md",
            f"{text_root}/conflict.md",
        ])
        marker.write_text(json.dumps(config))
        health_with_exclusion = journey.call("health")
        assert health_with_exclusion["broken_links"] == 1, health_with_exclusion
        assert rules() == complete
    finally:
        marker.write_bytes(marker_bytes)
    assert health["pending_proposals"] == 1 and health["max_pending_proposal_age_seconds"] >= 0

    # Publishing the new schema changes eligibility and clears the pending count.
    journey.publish(pending, "publish-event-state")
    assert [rule["id"] for rule in rules()["rules"]] == [rule, f"{text_root}/event.md", second]
    health = journey.call("health")
    assert health["pending_proposals"] == 0 and health["max_pending_proposal_age_seconds"] is None


def rules_view_selects_reviewed_scope_at_one_revision(journey, revision):
    """Check scoped selection, whole-page budgets and exact pins against the accepted fixture."""
    request = ("rules", "view", "--path", "src/a/unwritten/file.rs", "--path", "dst/new.rs",
               "--role", "builder", "--type", "repair", "--phase")

    def item(page, kind, *labels):
        """Read the independently authored page, not bytes from the response under test."""
        content = (journey.home / journey.text_root / f"{page}.md").read_bytes()
        return {"page_id": page, "kind": kind, "matched": list(labels),
                "content_digest": hashlib.sha256(content).hexdigest(), "content": content.decode()}

    example = item("a-example", "exemplar", "global", "path:src/a", "role:builder")
    rule = item("b-global", "rule", "global")
    lesson = item("c-lesson", "lesson", "path:src/a", "role:builder", "type:repair")
    destination = item("d-move", "lesson", "path:dst/new.rs")
    derive = [rule, lesson, destination]
    view = {"library_id": journey.repo.name, "notebook_revision": revision,
            "items": derive, "complete": True}
    assert journey.call(*request, "apply") == {**view, "items": [example, *derive]}
    assert journey.call(*request, "derive") == view
    sibling = item("e-prefix", "lesson", "path:src/ab")
    assert journey.call("rules", "view", "--path", "src/ab/new.rs", "--role", "reader",
                        "--type", "rewrite", "--phase", "derive") == {**view, "items": [rule, sibling]}
    assert journey.ordinary(*request, "unknown").returncode != 0
    assert journey.ordinary(*request, "apply", "--applies-to", SUBJECT).returncode != 0
    prefix = sum(len(entry["content"].encode()) for entry in derive[:2])
    pointers = [{k: v for k, v in entry.items() if k != "content"} for entry in derive]
    for budget, kept in [(0, 0), (prefix - 1, 1), (prefix, 2)]:
        assert journey.call(*request, "derive", "--budget-bytes", str(budget)) == {
            **view, "items": derive[:kept] + pointers[kept:], "complete": False,
        }
    # A replacement in the working tree cannot change either the answer or its cited bytes.
    loose = journey.home / journey.text_root / "c-lesson.md"
    loose.write_text("Not published.")
    try:
        assert journey.call(*request, "derive") == view
        pinned = journey.call("read", lesson["page_id"], "--revision", revision)
        assert pinned["content"] == lesson["content"]
        assert hashlib.sha256(pinned["content"].encode()).hexdigest() == lesson["content_digest"]
    finally:
        loose.write_bytes(lesson["content"].encode())


class Journey:
    """Run CLI operations with a private native cache and external History repository."""

    def __init__(self, binary, root, text_root, *, initialized=False):
        """Select a prepared library or initialize a new one in a restricted child environment."""
        self.binary = binary.resolve()
        self.home = root / "library"
        self.text_root = text_root
        self.env = {
            "PATH": os.defpath, "LC_ALL": "C.UTF-8", "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": "/dev/null", "OMNI_CACHE_DIR": str(root / "cache"),
            "OMNI_HISTORY_ROOT": str(root / "history"), "GIT_AUTHOR_NAME": "Fixture",
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid", "GIT_COMMITTER_NAME": "Fixture",
            "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
        }
        if not initialized:
            self.call("init", str(self.home))
        marker = self.home / "omni-knowledge.json"
        config = json.loads(marker.read_bytes())
        if config["text_root"] != text_root:
            (self.home / config["text_root"]).rename(self.home / text_root)
            config["text_root"] = text_root
            marker.write_text(json.dumps(config))
        library = config["library_id"]
        self.workspace = "ws_" + str(uuid.uuid5(
            uuid.UUID("41710f31-94f8-5e51-9589-1744ce75680d"), "omni:library:" + library))
        self.repo = root / "history" / library
        self.repo.mkdir(mode=0o700, parents=True)
        self.repo.parent.chmod(0o700)
        self.input = root / "candidate.md"

    def argv(self, *args):
        """Build the public CLI arguments for the selected fixture only."""
        return [str(self.binary), "--root", str(self.home), "--json", *args]

    def ordinary(self, *args):
        """Capture the result of a noninteractive public operation."""
        return subprocess.run(self.argv(*args), env=self.env, stdin=subprocess.DEVNULL,
                              capture_output=True, timeout=90, check=False)

    def call(self, *args):
        """Require a successful command and decode its response."""
        result = self.ordinary(*args)
        assert result.returncode == 0, (args[0], result.returncode, result.stderr)
        return json.loads(result.stdout)

    def git(self, *args):
        """Run fixture Git plumbing against the private bare repository."""
        return subprocess.check_output(
            ["git", "--git-dir", str(self.repo), *args], env=self.env, timeout=30).decode().strip()

    def approve(self, token, *args):
        """Wait for the curator prompt before answering it on the isolated terminal."""
        argv = ["script", "-qec", shlex.join(self.argv(*args)), "/dev/null"]
        prompt = f'Type "approve {token}" to confirm.'.encode()
        captured = bytearray()
        deadline = time.monotonic() + 45
        with subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, env=self.env) as process:
            try:
                with selectors.DefaultSelector() as reader:
                    reader.register(process.stdout, selectors.EVENT_READ)
                    while prompt not in captured:
                        assert reader.select(max(0, deadline - time.monotonic())), args[0]
                        chunk = os.read(process.stdout.fileno(), 65536)
                        assert chunk, (args[0], captured.decode())
                        captured.extend(chunk)
                reply, _ = process.communicate(f"approve {token}\n".encode(),
                                               timeout=max(0, deadline - time.monotonic()))
                captured.extend(reply)
                output = captured.decode()
                assert process.returncode == 0, (args[0], process.returncode, output)
                return next(json.loads(line) for line in reversed(output.splitlines())
                            if line.startswith("{"))
            finally:
                if process.poll() is None:
                    process.kill()
                    process.communicate(timeout=5)

    def baseline(self):
        """Bind a matching authored baseline through the actual curator command."""
        self.git("init", "--bare", "--quiet", "--template=", "--object-format=sha1")
        self.repo.chmod(0o700)
        self.git(f"--work-tree={self.home}", "add", "--", "omni-knowledge.json", self.text_root)
        base = self.git("commit-tree", self.git("write-tree"), "-m", "Fixture baseline")
        self.git("update-ref", "refs/heads/main", base)
        assert self.approve("bind", "history-bind", "--baseline", "refs/heads/main",
                            "--name", "Fixture", "--email", "fixture@example.invalid",
                            "--unsigned")["base"] == base
        return base

    def draft(self, proposal, base, path, content):
        """Draft exact fixture bytes against the current selected base."""
        self.input.write_bytes(content)
        self.call("propose", proposal, path, "--base", base, "--file", str(self.input),
                  "--operation-id", f"draft-{proposal}")
        return self.call("proposal-diff", proposal)

    def publish(self, diff, operation):
        """Confirm the exact fixture proposal tuple and return its installed revision."""
        return self.approve(operation, "publish", diff["proposal_id"], "--base", diff["base"],
                            "--candidate", diff["candidate"], "--diff-digest", diff["diff_digest"],
                            "--operation-id", operation)["commit_id"]


def direct_publications(binary, root, harness, case):
    """Run the stdio consumer across two confirmed 0.3 publications and a child takeover."""
    from okf_shared_publication import RULE, propose, publish_schema, shared_notebook

    journey = shared_notebook(Path(binary), Path(root))
    target = journey.home / RULE
    first = target.read_text().replace('"task:calibrate"', '"task:calibrate", "path:src/a"')
    target.write_text(first)
    # Both the JSON text and structured form must fit. A quoted page fits on its own.
    large = (journey.home / "pages/basis.md").read_text().replace("Reference weight", "Large page")
    # Exercise the frame limit without exhausting the separate line-scan budget.
    (journey.home / "pages/large.md").write_text(large + ('"' * 1_000 + "\n") * 300)
    (journey.home / "raw/loose.md").write_text("before each syntheticrawonly")
    initial = publish_schema(journey)

    def check(revision, *, denied=False):
        """Start a fresh client with only the selected temporary paths and proven revisions."""
        env = {**journey.env, "OMNI_RULES_HOME": str(journey.home), "OMNI_RULES_INITIAL": initial,
               "OMNI_RULES_CURRENT": revision, "OMNI_RULES_DENIED": str(int(denied))}
        subprocess.run([harness, "--exact", case, "--nocapture"], env=env, stdout=sys.stderr,
                       timeout=180, check=True)
        if not denied:
            assert journey.call("health")["pending_proposals"] == 0

    check(initial)
    change = propose(journey, initial, "new-guidance", first.replace("each batch", "each revised batch"))
    assert change.returncode == 0, change.stderr
    current = journey.publish(journey.call("proposal-diff", "new-guidance"), "publish-new-guidance")
    assert current != initial
    check(current)
    journey.call("init", str(target.parent))
    check(current, denied=True)


if __name__ == "__main__" and sys.argv[1] == "--direct":
    direct_publications(*sys.argv[2:])
elif __name__ == "__main__":
    for text_root in ("pages", "wiki"):
        with tempfile.TemporaryDirectory(prefix="governed-rules-", dir=Path.cwd()) as directory:
            journey = Journey(Path(sys.argv[1]), Path(directory), text_root)
            exercise(journey, "Review SWE code before landing.", text_root)
