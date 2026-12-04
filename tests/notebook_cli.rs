//! Verify revision-bound CLI evidence and reads through native History and Storage.

use knowledge_core::{
    admission::{Account, Configuration, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::{Key, Outcome, Priority, Submission},
};
use knowledge_history::{
    Change, Confirmation, Destination, History, Mode, Oid, OwnerContext, Request, State,
};
use knowledge_storage::{Expected, Phase, Scope, Store, WriteContext, WritePolicy, okf};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::Instant,
};

const MIB: u64 = 1024 * 1024;
const CITED: &str = "notebook/cited";
const CITED_PATH: &str = "pages/notebook/cited.md";
const LINKED: &str = "notebook/linked";
const LINKED_PATH: &str = "pages/notebook/linked.md";
const SUCCESSOR: &str = "notebook/successor";
const SUCCESSOR_PATH: &str = "pages/notebook/successor.md";
const TERM: &str = "notebookcitationorchid";

/// Native write approval confined to this synthetic library's authored tree.
struct FixturePolicy(String);

impl WritePolicy for FixturePolicy {
    /// Supply the actual fixture identity under an unchanging test curator selection.
    fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
        Ok(WriteContext {
            library_id: self.0.clone(),
            revision: 1,
            text_root: "pages".into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: Vec::new(),
        })
    }
}

/// Own a synthetic library, private History namespace and same-volume process scratch.
struct Fixture {
    _directory: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    history_root: PathBuf,
    cache: PathBuf,
    temporary: PathBuf,
    process_home: PathBuf,
    setup_cache: PathBuf,
    library: String,
}

impl Fixture {
    /// Initialize the actual public library and select only private, disposable directories.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let home = root.join("library");
        let history_root = root.join("history");
        let cache = root.join("query-cache");
        let temporary = root.join("query-temp");
        let process_home = root.join("process-home");
        let setup_cache = root.join("setup-cache");
        for path in [
            &history_root,
            &cache,
            &temporary,
            &process_home,
            &setup_cache,
        ] {
            DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let kb = omni_knowledge::KnowledgeBase::init(&home, "Notebook evidence fixture").unwrap();
        let library = kb.config.library_id.unwrap();
        let repo = history_root.join(&library);
        Self {
            _directory: directory,
            home,
            repo,
            history_root,
            cache,
            temporary,
            process_home,
            setup_cache,
            library,
        }
    }

