//! Public CLI and Storage verification of content-based library and History pairing.
#![cfg(unix)]

use knowledge_core::{
    admission::{Account, Configuration, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::{Key, Outcome, Priority, Submission},
};
use knowledge_history::{Confirmation, History, Mode, Oid, OwnerContext};
use knowledge_storage::{Error as StorageError, Phase, Scope, Store, WriteContext, WritePolicy};
use omni_knowledge::KnowledgeBase;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};
use tempfile::TempDir;
use uuid::Uuid;

const RULE_A: &str = "pages/calibration.md";
const RULE_B: &str = "pages/second.md";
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

expected, reply, stdout, stderr, pause_file, resume_file = sys.argv[1:7]
master, slave = pty.openpty()
child = None

def control_terminal():
    """Attach the PTY slave as the child's controlling terminal."""
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

try:
    with open(stdout, 'wb') as output, open(stderr, 'wb') as errors:
        child = subprocess.Popen(sys.argv[7:], stdin=slave, stdout=output, stderr=errors,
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
            if pause_file:
                with open(pause_file, 'w') as handle:
                    handle.write('ready\n')
                while not os.path.exists(resume_file):
                    if time.monotonic() >= deadline:
                        raise RuntimeError("timed out waiting for mid-prompt mutation")
                    time.sleep(0.02)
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

/// Captured exit status, stdout, stderr, and controlling-terminal display for one CLI invocation.
struct TerminalResult {
    status: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    display: String,
}

impl TerminalResult {
    /// Assert exit status zero and decode the JSON stdout payload.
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

    /// Assert non-zero failure and return the `"error"` message string from stderr JSON.
    fn error_message(&self) -> String {
        assert_ne!(self.status, 0, "unexpected success: {}", self.display);
        assert!(self.stdout.is_empty());
        let payload: Value = serde_json::from_slice(&self.stderr).unwrap();
        payload["error"].as_str().unwrap().to_owned()
    }
}

/// Run a CLI command attached to a real PTY, optionally running `between_prompt_and_reply` while the prompt waits.
fn terminal_with_hook(
    command: &Command,
    scratch: &Path,
    approval: Option<(&str, &[&str])>,
    between_prompt_and_reply: Option<&dyn Fn()>,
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
    let pause = streams.path().join("paused");
    let resume = streams.path().join("resume");
    let pause_arg = if between_prompt_and_reply.is_some() {
        pause.to_str().unwrap()
    } else {
        ""
    };
    let resume_arg = if between_prompt_and_reply.is_some() {
        resume.to_str().unwrap()
    } else {
        ""
    };
    let mut driver = Command::new("python3");
    driver.env_clear();
    for (key, value) in command.get_envs() {
        driver.env(key, value.unwrap());
    }
    driver
        .args([
            "-B",
            "-c",
            APPROVAL_DRIVER,
            &display,
            &reply,
            stdout.to_str().unwrap(),
            stderr.to_str().unwrap(),
            pause_arg,
            resume_arg,
        ])
        .arg(command.get_program())
        .args(command.get_args())
        .current_dir(scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let child = driver.spawn().unwrap();
    if let Some(hook) = between_prompt_and_reply {
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        while !pause.exists() {
            assert!(Instant::now() < deadline, "prompt hook timed out");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        hook();
        fs::write(&resume, b"go\n").unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "curator driver failed: {}\nCLI: {}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&fs::read(&stderr).unwrap_or_default())
    );
    let (status, display) = serde_json::from_slice(&output.stdout).unwrap();
    TerminalResult {
        status,
        stdout: fs::read(stdout).unwrap(),
        stderr: fs::read(stderr).unwrap(),
        display,
    }
}

/// Run a CLI command attached to a real PTY with no mid-prompt mutation hook.
fn terminal(
    command: &Command,
    scratch: &Path,
    approval: Option<(&str, &[&str])>,
) -> TerminalResult {
    terminal_with_hook(command, scratch, approval, None)
}

/// Isolated disposable library folder, cache root, and private bare History repository.
struct Fixture {
    scratch: TempDir,
    home: PathBuf,
    history: PathBuf,
    cache: PathBuf,
    repo: PathBuf,
    id: Uuid,
}

/// Drafted proposal coordinates ready for interactive curator publication.
#[derive(Clone)]
struct DraftedProposal {
    id: String,
    base: String,
    candidate: String,
    digest: String,
    patch: String,
}

impl Fixture {
    /// Initialize a disposable library in `base_dir` (or system temp when `None`).
    fn init_in(base_dir: Option<&Path>) -> Self {
        let scratch = match base_dir {
            Some(dir) => tempfile::tempdir_in(dir).unwrap(),
            None => tempfile::tempdir().unwrap(),
        };
        let home = scratch.path().join("library");
        let kb = KnowledgeBase::init(&home, "Content identity fixture").unwrap();
        let id = Uuid::parse_str(kb.config.library_id.as_deref().unwrap()).unwrap();
        let history = scratch.path().join("history");
        let cache = scratch.path().join("cache");
        let repo = history.join(id.to_string());
        for path in [&history, &cache, &repo, &scratch.path().join("tmp")] {
            DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        fs::create_dir(home.join("schema")).unwrap();
        fs::write(home.join(SCHEMA), schema()).unwrap();
        Self {
            scratch,
            home,
            history,
            cache,
            repo,
            id,
        }
    }

    /// Initialize a disposable library in the default temporary directory.
    fn init() -> Self {
        Self::init_in(None)
    }

    /// Construct a sanitized subprocess command rooted in this fixture's isolated environment.
    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .current_dir(self.scratch.path())
            .stdin(Stdio::null())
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

    /// Build a public `omni --root <home> --json ...` invocation.
    fn cli(&self, arguments: &[&str]) -> Command {
        let mut command = self.command(env!("CARGO_BIN_EXE_omni"));
        command
            .arg("--root")
            .arg(&self.home)
            .arg("--json")
            .args(arguments);
        command
    }

    /// Execute a public `omni --json` command and require exit code 0.
    fn call(&self, arguments: &[&str]) -> Value {
        let output = self.cli(arguments).output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Execute a public `omni --json` command expecting a refusal and return `(code_opt, message)`.
    fn call_err(&self, arguments: &[&str]) -> (Option<String>, String) {
        let output = self.cli(arguments).output().unwrap();
        assert_ne!(
            output.status.code(),
            Some(0),
            "expected failure for {arguments:?}, got stdout: {}",
            String::from_utf8_lossy(&output.stdout)
        );
        if !output.stdout.is_empty()
            && let Ok(payload) = serde_json::from_slice::<Value>(&output.stdout)
            && payload["result"]["type"] == "error"
        {
            let err = &payload["result"]["error"];
            let code = err.get("code").and_then(Value::as_str).map(str::to_owned);
            let msg = err
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            return (code, msg);
        }
        let payload: Value = serde_json::from_slice(&output.stderr).unwrap();
        let code = payload
            .get("code")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let msg = payload["error"]
            .as_str()
            .or_else(|| payload["message"].as_str())
            .unwrap_or_default()
            .to_owned();
        (code, msg)
    }

    /// Run Git plumbing inside the fixture's bare History repository.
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
        assert_eq!(
            output.status.code(),
            Some(0),
            "git {arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    }

    /// Seed `refs/heads/main` with the manifest, pages directory, and schema, then bind via PTY.
    fn bind(&self) -> String {
        self.git(&["init", "--bare", "--template=", "--object-format=sha1"]);
        self.git(&["--literal-pathspecs", "add", "--", MARKER, "pages", SCHEMA]);
        let tree = trim_line(self.git(&["write-tree"]));
        let base = trim_line(self.git(&["commit-tree", &tree, "-m", "Seed synthetic library"]));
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
        assert_eq!(result.success()["base"], base);
        base
    }

    /// Read the current `refs/heads/omni-accepted` commit hash.
    fn head(&self) -> String {
        trim_line(self.git(&["rev-parse", "--verify", ACCEPTED]))
    }

    /// Propose `text` at `path` over `base` and verify `proposal-diff`.
    fn draft(&self, id: &str, path: &str, base: &str, text: &str) -> DraftedProposal {
        let file = self.scratch.path().join(format!("{id}.md"));
        fs::write(&file, text).unwrap();
        let mut cmd = self.cli(&[
            "propose",
            id,
            path,
            "--base",
            base,
            "--operation-id",
            &format!("draft-{id}"),
            "--file",
        ]);
        cmd.arg(&file);
        let out = cmd.output().unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "propose {id}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let diff = self.call(&["proposal-diff", id]);
        let patch = diff["patch"].as_str().unwrap().to_owned();
        let digest = sha(patch.as_bytes());
        assert_eq!(diff["diff_digest"], digest);
        DraftedProposal {
            id: id.to_owned(),
            base: base.to_owned(),
            candidate: diff["candidate"].as_str().unwrap().to_owned(),
            digest,
            patch,
        }
    }
}

impl DraftedProposal {
    /// Build a `publish` CLI command for `operation`.
    fn command(&self, fixture: &Fixture, operation: &str) -> Command {
        fixture.cli(&[
            "publish",
            &self.id,
            "--operation-id",
            operation,
            "--base",
            &self.base,
            "--candidate",
            &self.candidate,
            "--diff-digest",
            &self.digest,
        ])
    }

    /// Interactively approve and publish this proposal as `operation`, returning the resulting commit OID.
    fn publish(&self, fixture: &Fixture, operation: &str) -> String {
        let cmd = self.command(fixture, operation);
        let res = terminal(
            &cmd,
            fixture.scratch.path(),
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
        let report = res.success();
        assert_eq!(report["phase"], "SavedLocal");
        report["commit_id"].as_str().unwrap().to_owned()
    }
}

/// Recursively copy a directory tree preserving owner-only permissions and creating fresh inodes (and fresh `st_dev` across mounts).
fn copy_tree_preserving_modes(src: &Path, dst: &Path) {
    let meta = fs::symlink_metadata(src).unwrap();
    assert!(!meta.file_type().is_symlink(), "unexpected symlink {src:?}");
    if meta.is_dir() {
        DirBuilder::new()
            .mode(meta.permissions().mode() & 0o7777)
            .create(dst)
            .unwrap();
        for entry in fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            copy_tree_preserving_modes(&entry.path(), &dst.join(entry.file_name()));
        }
    } else {
        fs::copy(src, dst).unwrap();
        fs::set_permissions(
            dst,
            fs::Permissions::from_mode(meta.permissions().mode() & 0o7777),
        )
        .unwrap();
    }
}

/// Clone a `Fixture` onto `dest_parent` (e.g. `/var/tmp` when moving from `/tmp`), producing real new inodes and device numbers.
fn clone_fixture_to(src: &Fixture, dest_parent: Option<&Path>) -> Fixture {
    let scratch = match dest_parent {
        Some(dir) => tempfile::tempdir_in(dir).unwrap(),
        None => tempfile::tempdir().unwrap(),
    };
    let home = scratch.path().join("library");
    let history = scratch.path().join("history");
    let cache = scratch.path().join("cache");
    copy_tree_preserving_modes(&src.home, &home);
    copy_tree_preserving_modes(&src.history, &history);
    DirBuilder::new().mode(0o700).create(&cache).unwrap();
    DirBuilder::new()
        .mode(0o700)
        .create(scratch.path().join("tmp"))
        .unwrap();
    let repo = history.join(src.id.to_string());
    Fixture {
        scratch,
        home,
        history,
        cache,
        repo,
        id: src.id,
    }
}

/// Trim trailing whitespace from one-line Git output.
fn trim_line(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap().trim_end().to_owned()
}

/// Compute lowercase hexadecimal SHA-256 of `bytes`.
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

/// Return the synthetic scope schema used for governed page publications.
fn schema() -> String {
    "schema_version: openkit-scope-knowledge-schema-v1\nallowed_types: [Rule]\nallowed_statuses: [active]\nallowed_review_states: [user-authored]\nallowed_sensitivities: [normal]\nallowed_freshness: [current]\nrequired_authoring_fields: {Rule: [enforced_by]}\nfired_events: []\n".to_owned()
}

/// Build a valid OKF Rule page containing `term` in its body.
fn rule_page(id: Uuid, title: &str, term: &str) -> String {
    let workspace = Uuid::new_v5(
        &WORKSPACE_NAMESPACE,
        format!("omni:library:{id}").as_bytes(),
    );
    format!(
        "---\ntype: Rule\ntitle: {title}\nschema_version: openkit-scope-knowledge-schema-v1\nopenkit_status: active\nscope: {{kind: workspace, workspaceId: ws_{workspace}}}\nrequired_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\nsource_refs: []\nreview_state: user-authored\nsensitivity: normal\nfreshness: current\ncreated_at: 2026-12-04T00:00:00Z\nupdated_at: 2026-12-04T00:00:00Z\napplies_to: [calibration]\nvalid_until_event: fixture:calibrated\nenforced_by: [none]\n---\n# {title}\n\n{term}\n"
    )
}

/// Moving or copying both folders together (including across `/tmp` and `/var/tmp` filesystems) opens, queries, and publishes without any command, and a same-head History copy missing an unpublished proposal opens cleanly.
#[test]
fn copied_or_cross_filesystem_moved_pair_opens_reads_and_publishes_directly() {
    let src = Fixture::init_in(Some(Path::new("/tmp")));
    let base = src.bind();
    let text_a = rule_page(src.id, "Alpha calibration", "alphauniquekeyword");
    let prop_a = src.draft("prop-a", RULE_A, &base, &text_a);
    let head_a = prop_a.publish(&src, "pub-a");

    // Take a backup of History at state A before drafting an unpublished proposal.
    let history_at_a_without_waiting = tempfile::tempdir().unwrap();
    let saved_hist = history_at_a_without_waiting.path().join("history");
    copy_tree_preserving_modes(&src.history, &saved_hist);

    // Draft an unpublished waiting proposal in the original History.
    let _waiting = src.draft(
        "prop-waiting",
        RULE_B,
        &head_a,
        &rule_page(src.id, "Waiting", "waitingkeyword"),
    );

    let var_tmp = Path::new("/var/tmp");
    let target_parent = if var_tmp.is_dir() {
        Some(var_tmp)
    } else {
        None
    };
    let moved = clone_fixture_to(&src, target_parent);
    let src_meta = fs::metadata(&src.home).unwrap();
    let dst_meta = fs::metadata(&moved.home).unwrap();
    assert_ne!(
        (src_meta.dev(), src_meta.ino()),
        (dst_meta.dev(), dst_meta.ino()),
        "copied pair must live on distinct directory inodes (and distinct devices across /tmp -> /var/tmp)"
    );

    // Search, proposal list, and a new publication work immediately with zero confirmation command.
    let hits = moved.call(&["search", "alphauniquekeyword"]);
    assert!(
        serde_json::to_string(&hits)
            .unwrap()
            .contains("pages/calibration.md"),
        "expected published page in governed search: {hits}"
    );
    let proposals = moved.call(&["proposals"]);
    assert_eq!(proposals["entries"].as_array().unwrap().len(), 1);

    // Replace History with the backup at the same published state A lacking `prop-waiting` (Precision 1).
    fs::remove_dir_all(&moved.history).unwrap();
    copy_tree_preserving_modes(&saved_hist, &moved.history);
    assert_eq!(
        moved.call(&["proposals"])["entries"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    let hits_after_same_head_copy = moved.call(&["search", "alphauniquekeyword"]);
    assert!(
        serde_json::to_string(&hits_after_same_head_copy)
            .unwrap()
            .contains("pages/calibration.md")
    );

    let text_b = rule_page(moved.id, "Beta calibration", "betauniquekeyword");
    let prop_b = moved.draft("prop-b", RULE_B, &head_a, &text_b);
    let head_b = prop_b.publish(&moved, "pub-b");
    assert_ne!(head_a, head_b);
    let hits_b = moved.call(&["search", "betauniquekeyword"]);
    assert!(
        serde_json::to_string(&hits_b)
            .unwrap()
            .contains("pages/second.md")
    );
}

/// Version-1 libraries (both published with mixed legacy device numbers across recovery records and never-published without `library_id`) open without conversion, and `a868203` continues reading `binding.json` on the same mount.
#[test]
fn version_1_published_and_unpublished_bindings_open_without_conversion() {
    // 1. Version-1 pair that already published, with mixed legacy device numbers in binding.json and recovery intents.
    let published = Fixture::init();
    let base = published.bind();
    let p1 = published.draft(
        "v1-p1",
        RULE_A,
        &base,
        &rule_page(published.id, "V1 first", "v1firsttoken"),
    );
    let h1 = p1.publish(&published, "v1-pub-1");
    let p2 = published.draft(
        "v1-p2",
        RULE_B,
        &h1,
        &rule_page(published.id, "V1 second", "v1secondtoken"),
    );
    let h2 = p2.publish(&published, "v1-pub-2");

    // Strip `library_id` and write two different stale OS device numbers into binding.json and the older recovery intent,
    // reproducing a version-1 library that underwent a manual binding repair and a subsequent reboot.
    let binding_path = published.repo.join("omni-state/binding.json");
    let mut binding: Value = serde_json::from_slice(&fs::read(&binding_path).unwrap()).unwrap();
    binding.as_object_mut().unwrap().remove("library_id");
    binding["repo"]["device"] = json!(999_001u64);
    binding["home"]["device"] = json!(999_002u64);
    fs::write(&binding_path, serde_json::to_vec(&binding).unwrap()).unwrap();

    let old_op_dir = published
        .home
        .join("journal/recovery")
        .join(sha(b"v1-pub-1"));
    let mut old_intent: Value =
        serde_json::from_slice(&fs::read(old_op_dir.join("intent.json")).unwrap()).unwrap();
    old_intent["root"] = json!([777_001u64, 123_456u64]);
    fs::write(
        old_op_dir.join("intent.json"),
        serde_json::to_vec(&old_intent).unwrap(),
    )
    .unwrap();

    // Must open, search, and publish a third revision directly without any confirmation or upgrade step.
    let hits = published.call(&["search", "v1secondtoken"]);
    assert!(
        serde_json::to_string(&hits)
            .unwrap()
            .contains("pages/second.md")
    );
    let p3 = published.draft(
        "v1-p3",
        RULE_A,
        &h2,
        &rule_page(published.id, "V1 third", "v1thirdtoken"),
    );
    let _h3 = p3.publish(&published, "v1-pub-3");

    // 2. Version-1 pair that NEVER published and whose baseline commit has no `omni-knowledge.json` (Precision 4).
    let unpublished = Fixture::init();
    unpublished.git(&["init", "--bare", "--template=", "--object-format=sha1"]);
    unpublished.git(&["--literal-pathspecs", "add", "--", SCHEMA]);
    let bare_tree = trim_line(unpublished.git(&["write-tree"]));
    let bare_base =
        trim_line(unpublished.git(&["commit-tree", &bare_tree, "-m", "Baseline without marker"]));
    unpublished.git(&["update-ref", "refs/heads/main", &bare_base]);
    let bind_cmd = unpublished.cli(&[
        "history-bind",
        "--baseline",
        "refs/heads/main",
        "--name",
        "Synthetic curator",
        "--email",
        "curator@example.invalid",
        "--unsigned",
    ]);
    assert_eq!(
        terminal(
            &bind_cmd,
            unpublished.scratch.path(),
            Some(("bind", &["refs/heads/main"]))
        )
        .success()["base"],
        bare_base
    );

    // Check `a868203` parent binary compatibility on the same mount while `library_id` IS present in `binding.json`.
    if let Some(parent_bin) = std::env::var_os("OMNI_TEST_PARENT_BIN") {
        let parent_path = PathBuf::from(&parent_bin);
        if parent_path.is_file() {
            let mut old_cmd = unpublished.command(&parent_path);
            old_cmd
                .arg("--root")
                .arg(&unpublished.home)
                .args(["--json", "proposals"]);
            let old_out = old_cmd.output().unwrap();
            assert_eq!(
                old_out.status.code(),
                Some(0),
                "parent binary a868203 must accept optional library_id field on same mount: {}",
                String::from_utf8_lossy(&old_out.stderr)
            );
        }
    }

    // Now convert to a version-1 binding (`library_id` removed, stale device numbers after remount) before any publication.
    let unpub_binding_path = unpublished.repo.join("omni-state/binding.json");
    let mut unpub_binding: Value =
        serde_json::from_slice(&fs::read(&unpub_binding_path).unwrap()).unwrap();
    unpub_binding.as_object_mut().unwrap().remove("library_id");
    unpub_binding["repo"]["device"] = json!(888_111u64);
    unpub_binding["home"]["device"] = json!(888_222u64);
    fs::write(
        &unpub_binding_path,
        serde_json::to_vec(&unpub_binding).unwrap(),
    )
    .unwrap();

    // Trust in the person's configuration lets the never-published v1 pair draft and publish its first revision.
    let first_prop = unpublished.draft(
        "v1-first",
        RULE_A,
        &bare_base,
        &rule_page(unpublished.id, "First ever", "firstevertoken"),
    );
    let first_head = first_prop.publish(&unpublished, "v1-first-pub");
    assert_eq!(unpublished.head(), first_head);
}

/// A power cut after `installed` and Git ref advancement to `B` but before `saved.json` (with or without `saved_local` in `history.jsonl`) never auto-writes on reads, refuses other operations naming the unfinished operation with `"repeat its confirmation"`, and completes cleanly when that exact confirmation is repeated.
#[test]
fn power_cut_after_git_ref_moved_before_saved_json_requires_repeating_confirmation() {
    let base_fixture = Fixture::init();
    let base = base_fixture.bind();
    let p_a = base_fixture.draft(
        "cut-a",
        RULE_A,
        &base,
        &rule_page(base_fixture.id, "Cut A", "cutatoken"),
    );
    let head_a = p_a.publish(&base_fixture, "op-cut-a");
    let p_b = base_fixture.draft(
        "cut-b",
        RULE_B,
        &head_a,
        &rule_page(base_fixture.id, "Cut B", "cutbtoken"),
    );
    let head_b = p_b.publish(&base_fixture, "op-cut-b");
    let op_b_hash = sha(b"op-cut-b");

    // Case 1: `saved_local` exists in `history.jsonl`, `saved.json` lost before sync, copied across directories (new inodes).
    let cut_with_line = clone_fixture_to(&base_fixture, None);
    let saved_json_1 = cut_with_line
        .home
        .join("journal/recovery")
        .join(&op_b_hash)
        .join("saved.json");
    fs::remove_file(&saved_json_1).unwrap();
    let stream_1 = cut_with_line.home.join("journal/history.jsonl");
    let journal_before_1 = fs::read(&stream_1).unwrap();
    let list_1 = cut_with_line.cli(&["list", "--pages"]).output().unwrap();
    assert!(
        !list_1.status.success(),
        "list must refuse an unfinished head rather than auto-completing it"
    );
    assert_eq!(
        fs::read(&stream_1).unwrap(),
        journal_before_1,
        "read must not write to history.jsonl"
    );
    assert!(!saved_json_1.exists(), "read must not recreate saved.json");

    // Another operation refuses naming `op-cut-b` and `"repeat its confirmation"`.
    let draft_file_1 = cut_with_line.scratch.path().join("cut-c-1.md");
    fs::write(
        &draft_file_1,
        rule_page(cut_with_line.id, "Cut C1", "cutc1token"),
    )
    .unwrap();
    let (_, msg_1) = cut_with_line.call_err(&[
        "propose",
        "cut-c-1",
        RULE_A,
        "--base",
        &head_b,
        "--operation-id",
        "draft-cut-c-1",
        "--file",
        draft_file_1.to_str().unwrap(),
    ]);
    assert!(
        msg_1.contains("op-cut-b") && msg_1.contains("repeat its confirmation"),
        "expected unfinished-head refusal naming op-cut-b and 'repeat its confirmation', got: {msg_1}"
    );

    // Repeating `op-cut-b`'s exact confirmation restores `saved.json` without duplicating `saved_local`.
    assert_eq!(p_b.publish(&cut_with_line, "op-cut-b"), head_b);
    assert!(saved_json_1.is_file());
    assert_eq!(
        fs::read(&stream_1).unwrap(),
        journal_before_1,
        "retrying op-cut-b when saved_local already exists must reuse it without appending a duplicate"
    );

    // Case 2: Neither `saved_local` nor `saved.json` was written yet after `refs/heads/omni-accepted` moved to `B`.
    let cut_without_line = clone_fixture_to(&base_fixture, None);
    let saved_json_2 = cut_without_line
        .home
        .join("journal/recovery")
        .join(&op_b_hash)
        .join("saved.json");
    fs::remove_file(&saved_json_2).unwrap();
    let journal_path = cut_without_line.home.join("journal/history.jsonl");
    let lines: Vec<String> = fs::read_to_string(&journal_path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let last_parsed: Value = serde_json::from_str(lines.last().unwrap()).unwrap();
    assert_eq!(last_parsed["outcome"], "saved_local");
    assert_eq!(last_parsed["operation_id"], "op-cut-b");
    let truncated = format!("{}\n", lines[..lines.len() - 1].join("\n"));
    fs::write(&journal_path, &truncated).unwrap();
    let journal_before_2 = fs::read(&journal_path).unwrap();

    // Reads/lists refuse an unfinished head and write nothing.
    let list_2 = cut_without_line.cli(&["list", "--pages"]).output().unwrap();
    assert!(
        !list_2.status.success(),
        "list must refuse an unfinished head rather than auto-completing it"
    );
    assert_eq!(fs::read(&journal_path).unwrap(), journal_before_2);
    assert!(!saved_json_2.exists());

    // Another operation refuses naming `op-cut-b` and `"repeat its confirmation"`.
    let draft_file_2 = cut_without_line.scratch.path().join("cut-c-2.md");
    fs::write(
        &draft_file_2,
        rule_page(cut_without_line.id, "Cut C", "cutctoken"),
    )
    .unwrap();
    let (_, msg_2) = cut_without_line.call_err(&[
        "propose",
        "cut-c",
        RULE_A,
        "--base",
        &head_b,
        "--operation-id",
        "draft-cut-c",
        "--file",
        draft_file_2.to_str().unwrap(),
    ]);
    assert!(
        msg_2.contains("op-cut-b") && msg_2.contains("repeat its confirmation"),
        "expected unfinished-head refusal naming op-cut-b and 'repeat its confirmation', got: {msg_2}"
    );

    // Repeating `op-cut-b`'s exact confirmation completes `saved_local` and `saved.json`, unblocking `cut-c`.
    assert_eq!(p_b.publish(&cut_without_line, "op-cut-b"), head_b);
    assert!(saved_json_2.is_file());
    let p_c = cut_without_line.draft(
        "cut-c",
        RULE_A,
        &head_b,
        &rule_page(cut_without_line.id, "Cut C", "cutctoken"),
    );
    let head_c = p_c.publish(&cut_without_line, "op-cut-c");
    assert_eq!(cut_without_line.head(), head_c);
}

/// Retrying an earlier completed publication `A` after `B` and `C` have published returns `SavedLocal` idempotently without rewinding or appending an out-of-order `saved_local`.
#[test]
fn retry_of_earlier_publication_after_head_advanced_stays_idempotent() {
    let src = Fixture::init();
    let base = src.bind();
    let prop_a = src.draft(
        "retry-a",
        RULE_A,
        &base,
        &rule_page(src.id, "Retry A", "retryatoken"),
    );
    let head_a = prop_a.publish(&src, "pub-retry-a");

    let prop_b = src.draft(
        "retry-b",
        RULE_B,
        &head_a,
        &rule_page(src.id, "Retry B", "retrybtoken"),
    );
    let head_b = prop_b.publish(&src, "pub-retry-b");

    let text_c = rule_page(src.id, "Retry C", "retryctoken");
    let prop_c = src.draft("retry-c", RULE_A, &head_b, &text_c);
    let head_c = prop_c.publish(&src, "pub-retry-c");

    // Move to fresh directory inodes and retry both `pub-retry-a` (whose file later changed in C) and `pub-retry-b` (whose file still matches).
    let moved = clone_fixture_to(&src, None);
    let journal_before = fs::read(moved.home.join("journal/history.jsonl")).unwrap();

    for (prop, op, expected_commit, expected_match) in [
        (&prop_a, "pub-retry-a", &head_a, false),
        (&prop_b, "pub-retry-b", &head_b, true),
    ] {
        let cmd = prop.command(&moved, op);
        let res = terminal(
            &cmd,
            moved.scratch.path(),
            Some((
                op,
                &[
                    &prop.id,
                    &prop.base,
                    &prop.candidate,
                    &prop.digest,
                    &prop.patch,
                ],
            )),
        );
        let report = res.success();
        assert_eq!(report["phase"], "SavedLocal");
        assert_eq!(report["commit_id"], *expected_commit);
        assert_eq!(report["current_matches"], expected_match);
    }

    assert_eq!(moved.head(), head_c);
    assert_eq!(
        fs::read(moved.home.join("journal/history.jsonl")).unwrap(),
        journal_before,
        "retrying an older completed publication must not append a late saved_local record"
    );
    assert_eq!(fs::read_to_string(moved.home.join(RULE_A)).unwrap(), text_c);
    let hits = moved.call(&["search", "retryctoken"]);
    assert!(
        serde_json::to_string(&hits)
            .unwrap()
            .contains("pages/calibration.md")
    );
}

/// Changing the accepted state (either advancing to a new publication or rewinding History) between displaying the confirmation prompt and receiving `"approve ..."` refuses before writing.
#[test]
fn accepted_state_change_between_prompt_and_approval_refuses_before_writing() {
    // 1. Pair mismatch introduced while `publish` prompt is open (History rewound to baseline A while home is at B).
    let fx = Fixture::init();
    let base = fx.bind();
    let prop_1 = fx.draft(
        "drift-1",
        RULE_A,
        &base,
        &rule_page(fx.id, "Drift 1", "drift1token"),
    );
    let head_1 = prop_1.publish(&fx, "pub-drift-1");
    let prop_2 = fx.draft(
        "drift-2",
        RULE_B,
        &head_1,
        &rule_page(fx.id, "Drift 2", "drift2token"),
    );
    let cmd_rewind = prop_2.command(&fx, "pub-drift-2");
    let rewind_hook = || {
        fx.git(&["update-ref", ACCEPTED, &base]);
    };
    let res_rewind = terminal_with_hook(
        &cmd_rewind,
        fx.scratch.path(),
        Some((
            "pub-drift-2",
            &[
                &prop_2.id,
                &prop_2.base,
                &prop_2.candidate,
                &prop_2.digest,
                &prop_2.patch,
            ],
        )),
        Some(&rewind_hook),
    );
    let err_rewind = res_rewind.error_message();
    assert!(
        err_rewind.contains("older published state"),
        "expected HistoryOlder refusal after mid-prompt rewind, got: {err_rewind}"
    );
    assert!(!fx.home.join(RULE_B).exists());

    // Restore History to `head_1` and verify concurrent publication advancement while prompt is open also refuses!
    fx.git(&["update-ref", ACCEPTED, &head_1]);
    let prop_competing = fx.draft(
        "drift-competing",
        RULE_A,
        &head_1,
        &rule_page(fx.id, "Competing", "competingtoken"),
    );
    let cmd_advance = prop_2.command(&fx, "pub-drift-2-adv");
    let advance_hook = || {
        let head_comp = prop_competing.publish(&fx, "pub-competing");
        assert_ne!(head_comp, head_1);
    };
    let res_advance = terminal_with_hook(
        &cmd_advance,
        fx.scratch.path(),
        Some((
            "pub-drift-2-adv",
            &[
                &prop_2.id,
                &prop_2.base,
                &prop_2.candidate,
                &prop_2.digest,
                &prop_2.patch,
            ],
        )),
        Some(&advance_hook),
    );
    let err_advance = res_advance.error_message();
    assert!(
        err_advance.contains("Conflict") || err_advance.contains("older state"),
        "expected conflict after mid-prompt advancement, got: {err_advance}"
    );
    assert!(!fx.home.join(RULE_B).exists());

    // 2. Baseline branch movement while `history-bind` prompt is open refuses before creating `omni-accepted`.
    let bind_fx = Fixture::init();
    bind_fx.git(&["init", "--bare", "--template=", "--object-format=sha1"]);
    bind_fx.git(&["--literal-pathspecs", "add", "--", MARKER, "pages", SCHEMA]);
    let tree = trim_line(bind_fx.git(&["write-tree"]));
    let c1 = trim_line(bind_fx.git(&["commit-tree", &tree, "-m", "First baseline"]));
    let c2 = trim_line(bind_fx.git(&["commit-tree", &tree, "-p", &c1, "-m", "Moved baseline"]));
    bind_fx.git(&["update-ref", "refs/heads/main", &c1]);
    let bind_cmd = bind_fx.cli(&[
        "history-bind",
        "--baseline",
        "refs/heads/main",
        "--name",
        "Synthetic curator",
        "--email",
        "curator@example.invalid",
        "--unsigned",
    ]);
    let move_baseline = || {
        bind_fx.git(&["update-ref", "refs/heads/main", &c2]);
    };
    let bind_res = terminal_with_hook(
        &bind_cmd,
        bind_fx.scratch.path(),
        Some(("bind", &["refs/heads/main"])),
        Some(&move_baseline),
    );
    assert!(bind_res.error_message().contains("Conflict"));
    assert!(!bind_fx.repo.join("omni-state").exists());
}

/// One-sided rollback reports `"older"` ONLY when History Git ancestry proves it and reports `"different"` when History lacks the newer commit object.
#[test]
fn one_sided_rollback_distinguishes_older_ancestry_from_different_without_ancestry() {
    let fx = Fixture::init();
    let base = fx.bind();
    let prop_a = fx.draft(
        "roll-a",
        RULE_A,
        &base,
        &rule_page(fx.id, "Roll A", "rollatoken"),
    );
    let head_a = prop_a.publish(&fx, "pub-roll-a");

    // Save clean backups of BOTH `home` and `history` at state A (before commit B exists in History!).
    let backup_dir = tempfile::tempdir().unwrap();
    let home_backup_a = backup_dir.path().join("home_a");
    let history_backup_a = backup_dir.path().join("history_a");
    copy_tree_preserving_modes(&fx.home, &home_backup_a);
    copy_tree_preserving_modes(&fx.history, &history_backup_a);

    // Advance the live pair to state B.
    let prop_b = fx.draft(
        "roll-b",
        RULE_B,
        &head_a,
        &rule_page(fx.id, "Roll B", "rollbtoken"),
    );
    let head_b = prop_b.publish(&fx, "pub-roll-b");
    let lib_str = fx.id.to_string();

    // Case 1: Rewind `refs/heads/omni-accepted` in-repo to `head_a` (commit `head_b` STILL exists in History, so ancestry IS proven).
    let in_repo_rewind = clone_fixture_to(&fx, None);
    in_repo_rewind.git(&["update-ref", ACCEPTED, &head_a]);
    let f1 = in_repo_rewind.scratch.path().join("r1.md");
    fs::write(&f1, rule_page(fx.id, "Next 1", "next1token")).unwrap();
    let (_, msg_1) = in_repo_rewind.call_err(&[
        "propose",
        "next-1",
        RULE_A,
        "--base",
        &head_a,
        "--operation-id",
        "draft-next-1",
        "--file",
        f1.to_str().unwrap(),
    ]);
    assert!(
        msg_1.contains(&lib_str)
            && msg_1.contains(&head_b)
            && msg_1.contains(&head_a)
            && msg_1.contains("History repository")
            && msg_1.contains("older published state"),
        "expected HistoryOlder naming lib, B, and A, got: {msg_1}"
    );

    // Case 2: Replace `history` with `history_backup_a` taken BEFORE `head_b` existed (History lacks commit `head_b`, so ancestry is NOT proven -> Precision 1 requires `"different"`!).
    let backup_hist_only = clone_fixture_to(&fx, None);
    fs::remove_dir_all(&backup_hist_only.history).unwrap();
    copy_tree_preserving_modes(&history_backup_a, &backup_hist_only.history);
    let f2 = backup_hist_only.scratch.path().join("r2.md");
    fs::write(&f2, rule_page(fx.id, "Next 2", "next2token")).unwrap();
    let (_, msg_2) = backup_hist_only.call_err(&[
        "propose",
        "next-2",
        RULE_A,
        "--base",
        &head_a,
        "--operation-id",
        "draft-next-2",
        "--file",
        f2.to_str().unwrap(),
    ]);
    assert!(
        msg_2.contains(&lib_str)
            && msg_2.contains(&head_b)
            && msg_2.contains(&head_a)
            && msg_2.contains("different published states")
            && !msg_2.contains("older published"),
        "backup History without commit B must say 'different', never 'older': {msg_2}"
    );

    // Case 3: Replace `home` with `home_backup_a` while `History` is at `head_b` (History contains both `head_a` and `head_b`, proving `home` is older!).
    let backup_home_only = clone_fixture_to(&fx, None);
    fs::remove_dir_all(&backup_home_only.home).unwrap();
    copy_tree_preserving_modes(&home_backup_a, &backup_home_only.home);
    let f3 = backup_home_only.scratch.path().join("r3.md");
    fs::write(&f3, rule_page(fx.id, "Next 3", "next3token")).unwrap();
    let (_, msg_3) = backup_home_only.call_err(&[
        "propose",
        "next-3",
        RULE_A,
        "--base",
        &head_b,
        "--operation-id",
        "draft-next-3",
        "--file",
        f3.to_str().unwrap(),
    ]);
    assert!(
        msg_3.contains(&lib_str)
            && msg_3.contains(&head_a)
            && msg_3.contains(&head_b)
            && msg_3.contains("folder is at an older published state than History"),
        "expected LibraryOlder naming lib, A, and B, got: {msg_3}"
    );
}

/// Foreign History repositories refuse on open (for both version-2 and version-1 bindings) and `history-bind` refuses foreign or invalid repositories before prompting or creating `omni-state`.
#[test]
fn foreign_history_refuses_on_open_and_before_history_bind_creates_state() {
    let lib1 = Fixture::init();
    let base1 = lib1.bind();
    let _h1 = lib1
        .draft(
            "l1-p1",
            RULE_A,
            &base1,
            &rule_page(lib1.id, "Lib 1", "lib1token"),
        )
        .publish(&lib1, "l1-pub-1");

    let lib2 = Fixture::init();
    let base2 = lib2.bind();
    let h2 = lib2
        .draft(
            "l2-p1",
            RULE_A,
            &base2,
            &rule_page(lib2.id, "Lib 2", "lib2token"),
        )
        .publish(&lib2, "l2-pub-1");

    // Place a copy of lib2's bound History under lib1's `<history_root>/<lib1.id>` slot!
    let swapped = clone_fixture_to(&lib1, None);
    fs::remove_dir_all(&swapped.repo).unwrap();
    copy_tree_preserving_modes(&lib2.repo, &swapped.repo);

    let (code_v2, msg_v2) = swapped.call_err(&["search", "--canonical", "lib1token"]);
    assert_eq!(code_v2.as_deref(), Some("recovery_required"));
    assert!(
        msg_v2.contains(&lib1.id.to_string())
            && msg_v2.contains(&lib2.id.to_string())
            && msg_v2.contains(&h2)
            && msg_v2.contains("foreign History repository")
            && msg_v2.contains("not read")
            && !msg_v2.contains("no completed publication"),
        "expected foreign History diagnostic naming both library IDs, head, and 'not read', got: {msg_v2}"
    );

    let (_, msg_proposals) = swapped.call_err(&["proposals"]);
    assert!(
        msg_proposals.contains(&h2)
            && msg_proposals.contains("not read")
            && !msg_proposals.contains("no completed publication"),
        "foreign History proposals diagnostic must say 'not read', never 'no completed publication': {msg_proposals}"
    );

    // Even when `library_id` is stripped from `binding.json` (version-1 foreign History), commit manifest check catches it!
    let swapped_binding = swapped.repo.join("omni-state/binding.json");
    let mut raw_binding: Value =
        serde_json::from_slice(&fs::read(&swapped_binding).unwrap()).unwrap();
    raw_binding.as_object_mut().unwrap().remove("library_id");
    fs::write(&swapped_binding, serde_json::to_vec(&raw_binding).unwrap()).unwrap();
    let (_, msg_v1) = swapped.call_err(&["proposals"]);
    assert!(
        msg_v1.contains(&lib1.id.to_string())
            && msg_v1.contains(&lib2.id.to_string())
            && msg_v1.contains("foreign History repository")
            && msg_v1.contains("not read")
            && !msg_v1.contains("no completed publication"),
        "version-1 foreign History must also refuse naming both IDs and 'not read': {msg_v1}"
    );

    // A malformed non-UUID `library_id` in `binding.json` refuses with `recovery_required` and is never reflected into public output (Correction E).
    let malformed = clone_fixture_to(&lib1, None);
    let malformed_binding = malformed.repo.join("omni-state/binding.json");
    let mut bad_val: Value =
        serde_json::from_slice(&fs::read(&malformed_binding).unwrap()).unwrap();
    bad_val["library_id"] = Value::String("synthetic-non-uuid-value".to_owned());
    fs::write(&malformed_binding, serde_json::to_vec(&bad_val).unwrap()).unwrap();
    let (code_bad, msg_bad) = malformed.call_err(&["search", "--canonical", "lib1token"]);
    assert_eq!(code_bad.as_deref(), Some("recovery_required"));
    assert!(
        !msg_bad.contains("synthetic-non-uuid-value"),
        "malformed non-UUID binding library_id must never be reflected: {msg_bad}"
    );

    // `omni history-bind` against an unbound bare repository whose `refs/heads/main` carries lib2's `omni-knowledge.json` refuses BEFORE prompting or creating `omni-state`!
    let fresh_lib1 = Fixture::init();
    fresh_lib1.git(&["init", "--bare", "--template=", "--object-format=sha1"]);
    // Commit lib2's manifest into `fresh_lib1.repo` `refs/heads/main` without `omni-state`.
    let mut foreign_git = fresh_lib1.command("git");
    let out = foreign_git
        .arg("--git-dir")
        .arg(&fresh_lib1.repo)
        .arg("--work-tree")
        .arg(&lib2.home)
        .args(["--literal-pathspecs", "add", "--", MARKER])
        .output()
        .unwrap();
    assert!(out.status.success());
    let foreign_tree = trim_line(fresh_lib1.git(&["write-tree"]));
    let foreign_commit =
        trim_line(fresh_lib1.git(&["commit-tree", &foreign_tree, "-m", "Foreign seed"]));
    fresh_lib1.git(&["update-ref", "refs/heads/main", &foreign_commit]);

    let bind_cmd = fresh_lib1.cli(&[
        "history-bind",
        "--baseline",
        "refs/heads/main",
        "--name",
        "Synthetic curator",
        "--email",
        "curator@example.invalid",
        "--unsigned",
    ]);
    let refused = terminal(&bind_cmd, fresh_lib1.scratch.path(), None);
    let bind_err = refused.error_message();
    assert!(
        !refused.display.contains("to confirm."),
        "foreign baseline must refuse before prompting"
    );
    assert!(
        bind_err.contains("foreign History repository") && bind_err.contains(&lib2.id.to_string()),
        "expected foreign baseline refusal, got: {bind_err}"
    );
    assert!(!fresh_lib1.repo.join("omni-state").exists());
}

/// Fixed write policy used to test multi-step interrupted `Store::apply_confirmation` across directory copies.
struct StaticPolicy(WriteContext);

impl WritePolicy for StaticPolicy {
    /// Return the static test write context.
    fn current(&self) -> Result<WriteContext, StorageError> {
        Ok(self.0.clone())
    }
}

/// Run one Storage/History closure under an admitted process account claim.
fn with_test_scope<T>(library_id: &str, f: impl FnOnce(&Scope<'_>) -> T) -> T {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        if Account::current().is_err() {
            let scratch =
                std::env::temp_dir().join(format!("omni-content-id-acct-{}", Uuid::new_v4()));
            DirBuilder::new().mode(0o700).create(&scratch).unwrap();
            Account::start(
                File::open(&scratch).unwrap(),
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
        }
    });
    let account = Account::current().unwrap();
    let digest = ContentDigest::new(sha(b"content-identity-test")).unwrap();
    let op = Uuid::new_v4().to_string();
    let key = Key {
        context: "test-content-identity",
        library: library_id,
        mount: None,
        source: "omni-knowledge.json",
        version: &digest,
        recipe: &digest,
        processor: &digest,
    };
    let budget = Budget {
        max_files: 512,
        max_bytes: 4 * 1024 * 1024,
        max_millis: 60_000,
        max_memory_bytes: 64 * 1024 * 1024,
    };
    let sub = account
        .submit(Submission {
            key,
            operation_id: &op,
            job_id: &op,
            budget,
            reservation: History::required_resources(&budget).unwrap(),
            priority: Priority::Normal,
            max_attempts: 1,
        })
        .unwrap();
    let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
    let scope = Scope {
        claim: &claim,
        key,
        scratch_bytes: 8 * 1024 * 1024,
    };
    let out = f(&scope);
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(sub.job, key).unwrap();
    out
}

/// Repeated interruptions across directory copies recover by content: displaced-empty resumes, equal-content result on a new inode succeeds, and human revert-to-base after recorded installation is preserved as a conflict.
#[test]
fn repeated_interruptions_across_copies_equal_result_and_revert_to_base() {
    let fx = Fixture::init();
    let base_str = fx.bind();
    let text_a1 = rule_page(fx.id, "Step A1", "stepa1token");
    let text_b1 = rule_page(fx.id, "Step B1", "stepb1token");
    let h1 = fx
        .draft("step-1", RULE_A, &base_str, &text_a1)
        .publish(&fx, "pub-step-1");
    let h2 = fx
        .draft("step-2", RULE_B, &h1, &text_b1)
        .publish(&fx, "pub-step-2");

    // Prepare a two-file proposal in History (`RULE_A` and `RULE_B` both updated) so we can interrupt mid-install across two entries!
    let lib_str = fx.id.to_string();
    let text_a2 = rule_page(fx.id, "Step A2", "stepa2token");
    let text_b2 = rule_page(fx.id, "Step B2", "stepb2token");
    let base_oid = Oid::parse(&h2).unwrap();

    let confirmation = with_test_scope(&lib_str, |scope| {
        let history = History::open(
            &fx.repo,
            &fx.home,
            "pages",
            OwnerContext {
                name: "Synthetic curator".into(),
                email: "curator@example.invalid".into(),
                agent: None,
                tool: None,
                session: None,
                mode: Mode::UnsignedExplicit,
            },
            scope.claim,
        )
        .unwrap();
        let req = knowledge_history::Request {
            operation_id: "draft-two-files".into(),
            base: Some(base_oid.clone()),
            destination: knowledge_history::Destination::Proposal {
                proposal_id: "two-files".into(),
            },
            changes: vec![
                knowledge_history::Change {
                    path: RULE_A.into(),
                    text: Some(text_a2.clone()),
                },
                knowledge_history::Change {
                    path: RULE_B.into(),
                    text: Some(text_b2.clone()),
                },
            ],
        };
        let prep = history.prepare(&req, scope.claim).unwrap();
        history.publish("draft-two-files", scope.claim).unwrap();
        let cand = prep.candidate.unwrap();
        let cmp = history
            .compare(Some(&base_oid), &cand, scope.claim)
            .unwrap();
        let conf = Confirmation {
            proposal_id: "two-files".into(),
            base: base_oid.clone(),
            candidate: cand,
            diff_digest: cmp.diff_digest,
        };
        // Complete `apply_confirmation` once on a scratch copy so we capture genuine recovery artifacts (`intent.json`, `begin.json`, `prepared.json`, `new-0`, `new-1`, `old-0`, `install-0.json`).
        conf
    });

    let completed_ref = clone_fixture_to(&fx, None);
    let op_name = "confirm-two-files";
    let op_hash = sha(op_name.as_bytes());
    with_test_scope(&lib_str, |scope| {
        let history = History::open(
            &completed_ref.repo,
            &completed_ref.home,
            "pages",
            OwnerContext {
                name: "Synthetic curator".into(),
                email: "curator@example.invalid".into(),
                agent: None,
                tool: None,
                session: None,
                mode: Mode::UnsignedExplicit,
            },
            scope.claim,
        )
        .unwrap();
        let store = Store::open(
            &completed_ref.home,
            &lib_str,
            "history",
            StaticPolicy(WriteContext {
                library_id: lib_str.clone(),
                revision: 0,
                text_root: "pages".into(),
                writable: true,
                raw_original_writes: false,
                outside_scope: vec![],
            }),
        )
        .unwrap();
        let res = store
            .apply_confirmation(&history, op_name, &confirmation, scope)
            .unwrap();
        assert_eq!(res.phase, Phase::SavedLocal);
    });

    // Build an interrupted mid-install fixture from `fx.home` paired with `completed_ref.repo` rewound to its exact `Prepared` state before `publish`.
    let stage_base = clone_fixture_to(&fx, None);
    fs::remove_dir_all(&stage_base.repo).unwrap();
    copy_tree_preserving_modes(&completed_ref.repo, &stage_base.repo);
    stage_base.git(&["update-ref", ACCEPTED, &h2]);
    stage_base.git(&[
        "update-ref",
        "-d",
        &format!("refs/omni/operations/{op_name}"),
    ]);
    let mut lines = Vec::new();
    for line in fs::read_to_string(completed_ref.home.join("journal/history.jsonl"))
        .unwrap()
        .lines()
    {
        let rec: Value = serde_json::from_str(line).unwrap();
        lines.push(line.to_owned());
        if rec["operation_id"] == op_name && rec["outcome"] == "prepared" {
            break;
        }
    }
    fs::write(
        stage_base.home.join("journal/history.jsonl"),
        format!("{}\n", lines.join("\n")),
    )
    .unwrap();
    let src_rec = completed_ref.home.join("journal/recovery").join(&op_hash);
    let dst_rec = stage_base.home.join("journal/recovery").join(&op_hash);
    DirBuilder::new().mode(0o700).create(&dst_rec).unwrap();
    for name in [
        "intent.json",
        "begin.json",
        "prepared.json",
        "new-0",
        "new-1",
    ] {
        fs::copy(src_rec.join(name), dst_rec.join(name)).unwrap();
    }

    // Subcase A: Entry 0 displaced to `old-0` (live `RULE_A` empty/absent!), Entry 1 still at base, copied across directories (new inodes!).
    let displaced_copy = clone_fixture_to(&stage_base, None);
    fs::rename(
        displaced_copy.home.join(RULE_A),
        displaced_copy
            .home
            .join("journal/recovery")
            .join(&op_hash)
            .join("old-0"),
    )
    .unwrap();
    let resumed_displaced = clone_fixture_to(&displaced_copy, None);
    with_test_scope(&lib_str, |scope| {
        let history = History::open(
            &resumed_displaced.repo,
            &resumed_displaced.home,
            "pages",
            OwnerContext {
                name: "Synthetic curator".into(),
                email: "curator@example.invalid".into(),
                agent: None,
                tool: None,
                session: None,
                mode: Mode::UnsignedExplicit,
            },
            scope.claim,
        )
        .unwrap();
        let store = Store::open(
            &resumed_displaced.home,
            &lib_str,
            "history",
            StaticPolicy(WriteContext {
                library_id: lib_str.clone(),
                revision: 0,
                text_root: "pages".into(),
                writable: true,
                raw_original_writes: false,
                outside_scope: vec![],
            }),
        )
        .unwrap();
        let res = store
            .apply_confirmation(&history, op_name, &confirmation, scope)
            .unwrap();
        assert_eq!(res.phase, Phase::SavedLocal);
    });
    assert_eq!(
        fs::read_to_string(resumed_displaced.home.join(RULE_A)).unwrap(),
        text_a2
    );
    assert_eq!(
        fs::read_to_string(resumed_displaced.home.join(RULE_B)).unwrap(),
        text_b2
    );

    // Subcase B (Precision 3): Entry 0 WAS recorded as installed (`old-0` + `install-0.json` present, `copy-new-0-*` already moved out),
    // and then a person manually reverted `RULE_A` back to `text_a1` (base bytes!). Retry MUST refuse with `Conflict` and leave `text_a1` untouched!
    let reverted_by_human = clone_fixture_to(&stage_base, None);
    let rev_rec = reverted_by_human
        .home
        .join("journal/recovery")
        .join(&op_hash);
    fs::copy(src_rec.join("old-0"), rev_rec.join("old-0")).unwrap();
    fs::copy(
        src_rec.join("install-0.json"),
        rev_rec.join("install-0.json"),
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(reverted_by_human.home.join(RULE_A)).unwrap(),
        text_a1
    );
    with_test_scope(&lib_str, |scope| {
        let history = History::open(
            &reverted_by_human.repo,
            &reverted_by_human.home,
            "pages",
            OwnerContext {
                name: "Synthetic curator".into(),
                email: "curator@example.invalid".into(),
                agent: None,
                tool: None,
                session: None,
                mode: Mode::UnsignedExplicit,
            },
            scope.claim,
        )
        .unwrap();
        let store = Store::open(
            &reverted_by_human.home,
            &lib_str,
            "history",
            StaticPolicy(WriteContext {
                library_id: lib_str.clone(),
                revision: 0,
                text_root: "pages".into(),
                writable: true,
                raw_original_writes: false,
                outside_scope: vec![],
            }),
        )
        .unwrap();
        let err = store
            .apply_confirmation(&history, op_name, &confirmation, scope)
            .err()
            .expect("revert to base after recorded install must refuse");
        assert_eq!(err, StorageError::Conflict);
    });
    assert_eq!(
        fs::read_to_string(reverted_by_human.home.join(RULE_A)).unwrap(),
        text_a1,
        "human revert to base must stay untouched"
    );

    // Subcase C (Point 5): Equal-content `result` (`text_a2`) placed on a brand-new inode at `RULE_A` while `RULE_B` is at `base` succeeds cleanly!
    let equal_result = clone_fixture_to(&reverted_by_human, None);
    let fresh_tmp = equal_result.scratch.path().join("external-equal.md");
    fs::write(&fresh_tmp, &text_a2).unwrap();
    fs::rename(&fresh_tmp, equal_result.home.join(RULE_A)).unwrap();
    with_test_scope(&lib_str, |scope| {
        let history = History::open(
            &equal_result.repo,
            &equal_result.home,
            "pages",
            OwnerContext {
                name: "Synthetic curator".into(),
                email: "curator@example.invalid".into(),
                agent: None,
                tool: None,
                session: None,
                mode: Mode::UnsignedExplicit,
            },
            scope.claim,
        )
        .unwrap();
        let store = Store::open(
            &equal_result.home,
            &lib_str,
            "history",
            StaticPolicy(WriteContext {
                library_id: lib_str.clone(),
                revision: 0,
                text_root: "pages".into(),
                writable: true,
                raw_original_writes: false,
                outside_scope: vec![],
            }),
        )
        .unwrap();
        let res = store
            .apply_confirmation(&history, op_name, &confirmation, scope)
            .unwrap();
        assert_eq!(res.phase, Phase::SavedLocal);
    });
    assert_eq!(
        fs::read_to_string(equal_result.home.join(RULE_B)).unwrap(),
        text_b2
    );
}

/// `"offline"` is reported only when the History directory is absent; bound unpublished History reports `"not_found"` and non-private permissions report `"denied"`.
#[test]
fn offline_only_when_offline_and_not_found_or_denied_truthfully_classified() {
    let fx = Fixture::init();
    // Create a minimal baseline without any published omni operation (`not_found` on governed search).
    fx.git(&["init", "--bare", "--template=", "--object-format=sha1"]);
    fx.git(&["--literal-pathspecs", "add", "--", MARKER, SCHEMA]);
    let tree = trim_line(fx.git(&["write-tree"]));
    let base = trim_line(fx.git(&["commit-tree", &tree, "-m", "Unpublished baseline"]));
    fx.git(&["update-ref", "refs/heads/main", &base]);
    let bind_cmd = fx.cli(&[
        "history-bind",
        "--baseline",
        "refs/heads/main",
        "--name",
        "Synthetic curator",
        "--email",
        "curator@example.invalid",
        "--unsigned",
    ]);
    terminal(
        &bind_cmd,
        fx.scratch.path(),
        Some(("bind", &["refs/heads/main"])),
    )
    .success();

    let (code_not_found, msg_not_found) = fx.call_err(&["search", "--canonical", "anything"]);
    assert_eq!(code_not_found.as_deref(), Some("not_found"));
    assert!(
        !msg_not_found.to_lowercase().contains("offline"),
        "accessible unpublished History must not claim offline: {msg_not_found}"
    );

    // Non-private History directory (`0755`) reports `denied`, never `offline`.
    fs::set_permissions(&fx.repo, fs::Permissions::from_mode(0o755)).unwrap();
    let (code_denied, msg_denied) = fx.call_err(&["search", "--canonical", "anything"]);
    fs::set_permissions(&fx.repo, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(code_denied.as_deref(), Some("denied"));
    assert!(msg_denied.contains("0700"), "{msg_denied}");

    // Publish one revision so `journal/history.jsonl` marks the library governed, then move the History folder away (`offline`).
    let _h = fx
        .draft(
            "off-1",
            RULE_A,
            &base,
            &rule_page(fx.id, "Offline check", "offlinetoken"),
        )
        .publish(&fx, "pub-off-1");
    let parked = fx.scratch.path().join("parked-history");
    fs::rename(&fx.repo, &parked).unwrap();
    let (code_offline, _) = fx.call_err(&["search", "--canonical", "offlinetoken"]);
    assert_eq!(code_offline.as_deref(), Some("offline"));
}

/// Opening library X's History against library Y's home refuses before any handle exists (covering both `Store::apply_confirmation` and direct `Store::apply(Destination::Accepted)`), and direct `Store::apply` on a mismatched same-library pair refuses under the writer lock.
#[test]
fn foreign_storage_apply_and_confirmation_refuse_at_open_before_writing() {
    let x = Fixture::init();
    let base = x.bind();
    let p = x.draft(
        "apple",
        RULE_A,
        &base,
        &rule_page(x.id, "Apple", "appletoken"),
    );
    let y = Fixture::init();
    let y_lib = y.id.to_string();

    // Both v2 (with `library_id`) and v1 (without `library_id`, checked via head commit manifest) refuse at `History::open_configured`.
    for strip_library_id in [false, true] {
        let x_case = clone_fixture_to(&x, None);
        if strip_library_id {
            let bp = x_case.repo.join("omni-state/binding.json");
            let mut val: Value = serde_json::from_slice(&fs::read(&bp).unwrap()).unwrap();
            val.as_object_mut().unwrap().remove("library_id");
            fs::write(&bp, serde_json::to_vec(&val).unwrap()).unwrap();
        }
        with_test_scope(&y_lib, |scope| {
            let opened =
                History::open_configured(&x_case.repo, &y.home, "pages", None, scope.claim);
            assert!(
                matches!(opened, Err(knowledge_history::Error::ContextMismatch)),
                "History::open_configured must refuse X/Y pair before any handle exists (strip={strip_library_id})"
            );
            // If a handle were ever returned, neither `apply_confirmation` nor `apply(Accepted)` may write to Y or advance X.
            if let Ok(h) = opened {
                let store = Store::open(
                    &y.home,
                    &y_lib,
                    "history",
                    StaticPolicy(WriteContext {
                        library_id: y_lib.clone(),
                        revision: 0,
                        text_root: "pages".into(),
                        writable: true,
                        raw_original_writes: false,
                        outside_scope: vec![],
                    }),
                )
                .unwrap();
                let conf = Confirmation {
                    proposal_id: p.id.clone(),
                    base: Oid::parse(&p.base).unwrap(),
                    candidate: Oid::parse(&p.candidate).unwrap(),
                    diff_digest: p.digest.clone(),
                };
                assert!(
                    store
                        .apply_confirmation(&h, "op-apple", &conf, scope)
                        .is_err()
                );
                assert!(
                    store
                        .apply(
                            &h,
                            &knowledge_history::Request {
                                operation_id: "direct-add".into(),
                                base: Some(Oid::parse(&base).unwrap()),
                                destination: knowledge_history::Destination::Accepted,
                                changes: vec![knowledge_history::Change {
                                    path: RULE_A.into(),
                                    text: Some(rule_page(y.id, "Direct", "directtoken")),
                                }],
                            },
                            &[knowledge_storage::Expected {
                                path: RULE_A.into(),
                                version: None,
                            }],
                            scope,
                        )
                        .is_err()
                );
            }
        });
        assert!(!y.home.join(RULE_A).exists() && x_case.head() == base);
    }

    // Direct `Store::apply(Destination::Accepted)` on the SAME library whose History was rewound refuses under the writer lock before writing.
    let same = clone_fixture_to(&x, None);
    let _head_a = p.publish(&same, "op-same-a");
    same.git(&["update-ref", ACCEPTED, &base]);
    let x_lib = same.id.to_string();
    with_test_scope(&x_lib, |scope| {
        let h =
            History::open_configured(&same.repo, &same.home, "pages", None, scope.claim).unwrap();
        let store = Store::open(
            &same.home,
            &x_lib,
            "history",
            StaticPolicy(WriteContext {
                library_id: x_lib.clone(),
                revision: 0,
                text_root: "pages".into(),
                writable: true,
                raw_original_writes: false,
                outside_scope: vec![],
            }),
        )
        .unwrap();
        let err = store
            .apply(
                &h,
                &knowledge_history::Request {
                    operation_id: "direct-rewound".into(),
                    base: Some(Oid::parse(&base).unwrap()),
                    destination: knowledge_history::Destination::Accepted,
                    changes: vec![knowledge_history::Change {
                        path: RULE_B.into(),
                        text: Some(rule_page(same.id, "Rewound", "rewoundtoken")),
                    }],
                },
                &[knowledge_storage::Expected {
                    path: RULE_B.into(),
                    version: None,
                }],
                scope,
            )
            .err()
            .expect("direct Store::apply(Accepted) must refuse mismatched pair");
        assert_eq!(err, StorageError::Recovery);
    });
    assert!(!same.home.join(RULE_B).exists() && same.head() == base);
}

/// A read or list never appends a stale receipt after a newer publication or recreates a missing historical `saved.json` (Correction A / Probe 2).
#[test]
fn read_does_not_append_stale_receipt_or_recreate_missing_saved_json() {
    let f = Fixture::init();
    let base = f.bind();
    let a = f
        .draft(
            "apple",
            RULE_A,
            &base,
            &rule_page(f.id, "Apple", "appletoken"),
        )
        .publish(&f, "op-apple");
    f.draft(
        "banana",
        RULE_B,
        &a,
        &rule_page(f.id, "Banana", "bananatoken"),
    )
    .publish(&f, "op-banana");
    f.git(&["update-ref", ACCEPTED, &a]);
    let proof = f
        .home
        .join("journal/recovery")
        .join(sha(b"op-apple"))
        .join("saved.json");
    fs::remove_file(&proof).unwrap();
    let stream = f.home.join("journal/history.jsonl");
    let before = fs::read(&stream).unwrap();
    let _ = f.cli(&["list", "--pages"]).output().unwrap();
    let _ = f.cli(&["proposals"]).output().unwrap();
    assert_eq!(
        fs::read(&stream).unwrap(),
        before,
        "reads must not append to history.jsonl"
    );
    assert!(
        !proof.exists(),
        "reads must not recreate missing saved.json"
    );
}

/// A non-empty journal without `journal/recovery` refuses publication instead of being treated as never published (Correction D / Probe 6).
#[test]
fn missing_recovery_directory_with_nonempty_journal_refuses_publish() {
    let f = Fixture::init();
    let base = f.bind();
    let p_b = f.draft(
        "banana",
        RULE_B,
        &base,
        &rule_page(f.id, "Banana", "bananatoken"),
    );
    f.draft(
        "apple",
        RULE_A,
        &base,
        &rule_page(f.id, "Apple", "appletoken"),
    )
    .publish(&f, "op-apple");
    f.git(&["update-ref", ACCEPTED, &base]);
    fs::rename(
        f.home.join("journal/recovery"),
        f.scratch.path().join("missing-recovery"),
    )
    .unwrap();
    let res = terminal(&p_b.command(&f, "op-banana"), f.scratch.path(), None);
    assert_ne!(res.status, 0);
    assert!(!f.home.join(RULE_B).exists() && f.head() == base);
}

/// Sample Linux `/proc/<pid>/io` `rchar` while `omni proposals` runs.
#[cfg(target_os = "linux")]
fn sampled_proposals_rchar(f: &Fixture) -> u64 {
    let driver = r#"import subprocess, sys, time
p = subprocess.Popen(sys.argv[1:], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
peak = 0
while p.poll() is None:
    try:
        with open('/proc/%d/io' % p.pid) as s:
            peak = max(peak, int(next(line.split()[1] for line in s if line.startswith('rchar:'))))
    except (OSError, StopIteration):
        pass
    time.sleep(0.0005)
print(peak)
sys.exit(p.wait())"#;
    let cli = f.cli(&["proposals"]);
    let out = f
        .command("python3")
        .args(["-B", "-c", driver])
        .arg(cli.get_program())
        .args(cli.get_args())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "rchar probe failed: {:?}",
        out.status.code()
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

/// Proposal listing does not scan a 24 MiB journal, and Storage's reverse `saved_local` scan enforces the call byte budget without scanning unboundedly (Correction G).
#[cfg(target_os = "linux")]
#[test]
fn proposals_and_reverse_journal_scan_stay_bounded_on_large_journal() {
    use std::io::Write;
    use std::os::unix::fs::FileExt;
    let f = Fixture::init();
    let base = f.bind();
    f.draft(
        "apple",
        RULE_A,
        &base,
        &rule_page(f.id, "Apple", "appletoken"),
    )
    .publish(&f, "op-apple");
    let path = f.home.join("journal/history.jsonl");
    let before = sampled_proposals_rchar(&f);
    let text = fs::read_to_string(&path).unwrap();
    let mut record: Value =
        serde_json::from_str(text.lines().find(|l| l.contains("\"installing\"")).unwrap()).unwrap();
    let mut j = fs::OpenOptions::new().append(true).open(&path).unwrap();
    let mut seq = text.lines().count();
    for i in 0..6144 {
        seq += 1;
        record["sequence"] = json!(seq.to_string());
        record["observation_id"] = json!(Uuid::new_v4().to_string());
        record["operation_id"] = json!(format!("probe-{i}"));
        let mut bytes = serde_json::to_vec(&record).unwrap();
        assert!(bytes.len() < 4096);
        bytes.resize(4095, b' ');
        bytes.push(b'\n');
        j.write_all(&bytes).unwrap();
    }
    j.sync_all().unwrap();
    drop(j);
    let after = sampled_proposals_rchar(&f);
    assert!(
        after.saturating_sub(before) < 8 * 1024 * 1024,
        "proposals must not scan 24 MiB journal (before={before}, after={after})"
    );
    // Corrupt one byte at the midpoint (> 8 MiB from each end); `proposals` still succeeds.
    let pos = text.len() as u64 + 3072 * 4096;
    let mid = fs::OpenOptions::new().write(true).open(&path).unwrap();
    mid.write_all_at(b"!", pos).unwrap();
    mid.sync_all().unwrap();
    let out = f.cli(&["proposals"]).output().unwrap();
    assert!(
        out.status.success(),
        "proposals must ignore interior journal bytes beyond tail"
    );

    // Storage's reverse scan stops within its 4 MiB byte budget instead of scanning all 24 MiB when no `saved_local` is in the tail.
    let lib = f.id.to_string();
    with_test_scope(&lib, |scope| {
        let h = History::open_configured(&f.repo, &f.home, "pages", None, scope.claim).unwrap();
        let store = Store::open(
            &f.home,
            &lib,
            "history",
            StaticPolicy(WriteContext {
                library_id: lib.clone(),
                revision: 0,
                text_root: "pages".into(),
                writable: true,
                raw_original_writes: false,
                outside_scope: vec![],
            }),
        )
        .unwrap();
        assert_eq!(
            store.verify_pair(&h, None, scope),
            Err(StorageError::Budget)
        );
    });
}
