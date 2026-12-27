//! Historical notebook reads use the pinned convention and present exposure policy.

#![cfg(target_os = "linux")]

/// Shared OKF 0.3 pages and their native library identity.
#[path = "support/okf_shared.rs"]
mod shared;

use knowledge_core::{
    admission::{Account, Configuration, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::{Key, Outcome, Priority, Submission},
};
use knowledge_history::{Change, Destination, History, Mode, Oid, OwnerContext, Request};
use knowledge_storage::{Phase, Scope, Store, WriteContext, WritePolicy};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use shared::{LIBRARY, RULE, SCHEMA, WORKSPACE, fixture};
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::Instant,
};

/// Resource units for the disposable publication job.
const MIB: u64 = 1024 * 1024;
/// Scope vocabulary for the OKF 0.2 editions.
const LEGACY_SCHEMA: &str = "schema_version: openkit-scope-knowledge-schema-v1
allowed_types: [Rule, Observation]
allowed_statuses: [draft, active, archived, superseded, invalid, deleted]
allowed_review_states: [unreviewed, user-authored, delegated, accepted, rejected, deferred, needs-review]
allowed_sensitivities: [public, normal, internal, confidential, restricted]
allowed_freshness: [evergreen, time-bound, stale, expired, unknown, current]
fired_events: ['tag:removed']
";

/// Run one case per process so the admission account uses only that case's temporary directory.
fn run_in_child(name: &str) -> bool {
    /// Identify the selected case in the isolated process.
    const CHILD: &str = "OMNI_HISTORICAL_CONVENTION_CHILD";
    if std::env::var_os(CHILD).as_deref() == Some(std::ffi::OsStr::new(name)) {
        return false;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, name)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("running 1 test"),
        "{name} failed ({})\n{stdout}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
    );
    true
}

/// Explicit owner admission for the disposable Storage publisher.
struct Policy(String);

impl WritePolicy for Policy {
    /// Supply the selected native write context for this fixture library.
    fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
        Ok(WriteContext {
            library_id: self.0.clone(),
            revision: 0,
            text_root: "pages".into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: vec![],
        })
    }
}

/// One disposable library with its own accepted History.
struct Notebook {
    dir: tempfile::TempDir,
    home: PathBuf,
    manifest: Value,
    account: &'static Account,
}