    /// Run the real CLI in its own process with only the fixture's native data roots.
    fn output(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_omni"))
            .env("HOME", &self.process_home)
            .env("XDG_CACHE_HOME", &self.cache)
            .env("TMPDIR", &self.temporary)
            .env("OMNI_CACHE_DIR", &self.cache)
            .env("OMNI_HISTORY_ROOT", &self.history_root)
            .arg("--root")
            .arg(&self.home)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// Require a successful invocation and parse its public JSON response.
    fn json(&self, args: &[&str]) -> Value {
        let response = self.output(args);
        assert_success(args, &response);
        serde_json::from_slice(&response.stdout).unwrap()
    }

    /// Verify that a denied revision or page delivers a typed error without any page bytes.
    fn refuses_read(&self, page: &str, revision: &Oid, expected_code: &str) {
        let result = self.output(&["--json", "read", page, "--revision", revision.as_str()]);
        assert!(
            !result.status.success(),
            "read disclosed {page}@{revision:?}"
        );
        assert!(result.stdout.is_empty(), "refusal returned page data");
        let error: Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_eq!(error["code"], expected_code, "unexpected refusal {error}");
    }
}

/// Assert successful execution with diagnostics from the entirely synthetic fixture.
fn assert_success(args: &[&str], response: &Output) {
    assert!(
        response.status.success(),
        "{args:?} failed ({})\n{}",
        response.status,
        String::from_utf8_lossy(&response.stderr),
    );
}

/// Construct a conforming Decision and preserve a non-ASCII body with no final newline.
fn decision(workspace: &str, title: &str, body: &str, sensitivity: &str, extra: &str) -> String {
    format!(
        "---\ntype: Decision\ntitle: {title}\nschema_version: openkit-scope-knowledge-schema-v1\n\
         openkit_status: active\nscope: {{kind: workspace, workspaceId: {workspace}}}\n\
         required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
         review_state: user-authored\nsensitivity: {sensitivity}\nfreshness: current\n\
         created_at: 2024-01-01T00:00:00Z\nupdated_at: 2024-01-01T00:00:00Z\n\
         {extra}---\n# {title}\n\n{body}"
    )
}

/// Compute the expected exact content digest independently of any read or search response.
fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A single authored change of exact bytes in the selected text tree.
fn change(path: &str, text: &str) -> Change {
    Change {
        path: path.into(),
        text: Some(text.into()),
    }
}

/// Prepare and publish an isolated draft, then capture the real exact confirmation tuple.
fn propose(
    history: &History,
    claim: &knowledge_core::jobs::Claim,
    id: &str,
    base: &Oid,
    changes: Vec<Change>,
) -> Confirmation {
    let request = Request {
        operation_id: format!("draft-{id}"),
        base: Some(base.clone()),
        destination: Destination::Proposal {
            proposal_id: id.into(),
        },
        changes,
    };
    let pending = history.prepare(&request, claim).unwrap();
    assert!(matches!(
        history.publish(&request.operation_id, claim).unwrap(),
        State::Published(_)
    ));
    let diff = history.proposal_diff(id, claim).unwrap();
    assert_eq!(diff.expected_base.as_ref(), Some(base));
    let candidate = pending.candidate.unwrap();
    assert_eq!(diff.proposal.candidate, candidate);
    Confirmation {
        proposal_id: id.into(),
        base: base.clone(),
        candidate,
        diff_digest: diff.comparison.diff_digest,
    }
}

/// Apply real curator confirmation to the exact prepared integration through Storage.
fn publish(
    store: &Store<FixturePolicy>,
    history: &History,
    scope: &Scope<'_>,
    confirmation: &Confirmation,
) -> Oid {
    let result = store
        .apply_confirmation(
            history,
            &format!("publish-{}", confirmation.proposal_id),
            confirmation,
            scope,
        )
        .unwrap();
    assert_eq!(result.phase, Phase::SavedLocal);
    assert!(result.current_matches);
    result.prepared.unwrap().candidate.unwrap()
}

/// Assert that list identifies the accepted snapshot, with exactly the expected eligible pages.
fn assert_list(fixture: &Fixture, revision: &Oid, expected: &[(&str, &str)]) {
    let listed = fixture.json(&["--json", "list", "--pages"]);
    assert_eq!(listed["library_id"], fixture.library);
    assert_eq!(listed["notebook_revision"], revision.as_str());
    let mut pages: Vec<_> = listed["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            (
                entry["page_id"].as_str().unwrap(),
                entry["title"].as_str().unwrap(),
            )
        })
        .collect();
    pages.sort_unstable();
    let mut expected = expected.to_vec();
    expected.sort_unstable();
    assert_eq!(pages, expected);
}

/// Assert the same evidence fields in canonical and retained array search output.
fn assert_hit(
    fixture: &Fixture,
    revision: &Oid,
    bytes: &str,
    source_ref: &str,
    successors: &[&str],
    stale_review: bool,
) {
    let canonical = fixture.json(&["--json", "search", TERM, "--mode", "literal", "--canonical"]);
    let retained = fixture.json(&["--json", "search", TERM, "--mode", "literal"]);
    let hits = canonical["groups"][0]["files"].as_array().unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(retained.as_array().unwrap().len(), 1);
    let digest = sha(bytes.as_bytes());
    for hit in [&hits[0], &retained[0]] {
        assert_eq!(hit["page_id"], CITED);
        assert_eq!(hit["notebook_revision"], revision.as_str());
        assert_eq!(hit["content_digest"], digest);
        assert_eq!(hit["representation_digest"], digest);
        assert_eq!(hit["source_refs"], json!([source_ref]));
        assert_eq!(hit["superseded_by"], json!(successors));
        assert_eq!(hit["stale_review"], stale_review);
    }
}

