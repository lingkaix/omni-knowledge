//! Process boundary checks for local curator publication.
#![cfg(unix)]

use knowledge_core::{
    admission::{Account, Configuration, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::{Key, Outcome, Priority, Reservation, Submission},
};
use knowledge_storage::Scope;
use omni_knowledge::{KnowledgeBase, publication::LocalHistory};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::Instant,
};
use tempfile::TempDir;
use uuid::Uuid;

const RULE: &str = "pages/calibration.md";
const LATER: &str = "pages/later.md";
const SCHEMA: &str = "schema/scope-schema.yaml";
const MARKER: &str = "omni-knowledge.json";
const ACCEPTED: &str = "refs/heads/omni-accepted";
const WORKSPACE_NAMESPACE: Uuid = Uuid::from_u128(0x41710f31_94f8_5e51_9589_1744ce75680d);

const APPROVAL_DRIVER: &str = r#"
import errno
import fcntl
import json
import os
import pty
import select
import subprocess
import sys
import termios
import time

expected, reply, stdout, stderr = sys.argv[1:5]
master, slave = pty.openpty()
child = None

def control_terminal():
    """Make the slave the CLI session's actual controlling terminal."""
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

try:
    with open(stdout, 'wb') as output, open(stderr, 'wb') as errors:
        child = subprocess.Popen(sys.argv[5:], stdin=slave, stdout=output, stderr=errors,
                                 preexec_fn=control_terminal)
    os.close(slave)
    slave = None
    terminal = bytearray()
    sent = False
    deadline = time.monotonic() + 45
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
            raise RuntimeError("curator process timed out")
        try:
            data = os.read(master, 65536)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            data = b""
        if not data:
            break
        terminal.extend(data)
        if len(terminal) > 2 * 1024 * 1024:
            raise RuntimeError("unexpectedly large curator terminal output")
        display = terminal.replace(b'\r\n', b'\n')
        if not sent and b' to confirm.\n' in display:
            if not reply:
                raise RuntimeError("refused tuple unexpectedly prompted the curator")
            prompt = f'Type "{reply}" to confirm.\n'.encode()
            if prompt not in display or any(part.encode() not in display for part in json.loads(expected)):
                raise RuntimeError("curator was asked to approve before the complete expected display")
            os.write(master, (reply + '\n').encode())
            sent = True
    status = child.wait(timeout=max(0.1, deadline - time.monotonic()))
    print(json.dumps([status, terminal.decode().replace('\r\n', '\n')]))
finally:
    if slave is not None:
        os.close(slave)
    os.close(master)
    if child is not None and child.poll() is None:
        child.kill()
        child.wait(timeout=5)
"#;

/// One CLI exit and its separately captured structured streams and curator display.
struct TerminalResult {
    status: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    display: String,
}

impl TerminalResult {
    /// Require successful approval and return the CLI's JSON output.
    fn success(&self) -> Value {
        assert_eq!(
            self.status,
            0,
            "{}\n{}",
            self.display,
            String::from_utf8_lossy(&self.stderr)
        );
        serde_json::from_slice(&self.stdout).unwrap()
    }

    /// Require an operation conflict before approval and no successful response.
    fn conflict_before_prompt(&self) {
        assert_eq!(self.status, 1, "{}", self.display);
        assert!(self.stdout.is_empty());
        let error: Value = serde_json::from_slice(&self.stderr).unwrap();
        assert!(
            error["error"].as_str().unwrap().contains("Conflict"),
            "{error}"
        );
        assert!(!self.display.contains("to confirm."));
    }
}

