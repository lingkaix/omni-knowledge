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
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Instant,
};

const MIB: u64 = 1024 * 1024;
const MARKER_PATH: &str = "omni-knowledge.json";
const SCHEMA_PATH: &str = "schema/scope-schema.yaml";
const CITED: &str = "notebook/cited";
const CITED_PATH: &str = "pages/notebook/cited.md";
const LINKED: &str = "notebook/linked";
const LINKED_PATH: &str = "pages/notebook/linked.md";
const RESTRICTED: &str = "notebook/restricted";
const RESTRICTED_PATH: &str = "pages/notebook/restricted.md";

/// Run one test case inside an isolated child test process so the process-global admission
/// account and its fixture-owned setup cache drop cleanly on both normal return and unwind.
fn run_isolated(test_name: &str) -> bool {
    if std::env::var_os("OMNI_HISTORICAL_CITATION_CHILD").is_some() {
        return false;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test_name, "--nocapture"])
        .env("OMNI_HISTORICAL_CITATION_CHILD", "1")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("running 1 test"),
        "expected isolated child to run {test_name}:\n{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert!(
        output.status.success(),
        "isolated {test_name} failed ({})\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    true
}

/// Start the process-global admission account against the fixture's scoped setup cache.
fn fixture_account(setup_cache: &Path) -> &'static Account {
    Account::start(
        File::open(setup_cache).unwrap(),
        Configuration {
            memory_bytes: Some(512 * MIB),
            storage_bytes: None,
        },
        Scheduling {
            max_pending: 8,
            max_records: 32,
            max_descriptor_bytes: 128 * 1024,
            per_mount: 1,
        },
    )
    .unwrap()
}

/// Construct a conforming OKF 0.3 Decision page with the requested sensitivity and body.
fn decision_v2(workspace: &str, title: &str, body: &str, sensitivity: &str) -> String {
    format!(
        "---\ntype: Decision\ntitle: {title}\nstatus: stable\nsources: []\n\
         generated:\n  by: process:omni\n  at: \"2026-12-27T00:00:00Z\"\n\
         x-openkit-schema-version: openkit-scope-knowledge-schema-v2\n\
         x-openkit-scope: {{kind: workspace, workspaceId: {workspace}}}\n\
         x-openkit-required-features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
         x-openkit-review-state: user-authored\nx-openkit-sensitivity: {sensitivity}\n\
         x-openkit-freshness: unknown\n---\n# {title}\n\n{body}"
    )
}

/// Apply one synchronized multi-file Storage+History publication for synthetic setup.
fn apply_changes(
    store: &Store<FixturePolicy>,
    history: &History,
    scope: &Scope<'_>,
    operation_id: &str,
    base: Option<Oid>,
    changes: Vec<Change>,
) -> Oid {
    let expected: Vec<Expected> = changes
        .iter()
        .map(|item| Expected {
            path: item.path.clone(),
            version: store.observe(&item.path, scope).unwrap(),
        })
        .collect();
    let result = store
        .apply(
            history,
            &Request {
                operation_id: operation_id.into(),
                base,
                destination: Destination::Accepted,
                changes,
            },
            &expected,
            scope,
        )
        .unwrap();
    assert_eq!(result.phase, Phase::SavedLocal);
    assert!(result.current_matches);
    result.prepared.unwrap().candidate.unwrap()
}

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
            .env_remove("OMNI_NATIVE_TRACE")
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

