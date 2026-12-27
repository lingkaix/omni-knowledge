"""Public History, governed Search and Rules journeys for the shared OKF 0.3 notebook."""

import hashlib
import json
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile

from governed_rules import Journey, SCHEMA
from governed_search_capacity import (
    GovernedSearch, PAGE, PAGE_COUNT, RAW, SOURCE_COUNT, TERM, file_count, query_stdio,
)

BUNDLE = Path("tests/fixtures/okf-shared")
RULE = "pages/rules/calibration.md"
SUBJECT = "task:calibrate"
TERM_EDIT = "batchquartz"
ACTOR = "agent:calibration"


def shared_notebook(binary, root, library):
    """Install only the shared fixtures under their portable library ID before binding History."""
    j = Journey(binary, root, "pages")
    marker = j.home / "omni-knowledge.json"
    config = json.loads(marker.read_bytes())
    config.update(library_id=library, convention_version="0.3")
    marker.write_text(json.dumps(config))
    j.repo = j.repo.rename(j.repo.with_name(library))
    (j.home / "pages").rename(root / "init-pages")
    shutil.copytree(BUNDLE / "pages", j.home / "pages")
    return j


def publish_schema(j):
    """Turn the adopted baseline into a verified publication through a real schema proposal."""
    diff = j.draft("scope", j.baseline(), SCHEMA, (BUNDLE / SCHEMA).read_bytes())
    return j.publish(diff, "publish-scope")


def propose(j, base, name, text, agent=ACTOR):
    """Return the unmodified CLI result for one rule proposal against the selected revision."""
    j.input.write_text(text)
    return j.ordinary("propose", name, RULE, "--base", base, "--file", str(j.input),
                      "--agent", agent, "--operation-id", "draft-" + name)


def conflict(j, diff, operation):
    """History must reject a changed or stale tuple before it asks the curator for consent."""
    args = j.argv("publish", diff["proposal_id"], "--base", diff["base"], "--candidate",
                  diff["candidate"], "--diff-digest", diff["diff_digest"], "--operation-id", operation)
    result = subprocess.run(["script", "-qec", shlex.join(args), "/dev/null"],
                            input=b"", env=j.env, capture_output=True, timeout=45)
    assert result.returncode == 1 and b"Conflict" in result.stdout, result.stdout
    assert b"to confirm." not in result.stdout


def active_rule(j):
    """Read the complete applicable page without accepting a partial or unrelated rule."""
    result = j.call("rules", "--applies-to", SUBJECT)
    assert result["complete"] and not result["omitted_rule_ids"]
    rule, = result["rules"]
    assert rule["id"] == RULE
    return rule["content"]


def publish_edit(j, workspace):
    """Require the accepted result to change only at publication of the inspected candidate."""
    base = publish_schema(j)
    original = (BUNDLE / RULE).read_text()
    assert active_rule(j) == original
    edited = original.replace("each batch", "each " + TERM_EDIT)
    edited = edited.replace("review-state: accepted", "review-state: user-authored")
    verified = 'verified: {by: "human:curator", at: "2026-02-01T00:00:00Z"}\n'
    foreign = "ws_018fd2fb-90e5-7000-8000-000000000777"
    for name, text, agent in [
        ("human", edited, "human:curator"),
        ("verification", edited.replace("generated:", verified + "generated:"), ACTOR),
        ("foreign", edited.replace(workspace, foreign), ACTOR),
    ]:
        assert propose(j, base, name, text, agent).returncode == 1, name
        assert j.ordinary("proposal-diff", name).returncode != 0
    stale = j.draft("obsolete", base, RULE, (original + "\nEarlier draft.\n").encode())
    submitted = propose(j, base, "revise", edited)
    assert submitted.returncode == 0, submitted.stderr
    diff = j.call("proposal-diff", "revise")
    assert diff["base"] == base and diff["affected_paths"] == [RULE]
    assert diff["candidate"] == json.loads(submitted.stdout)["candidate"]
    assert hashlib.sha256(diff["patch"].encode()).hexdigest() == diff["diff_digest"]
    assert TERM_EDIT in diff["patch"] and ACTOR in diff["patch"]
    conflict(j, dict(diff, diff_digest="0" * 64), "wrong-digest")
    assert active_rule(j) == original
    assert (j.home / RULE).read_text() == original
    revision = j.publish(diff, "publish-revision")
    conflict(j, stale, "publish-obsolete")
    accepted = (j.home / RULE).read_bytes()
    blob = j.git("rev-parse", diff["candidate"] + ":" + RULE)
    assert blob == j.git("hash-object", str(j.home / RULE))
    assert (j.home / "pages/basis.md").read_bytes() == (BUNDLE / "pages/basis.md").read_bytes()
    assert j.call("validate", RULE)["conformance"] == "scope-schema-valid"
    return revision, accepted


