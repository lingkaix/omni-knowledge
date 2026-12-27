"""Search §Freshness, eligibility and completeness and Service §Query, over real publication."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from governed_rules import Journey, SCHEMA

TERM = "calibrationquartz"
RAW = "raw/weight.md"
PAGE = "pages/scale.md"
# Omni issue 7 fixes the size of the accepted example, not a new product budget.
PAGE_COUNT = 23
SOURCE_COUNT = 2407


def file_count(home, *roots):
    """Count all files below the selected roots, including nested examples from init."""
    return sum(path.is_file() for root in roots for path in (home / root).rglob("*"))


def notebook(journey):
    """Publish a scoped rule, a restricted match and unrelated pages through the curator CLI."""
    header = {
        "type": "Rule", "title": "Calibration", "openkit_status": "active",
        "schema_version": "openkit-scope-knowledge-schema-v1",
        "scope": {"kind": "workspace", "workspaceId": journey.workspace},
        "required_features": ["openkit.knowledge-owner-scope.v1",
                              "openkit.knowledge-git-notebook.v1"],
        "applies_to": ["instrument"], "source_refs": [], "review_state": "user-authored",
        "freshness": "current", "created_at": "2001-01-01T00:00:00Z",
        "updated_at": "2001-01-01T00:00:00Z",
    }
    for index in range(PAGE_COUNT - file_count(journey.home, "pages")):
        path = PAGE if index == 0 else f"pages/reference-{index}.md"
        header["sensitivity"] = "restricted" if index == 1 else "normal"
        fields = "\n".join(f"{key}: {json.dumps(value)}" for key, value in header.items())
        body = TERM if index < 2 else "Unrelated instrument"
        (journey.home / path).write_text(f"---\n{fields}\n---\n\n{body}\n")
    schema = b"""schema_version: openkit-scope-knowledge-schema-v1
allowed_types: [Rule]
allowed_statuses: [draft, active, archived, superseded, invalid, deleted]
allowed_review_states: [unreviewed, user-authored, delegated, accepted, rejected, deferred, needs-review]
allowed_sensitivities: [public, normal, internal, confidential, restricted]
allowed_freshness: [evergreen, time-bound, stale, expired, unknown, current]
"""
    journey.publish(journey.draft("scope", journey.baseline(), SCHEMA, schema), "publish-scope")
    # A live edit cannot replace the accepted page, even if the optional scan runs out.
    (journey.home / PAGE).write_text("unpublished")
    (journey.home / RAW).write_text(TERM)


def query_stdio(journey, term):
    """Return the canonical MCP SearchResult for one search term."""
    query = {
        "library_ids": [journey.repo.name], "keywords": [term], "methods": ["bm25"],
        "include_sources": True, "required_tags": [], "case_sensitive": False,
        "limit": 3, "image_query": None,
        "budget": {"max_files": 1000, "max_bytes": "8388608", "max_millis": 60000,
                   "max_memory_bytes": "536870912"},
    }
    frames = [
        {"jsonrpc": "2.0", "id": 1, "method": "initialize",
         "params": {"protocolVersion": "2025-11-25"}},
        {"jsonrpc": "2.0", "id": 2, "method": "tools/call",
         "params": {"name": "query", "arguments": {"query": query}}},
    ]
    result = subprocess.run([str(journey.binary), "--root", str(journey.home), "serve", "--stdio"],
                            input="".join(json.dumps(frame) + "\n" for frame in frames),
                            env=journey.env, capture_output=True, text=True, timeout=90, check=True)
    replies = {reply["id"]: reply for reply in map(json.loads, result.stdout.splitlines())}
    assert replies[1]["result"]["protocolVersion"] == "2025-11-25"
    response = replies[2]["result"]["structuredContent"]["result"]
    assert "search" in response, response
    return response["search"]


class GovernedSearch(unittest.TestCase):
    """Check the canonical and legacy delivery boundaries on one isolated library."""

    def check_group(self, result, expected, partial):
        """Separate a stopped scan from truncation and check every returned source label."""
        group, = result["groups"]
        hits = [(hit["source"]["path"], hit.get("governance")) for hit in group["files"]]
        self.assertCountEqual(hits, expected)
        self.assertFalse(group["limit_reached"])
        coverage = group["coverage"]
        self.assertEqual(coverage["enumeration"], "partial" if partial else "complete")
        if partial:
            self.assertEqual(coverage["stopped_reason"], "budget_exhausted")
        else:
            self.assertIsNone(coverage["stopped_reason"])

    def test_source_capacity(self):
        """Issue 7: a large optional listing cannot hide results or manufacture a complete miss."""
        with tempfile.TemporaryDirectory(dir=Path.cwd()) as directory:
            journey = Journey(Path(sys.argv[1]), Path(directory), "pages")
            notebook(journey)
            self.assertEqual(file_count(journey.home, "pages"), PAGE_COUNT)
            expected = [(PAGE, None), (RAW, "ungoverned_source")]
            args = ["--canonical", "--limit", "3"]
            sources = [*args, "--include-sources"]
            self.check_group(journey.call("search", TERM, *sources), expected, False)
            limited, = journey.call("search", TERM, "--canonical", "--include-sources",
                                    "--limit", "1")["groups"]
            self.assertEqual(len(limited["files"]), 1)
            self.assertTrue(limited["limit_reached"])
            self.assertEqual(limited["coverage"]["enumeration"], "complete")
            seeded = file_count(journey.home, "raw", "sources")
            for number in range(SOURCE_COUNT - seeded):
                (journey.home / "sources" / f"pointer-{number}.md").write_text("pointerquartz")
            self.assertEqual(file_count(journey.home, "raw", "sources"), SOURCE_COUNT)
            self.check_group(journey.call("search", TERM, *args), [(PAGE, None)], False)
            with self.subTest(face="canonical"):
                self.check_group(journey.call("search", TERM, *sources), expected, True)
            with self.subTest(face="admitted pointers"):
                group, = journey.call("search", "pointerquartz", *sources)["groups"]
                self.assertEqual(group["coverage"]["enumeration"], "partial")
                self.assertEqual(group["coverage"]["stopped_reason"], "budget_exhausted")
                self.assertEqual(len(group["files"]), 3)
                for hit in group["files"]:
                    self.assertTrue(hit["source"]["path"].startswith("sources/"))
                    self.assertEqual(hit["governance"], "ungoverned_source")
            with self.subTest(face="empty"):
                self.check_group(journey.call("search", "absentquartz", *sources), [], True)
            with self.subTest(face="MCP"):
                self.check_group(query_stdio(journey, TERM), expected, True)
            with self.subTest(face="MCP empty"):
                self.check_group(query_stdio(journey, "absentquartz"), [], True)
            with self.subTest(face="legacy"):
                reply = journey.ordinary("search", TERM, "--include-sources")
                self.assertEqual(reply.returncode, 0, reply.stderr)
                hits = json.loads(reply.stdout)
                self.assertIsInstance(hits, list)
                self.assertCountEqual([(row["path"], row.get("governance")) for row in hits], expected)
                self.assertRegex(reply.stderr.lower(), rb"incomplete|partial")


if __name__ == "__main__":
    unittest.main(argv=sys.argv[:1])