/// Run a command on a real controlling PTY, replying only after the complete expected display.
fn terminal(
    command: &Command,
    scratch: &Path,
    approval: Option<(&str, &[&str])>,
) -> TerminalResult {
    let (reply, display) = approval.map_or_else(
        || (String::new(), "[]".to_owned()),
        |(operation, parts)| {
            (
                format!("approve {operation}"),
                serde_json::to_string(parts).unwrap(),
            )
        },
    );
    let streams = tempfile::tempdir_in(scratch).unwrap();
    let stdout = streams.path().join("stdout");
    let stderr = streams.path().join("stderr");
    let mut driver = Command::new("python3");
    driver.env_clear();
    for (key, value) in command.get_envs() {
        driver.env(key, value.unwrap());
    }
    let driver = driver
        .args(["-B", "-c", APPROVAL_DRIVER, &display, &reply])
        .arg(&stdout)
        .arg(&stderr)
        .arg(command.get_program())
        .args(command.get_args())
        .current_dir(scratch)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        driver.status.success(),
        "curator driver failed: {}\nCLI: {}",
        String::from_utf8_lossy(&driver.stderr),
        String::from_utf8_lossy(&fs::read(&stderr).unwrap_or_default())
    );
    let (status, display) = serde_json::from_slice(&driver.stdout).unwrap();
    TerminalResult {
        status,
        stdout: fs::read(stdout).unwrap(),
        stderr: fs::read(stderr).unwrap(),
        display,
    }
}

/// A private initialized home, isolated cache and external bare History repository.
struct Library {
    scratch: TempDir,
    home: PathBuf,
    history: PathBuf,
    cache: PathBuf,
    repo: PathBuf,
    id: Uuid,
}

impl Library {
    /// Initialize through the public SDK, then select fixture text paths and schema before Git bind.
    fn init(text_root: &str) -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let home = scratch.path().join("library");
        let kb = KnowledgeBase::init(&home, "Synthetic publication library").unwrap();
        let id = Uuid::parse_str(kb.config.library_id.as_deref().unwrap()).unwrap();
        let history = scratch.path().join("history");
        let cache = scratch.path().join("cache");
        let repo = history.join(id.to_string());
        for path in [&history, &cache, &repo, &scratch.path().join("tmp")] {
            DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        if text_root == "wiki" {
            let mut marker: Value =
                serde_json::from_slice(&fs::read(home.join(MARKER)).unwrap()).unwrap();
            marker["text_root"] = json!("wiki");
            fs::write(home.join(MARKER), serde_json::to_vec(&marker).unwrap()).unwrap();
            fs::rename(home.join("pages"), home.join("wiki")).unwrap();
        }
        fs::create_dir(home.join("schema")).unwrap();
        fs::write(home.join(SCHEMA), schema(false)).unwrap();
        Self {
            scratch,
            home,
            history,
            cache,
            repo,
            id,
        }
    }

