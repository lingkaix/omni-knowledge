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
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::Instant,
};

const MIB: u64 = 1024 * 1024;
const CITED: &str = "notebook/cited";
const CITED_PATH: &str = "pages/notebook/cited.md";
const LINKED: &str = "notebook/linked";
const LINKED_PATH: &str = "pages/notebook/linked.md";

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

/// A historical page cannot use a citation to a currently revoked page.
#[test]
fn historical_citation_respects_current_reference_revocation() {
    let fixture = Fixture::new();
    let marker = fixture.home.join("omni-knowledge.json");
    let marker_bytes = fs::read(&marker).unwrap();
    let account = Account::start(
        File::open(&fixture.setup_cache).unwrap(),
        Configuration {
            memory_bytes: Some(512 * MIB),
            storage_bytes: None,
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

    let accepted = decision(
        &workspace,
        "Historical citation",
        "REV-MERGE-HISTORIC-CITATION",
        "normal",
        &references,
    );
    let pending = propose(
        &history,
        &claim,
        "cite",
        &base,
        vec![change(CITED_PATH, &accepted)],
    );
    let earlier = publish(&store, &history, &scope, &pending);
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
        &history,
        &claim,
        "revoke-evidence",
        &earlier,
        vec![
            change(CITED_PATH, &current_bytes),
            change(LINKED_PATH, &revoked),
        ],
    );
    let latest = publish(&store, &history, &scope, &pending);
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
    drop((history, store));
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
}
