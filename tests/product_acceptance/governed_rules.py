#!/usr/bin/env python3
"""Exercise rule push and health against an actual, disposable publication."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import uuid

SUBJECT = "v021:swe-review"
RULE = "pages/eng-reviewer-1204.md"
SECOND = "pages/second-rule.md"
SCHEMA = "schema/scope-schema.yaml"


def exercise(journey, ruling):
    """Prove the CLI contract using a journey that owns only disposable state."""
    pin = "2001-01-01T00:00:00Z"
    uri = (f"openkit:page/workspace/{journey.workspace}/"
           "kb_018fd2fb-90e5-7000-8000-000000000001/held")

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
        (journey.home / path).write_text(f"---\n{yaml}\n---\n\n{body}\n")

    # An adopted baseline alone is insufficient. A real Storage publication provides the receipt.
    assert journey.ordinary("rules", "--applies-to", SUBJECT).returncode != 0
    write(RULE, ruling + "\n\n[Broken](./absent.md) and [Present](./second-rule.md).",
          enforced_by=["none"], review_by=pin, supersedes=["pages/retired.md"])
    write(SECOND, "Additional review rule. 東京", applies_to=[SUBJECT, "second-subject"],
          enforced_by=["check:review"])
    write("pages/retired.md", "Retired rule.", openkit_status="superseded")
    write("pages/draft.md", "Draft rule.", openkit_status="draft")
    write("pages/restricted.md", "Restricted rule.", sensitivity="restricted")
    write("pages/expired.md", "Expired rule.", stale_after=pin)
    write("pages/event.md", "Event-expired rule.", valid_until_event="fixture:closed")
    write("pages/held.md", "Conflicted rule.")
    write("pages/unrelated.md", "Rule for a different task.", applies_to=["unrelated"])
    write("pages/conflict.md", "An unresolved observation.", type="Observation",
          conflict_status="unresolved", subject_refs=[uri])
    (journey.home / "pages/invalid.md").write_text("# Invalid rule")
    base = journey.baseline()
    assert journey.ordinary("rules", "--applies-to", SUBJECT).returncode != 0
    schema = (
        "schema_version: openkit-scope-knowledge-schema-v1\n"
        "allowed_types: [Rule, Observation]\n"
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

    complete = rules()
    assert complete["complete"] and complete["omitted_rule_ids"] == []
    assert [rule["id"] for rule in complete["rules"]] == [RULE, SECOND]
    assert ruling in complete["rules"][0]["content"]
    journey.call("index", "--force")
    assert rules() == complete
    (journey.home / RULE).write_text("Unpublished live edit.")
    assert rules() == complete
    assert rules("--budget-bytes", "0") == {
        "rules": [], "complete": False, "omitted_rule_ids": [RULE, SECOND],
    }
    size = len(json.dumps(complete["rules"], ensure_ascii=False, separators=(",", ":")).encode())
    assert rules("--budget-bytes", str(size)) == complete
    tight = rules("--budget-bytes", str(size - 1))
    assert tight["complete"] is False
    assert tight["rules"] == complete["rules"][:1] and tight["omitted_rule_ids"] == [SECOND]
    assert journey.call("rules", "--applies-to", SUBJECT.upper()) == {
        "rules": [], "complete": True, "omitted_rule_ids": [],
    }
    health = journey.call("health")
    assert health["unbacked_active_rules"] == 1 and health["overdue_reviews"] == 1
    assert health["unresolved_conflicts"] == 1 and health["broken_links"] == 1
    assert health["pending_proposals"] == 1 and health["max_pending_proposal_age_seconds"] >= 0

    # Publishing the new schema changes eligibility and clears the pending count.
    journey.publish(pending, "publish-event-state")
    assert [rule["id"] for rule in rules()["rules"]] == [RULE, "pages/event.md", SECOND]
    health = journey.call("health")
    assert health["pending_proposals"] == 0 and health["max_pending_proposal_age_seconds"] is None


class Journey:
    """Run CLI operations with a private native cache and external History repository."""

    def __init__(self, binary, root):
        """Initialize a fresh selected library and a restricted child environment."""
        self.binary = binary.resolve()
        self.home = root / "library"
        self.env = {
            "PATH": os.defpath, "LC_ALL": "C.UTF-8", "GIT_CONFIG_NOSYSTEM": "1",
            "GIT_CONFIG_GLOBAL": "/dev/null", "OMNI_CACHE_DIR": str(root / "cache"),
            "OMNI_HISTORY_ROOT": str(root / "history"), "GIT_AUTHOR_NAME": "Fixture",
            "GIT_AUTHOR_EMAIL": "fixture@example.invalid", "GIT_COMMITTER_NAME": "Fixture",
            "GIT_COMMITTER_EMAIL": "fixture@example.invalid",
        }
        self.call("init", str(self.home))
        library = json.loads((self.home / "omni-knowledge.json").read_text())["library_id"]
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
        """Answer the explicit curator prompt in an isolated PTY using system script."""
        import shlex
        result = subprocess.run(
            ["script", "-qec", shlex.join(self.argv(*args)), "/dev/null"],
            input=f"approve {token}\n", text=True, capture_output=True, env=self.env, timeout=45)
        assert result.returncode == 0, (args[0], result.returncode, result.stdout)
        return next(json.loads(line) for line in reversed(result.stdout.splitlines())
                    if line.startswith("{"))

    def baseline(self):
        """Bind a matching authored baseline through the actual curator command."""
        self.git("init", "--bare", "--quiet", "--template=", "--object-format=sha1")
        self.repo.chmod(0o700)
        self.git(f"--work-tree={self.home}", "add", "--", "omni-knowledge.json", "pages")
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


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="governed-rules-", dir=Path.cwd()) as directory:
        exercise(Journey(Path(sys.argv[1]), Path(directory)), "Review SWE code before landing.")