/// U3 cites an accepted page, reopens its exact past bytes and honors current access changes.
#[test]
fn notebook_cli_reads_only_admitted_accepted_revisions() {
    let fixture = Fixture::new();
    let marker = fixture.home.join("omni-knowledge.json");
    let marker_bytes = fs::read(&marker).unwrap();
    let account = Account::start(
        File::open(&fixture.setup_cache).unwrap(),
        Configuration {
            memory_bytes: Some(512 * MIB),
            storage_bytes: Some(1024 * MIB),
        },
        Scheduling {
            max_pending: 8,
            max_records: 16,
            max_descriptor_bytes: 128 * 1024,
            per_mount: 1,
        },
    )
    .unwrap();
    let version = ContentDigest::new(sha(&marker_bytes)).unwrap();
    let recipe = ContentDigest::new(sha(b"notebook-cli-publication-fixture")).unwrap();
    let key = Key {
        context: "notebook-cli-fixture",
        library: &fixture.library,
        source: "pages",
        mount: None,
        version: &version,
        recipe: &recipe,
        processor: &recipe,
    };
    let budget = Budget {
        max_files: 192,
        max_bytes: 8 * MIB,
        max_millis: 180_000,
        max_memory_bytes: 96 * MIB,
    };
    let submission = account
        .submit(Submission {
            key,
            operation_id: "notebook-fixture-setup",
            job_id: "notebook-fixture-setup",
            budget,
            reservation: History::required_resources(&budget).unwrap(),
            priority: Priority::Normal,
            max_attempts: 1,
        })
        .unwrap();
    let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
    assert_eq!(claim.job(), submission.job);
    let scope = Scope {
        claim: &claim,
        key,
        scratch_bytes: 16 * MIB,
    };
    let owner = OwnerContext {
        name: "Notebook fixture".into(),
        email: "fixture@example.invalid".into(),
        agent: None,
        tool: None,
        session: None,
        mode: Mode::UnsignedExplicit,
    };
    let history =
        History::init(&fixture.repo, &fixture.home, "pages", owner.clone(), &claim).unwrap();
    fs::set_permissions(&fixture.repo, fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::open(
        &fixture.home,
        &fixture.library,
        "history",
        FixturePolicy(fixture.library.clone()),
    )
    .unwrap();

    let workspace = okf::workspace_id(fixture.library.parse().unwrap());
    let linked = decision(
        &workspace,
        "Linked source",
        "Pinned reference bytes",
        "normal",
        "source_refs: []\n",
    );
    let bootstrap = store
        .apply(
            &history,
            &Request {
                operation_id: "fixture-bootstrap".into(),
                base: None,
                destination: Destination::Accepted,
                changes: vec![change(LINKED_PATH, &linked)],
            },
            &[Expected {
                path: LINKED_PATH.into(),
                version: store.observe(LINKED_PATH, &scope).unwrap(),
            }],
            &scope,
        )
        .unwrap();
    assert_eq!(bootstrap.phase, Phase::SavedLocal);
    let base = bootstrap.prepared.unwrap().candidate.unwrap();
    let source_ref = format!(
        "openkit:page/workspace/{workspace}/kb_018fd2fb-90e5-7000-8000-000000000001/{LINKED}@sha256:{}",
        sha(linked.as_bytes()),
    );
    let references = format!("source_refs: [\"{source_ref}\"]\n");
    let original_bytes = decision(
        &workspace,
        "First citation",
        &format!("{TERM} original café"),
        "normal",
        &format!("{references}review_by: 2000-01-01T00:00:00Z\n"),
    );
    let original = propose(
        &history,
        &claim,
        "first",
        &base,
        vec![change(CITED_PATH, &original_bytes)],
    );
    let first = publish(&store, &history, &scope, &original);
    assert_hit(&fixture, &first, &original_bytes, &source_ref, &[], true);
    assert_list(
        &fixture,
        &first,
        &[(CITED, "First citation"), (LINKED, "Linked source")],
    );

    let later_bytes = decision(
        &workspace,
        "Later citation",
        &format!("{TERM} later café"),
        "normal",
        &format!("{references}review_by: 2099-01-01T00:00:00Z\n"),
    );
    let successor = decision(
        &workspace,
        "Successor",
        "A separate later decision",
        "normal",
        &format!("source_refs: []\nsupersedes: [\"{CITED}\"]\n"),
    );
    let agent_history = History::open(
        &fixture.repo,
        &fixture.home,
        "pages",
        OwnerContext {
            agent: Some("notebook-fixture-agent".into()),
            tool: Some("propose".into()),
            session: Some("notebook-fixture-session".into()),
            ..owner
        },
        &claim,
    )
    .unwrap();
    let pending = propose(
        &agent_history,
        &claim,
        "later",
        &first,
        vec![
            change(CITED_PATH, &later_bytes),
            change(SUCCESSOR_PATH, &successor),
        ],
    );
    let attributed = agent_history.version(&pending.candidate, &claim).unwrap();
    assert_eq!(
        attributed.attribution.agent.as_deref(),
        Some("notebook-fixture-agent")
    );
    drop(agent_history);
    fixture.refuses_read(CITED, &pending.candidate, "not_found");
    let later = publish(&store, &history, &scope, &pending);
    assert_ne!(first, later);
    fixture.refuses_read(CITED, &pending.candidate, "not_found");
    assert_list(
        &fixture,
        &later,
        &[
            (CITED, "Later citation"),
            (LINKED, "Linked source"),
            (SUCCESSOR, "Successor"),
        ],
    );
    assert_hit(
        &fixture,
        &later,
        &later_bytes,
        &source_ref,
        &[SUCCESSOR],
        false,
    );
    let undated = fixture.json(&[
        "--json",
        "search",
        "Pinned reference bytes",
        "--mode",
        "literal",
        "--canonical",
    ]);
    let undated_hits = undated["groups"][0]["files"].as_array().unwrap();
    assert_eq!(undated_hits.len(), 1);
    assert_eq!(undated_hits[0]["page_id"], LINKED);
    assert!(undated_hits[0].get("stale_review").is_none());

    let older = fixture.json(&["--json", "read", CITED, "--revision", first.as_str()]);
    assert_eq!(older["library_id"], fixture.library);
    assert_eq!(older["page_id"], CITED);
    assert_eq!(older["notebook_revision"], first.as_str());
    assert_eq!(older["content_digest"], sha(original_bytes.as_bytes()));
    assert_eq!(older["content"], original_bytes);
    let plain = fixture.output(&["read", CITED, "--revision", first.as_str()]);
    assert_success(&["read", CITED, "--revision", first.as_str()], &plain);
    assert_eq!(plain.stdout, original_bytes.as_bytes());
    let current = fixture.json(&["--json", "read", CITED]);
    assert_eq!(current["notebook_revision"], later.as_str());
    assert_eq!(current["content"], later_bytes);

    let mut restricted: Value = serde_json::from_slice(&marker_bytes).unwrap();
    restricted["exposure"]["excluded_paths"] = json!([CITED_PATH]);
    fs::write(&marker, serde_json::to_vec(&restricted).unwrap()).unwrap();
    fixture.refuses_read(CITED, &first, "not_exposed");
    assert_list(
        &fixture,
        &later,
        &[(LINKED, "Linked source"), (SUCCESSOR, "Successor")],
    );
    fs::write(&marker, &marker_bytes).unwrap();

    let sensitive = decision(
        &workspace,
        "Confidential citation",
        &format!("{TERM} confidential café"),
        "confidential",
        &references,
    );
    let withheld = propose(
        &history,
        &claim,
        "sensitivity",
        &later,
        vec![change(CITED_PATH, &sensitive)],
    );
    let restricted_revision = publish(&store, &history, &scope, &withheld);
    fixture.refuses_read(CITED, &first, "not_exposed");
    fixture.refuses_read(CITED, &restricted_revision, "not_exposed");

    let deleted = decision(
        &workspace,
        "Deleted citation",
        &format!("{TERM} tombstone café"),
        "normal",
        &references,
    )
    .replacen(
        "openkit_status: active\n",
        "openkit_status: deleted\nstatus: deprecated\n",
        1,
    );
    let tombstone_report = okf::validate(
        fixture.library.parse().unwrap(),
        "notebook/cited.md",
        &deleted,
        None,
        okf::Check::Existing,
        |_| false,
    );
    assert_eq!(
        tombstone_report.conformance,
        okf::Conformance::ScopeSchemaValid,
        "invalid tombstone fixture: {:?}",
        tombstone_report.errors,
    );
    let tombstone = propose(
        &history,
        &claim,
        "delete",
        &restricted_revision,
        vec![change(CITED_PATH, &deleted)],
    );
    let deleted_revision = publish(&store, &history, &scope, &tombstone);
    fixture.refuses_read(CITED, &first, "not_exposed");
    let inactive = fixture.json(&[
        "--json",
        "search",
        TERM,
        "--mode",
        "literal",
        "--include-inactive",
        "--canonical",
    ]);
    assert_eq!(
        inactive["groups"][0]["generation_id"],
        deleted_revision.as_str()
    );
    assert_eq!(inactive["groups"][0]["files"], json!([]));

    drop((history, store));
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
}