def check_recall(j, revision, accepted, workspace):
    """Check evidence, access, and rule selection after an unpublished edit to the live page."""
    target = j.home / RULE
    target.write_text("Unpublished replacement.")
    try:
        assert active_rule(j).encode() == accepted
        assert j.call("rules", "--applies-to", "task:other")["rules"] == []
        listing = j.call("list", "--pages")
        assert listing["notebook_revision"] == revision
        assert sorted(p["page_id"] for p in listing["pages"]) == ["basis", "rules/calibration"]
        page = j.call("read", "rules/calibration", "--revision", revision)
        assert page["content"].encode() == accepted
        citation = f"openkit:page/workspace/{workspace}/kb_018fd2fb-90e5-7000-8000-000000000001/basis"
        for result in (j.call("search", TERM_EDIT, "--canonical"), query_stdio(j, TERM_EDIT)):
            group, = result["groups"]
            hit, = group["files"]
            assert hit["source"]["path"] == RULE and hit["notebook_revision"] == revision
            assert hit["content_digest"] == hashlib.sha256(accepted).hexdigest()
            assert hit["source_refs"] == [citation]
        assert "ten grams" in j.call("read", "basis", "--revision", revision)["content"]
        marker = j.home / "omni-knowledge.json"
        prior = marker.read_bytes()
        config = json.loads(prior)
        config["exposure"].setdefault("excluded_paths", []).append("pages/basis.md")
        marker.write_text(json.dumps(config))
        try:
            for result in (j.call("search", TERM_EDIT, "--canonical", "--include-inactive"),
                           query_stdio(j, TERM_EDIT)):
                group, = result["groups"]
                assert group["files"] == [] and group["returned_files"] == 0
                assert RULE not in json.dumps(result) and citation not in json.dumps(result)
            assert j.call("rules", "--applies-to", SUBJECT)["rules"] == []
        finally:
            marker.write_bytes(prior)
    finally:
        target.write_bytes(accepted)


def capacity(j):
    """Replay issue 7 with v2 bytes and unchanged page, source and retrieval limits."""
    sample = (BUNDLE / "pages/basis.md").read_text()
    (j.home / PAGE).write_text(sample + "\n" + TERM + "\n")
    hidden = j.home / "pages/restricted.md"
    hidden.write_text(hidden.read_text() + "\n" + TERM + " restrictedquartz\n")
    for n in range(PAGE_COUNT - file_count(j.home, "pages")):
        (j.home / f"pages/reference-{n}.md").write_text(sample)
    assert file_count(j.home, "pages") == PAGE_COUNT
    publish_schema(j)
    (j.home / PAGE).write_text("Unpublished.")
    (j.home / RAW).write_text(TERM)
    args = ["--canonical", "--limit", "3", "--include-sources"]
    expected = [(PAGE, None), (RAW, "ungoverned_source")]
    control = GovernedSearch()
    control.check_group(j.call("search", TERM, *args), expected, False)
    limited, = j.call("search", TERM, "--canonical", "--include-sources", "--limit", "1")["groups"]
    assert len(limited["files"]) == 1 and limited["limit_reached"]
    assert limited["coverage"]["enumeration"] == "complete"
    for n in range(SOURCE_COUNT - file_count(j.home, "raw", "sources")):
        (j.home / f"sources/pointer-{n}.md").write_text("pointerquartz")
    assert file_count(j.home, "raw", "sources") == SOURCE_COUNT
    control.check_group(j.call("search", TERM, "--canonical"), [(PAGE, None)], False)
    for search in (lambda term: j.call("search", term, *args), lambda term: query_stdio(j, term)):
        matches = search(TERM)
        control.check_group(matches, expected, True)
        assert matches["groups"][0]["returned_files"] == 2
        assert "restrictedquartz" not in json.dumps(matches)
        assert "pages/restricted.md" not in json.dumps(matches)
        control.check_group(search("absentquartz"), [], True)
        group, = search("pointerquartz")["groups"]
        assert group["coverage"]["enumeration"] == "partial"
        assert group["coverage"]["stopped_reason"] == "budget_exhausted"
        assert len(group["files"]) == 3
        for hit in group["files"]:
            assert hit["source"]["path"].startswith("sources/pointer-")
            assert hit["governance"] == "ungoverned_source"
    legacy = j.ordinary("search", TERM, "--include-sources")
    assert legacy.returncode == 0
    control.assertCountEqual([(x["path"], x.get("governance")) for x in json.loads(legacy.stdout)],
                             expected)
    control.assertRegex(legacy.stderr.lower(), rb"partial|incomplete")
    # A missing publication is a delivery failure even when the optional scan would stop early.
    j.env["OMNI_HISTORY_ROOT"] = str(j.home.parent / "missing-history")
    failed = j.ordinary("search", TERM, *args)
    assert failed.returncode != 0 and json.loads(failed.stdout)["result"]["error"]["code"] == "offline"


def previous_review(j):
    """A previously verified rule keeps its history through an agent edit but loses current trust."""
    target = j.home / RULE
    verified = 'verified: {by: "human:curator", at: "2026-02-01T00:00:00Z"}\n'
    target.write_text(target.read_text().replace("generated:", verified + "generated:"))
    base = publish_schema(j)
    text = active_rule(j).replace("each batch", "each " + TERM_EDIT)
    altered = text.replace("human:curator", "human:reviewer")
    assert propose(j, base, "altered", altered).returncode == 1
    assert j.ordinary("proposal-diff", "altered").returncode != 0
    submitted = propose(j, base, "preserved", text)
    assert submitted.returncode == 0, submitted.stderr
    return j.publish(j.call("proposal-diff", "preserved"), "publish-preserved")


def exercise():
    """Dispatch a single test. Native inspection inherits only this journey's disposable roots."""
    binary, library, workspace, action, harness = sys.argv[1:]
    with tempfile.TemporaryDirectory(dir=Path.cwd()) as scratch:
        j = shared_notebook(Path(binary), Path(scratch), library)
        j.workspace = workspace
        if action == "capacity":
            capacity(j)
            return
        if action == "shared_rule_authorship":
            revision = previous_review(j)
        else:
            revision, accepted = publish_edit(j, workspace)
            check_recall(j, revision, accepted, workspace)
        env = {**j.env, "OMNI_SHARED_REVISION": revision, "OMNI_SHARED_HOME": str(j.home)}
        subprocess.run([harness, "--exact", action], env=env, stdout=sys.stderr, timeout=90, check=True)


if __name__ == "__main__":
    exercise()