impl Notebook {
    /// Keep the native marker defaults apart from the shared fixture identity.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
        let home = dir.path().join("library");
        omni_knowledge::KnowledgeBase::init(&home, "Historical convention").unwrap();
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(home.join("omni-knowledge.json")).unwrap()).unwrap();
        manifest["library_id"] = json!(LIBRARY.to_string());
        for name in ["history", "cache"] {
            let path = dir.path().join(name);
            fs::create_dir(&path).unwrap();
            fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
        }
        let account = Account::start(
            File::open(dir.path()).unwrap(),
            Configuration {
                memory_bytes: Some(512 * MIB),
                storage_bytes: Some(1024 * MIB),
            },
            Scheduling {
                max_pending: 8,
                max_records: 32,
                max_descriptor_bytes: 64 * 1024,
                per_mount: 8,
            },
        )
        .unwrap();
        Self {
            account,
            dir,
            home,
            manifest,
        }
    }

    /// Publish the manifest in the same accepted revision as the pages it describes.
    fn publish(&self, version: Option<&str>, mut changes: Vec<Change>) -> Oid {
        let mut marker = self.manifest.clone();
        if let Some(version) = version {
            marker["convention_version"] = json!(version);
        } else {
            marker.as_object_mut().unwrap().remove("convention_version");
        }
        changes.push(change("omni-knowledge.json", marker.to_string()));
        self.apply(changes)
    }

    /// Record exactly these files through the native History and Storage owners.
    fn apply(&self, changes: Vec<Change>) -> Oid {
        let account = self.account;
        let id = LIBRARY.to_string();
        let identity = ContentDigest::new(hex::encode(Sha256::digest(id.as_bytes()))).unwrap();
        let operation = uuid::Uuid::new_v4().to_string();
        let key = Key {
            context: "historical-convention",
            library: &id,
            mount: None,
            source: "omni-knowledge.json",
            version: &identity,
            recipe: &identity,
            processor: &identity,
        };
        let budget = Budget {
            max_files: 128,
            max_bytes: 8 * MIB,
            max_millis: 60_000,
            max_memory_bytes: 96 * MIB,
        };
        let submission = account
            .submit(Submission {
                key,
                operation_id: &operation,
                job_id: &operation,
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
        let repo = self.dir.path().join("history").join(&id);
        let owner = OwnerContext {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            agent: None,
            tool: None,
            session: None,
            mode: Mode::UnsignedExplicit,
        };
        let history = if repo.exists() {
            History::open(&repo, &self.home, "pages", owner, &claim).unwrap()
        } else {
            let history = History::init(&repo, &self.home, "pages", owner, &claim).unwrap();
            fs::set_permissions(&repo, Permissions::from_mode(0o700)).unwrap();
            history
        };
        let store = Store::open(&self.home, &id, "history", Policy(id.clone())).unwrap();
        let expected: Vec<_> = changes
            .iter()
            .map(|c| knowledge_storage::Expected {
                path: c.path.clone(),
                version: store.observe(&c.path, &scope).unwrap(),
            })
            .collect();
        let request = Request {
            operation_id: operation,
            base: history.head(&claim).unwrap(),
            destination: Destination::Accepted,
            changes,
        };
        let saved = store.apply(&history, &request, &expected, &scope).unwrap();
        assert_eq!(saved.phase, Phase::SavedLocal);
        account
            .queue()
            .settle(&claim, key, Outcome::Completed)
            .unwrap();
        account.queue().retire(claim.job(), key).unwrap();
        saved.prepared.unwrap().candidate.unwrap()
    }

    /// Exercise NotebookCommand::Read through the public CLI.
    fn read(&self, page: &str, revision: &Oid, json: bool) -> Output {
        let root = self.dir.path();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_omni"));
        cmd.env_remove("OMNI_NATIVE_TRACE")
            .env("HOME", root)
            .env("OMNI_CACHE_DIR", root.join("cache"))
            .env("OMNI_HISTORY_ROOT", root.join("history"))
            .arg("--root")
            .arg(&self.home);
        if json {
            cmd.arg("--json");
        }
        cmd.args(["read", page, "--revision", revision.as_str()])
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// Verify the selected identity and exact page bytes.
    fn expect_page(&self, page: &str, revision: &Oid, body: &str) {
        let out = self.read(page, revision, true);
        assert!(
            out.status.success(),
            "{page}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let value: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(value["page_id"], page);
        assert_eq!(value["notebook_revision"], revision.as_str());
        assert_eq!(value["content"], body);
    }

    /// Require a typed refusal without any page output.
    fn refusal(&self, page: &str, revision: &Oid, code: &str) -> Value {
        let out = self.read(page, revision, true);
        assert!(!out.status.success(), "expected {code} for {page}");
        assert!(
            out.stdout.is_empty(),
            "refusal returned page data for {page}"
        );
        let err: Value = serde_json::from_slice(&out.stderr).unwrap();
        assert_eq!(err["code"], code, "{page}: {err}");
        err
    }
}

/// One authored text change for Storage.
fn change(path: &str, text: impl Into<String>) -> Change {
    Change {
        path: path.into(),
        text: Some(text.into()),
    }
}

/// A readable OKF 0.2 rule with no references.
fn legacy(body: &str) -> String {
    format!(
        "---
type: Rule
title: Fixture
schema_version: openkit-scope-knowledge-schema-v1
scope: {{kind: workspace, workspaceId: {WORKSPACE}}}
required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]
status: stable
openkit_status: active
source_refs: []
review_state: user-authored
sensitivity: normal
freshness: current
applies_to: [fixture]
created_at: '2000-01-01T00:00:00Z'
updated_at: '2000-01-01T00:00:00Z'
---
{body}
"
    )
}

/// A pinned read across a 0.2 to 0.3 change retains the original bytes in both CLI formats.
#[test]
fn reads_legacy_page_after_upgrade() {
    if run_in_child("reads_legacy_page_after_upgrade") {
        return;
    }
    let book = Notebook::new();
    let before = legacy("Old instructions");
    let after = fixture("pages/basis.md");
    let older = book.publish(
        Some("0.2"),
        vec![
            change(SCHEMA, LEGACY_SCHEMA),
            change("pages/basis.md", &before),
        ],
    );
    book.expect_page("basis", &older, &before);
    let newer = book.publish(
        Some("0.3"),
        vec![
            change(SCHEMA, fixture(SCHEMA)),
            change("pages/basis.md", &after),
        ],
    );
    book.expect_page("basis", &newer, &after);
    book.expect_page("basis", &older, &before);
    let plain = book.read("basis", &older, false);
    assert!(plain.status.success());
    assert_eq!(plain.stdout, before.as_bytes());
}

/// A pinned 0.3 rule stays readable when its citation is still visible under today's 0.2 marker.
#[test]
fn reads_modern_page_under_legacy_head() {
    if run_in_child("reads_modern_page_under_legacy_head") {
        return;
    }
    let book = Notebook::new();
    let rule_path = format!("pages/{RULE}");
    let rule_id = RULE.strip_suffix(".md").unwrap();
    let before = fixture(&rule_path);
    let after = legacy("New instructions");
    let older = book.publish(
        Some("0.3"),
        vec![
            change(SCHEMA, fixture(SCHEMA)),
            change(&rule_path, &before),
            change("pages/retired.md", fixture("pages/retired.md")),
            change("pages/basis.md", fixture("pages/basis.md")),
        ],
    );
    book.expect_page(rule_id, &older, &before);
    let newer = book.publish(
        Some("0.2"),
        vec![
            change(SCHEMA, LEGACY_SCHEMA),
            change(&rule_path, &after),
            change("pages/basis.md", legacy("Available reference")),
        ],
    );
    book.expect_page(rule_id, &newer, &after);
    book.expect_page(rule_id, &older, &before);
}

/// Identical page bytes work today but cannot supply the missing historical convention.
fn unsupported(version: Option<&str>, reason: &str) {
    let book = Notebook::new();
    let body = legacy("Unchanged page");
    let older = book.publish(
        version,
        vec![
            change(SCHEMA, LEGACY_SCHEMA),
            change("pages/basis.md", &body),
        ],
    );
    let newer = book.publish(Some("0.2"), vec![]);
    book.expect_page("basis", &newer, &body);
    let err = book.refusal("basis", &older, "unsupported");
    let message = err["error"].as_str().unwrap();
    assert!(
        message.contains("convention_version") && message.to_lowercase().contains(reason),
        "{err}"
    );
}

/// Missing convention metadata cannot default to the current version.
#[test]
fn missing_version_is_explicit() {
    if run_in_child("missing_version_is_explicit") {
        return;
    }
    unsupported(None, "missing");
}

/// Unknown conventions cannot fall back to any known page parser.
#[test]
fn unknown_version_is_explicit() {
    if run_in_child("unknown_version_is_explicit") {
        return;
    }
    unsupported(Some("9.9"), "unsupported");
}

/// Current restrictions, exclusions, conflict holds and revocations also govern prior pages and citations.
#[test]
fn old_convention_does_not_restore_access() {
    if run_in_child("old_convention_does_not_restore_access") {
        return;
    }
    let mut book = Notebook::new();
    let rule_path = format!("pages/{RULE}");
    let rule = fixture(&rule_path);
    let basis = fixture("pages/basis.md");
    let older = book.publish(
        Some("0.3"),
        vec![
            change(SCHEMA, fixture(SCHEMA)),
            change(&rule_path, &rule),
            change("pages/retired.md", fixture("pages/retired.md")),
            change("pages/basis.md", &basis),
            change("pages/limited.md", &basis),
            change("pages/excluded.md", &basis),
            change("pages/held.md", &basis),
        ],
    );
    let rule_id = RULE.strip_suffix(".md").unwrap();
    book.expect_page(rule_id, &older, &rule);
    for page in ["basis", "limited", "excluded", "held"] {
        book.expect_page(page, &older, &basis);
    }

    book.manifest["exposure"]["excluded_paths"] = json!(["pages/excluded.md"]);
    let current = legacy("Current rule with no citations");
    let revoked = legacy("Removed")
        .replace("status: stable", "status: deprecated")
        .replace("openkit_status: active", "openkit_status: deleted");
    let restricted = legacy("Limited").replace("sensitivity: normal", "sensitivity: restricted");
    let subject =
        format!("openkit:page/workspace/{WORKSPACE}/kb_018fd2fb-90e5-7000-8000-000000000001/held");
    let hold = legacy("Unresolved observation").replace(
        "type: Rule",
        &format!("type: Observation\nconflict_status: unresolved\nsubject_refs: [\"{subject}\"]"),
    );
    let newer = book.publish(
        Some("0.2"),
        vec![
            change(SCHEMA, LEGACY_SCHEMA),
            change(&rule_path, &current),
            change("pages/basis.md", revoked),
            change("pages/limited.md", restricted),
            change("pages/excluded.md", legacy("Excluded")),
            change("pages/held.md", legacy("Held")),
            change("pages/observation.md", hold),
        ],
    );
    book.expect_page(rule_id, &newer, &current);
    for page in ["basis", "limited", "excluded", "held"] {
        book.refusal(page, &newer, "not_exposed");
        book.refusal(page, &older, "not_exposed");
    }
    book.refusal(rule_id, &older, "not_exposed");
}

/// A missing manifest is reported only for pages the caller can still read.
#[test]
fn missing_manifest_respects_current_visibility() {
    if run_in_child("missing_manifest_respects_current_visibility") {
        return;
    }
    let book = Notebook::new();
    let body = legacy("Prior edition");
    let older = book.apply(vec![
        change(SCHEMA, LEGACY_SCHEMA),
        change("pages/visible.md", &body),
        change("pages/limited.md", &body),
    ]);
    let restricted = legacy("Limited").replace("sensitivity: normal", "sensitivity: restricted");
    let newer = book.publish(Some("0.2"), vec![change("pages/limited.md", restricted)]);
    book.expect_page("visible", &newer, &body);
    book.refusal("limited", &newer, "not_exposed");
    book.refusal("limited", &older, "not_exposed");
    let err = book.refusal("visible", &older, "unsupported");
    let message = err["error"].as_str().unwrap();
    assert!(
        message.contains("convention_version") && message.to_lowercase().contains("missing"),
        "{err}"
    );
}