/// Run a revision check with a published target and settle its native owner claim on success.
fn with_published_target(
    test: &str,
    check: impl FnOnce(&Fixture, &Store<FixturePolicy>, &History, &Scope<'_>, Oid, &str),
) {
    if run_isolated(test) {
        return;
    }
    let fixture = Fixture::new();
    let marker = fixture.home.join(MARKER_PATH);
    let marker_bytes = fs::read(&marker).unwrap();
    let marker_text = String::from_utf8(marker_bytes.clone()).unwrap();
    let account = fixture_account(&fixture.setup_cache);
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
    let base = apply_changes(
        &store,
        &history,
        &scope,
        "fixture-bootstrap",
        None,
        vec![
            change(MARKER_PATH, &marker_text),
            change(LINKED_PATH, &linked),
        ],
    );
    check(&fixture, &store, &history, &scope, base, &linked);
    drop((history, store));
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
}

/// A historical page cannot use a citation to a currently revoked page.
#[test]
fn historical_citation_respects_current_reference_revocation() {
    with_published_target(
        "historical_citation_respects_current_reference_revocation",
        check_reference_revocation,
    );
}

/// Publish a pinned citation against the supplied baseline and check that current revocation wins.
fn check_reference_revocation(
    fixture: &Fixture,
    store: &Store<FixturePolicy>,
    history: &History,
    scope: &Scope<'_>,
    base: Oid,
    linked: &str,
) {
    let workspace = okf::workspace_id(fixture.library.parse().unwrap());
    let source_ref = format!(
        "openkit:page/workspace/{workspace}/kb_018fd2fb-90e5-7000-8000-000000000001/{LINKED}@sha256:{}",
        sha(linked.as_bytes()),
    );
    let references = format!("source_refs: [\"{source_ref}\"]\n");

    let accepted = decision(
        &workspace,
        "Historical citation",
        "REV-MERGE-HISTORIC-CITATION",
        "normal",
        &references,
    );
    let pending = propose(
        history,
        scope.claim,
        "cite",
        &base,
        vec![change(CITED_PATH, &accepted)],
    );
    let earlier = publish(store, history, scope, &pending);
    let control = fixture.json(&["--json", "read", CITED, "--revision", earlier.as_str()]);
    assert_eq!(control["content"], accepted);

    let revoked = linked.replace(
        "openkit_status: active\n",
        "openkit_status: deleted\nstatus: deprecated\n",
    );
    assert_eq!(
        okf::validate(
            fixture.library.parse().unwrap(),
            "notebook/linked.md",
            &revoked,
            None,
            okf::Check::Existing,
            |_| true,
        )
        .conformance,
        okf::Conformance::ScopeSchemaValid,
    );
    let current_bytes = decision(
        &workspace,
        "Current citation",
        "current public page",
        "normal",
        "source_refs: []\n",
    );
    let pending = propose(
        history,
        scope.claim,
        "revoke-evidence",
        &earlier,
        vec![
            change(CITED_PATH, &current_bytes),
            change(LINKED_PATH, &revoked),
        ],
    );
    let latest = publish(store, history, scope, &pending);
    let current = fixture.json(&["--json", "read", CITED]);
    assert_eq!(current["notebook_revision"], latest.as_str());
    assert_eq!(current["content"], current_bytes);
    fixture.refuses_read(LINKED, &latest, "not_exposed");

    let historic = fixture.output(&["--json", "read", CITED, "--revision", earlier.as_str()]);
    if historic.status.success() {
        let observed: Value = serde_json::from_slice(&historic.stdout).unwrap();
        assert_eq!(observed["content"], accepted);
        panic!(
            "historic read returned accepted citation bytes even though the currently revoked reference is not exposed: {}",
            observed["page_id"]
        );
    }
    let error: Value = serde_json::from_slice(&historic.stderr).unwrap();
    assert_eq!(error["code"], "not_exposed");
    assert!(historic.stdout.is_empty());
}

/// A pin preserves the old edge and title, but cannot restore access to either endpoint.
#[test]
fn pinned_backlinks_use_historical_edges_and_current_access() {
    with_published_target(
        "pinned_backlinks_use_historical_edges_and_current_access",
        |fixture, store, history, scope, base, target| {
            let workspace = okf::workspace_id(fixture.library.parse().unwrap());
            let source =
                |title, link| decision(&workspace, title, link, "normal", "source_refs: []\n");
            let first = source("Earlier title", "[target](linked.md)");
            let pending = propose(
                history,
                scope.claim,
                "link",
                &base,
                vec![change(CITED_PATH, &first)],
            );
            let current = || fixture.json(&["--json", "read", LINKED]);
            assert_eq!(current()["facts"]["linked_from"], serde_json::json!([]));
            let earlier = publish(store, history, scope, &pending);
            let updated = source("Later title", "[other](restricted.md)");
            let latest = apply_changes(
                store,
                history,
                scope,
                "retarget",
                Some(earlier.clone()),
                vec![
                    change(CITED_PATH, &updated),
                    change(RESTRICTED_PATH, target),
                ],
            );
            let pinned =
                || fixture.json(&["--json", "read", LINKED, "--revision", earlier.as_str()]);
            assert_eq!(current()["facts"]["linked_from"], serde_json::json!([]));
            let old = pinned();
            assert_eq!(old["notebook_revision"], earlier.as_str());
            assert_eq!(
                old["facts"]["linked_from"],
                serde_json::json!([{"page_id":CITED, "title":"Earlier title", "eligible":true}])
            );
            let restricted =
                |text: &str| text.replace("sensitivity: normal", "sensitivity: confidential");
            let hidden = apply_changes(
                store,
                history,
                scope,
                "hide-source",
                Some(latest),
                vec![change(CITED_PATH, &restricted(&updated))],
            );
            let redacted = pinned();
            assert_eq!(redacted["facts"]["linked_from"], serde_json::json!([]));
            assert!(!redacted.to_string().contains("Earlier title"));
            apply_changes(
                store,
                history,
                scope,
                "hide-target",
                Some(hidden),
                vec![change(LINKED_PATH, &restricted(target))],
            );
            fixture.refuses_read(LINKED, &earlier, "not_exposed");
        },
    );
}

/// Reading a pinned OKF 0.2 revision after converting a library to OKF 0.3 uses the pinned
/// revision's recorded convention while enforcing current read access and visibility.
#[test]
fn historical_read_uses_pinned_revision_convention_across_conversion() {
    if run_isolated("historical_read_uses_pinned_revision_convention_across_conversion") {
        return;
    }
    let fixture = Fixture::new();
    let marker_bytes = fs::read(fixture.home.join(MARKER_PATH)).unwrap();
    let marker_v02 = String::from_utf8(marker_bytes.clone()).unwrap();
    let mut marker_json: Value = serde_json::from_str(&marker_v02).unwrap();
    marker_json["convention_version"] = Value::String("0.3".into());
    let marker_v03 = serde_json::to_string_pretty(&marker_json).unwrap();

    let account = fixture_account(&fixture.setup_cache);
    let version = ContentDigest::new(sha(&marker_bytes)).unwrap();
    let recipe = ContentDigest::new(sha(b"historical-conversion-fixture")).unwrap();
    let key = Key {
        context: "historical-conversion-fixture",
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
            operation_id: "historical-conversion-setup",
            job_id: "historical-conversion-setup",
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
    let history = History::init(&fixture.repo, &fixture.home, "pages", owner, &claim).unwrap();
    fs::set_permissions(&fixture.repo, fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::open(
        &fixture.home,
        &fixture.library,
        "history",
        FixturePolicy(fixture.library.clone()),
    )
    .unwrap();

    let workspace = okf::workspace_id(fixture.library.parse().unwrap());
    let schema_v1 = "schema_version: openkit-scope-knowledge-schema-v1\nallowed_types: [Decision]\nallowed_statuses: [active]\nallowed_review_states: [user-authored]\nallowed_sensitivities: [normal, restricted]\nallowed_freshness: [current]\n";
    let schema_v2 = "schema_version: openkit-scope-knowledge-schema-v2\nallowed_types: [Decision]\nallowed_statuses: [stable]\nallowed_review_states: [user-authored]\nallowed_sensitivities: [normal, restricted]\nallowed_freshness: [unknown]\n";
    let page_v1 = decision(
        &workspace,
        "Conversion Decision",
        "Original OKF 0.2 bytes",
        "normal",
        "source_refs: []\n",
    );
    let restricted_v1 = decision(
        &workspace,
        "Later Restricted",
        "Originally normal in OKF 0.2",
        "normal",
        "source_refs: []\n",
    );
    let rev_02 = apply_changes(
        &store,
        &history,
        &scope,
        "commit-okf-02",
        None,
        vec![
            change(MARKER_PATH, &marker_v02),
            change(SCHEMA_PATH, schema_v1),
            change(CITED_PATH, &page_v1),
            change(RESTRICTED_PATH, &restricted_v1),
        ],
    );

    let page_v2 = decision_v2(
        &workspace,
        "Conversion Decision",
        "Converted OKF 0.3 bytes",
        "normal",
    );
    let restricted_v2 = decision_v2(
        &workspace,
        "Later Restricted",
        "Restricted in OKF 0.3",
        "restricted",
    );
    let rev_03 = apply_changes(
        &store,
        &history,
        &scope,
        "convert-to-okf-03",
        Some(rev_02.clone()),
        vec![
            change(MARKER_PATH, &marker_v03),
            change(SCHEMA_PATH, schema_v2),
            change(CITED_PATH, &page_v2),
            change(RESTRICTED_PATH, &restricted_v2),
        ],
    );

    let current = fixture.json(&["--json", "read", CITED]);
    assert_eq!(current["notebook_revision"], rev_03.as_str());
    assert_eq!(current["content"], page_v2);

    let historic = fixture.json(&["--json", "read", CITED, "--revision", rev_02.as_str()]);
    assert_eq!(historic["notebook_revision"], rev_02.as_str());
    assert_eq!(historic["content"], page_v1);
    assert_eq!(historic["content_digest"], sha(page_v1.as_bytes()));
    assert_eq!(historic["facts"]["freshness"], "current");

    // Current sensitivity restriction still blocks reading the earlier normal revision.
    fixture.refuses_read(RESTRICTED, &rev_02, "not_exposed");
    fixture.refuses_read(RESTRICTED, &rev_03, "not_exposed");

    drop((history, store));
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
}

/// Pinned historical revisions missing a manifest or declaring an unknown/missing convention
/// are refused explicitly as unsupported rather than guessed.
#[test]
fn historical_read_refuses_missing_or_unknown_revision_convention() {
    if run_isolated("historical_read_refuses_missing_or_unknown_revision_convention") {
        return;
    }
    let fixture = Fixture::new();
    let marker_bytes = fs::read(fixture.home.join(MARKER_PATH)).unwrap();
    let marker_v02 = String::from_utf8(marker_bytes.clone()).unwrap();
    let mut unknown_json: Value = serde_json::from_str(&marker_v02).unwrap();
    unknown_json["convention_version"] = Value::String("0.9".into());
    let marker_unknown = serde_json::to_string_pretty(&unknown_json).unwrap();
    let mut omitted_json: Value = serde_json::from_str(&marker_v02).unwrap();
    omitted_json
        .as_object_mut()
        .unwrap()
        .remove("convention_version");
    let marker_omitted = serde_json::to_string_pretty(&omitted_json).unwrap();

    let account = fixture_account(&fixture.setup_cache);
    let version = ContentDigest::new(sha(&marker_bytes)).unwrap();
    let recipe = ContentDigest::new(sha(b"historical-unknown-convention-fixture")).unwrap();
    let key = Key {
        context: "historical-unknown-convention-fixture",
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
            operation_id: "historical-unknown-setup",
            job_id: "historical-unknown-setup",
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
    let history = History::init(&fixture.repo, &fixture.home, "pages", owner, &claim).unwrap();
    fs::set_permissions(&fixture.repo, fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::open(
        &fixture.home,
        &fixture.library,
        "history",
        FixturePolicy(fixture.library.clone()),
    )
    .unwrap();

    let workspace = okf::workspace_id(fixture.library.parse().unwrap());
    let page_v1 = decision(
        &workspace,
        "Convention Guard",
        "OKF 0.2 page body",
        "normal",
        "source_refs: []\n",
    );

    // Revision 1: omni-knowledge.json absent from the accepted commit tree.
    let rev_missing = apply_changes(
        &store,
        &history,
        &scope,
        "commit-no-manifest",
        None,
        vec![change(CITED_PATH, &page_v1)],
    );
    // Revision 2: omni-knowledge.json declares an unknown convention_version ("0.9").
    let rev_unknown = apply_changes(
        &store,
        &history,
        &scope,
        "commit-unknown-convention",
        Some(rev_missing.clone()),
        vec![change(MARKER_PATH, &marker_unknown)],
    );
    // Revision 3: omni-knowledge.json omits convention_version.
    let rev_omitted = apply_changes(
        &store,
        &history,
        &scope,
        "commit-omitted-convention",
        Some(rev_unknown.clone()),
        vec![change(MARKER_PATH, &marker_omitted)],
    );
    // Revision 4 (current): valid OKF 0.2 manifest on disk and in accepted history.
    let rev_valid = apply_changes(
        &store,
        &history,
        &scope,
        "commit-valid-manifest",
        Some(rev_omitted.clone()),
        vec![change(MARKER_PATH, &marker_v02)],
    );

    let current = fixture.json(&["--json", "read", CITED]);
    assert_eq!(current["notebook_revision"], rev_valid.as_str());

    for bad_rev in [&rev_missing, &rev_unknown, &rev_omitted] {
        let result = fixture.output(&["--json", "read", CITED, "--revision", bad_rev.as_str()]);
        assert!(!result.status.success(), "read succeeded on {bad_rev:?}");
        assert!(result.stdout.is_empty());
        let error: Value = serde_json::from_slice(&result.stderr).unwrap();
        assert_eq!(error["code"], "unsupported", "unexpected error {error}");
        assert!(
            error["error"]
                .as_str()
                .is_some_and(|message| message.contains("convention_version")),
            "expected convention_version reason in {error}"
        );
    }

    drop((history, store));
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
}