    /// Build a command with no inherited Git configuration, user data or cache settings.
    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .current_dir(self.scratch.path())
            .stdin(Stdio::null());
        command
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("HOME", self.scratch.path())
            .env("TMPDIR", self.scratch.path().join("tmp"))
            .env("OMNI_HISTORY_ROOT", &self.history)
            .env("OMNI_CACHE_DIR", &self.cache)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        command
    }

    /// Build one public CLI command over the selected synthetic home.
    fn cli(&self, arguments: &[&str]) -> Command {
        let mut command = self.command(env!("CARGO_BIN_EXE_omni"));
        command
            .arg("--root")
            .arg(&self.home)
            .arg("--json")
            .args(arguments);
        command
    }

    /// Run the public CLI and require a successful JSON response.
    fn call(&self, arguments: &[&str]) -> Value {
        let output = self.cli(arguments).output().unwrap();
        assert_success(&output, arguments);
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Run author-free Git inspection or fixture-only mutations on our own bare repository.
    fn git(&self, arguments: &[&str]) -> Vec<u8> {
        let mut command = self.command("git");
        command.arg("--git-dir").arg(&self.repo);
        if arguments.first() != Some(&"init") {
            command.arg("--work-tree").arg(&self.home);
        }
        let output = command
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .env("GIT_AUTHOR_NAME", "Synthetic curator")
            .env("GIT_AUTHOR_EMAIL", "curator@example.invalid")
            .env("GIT_COMMITTER_NAME", "Synthetic curator")
            .env("GIT_COMMITTER_EMAIL", "curator@example.invalid")
            .args(arguments)
            .output()
            .unwrap();
        assert_success(&output, arguments);
        output.stdout
    }

    /// Seed the external repository and bind the exact initial commit via its curator terminal.
    fn bind(&self, text_root: &str) -> String {
        self.git(&["init", "--bare", "--template=", "--object-format=sha1"]);
        self.git(&[
            "--literal-pathspecs",
            "add",
            "--",
            MARKER,
            text_root,
            SCHEMA,
        ]);
        let tree = line(self.git(&["write-tree"]));
        let base = line(self.git(&["commit-tree", &tree, "-m", "Seed synthetic library"]));
        self.git(&["update-ref", "refs/heads/main", &base]);
        let command = self.cli(&[
            "history-bind",
            "--baseline",
            "refs/heads/main",
            "--name",
            "Synthetic curator",
            "--email",
            "curator@example.invalid",
            "--unsigned",
        ]);
        let result = terminal(
            &command,
            self.scratch.path(),
            Some(("bind", &["refs/heads/main"])),
        );
        assert!(result.display.contains("approve bind"));
        assert_eq!(result.success()["base"], base);
        assert_eq!(self.head(), base);
        base
    }

    /// Read the current accepted commit without author metadata.
    fn head(&self) -> String {
        line(self.git(&["rev-parse", "--verify", ACCEPTED]))
    }

    /// Draft exact fixture text through the CLI and return its unmodified exit and streams.
    fn propose(&self, id: &str, path: &str, base: &str, text: &str) -> Output {
        let input = self.scratch.path().join(id);
        fs::write(&input, text).unwrap();
        self.cli(&[
            "propose",
            id,
            path,
            "--base",
            base,
            "--operation-id",
            &format!("draft-{id}"),
        ])
        .arg("--file")
        .arg(input)
        .output()
        .unwrap()
    }

    /// Draft successfully and verify the exact path, accepted base and digest-bound patch.
    fn draft(&self, id: &str, path: &str, base: &str, text: &str) -> Proposal {
        let output = self.propose(id, path, base, text);
        assert_success(&output, &["propose", id]);
        let prepared: Value = serde_json::from_slice(&output.stdout).unwrap();
        let diff = self.call(&["proposal-diff", id]);
        assert_eq!(diff["proposal_id"], id);
        assert_eq!(diff["base"], base);
        assert_eq!(diff["candidate"], prepared["candidate"]);
        assert_eq!(diff["affected_paths"], json!([path]));
        let patch = diff["patch"].as_str().unwrap().to_owned();
        let digest = sha(patch.as_bytes());
        assert_eq!(diff["diff_digest"], digest);

        Proposal {
            id: id.to_owned(),
            base: base.to_owned(),
            candidate: diff["candidate"].as_str().unwrap().to_owned(),
            digest,
            patch,
        }
    }
}

/// Exact Git and patch identity returned through the proposal-diff command.
struct Proposal {
    id: String,
    base: String,
    candidate: String,
    digest: String,
    patch: String,
}

impl Proposal {
    /// Build a publication call with the specified operation and digest.
    fn command(&self, library: &Library, operation: &str, digest: &str) -> Command {
        library.cli(&[
            "publish",
            &self.id,
            "--operation-id",
            operation,
            "--base",
            &self.base,
            "--candidate",
            &self.candidate,
            "--diff-digest",
            digest,
        ])
    }

    /// Approve only after seeing the complete tuple and exact patch, then return the saved commit.
    fn publish(&self, library: &Library, operation: &str) -> String {
        let command = self.command(library, operation, &self.digest);
        let result = terminal(
            &command,
            library.scratch.path(),
            Some((
                operation,
                &[
                    &self.id,
                    &self.base,
                    &self.candidate,
                    &self.digest,
                    &self.patch,
                ],
            )),
        );
        let report = result.success();
        assert_eq!(report["phase"], "SavedLocal");
        assert_eq!(report["operation_id"], operation);
        assert_eq!(report["current_matches"], true);
        report["commit_id"].as_str().unwrap().to_owned()
    }
}

/// Require a successful fixture command and retain diagnostic streams for synthetic failures.
fn assert_success(output: &Output, arguments: &[&str]) {
    assert_eq!(
        output.status.code(),
        Some(0),
        "{arguments:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Decode synthetic Git output that consists of one line or one commit header.
fn line(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim_end().to_owned()
}

/// Compute a fixture digest independently of the CLI's reported value.
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Return the exact fixture schema with mandatory new Rule enforcement and the chosen event state.
fn schema(fired: bool) -> String {
    let events = if fired { "[fixture:calibrated]" } else { "[]" };
    format!(
        "schema_version: openkit-scope-knowledge-schema-v1
allowed_types: [Rule]
allowed_statuses: [active]
allowed_review_states: [user-authored]
allowed_sensitivities: [normal]
allowed_freshness: [current]
required_authoring_fields: {{Rule: [enforced_by]}}
fired_events: {events}
"
    )
}

/// Produce a valid Rule with the portable Workspace ID derived from the synthetic native ID.
fn rule(id: Uuid, term: &str, enforcement: &str) -> String {
    let workspace = Uuid::new_v5(
        &WORKSPACE_NAMESPACE,
        format!("omni:library:{id}").as_bytes(),
    );
    format!(
        "---
type: Rule
title: Synthetic calibration
schema_version: openkit-scope-knowledge-schema-v1
openkit_status: active
scope: {{kind: workspace, workspaceId: ws_{workspace}}}
required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]
source_refs: []
review_state: user-authored
sensitivity: normal
freshness: current
created_at: 2026-12-04T00:00:00Z
updated_at: 2026-12-04T00:00:00Z
applies_to: [calibration]
valid_until_event: fixture:calibrated
{enforcement}---
# Synthetic calibration

{term}
"
    )
}

/// A valid publish tuple on a noninteractive process cannot obtain curator approval.
#[test]
fn noninteractive_publish_refuses_owner_confirmation() {
    let root = tempfile::tempdir().unwrap();
    omni_knowledge::KnowledgeBase::init(root.path(), "Publication boundary").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_omni"))
        .args(["--root"])
        .arg(root.path())
        .args([
            "--json",
            "publish",
            "draft",
            "--operation-id",
            "integrate",
            "--base",
            &"a".repeat(40),
            "--candidate",
            &"b".repeat(40),
            "--diff-digest",
            &"d".repeat(64),
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("owner-required"));
    assert!(!root.path().join("journal").exists());
}

/// Fill the page with pending entries even when an earlier proposal is already accepted.
#[test]
fn proposals_list_excludes_accepted_ancestors() {
    let library = Library::init("pages");
    let base = library.bind("pages");
    let text = rule(library.id, "Synthetic proposal", "enforced_by: [none]\n");
    let accepted = library.draft("accepted", RULE, &base, &text);
    let head = accepted.publish(&library, "publish-accepted");
    assert_eq!(
        line(library.git(&["rev-parse", &format!("{head}^2")])),
        accepted.candidate
    );
    let pending = library.draft("pending", LATER, &head, &text);

    let page = library.call(&["proposals", "--limit", "1"]);
    assert_eq!(page["entries"].as_array().unwrap().len(), 1);
    assert_eq!(page["entries"][0]["proposal_id"], "pending");
    assert_eq!(page["entries"][0]["candidate"], pending.candidate);
    assert!(page["next"].is_null());
}

/// Continue past an accepted proposal and advance the cursor only through pending proposals.
#[test]
fn proposals_cursor_skips_accepted_ancestors() {
    let library = Library::init("pages");
    let base = library.bind("pages");
    let text = rule(library.id, "Synthetic proposal", "enforced_by: [none]\n");
    let accepted = library.draft("b-accepted", RULE, &base, &text);
    let head = accepted.publish(&library, "publish-b-accepted");
    assert_eq!(
        line(library.git(&[
            "rev-parse",
            "--verify",
            "refs/heads/omni-proposals/b-accepted"
        ])),
        accepted.candidate
    );
    for id in ["a-pending", "c-pending", "d-pending"] {
        library.draft(id, LATER, &head, &text);
    }

    let first = library.call(&["proposals", "--limit", "1"]);
    assert_eq!(first["entries"].as_array().unwrap().len(), 1);
    assert_eq!(first["entries"][0]["proposal_id"], "a-pending");
    assert_eq!(first["next"], "a-pending");

    let cursor = first["next"].as_str().unwrap();
    let second = library.call(&["proposals", "--limit", "1", "--after", cursor]);
    assert_eq!(second["entries"].as_array().unwrap().len(), 1);
    assert_eq!(second["entries"][0]["proposal_id"], "c-pending");
    assert_eq!(second["next"], "c-pending");

    let cursor = second["next"].as_str().unwrap();
    let last = library.call(&["proposals", "--limit", "1", "--after", cursor]);
    assert_eq!(last["entries"].as_array().unwrap().len(), 1);
    assert_eq!(last["entries"][0]["proposal_id"], "d-pending");
    assert_eq!(last.get("next"), Some(&Value::Null));
}

/// Bind, draft, inspect and publish actual proposals, preserving the approved operation and bytes.
#[test]
fn curator_publication_roundtrip() {
    if let Ok(revision) = std::env::var("OMNI_PUBLICATION_FIXTURE_REVISION") {
        check_snapshot(&revision);
        return;
    }

    let library = Library::init("pages");
    let base = library.bind("pages");

    let schema_path = library.home.join(SCHEMA);
    let authored_schema = schema(false);
    let unrequired =
        authored_schema.replace("required_authoring_fields: {Rule: [enforced_by]}\n", "");
    fs::write(&schema_path, unrequired).unwrap();
    let missing_enforcement = rule(library.id, "Synthetic incomplete candidate", "");
    let output = library.propose("incomplete", RULE, &base, &missing_enforcement);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(
        error["error"]
            .as_str()
            .unwrap()
            .contains("scope_schema.missing_authoring_field"),
        "{error}"
    );
    fs::write(&schema_path, &authored_schema).unwrap();

    let winner_text = rule(
        library.id,
        "acceptedcalibrationquartz",
        "enforced_by: [none]\n",
    );
    let winner = library.draft("winner", RULE, &base, &winner_text);
    let stale_text = rule(
        library.id,
        "stalecalibrationquartz",
        "enforced_by: [none]\n",
    );
    let stale = library.draft("stale", RULE, &base, &stale_text);
    assert_eq!(library.head(), base);
    let working_page = library.home.join(RULE);
    assert!(!working_page.exists());

    let first = library.call(&["proposals", "--limit", "1"]);
    assert_eq!(first["entries"].as_array().unwrap().len(), 1);
    assert_eq!(first["entries"][0]["proposal_id"], "stale");
    let cursor = first["next"].as_str().unwrap();
    let second = library.call(&["proposals", "--limit", "1", "--after", cursor]);
    assert_eq!(second["entries"].as_array().unwrap().len(), 1);
    assert_eq!(second["entries"][0]["proposal_id"], "winner");
    assert!(second["next"].is_null());

    let operation = "publish-winner";
    let denied = winner
        .command(&library, operation, &winner.digest)
        .output()
        .unwrap();
    assert_eq!(denied.status.code(), Some(1));
    let error: Value = serde_json::from_slice(&denied.stderr).unwrap();
    assert!(
        error["error"].as_str().unwrap().contains("owner-required"),
        "{error}"
    );
    let wrong = winner.command(&library, operation, &"0".repeat(64));
    terminal(&wrong, library.scratch.path(), None).conflict_before_prompt();
    assert_eq!(library.head(), base);
    assert!(!working_page.exists());

    let commit = winner.publish(&library, operation);
    assert_eq!(library.head(), commit);
    let integration = line(library.git(&["rev-list", "--parents", "-n", "1", &commit]));
    assert_eq!(
        integration.split_whitespace().collect::<Vec<_>>(),
        [&commit, &base, &winner.candidate]
    );
    assert_eq!(
        library.git(&["show", &format!("{commit}:{RULE}")]),
        winner_text.as_bytes()
    );
    assert_eq!(fs::read(&working_page).unwrap(), winner_text.as_bytes());
    assert_eq!(
        line(library.git(&[
            "rev-parse",
            "--verify",
            &format!("refs/omni/operations/{operation}")
        ])),
        commit
    );

    let (proof, stream) = journal_proof(&library, operation, &commit);
    let installed = fs::metadata(&working_page).unwrap();
    assert_eq!(winner.publish(&library, operation), commit);
    let retried = fs::metadata(&working_page).unwrap();
    assert_eq!(
        (
            installed.dev(),
            installed.ino(),
            installed.mtime(),
            installed.mtime_nsec()
        ),
        (
            retried.dev(),
            retried.ino(),
            retried.mtime(),
            retried.mtime_nsec()
        )
    );
    assert_eq!(journal_proof(&library, operation, &commit), (proof, stream));

    let stale = stale.command(&library, "publish-stale", &stale.digest);
    terminal(&stale, library.scratch.path(), None).conflict_before_prompt();
    assert_eq!(library.head(), commit);
    assert_eq!(fs::read(&working_page).unwrap(), winner_text.as_bytes());

    let results = library.call(&[
        "search",
        "acceptedcalibrationquartz",
        "--mode",
        "literal",
        "--canonical",
    ]);
    assert!(
        results["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|group| group["files"].as_array().unwrap())
            .any(|hit| hit["source"]["path"] == RULE),
        "{results}"
    );

    library.draft("later", LATER, &commit, &stale_text);
    fs::write(&working_page, &stale_text).unwrap();
    fs::write(&schema_path, schema(true)).unwrap();
    assert_eq!(library.head(), commit);
    assert!(!library.home.join(LATER).exists());
    assert_eq!(library.call(&["validate", RULE])["fired_event"], true);
    let output = library
        .command(std::env::current_exe().unwrap())
        .args(["--exact", "curator_publication_roundtrip", "--nocapture"])
        .env("OMNI_PUBLICATION_FIXTURE_REVISION", &commit)
        .env("OMNI_PUBLICATION_FIXTURE_HOME", &library.home)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "snapshot reader process: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Verify the exact saved proof, stream frame and operation attribution and return both byte strings.
fn journal_proof(library: &Library, operation: &str, commit: &str) -> (Vec<u8>, Vec<u8>) {
    let journal = library.home.join("journal");
    let recovery = journal.join("recovery").join(sha(operation.as_bytes()));
    let proof_bytes = fs::read(recovery.join("saved.json")).unwrap();
    let proof: Value = serde_json::from_slice(&proof_bytes).unwrap();
    assert_eq!(proof["writer"], "history");
    let stream = fs::read(journal.join("history.jsonl")).unwrap();
    let offset = usize::try_from(proof["offset"].as_u64().unwrap()).unwrap();
    let length = usize::try_from(proof["length"].as_u64().unwrap()).unwrap();
    let frame = &stream[offset..offset + length];
    assert_eq!(proof["digest"], sha(frame));
    let record: Value = serde_json::from_slice(frame).unwrap();
    assert_eq!(record["operation_id"], operation);
    assert_eq!(record["candidate"], commit);
    assert_eq!(record["outcome"], "saved_local");
    assert_eq!(
        serde_json::Deserializer::from_slice(&stream)
            .into_iter::<Value>()
            .map(Result::unwrap)
            .filter(|entry| entry["operation_id"] == operation && entry["outcome"] == "saved_local")
            .count(),
        1
    );
    (proof_bytes, stream)
}

/// Read the receipt-bound snapshot through the public SDK under a fresh process's actual claim.
fn check_snapshot(revision: &str) {
    let home = PathBuf::from(std::env::var_os("OMNI_PUBLICATION_FIXTURE_HOME").unwrap());
    let cache = File::open(std::env::var_os("OMNI_CACHE_DIR").unwrap()).unwrap();
    let kb = KnowledgeBase::open(&home).unwrap();
    let id = kb.config.library_id.as_deref().unwrap();
    let account = Account::start(
        cache,
        Configuration {
            memory_bytes: None,
            storage_bytes: None,
        },
        Scheduling {
            max_pending: 8,
            max_records: 8,
            max_descriptor_bytes: 1024 * 1024,
            per_mount: 1,
        },
    )
    .unwrap();
    let version = ContentDigest::new(sha(&fs::read(home.join(MARKER)).unwrap())).unwrap();
    let recipe = ContentDigest::new(sha(b"accepted snapshot regression")).unwrap();
    let key = Key {
        context: "publication-cli-test",
        library: id,
        mount: None,
        source: MARKER,
        version: &version,
        recipe: &recipe,
        processor: &recipe,
    };
    let budget = Budget {
        max_files: 4096,
        max_bytes: 8 * 1024 * 1024,
        max_millis: 60_000,
        max_memory_bytes: 96 * 1024 * 1024,
    };
    account
        .submit(Submission {
            key,
            operation_id: "read-accepted-snapshot",
            job_id: "read-accepted-snapshot",
            budget,
            reservation: Reservation {
                memory_bytes: budget.max_memory_bytes,
                temporary_bytes: 80 * 1024 * 1024,
            },
            priority: Priority::Normal,
            max_attempts: 1,
        })
        .unwrap();
    let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
    let scope = Scope {
        claim: &claim,
        key,
        scratch_bytes: 16 * 1024 * 1024,
    };
    {
        let history = LocalHistory::open(&kb, &claim).unwrap().unwrap();
        let snapshot = history.accepted_snapshot(&scope).unwrap().unwrap();
        assert_eq!(snapshot.library_id(), id);
        assert_eq!(snapshot.revision().as_str(), revision);
        let paths = snapshot.page_paths().unwrap();
        assert!(paths.iter().any(|path| path == RULE));
        assert!(!paths.iter().any(|path| path == LATER));
        let expected = rule(
            Uuid::parse_str(id).unwrap(),
            "acceptedcalibrationquartz",
            "enforced_by: [none]\n",
        );
        assert_eq!(snapshot.page(RULE).unwrap().unwrap(), expected);
        assert_eq!(snapshot.scope_schema().unwrap().unwrap(), schema(false));
        assert_ne!(fs::read_to_string(home.join(RULE)).unwrap(), expected);
        assert_eq!(fs::read_to_string(home.join(SCHEMA)).unwrap(), schema(true));
        snapshot.check().unwrap();

        // A second reader is compatible with the lane used to verify this receipt.
        let other_reader = File::open(home.join("journal/.write.lock")).unwrap();
        other_reader.try_lock_shared().unwrap();
        let concurrent = history.accepted_snapshot(&scope).unwrap().unwrap();
        assert_eq!(concurrent.revision().as_str(), revision);
    }
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
}

/// The proposal owner admits the selected wiki text root and its published Markdown links.
#[test]
fn propose_uses_manifest_wiki_text_root() {
    let library = Library::init("wiki");
    fs::write(
        library.home.join("wiki/ground.md"),
        "# Synthetic base page\n",
    )
    .unwrap();
    let base = library.bind("wiki");
    let text = rule(
        library.id,
        "[Evidence](/ground.md)",
        "enforced_by: [none]\n",
    );
    let proposal = library.draft("wiki-draft", "wiki/calibration.md", &base, &text);
    assert!(proposal.patch.contains("+[Evidence](/ground.md)"));
    assert_eq!(library.head(), base);
    assert!(!library.home.join("wiki/calibration.md").exists());

    let output = library.propose("wrong-root-draft", RULE, &base, &text);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(library.head(), base);
}
