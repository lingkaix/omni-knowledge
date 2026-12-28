//! Regression checks for remount-safe History and Storage bindings and truthful refusal reasons.
#![cfg(unix)]

use knowledge_core::{
    admission::{Account, Configuration, Decision, Origin, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::{Key, Outcome, Priority, Submission},
};
use knowledge_history::{
    BindingDiagnosis, Change, Confirmation, Destination, DirectoryIdentity, DirectoryMismatch,
    Error as HistoryError, ExistingRepository, ExternalBatchState, ExternalText, GitPlacement,
    History, HistoryWork, Mode, NativeHistoryOwner, OwnerContext, Prepared, RemoteEffects,
    RemotePush, Request, State as GitState, external_batch_version, verify_binding_pair,
};
use knowledge_local::{
    CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, ReadDecision,
};
use knowledge_storage::{
    Error as StorageError, Phase, Preflight, Scope, Seed, Store, WriteContext, WritePolicy,
};
use omni_knowledge::KnowledgeBase;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tempfile::TempDir;
use uuid::Uuid;

const FIRST_PAGE: &str = "pages/first.md";
const SECOND_PAGE: &str = "pages/second.md";
const SCHEMA_PATH: &str = "schema/scope-schema.yaml";
const MARKER: &str = "omni-knowledge.json";
const WORKSPACE_NAMESPACE: Uuid = Uuid::from_u128(0x41710f31_94f8_5e51_9589_1744ce75680d);
const MIB: u64 = 1024 * 1024;
static ACCOUNT_LOCK: Mutex<()> = Mutex::new(());
static ACCOUNT_CACHE: OnceLock<TempDir> = OnceLock::new();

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

reply, stdout, stderr = sys.argv[1:4]
master, slave = pty.openpty()
child = None

def control_terminal():
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

try:
    with open(stdout, 'wb') as output, open(stderr, 'wb') as errors:
        child = subprocess.Popen(sys.argv[4:], stdin=slave, stdout=output, stderr=errors,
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
        display = terminal.replace(b'\r\n', b'\n')
        if not sent and b' to confirm.\n' in display:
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

/// Captured exit status, stdout, stderr, and PTY display for an interactive curator command.
struct TerminalResult {
    status: i32,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    display: String,
}

impl TerminalResult {
    /// Assert exit status zero and parse JSON stdout.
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
}

/// Run an interactive `omni` curator command under a disposable PTY and send the confirmation phrase.
fn run_interactive(command: &Command, scratch: &Path, operation: &str) -> TerminalResult {
    let reply = format!("approve {operation}");
    let streams = tempfile::tempdir_in(scratch).unwrap();
    let stdout = streams.path().join("stdout");
    let stderr = streams.path().join("stderr");
    let mut driver = Command::new("python3");
    driver.env_clear();
    for (key, value) in command.get_envs() {
        driver.env(key, value.unwrap());
    }
    let output = driver
        .args(["-B", "-c", APPROVAL_DRIVER, &reply])
        .arg(&stdout)
        .arg(&stderr)
        .arg(command.get_program())
        .args(command.get_args())
        .current_dir(scratch)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "PTY driver failed: {}\nCLI stderr: {}",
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

/// Disposable governed library, external bare History repository, and isolated cache directory.
struct CliFixture {
    scratch: TempDir,
    home: PathBuf,
    history_root: PathBuf,
    empty_history: PathBuf,
    cache: PathBuf,
    repo: PathBuf,
    id: Uuid,
}

impl CliFixture {
    /// Initialize a new version-2 library, bind external History, and publish an initial page.
    fn bound_with_published_page(term: &str) -> (Self, String) {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        let scratch = tempfile::Builder::new().tempdir_in(parent).unwrap();
        let home = scratch.path().join("library");
        let kb = KnowledgeBase::init(&home, "Remount test library").unwrap();
        let id = Uuid::parse_str(kb.config.library_id.as_deref().unwrap()).unwrap();
        let history_root = scratch.path().join("history");
        let empty_history = scratch.path().join("empty-history");
        let cache = scratch.path().join("cache");
        let repo = history_root.join(id.to_string());
        for dir in [
            &history_root,
            &empty_history,
            &cache,
            &repo,
            &scratch.path().join("tmp"),
        ] {
            DirBuilder::new().mode(0o700).create(dir).unwrap();
        }
        fs::create_dir(home.join("schema")).unwrap();
        fs::write(home.join(SCHEMA_PATH), scope_schema()).unwrap();
        let fixture = Self {
            scratch,
            home,
            history_root,
            empty_history,
            cache,
            repo,
            id,
        };
        let base = fixture.bind_baseline();
        let published =
            fixture.propose_and_publish("first", FIRST_PAGE, &base, &fixture.page(term));
        (fixture, published)
    }

    /// Format a valid OKF 0.2 Rule page scoped to this library's portable Workspace ID.
    fn page(&self, body: &str) -> String {
        let ws = format!(
            "ws_{}",
            Uuid::new_v5(
                &WORKSPACE_NAMESPACE,
                format!("omni:library:{}", self.id).as_bytes()
            )
        );
        format!(
            "---\ntype: Rule\ntitle: Remount Rule\nschema_version: openkit-scope-knowledge-schema-v1\n\
             openkit_status: active\nstatus: stable\nreview_state: user-authored\nsensitivity: normal\n\
             freshness: evergreen\napplies_to: [remount]\nsource_refs: []\n\
             created_at: 2026-01-01T00:00:00Z\nupdated_at: 2026-01-01T00:00:00Z\n\
             scope: {{kind: workspace, workspaceId: {ws}}}\n\
             required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n---\n\
             # Remount Rule\n\n{body}\n"
        )
    }

    /// Construct an isolated `omni` command with explicit root and History parent overrides.
    fn cli_at(&self, root: &Path, history_root: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_omni"));
        cmd.env_clear()
            .current_dir(self.scratch.path())
            .stdin(Stdio::null())
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("HOME", self.scratch.path())
            .env("TMPDIR", self.scratch.path().join("tmp"))
            .env("OMNI_HISTORY_ROOT", history_root)
            .env("OMNI_CACHE_DIR", &self.cache)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0")
            .arg("--root")
            .arg(root)
            .arg("--json")
            .args(args);
        cmd
    }

    /// Construct an isolated `omni` command over this fixture's primary home and History root.
    fn cli(&self, args: &[&str]) -> Command {
        self.cli_at(&self.home, &self.history_root, args)
    }

    /// Seed the bare baseline commit and run interactive `omni history-bind`.
    fn bind_baseline(&self) -> String {
        let git = |args: &[&str]| -> String {
            let mut cmd = Command::new("/usr/bin/git");
            cmd.env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("LC_ALL", "C")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_AUTHOR_NAME", "Synthetic Curator")
                .env("GIT_AUTHOR_EMAIL", "curator@example.invalid")
                .env("GIT_COMMITTER_NAME", "Synthetic Curator")
                .env("GIT_COMMITTER_EMAIL", "curator@example.invalid")
                .arg("--git-dir")
                .arg(&self.repo);
            if args.first() != Some(&"init") {
                cmd.arg("--work-tree").arg(&self.home);
            }
            let out = cmd
                .args([
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8(out.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "--bare", "--template=", "--object-format=sha1"]);
        git(&[
            "--literal-pathspecs",
            "add",
            "--",
            MARKER,
            "pages",
            SCHEMA_PATH,
        ]);
        let tree = git(&["write-tree"]);
        let base = git(&["commit-tree", &tree, "-m", "Initial baseline"]);
        git(&["update-ref", "refs/heads/main", &base]);
        let bind_cmd = self.cli(&[
            "history-bind",
            "--baseline",
            "refs/heads/main",
            "--name",
            "Synthetic Curator",
            "--email",
            "curator@example.invalid",
            "--unsigned",
        ]);
        let bound = run_interactive(&bind_cmd, self.scratch.path(), "bind").success();
        assert_eq!(bound["base"].as_str(), Some(base.as_str()));
        base
    }

    /// Propose a single page change and approve its publication, returning the new accepted commit.
    fn propose_and_publish(&self, id: &str, path: &str, base: &str, content: &str) -> String {
        let candidate_file = self.scratch.path().join(format!("{id}.md"));
        fs::write(&candidate_file, content).unwrap();
        let draft_out = self
            .cli(&[
                "propose",
                id,
                path,
                "--base",
                base,
                "--operation-id",
                &format!("draft-{id}"),
                "--file",
                candidate_file.to_str().unwrap(),
            ])
            .output()
            .unwrap();
        assert!(
            draft_out.status.success(),
            "propose {id} failed: {}",
            String::from_utf8_lossy(&draft_out.stderr)
        );
        let diff_out = self.cli(&["proposal-diff", id]).output().unwrap();
        assert!(
            diff_out.status.success(),
            "proposal-diff {id} failed: {}",
            String::from_utf8_lossy(&diff_out.stderr)
        );
        let diff: Value = serde_json::from_slice(&diff_out.stdout).unwrap();
        let candidate = diff["candidate"].as_str().unwrap();
        let digest = diff["diff_digest"].as_str().unwrap();
        let op = format!("publish-{id}");
        let publish_cmd = self.cli(&[
            "publish",
            id,
            "--operation-id",
            &op,
            "--base",
            base,
            "--candidate",
            candidate,
            "--diff-digest",
            digest,
        ]);
        let report = run_interactive(&publish_cmd, self.scratch.path(), &op).success();
        assert_eq!(report["phase"], "SavedLocal");
        report["commit_id"].as_str().unwrap().to_owned()
    }
}

/// Minimal OKF 0.2 scope schema admitting Rule pages for the disposable fixture.
fn scope_schema() -> &'static str {
    "schema_version: openkit-scope-knowledge-schema-v1\n\
     allowed_types: [Rule]\n\
     allowed_statuses: [draft, active, archived, superseded]\n\
     allowed_review_states: [user-authored, accepted]\n\
     allowed_sensitivities: [normal]\n\
     allowed_freshness: [evergreen, current]\n"
}

/// Recursively copy a directory tree into a fresh directory (producing new directory inodes).
fn copy_tree_fresh_inodes(src: &Path, dst: &Path) {
    let mode = fs::symlink_metadata(src).unwrap().permissions().mode() & 0o7777;
    DirBuilder::new().mode(mode).create(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_tree_fresh_inodes(&entry.path(), &target);
        } else if ty.is_file() {
            fs::copy(entry.path(), &target).unwrap();
            let file_mode = entry.metadata().unwrap().permissions().mode() & 0o7777;
            fs::set_permissions(&target, fs::Permissions::from_mode(file_mode)).unwrap();
        }
    }
}

/// Rewrite stored device numbers in `binding.json` (optionally stripping new fields to simulate legacy v1) and `journal/recovery`.
fn rewrite_stored_devices(repo: &Path, home: &Path, new_dev: u64, strip_to_legacy_v1: bool) {
    let binding_path = repo.join("omni-state/binding.json");
    let mut binding: Value = serde_json::from_slice(&fs::read(&binding_path).unwrap()).unwrap();
    for side in ["repo", "home"] {
        binding[side]["device"] = json!(new_dev);
        if strip_to_legacy_v1 && let Some(obj) = binding[side].as_object_mut() {
            obj.retain(|k, _| k == "device" || k == "inode");
        }
    }
    fs::write(&binding_path, serde_json::to_vec(&binding).unwrap()).unwrap();

    let recovery = home.join("journal/recovery");
    if recovery.is_dir() {
        for op_entry in fs::read_dir(&recovery).unwrap() {
            let op_dir = op_entry.unwrap().path();
            let intent_path = op_dir.join("intent.json");
            if intent_path.is_file() {
                let mut intent: Value =
                    serde_json::from_slice(&fs::read(&intent_path).unwrap()).unwrap();
                if let Some(root) = intent["root"].as_array_mut() {
                    root[0] = json!(new_dev);
                }
                fs::write(&intent_path, serde_json::to_vec(&intent).unwrap()).unwrap();
            }
        }
    }
}

/// Parse the JSON error envelope written to stderr by `omni --json list --pages`.
fn parse_stderr_json(output: &Output) -> Value {
    assert!(
        !output.status.success(),
        "expected failure, got stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stderr).unwrap_or_else(|err| {
        panic!(
            "stderr was not JSON ({err}): {}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// Parse the canonical wire JSON error envelope written to stdout by `omni --json search --canonical` on refusal.
fn parse_search_error(output: &Output) -> Value {
    assert!(
        !output.status.success(),
        "expected search failure, got stdout: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let payload: Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|err| {
        panic!(
            "search stdout was not JSON ({err}); stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    assert_eq!(payload["result"]["type"], "error", "{payload}");
    payload["result"]["error"].clone()
}

/// Read policy admitting ordinary local reads for `observe_external_batch`.
struct AdmitLocal(String);

impl LocalReadPolicy for AdmitLocal {
    /// Admit home-relative ordinary local reads for the fixture library.
    fn decide(&self) -> ReadDecision {
        ReadDecision::Admit(CurrentAdmission {
            library_id: self.0.clone(),
            mount_id: None,
            revision: 1,
            locality: LocalityPremise::OrdinaryLocal,
            outside_scope: Vec::new(),
        })
    }
}

/// Write policy for direct `Store` mid-install interruption and post-remount recovery tests.
struct FixedWritePolicy(String);

impl WritePolicy for FixedWritePolicy {
    /// Admit home writes for the synthetic library.
    fn current(&self) -> Result<WriteContext, StorageError> {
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

/// After a reboot changes `st_dev`, upgraded bindings open, read, and publish directly, while legacy version-1 bindings with a changed device refuse until `omni history-confirm`.
#[test]
fn same_folders_with_changed_stored_device_numbers_open_read_and_publish() {
    let (fixture, base) = CliFixture::bound_with_published_page("remountsurvivesalpha");
    let live_dev = fs::symlink_metadata(&fixture.home).unwrap().dev();
    let prior_boot_dev = live_dev ^ 0x1_0001;

    // Simulate a legacy version-1 binding after a reboot changed `st_dev`: it refuses snapshot ambiguity and names `omni history-confirm`.
    rewrite_stored_devices(&fixture.repo, &fixture.home, prior_boot_dev, true);
    let legacy_refused = parse_stderr_json(&fixture.cli(&["list", "--pages"]).output().unwrap());
    assert_eq!(
        legacy_refused["code"], "recovery_required",
        "{legacy_refused}"
    );
    assert!(
        legacy_refused["error"]
            .as_str()
            .unwrap()
            .contains("history-confirm"),
        "{legacy_refused}"
    );

    // Opening for reads must not rewrite legacy binding.json before confirmation or publish.
    let before_confirm_binding: Value =
        serde_json::from_slice(&fs::read(fixture.repo.join("omni-state/binding.json")).unwrap())
            .unwrap();
    assert!(
        before_confirm_binding["repo"].get("volume").is_none(),
        "read-only open must not rewrite legacy v1 binding.json: {before_confirm_binding}"
    );

    // Confirm once via `omni history-confirm`, then reads, search, and publish all succeed across further reboots without confirmation.
    run_interactive(
        &fixture.cli(&["history-confirm"]),
        fixture.scratch.path(),
        "history-confirm",
    )
    .success();

    let list_out = fixture.cli(&["list", "--pages"]).output().unwrap();
    assert!(
        list_out.status.success(),
        "list --pages after history-confirm failed: {}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    let listed: Value = serde_json::from_slice(&list_out.stdout).unwrap();
    assert_eq!(listed["pages"][0]["page_id"], "first", "{listed}");

    let search_out = fixture
        .cli(&["search", "remountsurvivesalpha", "--canonical"])
        .output()
        .unwrap();
    assert!(
        search_out.status.success(),
        "governed search after history-confirm failed: {}",
        String::from_utf8_lossy(&search_out.stderr)
    );
    let search_json: Value = serde_json::from_slice(&search_out.stdout).unwrap();
    assert_eq!(
        search_json["groups"][0]["files"][0]["source"]["path"],
        FIRST_PAGE
    );

    // Publishing after confirmation succeeds and refreshes lasting volume + birth_ns + live device.
    let second_commit = fixture.propose_and_publish(
        "second",
        SECOND_PAGE,
        &base,
        &fixture.page("remountsurvivesbeta"),
    );
    assert_ne!(second_commit, base);

    let upgraded_binding: Value =
        serde_json::from_slice(&fs::read(fixture.repo.join("omni-state/binding.json")).unwrap())
            .unwrap();
    assert_eq!(upgraded_binding["version"], 1);
    assert!(
        upgraded_binding["repo"]["volume"].as_str().is_some(),
        "publish must upgrade repo volume identity: {upgraded_binding}"
    );
    assert!(
        upgraded_binding["home"]["volume"].as_str().is_some(),
        "publish must upgrade home volume identity: {upgraded_binding}"
    );

    // A second reboot changing st_dev again still opens, observes external batches (batch.rs:111), and reselects (adopt.rs).
    let third_boot_dev = live_dev ^ 0x2_0002;
    rewrite_stored_devices(&fixture.repo, &fixture.home, third_boot_dev, false);

    let list_again = fixture.cli(&["list", "--pages"]).output().unwrap();
    assert!(
        list_again.status.success(),
        "list --pages after second device change failed: {}",
        String::from_utf8_lossy(&list_again.stderr)
    );

    // Exercise History::use_existing re-selection and History::observe_external_batch under a changed stored device number.
    let _guard = ACCOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cache = ACCOUNT_CACHE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    });
    let account = Account::current().unwrap_or_else(|_| {
        Account::start(
            File::open(cache.path()).unwrap(),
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
        .unwrap()
    });
    let owner = OwnerContext {
        name: "Synthetic Curator".into(),
        email: "curator@example.invalid".into(),
        agent: None,
        tool: None,
        session: None,
        mode: Mode::UnsignedExplicit,
    };
    let lib_str = fixture.id.to_string();
    let mount = LocalMount::open(
        &fixture.home,
        lib_str.clone(),
        None,
        AdmitLocal(lib_str.clone()),
    )
    .unwrap();
    let budget = Budget {
        max_files: 64,
        max_bytes: 4 * MIB,
        max_millis: 30_000,
        max_memory_bytes: 64 * MIB,
    };
    let Decision::Ready(mut holding) = account
        .reserve(
            knowledge_core::jobs::Reservation {
                memory_bytes: 64 * MIB,
                temporary_bytes: 0,
            },
            Origin::BeforeVerification,
        )
        .unwrap()
    else {
        panic!("expected holding");
    };
    let rel = knowledge_core::data::RelativePath::new(FIRST_PAGE.to_owned()).unwrap();
    let verified = mount.verify(&rel, budget, &holding).unwrap();
    holding.finish().unwrap();
    let sources = vec![ExternalText {
        version: verified,
        observation_id: "obs-remount-1".into(),
        deleted: false,
    }];
    let batch_ver = external_batch_version(&sources).unwrap();
    let key = Key {
        context: "remount-batch-check",
        library: &lib_str,
        mount: None,
        source: FIRST_PAGE,
        version: &batch_ver,
        recipe: &batch_ver,
        processor: &batch_ver,
    };
    let sub = account
        .submit(Submission {
            operation_id: "batch-after-remount",
            job_id: "batch-after-remount",
            key,
            budget,
            reservation: History::required_resources(&budget).unwrap(),
            priority: Priority::Normal,
            max_attempts: 1,
        })
        .unwrap();
    let claim = std::sync::Arc::new(account.queue().claim(Instant::now()).unwrap().unwrap());
    assert_eq!(claim.job(), sub.job);
    let reselected = History::use_existing(
        ExistingRepository {
            git_dir: &fixture.repo,
            baseline: "refs/heads/main",
            placement: GitPlacement::LocalUnsynced,
        },
        &fixture.home,
        "pages",
        owner,
        &claim,
    )
    .expect("use_existing re-selection must succeed after device change");
    let native_owner =
        NativeHistoryOwner::select(&reselected, "remount-batch-check", &lib_str).unwrap();
    let batch_state = reselected
        .observe_external_batch(
            "batch-after-remount",
            &sources,
            &mount,
            Duration::from_secs(5),
            &native_owner,
            HistoryWork { claim: &claim, key },
        )
        .expect("observe_external_batch must compare live home rather than stale stored device");
    assert!(matches!(batch_state, ExternalBatchState::Waiting { .. }));
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(sub.job, key).unwrap();
}

/// Ablation proof: `volume`, `inode`, and `birth_ns` each refuse a distinct directory substitution that the other two let through.
#[test]
fn ablation_proves_volume_inode_and_birth_ns_each_refuse_distinct_swaps() {
    let (fixture, _) = CliFixture::bound_with_published_page("ablationprobe");
    let live_repo = DirectoryIdentity::observe_path(&fixture.repo).unwrap();
    let live_home = DirectoryIdentity::observe_path(&fixture.home).unwrap();
    assert!(
        live_home.volume.is_some(),
        "supported Linux/macOS filesystem must report a lasting volume identity"
    );
    assert!(
        live_home.birth_ns.is_some(),
        "test filesystem must report directory birth_ns so birth_ns ablation runs"
    );

    // Control: changing only kernel st_dev (remount) passes on both sides.
    let mut remounted_stored_home = live_home.clone();
    remounted_stored_home.device ^= 0x5555;
    assert_eq!(live_home.matches_stored(&remounted_stored_home), Ok(()));
    assert_eq!(
        verify_binding_pair(&live_repo, &remounted_stored_home, &live_repo, &live_home),
        Ok(())
    );

    // 1. Ablate `volume` (snapshot case: identical `inode` AND identical `birth_ns` on another volume/subvolume).
    let mut snapshot_home = remounted_stored_home.clone();
    snapshot_home.volume = Some("linux-fsid:9123683e:0000000000000001".into());
    assert_eq!(
        live_home.matches_stored(&snapshot_home),
        Err(DirectoryMismatch::DifferentVolume)
    );
    assert_eq!(
        verify_binding_pair(&live_repo, &snapshot_home, &live_repo, &live_home),
        Err(BindingDiagnosis::LibraryOnDifferentFilesystem)
    );

    // 2. Ablate `inode` (same-tick sibling node on the same volume: identical `volume` AND identical `birth_ns`).
    let mut sibling_home = remounted_stored_home.clone();
    sibling_home.inode ^= 1;
    assert_eq!(
        live_home.matches_stored(&sibling_home),
        Err(DirectoryMismatch::ReplacedOrCopied)
    );
    assert_eq!(
        verify_binding_pair(&live_repo, &sibling_home, &live_repo, &live_home),
        Err(BindingDiagnosis::LibraryFolderReplaced)
    );

    // 3. Ablate `birth_ns` (reused inode on the same volume: identical `volume` AND identical `inode`, different creation time).
    let mut reused_inode_home = remounted_stored_home;
    reused_inode_home.birth_ns = live_home.birth_ns.map(|ns| ns.saturating_sub(1_000_000));
    assert_eq!(
        live_home.matches_stored(&reused_inode_home),
        Err(DirectoryMismatch::ReplacedOrCopied)
    );
    assert_eq!(
        verify_binding_pair(&live_repo, &reused_inode_home, &live_repo, &live_home),
        Err(BindingDiagnosis::LibraryFolderReplaced)
    );

    // Also verify end-to-end through `binding.json` and `journal/recovery/<op>/root.json` on CLI `list --pages`.
    let binding_path = fixture.repo.join("omni-state/binding.json");
    let saved_binding = fs::read(&binding_path).unwrap();
    for (field, replacement, expected_diagnosis) in [
        (
            "volume",
            json!("linux-fsid:9123683e:0000000000000001"),
            "filesystem",
        ),
        ("inode", json!(live_home.inode ^ 1), "replaced"),
        (
            "birth_ns",
            json!(live_home.birth_ns.unwrap().saturating_sub(1_000_000)),
            "replaced",
        ),
    ] {
        let mut mutated: Value = serde_json::from_slice(&saved_binding).unwrap();
        mutated["home"]["device"] = json!(live_home.device ^ 0x4444);
        mutated["home"][field] = replacement.clone();
        fs::write(&binding_path, serde_json::to_vec(&mutated).unwrap()).unwrap();
        let err = parse_stderr_json(&fixture.cli(&["list", "--pages"]).output().unwrap());
        assert_eq!(err["code"], "recovery_required", "{field}: {err}");
        assert!(
            err["error"]
                .as_str()
                .unwrap()
                .to_ascii_lowercase()
                .contains(expected_diagnosis),
            "{field}: {err}"
        );
    }
    fs::write(&binding_path, &saved_binding).unwrap();

    // And verify `journal/recovery/<op>/root.json` independently refuses each of the three perturbations.
    let op_dir = fs::read_dir(fixture.home.join("journal/recovery"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let root_json_path = op_dir.join("root.json");
    let saved_root_json = fs::read(&root_json_path).unwrap();
    for (field, replacement) in [
        ("volume", json!("linux-fsid:9123683e:0000000000000002")),
        ("inode", json!(live_home.inode ^ 1)),
        (
            "birth_ns",
            json!(live_home.birth_ns.unwrap().saturating_sub(1_000_000)),
        ),
    ] {
        let mut mutated: Value = serde_json::from_slice(&saved_root_json).unwrap();
        mutated["device"] = json!(live_home.device ^ 0x4444);
        mutated[field] = replacement;
        fs::write(&root_json_path, serde_json::to_vec(&mutated).unwrap()).unwrap();
        let err = parse_stderr_json(&fixture.cli(&["list", "--pages"]).output().unwrap());
        assert_ne!(err["code"], "offline", "root.json {field}: {err}");
    }
    fs::write(&root_json_path, saved_root_json).unwrap();
}

/// Real-library shape: older publish records carry D1, hand-repaired binding.json + newest publish record carry D2, live mount is D3; open, current/historical read, and publish succeed.
#[test]
fn mixed_device_generations_after_hand_repair_and_next_reboot_open_read_historical_and_publish() {
    let (fixture, rev1) = CliFixture::bound_with_published_page("generationonealpha");
    let rev2 = fixture.propose_and_publish(
        "second-gen",
        FIRST_PAGE,
        &rev1,
        &fixture.page("generationtwobeta"),
    );
    let live_dev = fs::symlink_metadata(&fixture.home).unwrap().dev();
    let d1 = live_dev ^ 0x1111;
    let d2 = live_dev ^ 0x2222;
    assert!(d1 != d2 && d1 != live_dev && d2 != live_dev);

    // Strip `root.json` and new `binding.json` fields to reproduce pre-fix records: rev1 on D1, hand-repaired binding.json + rev2 on D2.
    let binding_path = fixture.repo.join("omni-state/binding.json");
    let mut binding: Value = serde_json::from_slice(&fs::read(&binding_path).unwrap()).unwrap();
    for side in ["repo", "home"] {
        binding[side]["device"] = json!(d2);
        if let Some(obj) = binding[side].as_object_mut() {
            obj.retain(|k, _| k == "device" || k == "inode");
        }
    }
    fs::write(&binding_path, serde_json::to_vec(&binding).unwrap()).unwrap();

    let rev1_dir = fixture
        .home
        .join("journal/recovery")
        .join(format!("{:x}", Sha256::digest(b"publish-first")));
    let rev2_dir = fixture
        .home
        .join("journal/recovery")
        .join(format!("{:x}", Sha256::digest(b"publish-second-gen")));
    for (dir, dev) in [(&rev1_dir, d1), (&rev2_dir, d2)] {
        let _ = fs::remove_file(dir.join("root.json"));
        let intent_path = dir.join("intent.json");
        let mut intent: Value = serde_json::from_slice(&fs::read(&intent_path).unwrap()).unwrap();
        intent["root"][0] = json!(dev);
        fs::write(&intent_path, serde_json::to_vec(&intent).unwrap()).unwrap();
    }

    // Live mount is on `live_dev` (D3 != D1 and D3 != D2). Before confirmation it refuses naming `omni history-confirm`; after one confirmation, current list, current read, historical read on D1, search, and a new publish all succeed.
    let pre_confirm = parse_stderr_json(&fixture.cli(&["list", "--pages"]).output().unwrap());
    assert!(
        pre_confirm["error"]
            .as_str()
            .unwrap()
            .contains("history-confirm"),
        "{pre_confirm}"
    );
    run_interactive(
        &fixture.cli(&["history-confirm"]),
        fixture.scratch.path(),
        "history-confirm",
    )
    .success();

    let list_out = fixture.cli(&["list", "--pages"]).output().unwrap();
    assert!(
        list_out.status.success(),
        "list --pages failed across D1/D2/D3: {}",
        String::from_utf8_lossy(&list_out.stderr)
    );

    let current_read = fixture.cli(&["read", "first"]).output().unwrap();
    assert!(
        current_read.status.success(),
        "current read failed across D1/D2/D3: {}",
        String::from_utf8_lossy(&current_read.stderr)
    );
    let current_json: Value = serde_json::from_slice(&current_read.stdout).unwrap();
    assert!(
        current_json["content"]
            .as_str()
            .unwrap()
            .contains("generationtwobeta"),
        "{current_json}"
    );

    let historical_read = fixture
        .cli(&["read", "first", "--revision", &rev1])
        .output()
        .unwrap();
    assert!(
        historical_read.status.success(),
        "historical read of D1 revision failed on D3: {}",
        String::from_utf8_lossy(&historical_read.stderr)
    );
    let historical_json: Value = serde_json::from_slice(&historical_read.stdout).unwrap();
    assert!(
        historical_json["content"]
            .as_str()
            .unwrap()
            .contains("generationonealpha"),
        "{historical_json}"
    );

    let rev3 = fixture.propose_and_publish(
        "third-gen",
        SECOND_PAGE,
        &rev2,
        &fixture.page("generationthreegamma"),
    );
    assert_ne!(rev3, rev2);
}

/// Going back: strict version-1 readers (including `#[serde(deny_unknown_fields)]` on Storage files) still parse all records written by new `omni`.
#[test]
fn going_back_to_v1_strict_readers_succeeds_after_new_omni_publish() {
    /// Legacy version-1 `Identity` reader without `volume` or `birth_ns`.
    #[derive(serde::Deserialize)]
    struct V1Identity {
        device: u64,
        inode: u64,
    }
    /// Legacy version-1 `Existing` reader.
    #[derive(serde::Deserialize)]
    struct V1Existing {
        config_digest: String,
        #[allow(dead_code)]
        initial: Option<String>,
    }
    /// Legacy version-1 `Binding` reader mirroring prior `knowledge-history`.
    #[derive(serde::Deserialize)]
    struct V1Binding {
        version: u32,
        repo: V1Identity,
        home: V1Identity,
        text_root: String,
        name: String,
        email: String,
        #[allow(dead_code)]
        mode: Mode,
        existing: Option<V1Existing>,
    }
    /// Strict `deny_unknown_fields` version-1 `Version` reader mirroring `knowledge-storage`.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V1Version {
        #[allow(dead_code)]
        device: u64,
        #[allow(dead_code)]
        inode: u64,
        #[allow(dead_code)]
        length: u64,
        #[allow(dead_code)]
        modified: (i64, i64),
        #[allow(dead_code)]
        changed: (i64, i64),
        #[allow(dead_code)]
        digest: String,
    }
    /// Strict `deny_unknown_fields` version-1 `Expected` reader mirroring `knowledge-storage`.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V1Expected {
        #[allow(dead_code)]
        path: String,
        #[allow(dead_code)]
        version: Option<V1Version>,
    }
    /// Strict `deny_unknown_fields` version-1 `Entry` reader mirroring `knowledge-storage`.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V1Entry {
        #[allow(dead_code)]
        expected: V1Expected,
        #[allow(dead_code)]
        digest: Option<String>,
    }
    /// Strict `deny_unknown_fields` version-1 `Intent` reader mirroring `knowledge-storage`.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V1Intent {
        format_version: u32,
        #[allow(dead_code)]
        operation_id: String,
        #[allow(dead_code)]
        writer_id: String,
        root: (u64, u64),
        #[allow(dead_code)]
        library_id: String,
        #[allow(dead_code)]
        revision: u64,
        #[allow(dead_code)]
        fingerprint: String,
        #[allow(dead_code)]
        proposal: bool,
        #[allow(dead_code)]
        base: Option<String>,
        #[allow(dead_code)]
        destination: Destination,
        #[serde(default)]
        #[allow(dead_code)]
        confirmation: Option<Confirmation>,
        #[allow(dead_code)]
        entries: Vec<V1Entry>,
    }
    /// Strict `deny_unknown_fields` version-1 `Proof` reader mirroring `knowledge-storage`.
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct V1Proof {
        #[allow(dead_code)]
        writer: String,
        #[allow(dead_code)]
        offset: u64,
        #[allow(dead_code)]
        length: u64,
        #[allow(dead_code)]
        digest: String,
    }

    let (fixture, _) = CliFixture::bound_with_published_page("rollbackcompatprobe");
    let live_home_meta = fs::symlink_metadata(&fixture.home).unwrap();
    let live_repo_meta = fs::symlink_metadata(&fixture.repo).unwrap();

    let v1_binding: V1Binding =
        serde_json::from_slice(&fs::read(fixture.repo.join("omni-state/binding.json")).unwrap())
            .expect("v1 Binding reader must ignore additive volume and birth_ns fields");
    assert_eq!(v1_binding.version, 1);
    assert_eq!(
        (v1_binding.repo.device, v1_binding.repo.inode),
        (live_repo_meta.dev(), live_repo_meta.ino())
    );
    assert_eq!(
        (v1_binding.home.device, v1_binding.home.inode),
        (live_home_meta.dev(), live_home_meta.ino())
    );
    assert_eq!(v1_binding.text_root, "pages");
    assert_eq!(v1_binding.name, "Synthetic Curator");
    assert_eq!(v1_binding.email, "curator@example.invalid");
    assert!(!v1_binding.existing.unwrap().config_digest.is_empty());

    let op_dir = fixture
        .home
        .join("journal/recovery")
        .join(format!("{:x}", Sha256::digest(b"publish-first")));
    assert!(
        op_dir.join("root.json").is_file(),
        "new omni must write sibling root.json"
    );
    let v1_intent: V1Intent =
        serde_json::from_slice(&fs::read(op_dir.join("intent.json")).unwrap())
            .expect("strict deny_unknown_fields V1Intent must accept new-omni intent.json");
    assert_eq!(v1_intent.format_version, 1);
    assert_eq!(v1_intent.root, (live_home_meta.dev(), live_home_meta.ino()));
    let _: V1Proof = serde_json::from_slice(&fs::read(op_dir.join("begin.json")).unwrap())
        .expect("strict V1Proof must accept begin.json");
    let _: V1Proof = serde_json::from_slice(&fs::read(op_dir.join("saved.json")).unwrap())
        .expect("strict V1Proof must accept saved.json");
    let _: Prepared = serde_json::from_slice(&fs::read(op_dir.join("prepared.json")).unwrap())
        .expect("Prepared must accept prepared.json");
}

/// Replacing the library folder at the same path refuses with its real cause and next step, never Offline.
#[test]
fn replaced_library_folder_is_refused_with_cause_and_next_step() {
    let (fixture, base) = CliFixture::bound_with_published_page("replacedfolderprobe");
    let displaced = fixture.scratch.path().join("library-original");
    fs::rename(&fixture.home, &displaced).unwrap();
    copy_tree_fresh_inodes(&displaced, &fixture.home);

    let list_err = parse_stderr_json(&fixture.cli(&["list", "--pages"]).output().unwrap());
    assert_ne!(list_err["code"], "offline", "{list_err}");
    let list_msg = list_err["error"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        list_msg.contains("library")
            && (list_msg.contains("replaced") || list_msg.contains("copied")),
        "expected replaced library cause in: {list_err}"
    );
    assert!(
        list_msg.contains("restore") || list_msg.contains("init"),
        "expected next step in: {list_err}"
    );

    let search_err = parse_search_error(
        &fixture
            .cli(&["search", "replacedfolderprobe", "--canonical"])
            .output()
            .unwrap(),
    );
    assert_ne!(search_err["code"], "offline", "{search_err}");
    let search_msg = search_err["message"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        search_msg.contains("library")
            && (search_msg.contains("replaced") || search_msg.contains("copied")),
        "expected replaced library cause in search error: {search_err}"
    );

    let candidate = fixture.scratch.path().join("candidate.md");
    fs::write(&candidate, fixture.page("should not propose")).unwrap();
    let propose_err = parse_stderr_json(
        &fixture
            .cli(&[
                "propose",
                "after-replace",
                SECOND_PAGE,
                "--base",
                &base,
                "--operation-id",
                "draft-after-replace",
                "--file",
                candidate.to_str().unwrap(),
            ])
            .output()
            .unwrap(),
    );
    let propose_msg = propose_err["error"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        propose_msg.contains("library")
            && (propose_msg.contains("replaced") || propose_msg.contains("copied")),
        "expected replaced library cause in propose error: {propose_err}"
    );
}

/// Copying the bound History repository to another directory refuses with its real cause and next step, never Offline.
#[test]
fn copied_history_repository_is_refused_with_cause_and_next_step() {
    let (fixture, base) = CliFixture::bound_with_published_page("copiedrepoprobe");
    let copied_parent = fixture.scratch.path().join("copied-history");
    DirBuilder::new()
        .mode(0o700)
        .create(&copied_parent)
        .unwrap();
    let copied_repo = copied_parent.join(fixture.id.to_string());
    copy_tree_fresh_inodes(&fixture.repo, &copied_repo);

    let list_err = parse_stderr_json(
        &fixture
            .cli_at(&fixture.home, &copied_parent, &["list", "--pages"])
            .output()
            .unwrap(),
    );
    assert_ne!(list_err["code"], "offline", "{list_err}");
    let list_msg = list_err["error"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        list_msg.contains("history")
            && (list_msg.contains("copied") || list_msg.contains("replaced")),
        "expected copied History repository cause in: {list_err}"
    );
    assert!(
        list_msg.contains("original") || list_msg.contains("history-bind"),
        "expected next step in: {list_err}"
    );

    let search_err = parse_search_error(
        &fixture
            .cli_at(
                &fixture.home,
                &copied_parent,
                &["search", "copiedrepoprobe", "--canonical"],
            )
            .output()
            .unwrap(),
    );
    assert_ne!(search_err["code"], "offline", "{search_err}");
    let search_msg = search_err["message"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        search_msg.contains("history")
            && (search_msg.contains("copied") || search_msg.contains("replaced")),
        "expected copied History cause in search error: {search_err}"
    );

    let candidate = fixture.scratch.path().join("candidate-copy.md");
    fs::write(
        &candidate,
        fixture.page("should not propose on copied repo"),
    )
    .unwrap();
    let propose_err = parse_stderr_json(
        &fixture
            .cli_at(
                &fixture.home,
                &copied_parent,
                &[
                    "propose",
                    "on-copy",
                    SECOND_PAGE,
                    "--base",
                    &base,
                    "--operation-id",
                    "draft-on-copy",
                    "--file",
                    candidate.to_str().unwrap(),
                ],
            )
            .output()
            .unwrap(),
    );
    let propose_msg = propose_err["error"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        propose_msg.contains("history")
            && (propose_msg.contains("copied") || propose_msg.contains("replaced")),
        "expected copied History cause in propose error: {propose_err}"
    );
}

/// Moving or opening a bound folder on another mounted filesystem refuses with its real cause and next step, never Offline.
#[test]
fn folder_on_another_filesystem_is_refused_with_cause_and_next_step() {
    let (fixture, base) = CliFixture::bound_with_published_page("crossfsprobe");
    let home_dev = fs::symlink_metadata(&fixture.home).unwrap().dev();
    let alt_parent = ["/dev/shm", "/tmp", "/var/tmp"]
        .into_iter()
        .map(Path::new)
        .find(|candidate| {
            candidate.is_dir()
                && candidate
                    .canonicalize()
                    .ok()
                    .and_then(|c| fs::symlink_metadata(c).ok())
                    .is_some_and(|m| m.dev() != home_dev)
        })
        .expect("test host must expose a second mounted filesystem such as /dev/shm or /tmp")
        .canonicalize()
        .unwrap();
    let other_fs = tempfile::Builder::new()
        .prefix("omni-crossfs-")
        .tempdir_in(&alt_parent)
        .unwrap();
    let foreign_home = other_fs.path().join("library");
    copy_tree_fresh_inodes(&fixture.home, &foreign_home);
    assert_ne!(
        fs::symlink_metadata(&foreign_home).unwrap().dev(),
        home_dev,
        "foreign_home must reside on a distinct mounted filesystem"
    );

    let list_err = parse_stderr_json(
        &fixture
            .cli_at(&foreign_home, &fixture.history_root, &["list", "--pages"])
            .output()
            .unwrap(),
    );
    assert_ne!(list_err["code"], "offline", "{list_err}");
    let list_msg = list_err["error"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        list_msg.contains("filesystem") || list_msg.contains("volume"),
        "expected cross-filesystem cause in: {list_err}"
    );

    let search_err = parse_search_error(
        &fixture
            .cli_at(
                &foreign_home,
                &fixture.history_root,
                &["search", "crossfsprobe", "--canonical"],
            )
            .output()
            .unwrap(),
    );
    assert_ne!(search_err["code"], "offline", "{search_err}");
    let search_msg = search_err["message"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        search_msg.contains("filesystem") || search_msg.contains("volume"),
        "expected cross-filesystem cause in search error: {search_err}"
    );

    let candidate = fixture.scratch.path().join("candidate-crossfs.md");
    fs::write(&candidate, fixture.page("should not propose on another fs")).unwrap();
    let propose_err = parse_stderr_json(
        &fixture
            .cli_at(
                &foreign_home,
                &fixture.history_root,
                &[
                    "propose",
                    "cross-fs",
                    SECOND_PAGE,
                    "--base",
                    &base,
                    "--operation-id",
                    "draft-cross-fs",
                    "--file",
                    candidate.to_str().unwrap(),
                ],
            )
            .output()
            .unwrap(),
    );
    let propose_msg = propose_err["error"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        propose_msg.contains("filesystem") || propose_msg.contains("volume"),
        "expected cross-filesystem cause in propose error: {propose_err}"
    );
}

/// Offline is returned only when History is absent, while non-private permissions report Denied with cause.
#[test]
fn offline_only_when_history_is_absent_and_nonprivate_mode_reports_permission_cause() {
    let (fixture, _) = CliFixture::bound_with_published_page("offlinevsdeniedprobe");

    // Genuinely missing History directory reports Offline.
    let missing_search = parse_search_error(
        &fixture
            .cli_at(
                &fixture.home,
                &fixture.empty_history,
                &["search", "offlinevsdeniedprobe", "--canonical"],
            )
            .output()
            .unwrap(),
    );
    assert_eq!(missing_search["code"], "offline", "{missing_search}");

    let missing_list = parse_stderr_json(
        &fixture
            .cli_at(&fixture.home, &fixture.empty_history, &["list", "--pages"])
            .output()
            .unwrap(),
    );
    assert_eq!(missing_list["code"], "offline", "{missing_list}");

    // Mode 0755 on the History directory is a local permission refusal, never Offline.
    fs::set_permissions(&fixture.history_root, fs::Permissions::from_mode(0o755)).unwrap();
    let perm_search = parse_search_error(
        &fixture
            .cli(&["search", "offlinevsdeniedprobe", "--canonical"])
            .output()
            .unwrap(),
    );
    let perm_list = parse_stderr_json(&fixture.cli(&["list", "--pages"]).output().unwrap());
    fs::set_permissions(&fixture.history_root, fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(perm_search["code"], "denied", "{perm_search}");
    assert_eq!(perm_list["code"], "denied", "{perm_list}");
    assert!(
        perm_list["error"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("private"),
        "{perm_list}"
    );
}

/// An interrupted confirmed multi-page install completes cleanly after a reboot changes stored `st_dev` numbers.
#[test]
fn mid_install_crash_recovers_after_device_number_changes() {
    /// Policy that revokes write admission right after the first target page is displaced into recovery.
    struct StopAfterDisplacement {
        library_id: String,
        displaced_target: PathBuf,
    }

    impl WritePolicy for StopAfterDisplacement {
        /// Refuse writes once `pages/a.md` has been displaced so installation stops mid-flight.
        fn current(&self) -> Result<WriteContext, StorageError> {
            let writable = self.displaced_target.exists();
            Ok(WriteContext {
                library_id: self.library_id.clone(),
                revision: 1,
                text_root: "pages".into(),
                writable,
                raw_original_writes: false,
                outside_scope: Vec::new(),
            })
        }
    }

    let _guard = ACCOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cache = ACCOUNT_CACHE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    });
    let account = Account::current().unwrap_or_else(|_| {
        Account::start(
            File::open(cache.path()).unwrap(),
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
        .unwrap()
    });
    let parent = std::env::temp_dir().canonicalize().unwrap();
    let dir = tempfile::Builder::new().tempdir_in(parent).unwrap();
    let home = dir.path().join("home");
    let repo = dir.path().join("repo");
    DirBuilder::new().mode(0o700).create(&home).unwrap();
    DirBuilder::new()
        .mode(0o700)
        .create(home.join("pages"))
        .unwrap();

    let lib = "mid-install-reboot-lib";
    let digest = ContentDigest::new("b".repeat(64)).unwrap();
    let key = Key {
        context: "mid-install-reboot",
        library: lib,
        mount: None,
        source: MARKER,
        version: &digest,
        recipe: &digest,
        processor: &digest,
    };
    let budget = Budget {
        max_files: 64,
        max_bytes: 4 * MIB,
        max_millis: 60_000,
        max_memory_bytes: 96 * MIB,
    };
    let sub = account
        .submit(Submission {
            operation_id: "mid-install-job",
            job_id: "mid-install-job",
            key,
            budget,
            reservation: History::required_resources(&budget).unwrap(),
            priority: Priority::Normal,
            max_attempts: 1,
        })
        .unwrap();
    let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
    assert_eq!(claim.job(), sub.job);
    let scope = Scope {
        claim: &claim,
        key,
        scratch_bytes: 16 * MIB,
    };
    let owner = OwnerContext {
        name: "Synthetic Curator".into(),
        email: "curator@example.invalid".into(),
        agent: None,
        tool: None,
        session: None,
        mode: Mode::UnsignedExplicit,
    };

    let history = History::init(&repo, &home, "pages", owner.clone(), &claim).unwrap();
    let store = Store::open(&home, lib, "history", FixedWritePolicy(lib.into())).unwrap();

    // Seed initial accepted commit with pages/a.md and pages/b.md.
    let seed = store
        .apply(
            &history,
            &Request {
                operation_id: "seed-op".into(),
                base: None,
                destination: Destination::Accepted,
                changes: vec![
                    Change {
                        path: "pages/a.md".into(),
                        text: Some("base a\n".into()),
                    },
                    Change {
                        path: "pages/b.md".into(),
                        text: Some("base b\n".into()),
                    },
                ],
            },
            &[
                knowledge_storage::Expected {
                    path: "pages/a.md".into(),
                    version: None,
                },
                knowledge_storage::Expected {
                    path: "pages/b.md".into(),
                    version: None,
                },
            ],
            &scope,
        )
        .unwrap();
    assert_eq!(seed.phase, Phase::SavedLocal);
    let base_oid = seed.prepared.unwrap().candidate.unwrap();

    // Prepare and publish an agent proposal changing both pages.
    let agent_history = History::open(
        &repo,
        &home,
        "pages",
        OwnerContext {
            agent: Some("agent-1".into()),
            tool: Some("propose".into()),
            session: Some("sess-1".into()),
            ..owner.clone()
        },
        &claim,
    )
    .unwrap();
    let prop_prepared = agent_history
        .prepare(
            &Request {
                operation_id: "prop-op".into(),
                base: Some(base_oid.clone()),
                destination: Destination::Proposal {
                    proposal_id: "p1".into(),
                },
                changes: vec![
                    Change {
                        path: "pages/a.md".into(),
                        text: Some("updated a\n".into()),
                    },
                    Change {
                        path: "pages/b.md".into(),
                        text: Some("updated b\n".into()),
                    },
                ],
            },
            &claim,
        )
        .unwrap();
    assert!(matches!(
        agent_history.publish("prop-op", &claim).unwrap(),
        GitState::Published(_)
    ));
    let candidate_oid = prop_prepared.candidate.unwrap();
    let cmp = history
        .compare(Some(&base_oid), &candidate_oid, &claim)
        .unwrap();
    let confirmation = Confirmation {
        proposal_id: "p1".into(),
        base: base_oid.clone(),
        candidate: candidate_oid,
        diff_digest: cmp.diff_digest,
    };

    // Interrupt confirmed installation right after pages/a.md is displaced into journal/recovery/<op>/old-0.
    let interrupted_store = Store::open(
        &home,
        lib,
        "history",
        StopAfterDisplacement {
            library_id: lib.into(),
            displaced_target: home.join("pages/a.md"),
        },
    )
    .unwrap();
    assert!(matches!(
        interrupted_store.apply_confirmation(&history, "confirm-op", &confirmation, &scope),
        Err(StorageError::Context)
    ));
    assert!(!home.join("pages/a.md").exists());
    assert_eq!(
        fs::read_to_string(home.join("pages/b.md")).unwrap(),
        "base b\n"
    );

    // Simulate power cut + reboot assigning a new st_dev to the mount: stored receipts, expected file versions, and journal proofs all came from old_dev.
    /// Struct-order serializer matching `knowledge-storage` `Entry` for fingerprint recalculation.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct CanonicalEntry {
        expected: knowledge_storage::Expected,
        digest: Option<String>,
    }
    let old_dev = fs::symlink_metadata(&home).unwrap().dev() ^ 0x3_0003;
    rewrite_stored_devices(&repo, &home, old_dev, false);
    let op_hash = format!("{:x}", Sha256::digest(b"confirm-op"));
    let op_dir = home.join("journal/recovery").join(op_hash);
    let intent_path = op_dir.join("intent.json");
    let mut intent_val: Value = serde_json::from_slice(&fs::read(&intent_path).unwrap()).unwrap();
    let old_fp = intent_val["fingerprint"].as_str().unwrap().to_owned();
    let mut typed_entries: Vec<CanonicalEntry> =
        serde_json::from_value(intent_val["entries"].clone()).unwrap();
    for entry in &mut typed_entries {
        if let Some(version) = &mut entry.expected.version {
            version.device = old_dev;
        }
    }
    let typed_changes = vec![
        Change {
            path: "pages/a.md".into(),
            text: Some("updated a\n".into()),
        },
        Change {
            path: "pages/b.md".into(),
            text: Some("updated b\n".into()),
        },
    ];
    let new_fp = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(&confirmation, &typed_changes, &typed_entries)).unwrap()
        )
    );
    intent_val["entries"] = serde_json::to_value(&typed_entries).unwrap();
    intent_val["fingerprint"] = json!(new_fp);
    fs::write(&intent_path, serde_json::to_vec(&intent_val).unwrap()).unwrap();
    let begin_path = op_dir.join("begin.json");
    let mut begin_val: Value = serde_json::from_slice(&fs::read(&begin_path).unwrap()).unwrap();
    let journal_path = home.join("journal/history.jsonl");
    let updated_journal = fs::read_to_string(&journal_path)
        .unwrap()
        .replace(&old_fp, &new_fp);
    fs::write(&journal_path, &updated_journal).unwrap();
    let offset = begin_val["offset"].as_u64().unwrap() as usize;
    let length = begin_val["length"].as_u64().unwrap() as usize;
    let begin_slice = &updated_journal.as_bytes()[offset..offset + length];
    begin_val["digest"] = json!(format!("{:x}", Sha256::digest(begin_slice)));
    fs::write(&begin_path, serde_json::to_vec(&begin_val).unwrap()).unwrap();
    drop((interrupted_store, store, history));

    // Reopen after the simulated reboot and complete recovery under the same operation ID.
    let reopened_history = History::open(&repo, &home, "pages", owner, &claim)
        .expect("History::open must succeed after reboot device change");
    let reopened_store = Store::open(&home, lib, "history", FixedWritePolicy(lib.into())).unwrap();
    let resumed: Prepared = reopened_store
        .apply_confirmation(&reopened_history, "confirm-op", &confirmation, &scope)
        .expect("mid-install recovery must complete after device change")
        .prepared
        .unwrap();
    assert_eq!(reopened_history.head(&claim).unwrap(), resumed.candidate);
    assert_eq!(
        fs::read_to_string(home.join("pages/a.md")).unwrap(),
        "updated a\n"
    );
    assert_eq!(
        fs::read_to_string(home.join("pages/b.md")).unwrap(),
        "updated b\n"
    );

    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(sub.job, key).unwrap();
}

/// Run an interactive `omni` curator command under a disposable PTY and send an arbitrary reply line when prompted.
fn run_interactive_reply(command: &Command, scratch: &Path, reply: &str) -> TerminalResult {
    let streams = tempfile::tempdir_in(scratch).unwrap();
    let stdout = streams.path().join("stdout");
    let stderr = streams.path().join("stderr");
    let mut driver = Command::new("python3");
    driver.env_clear();
    for (key, value) in command.get_envs() {
        driver.env(key, value.unwrap());
    }
    let output = driver
        .args(["-B", "-c", APPROVAL_DRIVER, reply])
        .arg(&stdout)
        .arg(&stderr)
        .arg(command.get_program())
        .args(command.get_args())
        .current_dir(scratch)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "PTY driver failed: {}\nCLI stderr: {}",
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

/// Acquire or initialize the shared test `Account` used by in-process `History` and `Store` regressions.
fn shared_test_account() -> &'static Account {
    let cache = ACCOUNT_CACHE.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    });
    Account::current().unwrap_or_else(|_| {
        Account::start(
            File::open(cache.path()).unwrap(),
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
        .unwrap()
    })
}

/// Rewrite a Storage recovery `intent.json` and matching `begin.json` journal digest to simulate an earlier mount's `st_dev`.
fn rewrite_confirm_intent_devices(
    home: &Path,
    operation: &str,
    confirmation: &Confirmation,
    typed_changes: &[Change],
    target_dev: u64,
) {
    /// Struct-order serializer matching `knowledge-storage` `Entry` for fingerprint recalculation.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct CanonicalEntry {
        expected: knowledge_storage::Expected,
        digest: Option<String>,
    }

    let op_hash = format!("{:x}", Sha256::digest(operation.as_bytes()));
    let op_dir = home.join("journal/recovery").join(op_hash);
    let intent_path = op_dir.join("intent.json");
    let mut intent_val: Value = serde_json::from_slice(&fs::read(&intent_path).unwrap()).unwrap();
    let old_fp = intent_val["fingerprint"].as_str().unwrap().to_owned();
    intent_val["root"][0] = json!(target_dev);
    let mut typed_entries: Vec<CanonicalEntry> =
        serde_json::from_value(intent_val["entries"].clone()).unwrap();
    for entry in &mut typed_entries {
        if let Some(version) = &mut entry.expected.version {
            version.device = target_dev;
        }
    }
    let new_fp = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(confirmation, typed_changes, &typed_entries)).unwrap())
    );
    intent_val["entries"] = serde_json::to_value(&typed_entries).unwrap();
    intent_val["fingerprint"] = json!(new_fp);
    fs::write(&intent_path, serde_json::to_vec(&intent_val).unwrap()).unwrap();

    let journal_path = home.join("journal/history.jsonl");
    let updated_journal = fs::read_to_string(&journal_path)
        .unwrap()
        .replace(&old_fp, &new_fp);
    fs::write(&journal_path, &updated_journal).unwrap();
    for proof_file in ["begin.json", "saved.json"] {
        let proof_path = op_dir.join(proof_file);
        if proof_path.is_file() {
            let mut proof_val: Value =
                serde_json::from_slice(&fs::read(&proof_path).unwrap()).unwrap();
            let offset = proof_val["offset"].as_u64().unwrap() as usize;
            let length = proof_val["length"].as_u64().unwrap() as usize;
            let slice = &updated_journal.as_bytes()[offset..offset + length];
            proof_val["digest"] = json!(format!("{:x}", Sha256::digest(slice)));
            fs::write(&proof_path, serde_json::to_vec(&proof_val).unwrap()).unwrap();
        }
    }
}

/// R2 Finding 1: legacy version-1 bindings with changed `st_dev` refuse snapshot ambiguity until explicit `omni history-confirm`, while equal-device version-1 bindings open and upgrade on publish.
#[test]
fn r2_finding1_legacy_snapshot_refused_until_explicit_history_confirm() {
    let legacy_same_repo = DirectoryIdentity {
        device: 41,
        inode: 100,
        volume: None,
        birth_ns: None,
    };
    let legacy_same_home = DirectoryIdentity {
        device: 41,
        inode: 101,
        volume: None,
        birth_ns: None,
    };
    let snapshot_repo = DirectoryIdentity {
        device: 52,
        inode: 100,
        volume: Some("linux-fsid:9123683e:0000000000000099".into()),
        birth_ns: Some(1_700_000_000_000_000_000),
    };
    let snapshot_home = DirectoryIdentity {
        device: 52,
        inode: 101,
        volume: Some("linux-fsid:9123683e:0000000000000099".into()),
        birth_ns: Some(1_700_000_000_000_000_000),
    };
    assert!(
        verify_binding_pair(
            &legacy_same_repo,
            &legacy_same_home,
            &snapshot_repo,
            &snapshot_home,
        )
        .is_err(),
        "a snapshot holding both legacy directories on a new device must be refused without confirmation"
    );

    let legacy_split_home = DirectoryIdentity {
        device: 42,
        inode: 101,
        volume: None,
        birth_ns: None,
    };
    let unmoved_repo = DirectoryIdentity {
        device: 41,
        inode: 100,
        volume: Some("linux-fsid:0000ef53:1111222233334444".into()),
        birth_ns: Some(1_700_000_000_000_000_000),
    };
    assert!(
        verify_binding_pair(
            &legacy_same_repo,
            &legacy_split_home,
            &unmoved_repo,
            &snapshot_home,
        )
        .is_err(),
        "replacing only a split-volume home by its snapshot must be refused without confirmation"
    );

    let (eq_fixture, eq_rev1) = CliFixture::bound_with_published_page("equaldevlegacyalpha");
    let eq_live_repo_dev = fs::symlink_metadata(&eq_fixture.repo).unwrap().dev();
    let eq_live_home_dev = fs::symlink_metadata(&eq_fixture.home).unwrap().dev();
    let eq_binding_path = eq_fixture.repo.join("omni-state/binding.json");
    let mut eq_binding: Value =
        serde_json::from_slice(&fs::read(&eq_binding_path).unwrap()).unwrap();
    eq_binding["repo"]["device"] = json!(eq_live_repo_dev);
    eq_binding["home"]["device"] = json!(eq_live_home_dev);
    for side in ["repo", "home"] {
        if let Some(obj) = eq_binding[side].as_object_mut() {
            obj.retain(|k, _| k == "device" || k == "inode");
        }
    }
    fs::write(&eq_binding_path, serde_json::to_vec(&eq_binding).unwrap()).unwrap();
    let eq_op1_dir = eq_fixture
        .home
        .join("journal/recovery")
        .join(format!("{:x}", Sha256::digest(b"publish-first")));
    let _ = fs::remove_file(eq_op1_dir.join("root.json"));

    let eq_list = eq_fixture.cli(&["list", "--pages"]).output().unwrap();
    assert!(
        eq_list.status.success(),
        "equal-device v1 binding must open as today: {}",
        String::from_utf8_lossy(&eq_list.stderr)
    );
    let after_read_eq: Value =
        serde_json::from_slice(&fs::read(&eq_binding_path).unwrap()).unwrap();
    assert!(
        after_read_eq["repo"].get("volume").is_none(),
        "read-only open must not rewrite v1 binding.json"
    );
    let eq_rev2 = eq_fixture.propose_and_publish(
        "eq-second",
        SECOND_PAGE,
        &eq_rev1,
        &eq_fixture.page("equaldevlegacybeta"),
    );
    assert_ne!(eq_rev2, eq_rev1);
    let upgraded_eq: Value = serde_json::from_slice(&fs::read(&eq_binding_path).unwrap()).unwrap();
    assert!(upgraded_eq["repo"]["volume"].as_str().is_some());
    assert!(upgraded_eq["home"]["volume"].as_str().is_some());
    rewrite_stored_devices(
        &eq_fixture.repo,
        &eq_fixture.home,
        eq_live_home_dev ^ 0x9999,
        false,
    );
    let eq_hist = eq_fixture
        .cli(&["read", "first", "--revision", &eq_rev1])
        .output()
        .unwrap();
    assert!(
        eq_hist.status.success(),
        "historical read after equal-device upgrade and later remount failed: {}",
        String::from_utf8_lossy(&eq_hist.stderr)
    );

    let (fixture, rev1) = CliFixture::bound_with_published_page("confirmflowalpha");
    let rev2 = fixture.propose_and_publish(
        "second-gen",
        FIRST_PAGE,
        &rev1,
        &fixture.page("confirmflowbeta"),
    );
    let live_dev = fs::symlink_metadata(&fixture.home).unwrap().dev();
    let d1 = live_dev ^ 0x1111;
    let d2 = live_dev ^ 0x2222;

    {
        let _guard = ACCOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let account = shared_test_account();
        let lib_str = fixture.id.to_string();
        let digest = ContentDigest::new("c".repeat(64)).unwrap();
        let key = Key {
            context: "unconfirmed-store-check",
            library: &lib_str,
            mount: None,
            source: MARKER,
            version: &digest,
            recipe: &digest,
            processor: &digest,
        };
        let budget = Budget {
            max_files: 32,
            max_bytes: 2 * MIB,
            max_millis: 30_000,
            max_memory_bytes: 64 * MIB,
        };
        let sub = account
            .submit(Submission {
                operation_id: "unconfirmed-store-job",
                job_id: "unconfirmed-store-job",
                key,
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
            scratch_bytes: 16 * MIB,
        };
        let pre_history =
            History::open_configured(&fixture.repo, &fixture.home, "pages", None, &claim).unwrap();
        let rev1_dir = fixture
            .home
            .join("journal/recovery")
            .join(format!("{:x}", Sha256::digest(b"publish-first")));
        let rev2_dir = fixture
            .home
            .join("journal/recovery")
            .join(format!("{:x}", Sha256::digest(b"publish-second-gen")));
        for (dir, dev) in [(&rev1_dir, d1), (&rev2_dir, d2)] {
            let _ = fs::remove_file(dir.join("root.json"));
            let intent_path = dir.join("intent.json");
            let mut intent: Value =
                serde_json::from_slice(&fs::read(&intent_path).unwrap()).unwrap();
            intent["root"][0] = json!(dev);
            fs::write(&intent_path, serde_json::to_vec(&intent).unwrap()).unwrap();
        }
        let store = Store::open(
            &fixture.home,
            &lib_str,
            "history",
            FixedWritePolicy(lib_str.clone()),
        )
        .unwrap();
        let unconfirmed_inspect = store.inspect(&pre_history, "publish-first", &scope);
        account
            .queue()
            .settle(&claim, key, Outcome::Completed)
            .unwrap();
        account.queue().retire(sub.job, key).unwrap();
        assert!(
            unconfirmed_inspect.is_err(),
            "legacy operation record without root.json and with changed device must be refused before confirmation"
        );
    }

    let binding_path = fixture.repo.join("omni-state/binding.json");
    let mut binding: Value = serde_json::from_slice(&fs::read(&binding_path).unwrap()).unwrap();
    for side in ["repo", "home"] {
        binding[side]["device"] = json!(d2);
        if let Some(obj) = binding[side].as_object_mut() {
            obj.retain(|k, _| k == "device" || k == "inode");
        }
    }
    let legacy_binding_bytes = serde_json::to_vec(&binding).unwrap();
    fs::write(&binding_path, &legacy_binding_bytes).unwrap();

    let refused_list = parse_stderr_json(&fixture.cli(&["list", "--pages"]).output().unwrap());
    assert_eq!(refused_list["code"], "recovery_required", "{refused_list}");
    let refused_msg = refused_list["error"].as_str().unwrap();
    assert!(
        refused_msg.contains("history-confirm") && refused_msg.contains("snapshot"),
        "expected snapshot-ambiguity refusal naming omni history-confirm: {refused_msg}"
    );
    assert!(
        !refused_msg.contains("library folder is on another")
            && !refused_msg.contains("History repository is on another"),
        "must not claim which side moved: {refused_msg}"
    );

    let declined = run_interactive_reply(
        &fixture.cli(&["history-confirm"]),
        fixture.scratch.path(),
        "decline",
    );
    assert_ne!(
        declined.status, 0,
        "declined confirmation must exit non-zero"
    );
    assert_eq!(
        fs::read(&binding_path).unwrap(),
        legacy_binding_bytes,
        "declined confirmation must not modify binding.json"
    );
    assert!(
        !fixture
            .home
            .join("journal/recovery/confirmed-root.json")
            .exists(),
        "declined confirmation must not write confirmed-root.json"
    );

    let mut bad_binding = binding.clone();
    bad_binding["home"]["inode"] = json!(bad_binding["home"]["inode"].as_u64().unwrap() ^ 1);
    fs::write(&binding_path, serde_json::to_vec(&bad_binding).unwrap()).unwrap();
    let contradicted = run_interactive_reply(
        &fixture.cli(&["history-confirm"]),
        fixture.scratch.path(),
        "approve history-confirm",
    );
    assert_ne!(contradicted.status, 0);
    assert!(
        !contradicted.display.contains("to confirm."),
        "contradictory inode must refuse before prompting: {}",
        contradicted.display
    );
    fs::write(&binding_path, &legacy_binding_bytes).unwrap();

    let confirmed = run_interactive(
        &fixture.cli(&["history-confirm"]),
        fixture.scratch.path(),
        "history-confirm",
    );
    let confirm_json = confirmed.success();
    assert_eq!(confirm_json["confirmed"], true, "{confirm_json}");
    assert!(
        confirmed.display.contains(fixture.home.to_str().unwrap())
            && confirmed.display.contains(fixture.repo.to_str().unwrap())
            && confirmed.display.contains(&rev2),
        "confirmation display must show both paths and last published revision: {}",
        confirmed.display
    );

    let list_ok = fixture.cli(&["list", "--pages"]).output().unwrap();
    assert!(
        list_ok.status.success(),
        "list --pages after history-confirm failed: {}",
        String::from_utf8_lossy(&list_ok.stderr)
    );
    let hist_ok = fixture
        .cli(&["read", "first", "--revision", &rev1])
        .output()
        .unwrap();
    assert!(
        hist_ok.status.success(),
        "historical D1 read after history-confirm failed: {}",
        String::from_utf8_lossy(&hist_ok.stderr)
    );
    let rev3 = fixture.propose_and_publish(
        "third-gen",
        SECOND_PAGE,
        &rev2,
        &fixture.page("confirmflowgamma"),
    );
    assert_ne!(rev3, rev2);

    rewrite_stored_devices(&fixture.repo, &fixture.home, live_dev ^ 0x4444, false);
    let post_d4_hist = fixture
        .cli(&["read", "first", "--revision", &rev1])
        .output()
        .unwrap();
    assert!(
        post_d4_hist.status.success(),
        "historical D1 read after subsequent D4 remount failed: {}",
        String::from_utf8_lossy(&post_d4_hist.stderr)
    );
}

/// R2 Finding 2: after a remount of an already-upgraded library, both an accepted publish and an already-published retry refresh compatibility `device` numbers so the parent `a868203` binary works.
#[test]
fn r2_finding2_rollback_to_parent_a868203_succeeds_after_upgraded_remount_publish_and_retry() {
    let (fixture, rev1) = CliFixture::bound_with_published_page("rollbackremountalpha");
    let live_repo_dev = fs::symlink_metadata(&fixture.repo).unwrap().dev();
    let live_home_dev = fs::symlink_metadata(&fixture.home).unwrap().dev();

    let prior_dev = live_home_dev ^ 0x7777;
    rewrite_stored_devices(&fixture.repo, &fixture.home, prior_dev, false);

    let second_file = fixture.scratch.path().join("second.md");
    fs::write(&second_file, fixture.page("rollbackremountbeta")).unwrap();
    let draft_second = fixture
        .cli(&[
            "propose",
            "second",
            SECOND_PAGE,
            "--base",
            &rev1,
            "--operation-id",
            "draft-second",
            "--file",
            second_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        draft_second.status.success(),
        "propose second failed: {}",
        String::from_utf8_lossy(&draft_second.stderr)
    );
    let diff_out = fixture.cli(&["proposal-diff", "second"]).output().unwrap();
    assert!(diff_out.status.success());
    let diff: Value = serde_json::from_slice(&diff_out.stdout).unwrap();
    let second_candidate = diff["candidate"].as_str().unwrap().to_owned();
    let second_diff_digest = diff["diff_digest"].as_str().unwrap().to_owned();

    let first_publish = fixture.cli(&[
        "publish",
        "second",
        "--operation-id",
        "publish-second",
        "--base",
        &rev1,
        "--candidate",
        &second_candidate,
        "--diff-digest",
        &second_diff_digest,
    ]);
    let first_report =
        run_interactive(&first_publish, fixture.scratch.path(), "publish-second").success();
    assert_eq!(first_report["phase"], "SavedLocal");
    let rev2 = first_report["commit_id"].as_str().unwrap().to_owned();
    assert_ne!(rev2, rev1);

    let binding_after_pub: Value =
        serde_json::from_slice(&fs::read(fixture.repo.join("omni-state/binding.json")).unwrap())
            .unwrap();
    assert_eq!(
        binding_after_pub["repo"]["device"].as_u64(),
        Some(live_repo_dev),
        "accepted publish after remount must refresh repo.device to live st_dev: {binding_after_pub}"
    );
    assert_eq!(
        binding_after_pub["home"]["device"].as_u64(),
        Some(live_home_dev),
        "accepted publish after remount must refresh home.device to live st_dev: {binding_after_pub}"
    );

    let stale_retry_dev = live_home_dev ^ 0x8888;
    rewrite_stored_devices(&fixture.repo, &fixture.home, stale_retry_dev, false);
    let retry_publish = fixture.cli(&[
        "publish",
        "second",
        "--operation-id",
        "publish-second",
        "--base",
        &rev1,
        "--candidate",
        &second_candidate,
        "--diff-digest",
        &second_diff_digest,
    ]);
    let retry_report =
        run_interactive(&retry_publish, fixture.scratch.path(), "publish-second").success();
    assert_eq!(retry_report["phase"], "SavedLocal");

    let binding_after_retry: Value =
        serde_json::from_slice(&fs::read(fixture.repo.join("omni-state/binding.json")).unwrap())
            .unwrap();
    assert_eq!(
        binding_after_retry["repo"]["device"].as_u64(),
        Some(live_repo_dev),
        "already-published retry must refresh repo.device to live st_dev: {binding_after_retry}"
    );
    assert_eq!(
        binding_after_retry["home"]["device"].as_u64(),
        Some(live_home_dev),
        "already-published retry must refresh home.device to live st_dev: {binding_after_retry}"
    );
    let pub2_intent: Value = serde_json::from_slice(
        &fs::read(
            fixture
                .home
                .join("journal/recovery")
                .join(format!("{:x}", Sha256::digest(b"publish-second")))
                .join("intent.json"),
        )
        .unwrap(),
    )
    .unwrap();
    assert_eq!(
        pub2_intent["root"][0].as_u64(),
        Some(live_home_dev),
        "already-published retry must refresh head intent.json root[0] to live st_dev: {pub2_intent}"
    );

    rewrite_stored_devices(&fixture.repo, &fixture.home, stale_retry_dev, false);
    {
        let _guard = ACCOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let account = shared_test_account();
        let lib_str = fixture.id.to_string();
        let digest = ContentDigest::new("d".repeat(64)).unwrap();
        let key = Key {
            context: "direct-publish-retry",
            library: &lib_str,
            mount: None,
            source: MARKER,
            version: &digest,
            recipe: &digest,
            processor: &digest,
        };
        let budget = Budget {
            max_files: 32,
            max_bytes: 2 * MIB,
            max_millis: 30_000,
            max_memory_bytes: 64 * MIB,
        };
        let sub = account
            .submit(Submission {
                operation_id: "direct-publish-retry-job",
                job_id: "direct-publish-retry-job",
                key,
                budget,
                reservation: History::required_resources(&budget).unwrap(),
                priority: Priority::Normal,
                max_attempts: 1,
            })
            .unwrap();
        let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
        let reopened =
            History::open_configured(&fixture.repo, &fixture.home, "pages", None, &claim).unwrap();
        let state = reopened.publish("publish-second", &claim).unwrap();
        assert!(matches!(state, GitState::Published(_)));
        account
            .queue()
            .settle(&claim, key, Outcome::Completed)
            .unwrap();
        account.queue().retire(sub.job, key).unwrap();
    }
    let binding_after_direct: Value =
        serde_json::from_slice(&fs::read(fixture.repo.join("omni-state/binding.json")).unwrap())
            .unwrap();
    assert_eq!(
        binding_after_direct["repo"]["device"].as_u64(),
        Some(live_repo_dev)
    );
    assert_eq!(
        binding_after_direct["home"]["device"].as_u64(),
        Some(live_home_dev)
    );
    let refresh_for_parent =
        run_interactive(&retry_publish, fixture.scratch.path(), "publish-second").success();
    assert_eq!(refresh_for_parent["phase"], "SavedLocal");

    if let Some(parent_bin) = std::env::var_os("OMNI_TEST_PARENT_BIN") {
        let parent_path = PathBuf::from(parent_bin);
        assert!(
            parent_path.is_file(),
            "OMNI_TEST_PARENT_BIN does not exist: {}",
            parent_path.display()
        );
        let parent_cli = |args: &[&str]| -> Command {
            let mut cmd = Command::new(&parent_path);
            cmd.env_clear()
                .current_dir(fixture.scratch.path())
                .stdin(Stdio::null())
                .env("PATH", "/usr/bin:/bin")
                .env("LC_ALL", "C")
                .env("HOME", fixture.scratch.path())
                .env("TMPDIR", fixture.scratch.path().join("tmp"))
                .env("OMNI_HISTORY_ROOT", &fixture.history_root)
                .env("OMNI_CACHE_DIR", &fixture.cache)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_TERMINAL_PROMPT", "0")
                .arg("--root")
                .arg(&fixture.home)
                .arg("--json")
                .args(args);
            cmd
        };
        let list_out = parent_cli(&["list", "--pages"]).output().unwrap();
        assert!(
            list_out.status.success(),
            "parent a868203 list --pages failed after upgraded remount + publish: {}",
            String::from_utf8_lossy(&list_out.stderr)
        );
        let read_out = parent_cli(&["read", "second"]).output().unwrap();
        assert!(
            read_out.status.success(),
            "parent a868203 read failed: {}",
            String::from_utf8_lossy(&read_out.stderr)
        );
        let search_out = parent_cli(&["search", "rollbackremountbeta", "--canonical"])
            .output()
            .unwrap();
        assert!(
            search_out.status.success(),
            "parent a868203 search failed: {}",
            String::from_utf8_lossy(&search_out.stderr)
        );

        let third_file = fixture.scratch.path().join("parent-third.md");
        fs::write(&third_file, fixture.page("rollbackparentpublishedgamma")).unwrap();
        let prop_out = parent_cli(&[
            "propose",
            "third",
            "pages/third.md",
            "--base",
            &rev2,
            "--operation-id",
            "draft-parent-third",
            "--file",
            third_file.to_str().unwrap(),
        ])
        .output()
        .unwrap();
        assert!(
            prop_out.status.success(),
            "parent a868203 propose failed: {}",
            String::from_utf8_lossy(&prop_out.stderr)
        );
        let diff3: Value = serde_json::from_slice(
            &parent_cli(&["proposal-diff", "third"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        let pub3_cmd = parent_cli(&[
            "publish",
            "third",
            "--operation-id",
            "publish-parent-third",
            "--base",
            &rev2,
            "--candidate",
            diff3["candidate"].as_str().unwrap(),
            "--diff-digest",
            diff3["diff_digest"].as_str().unwrap(),
        ]);
        let pub3_res =
            run_interactive(&pub3_cmd, fixture.scratch.path(), "publish-parent-third").success();
        assert_eq!(pub3_res["phase"], "SavedLocal");
    }
}

/// R2 Finding 3: a confirmed multi-file install interrupted across multiple remounts (`A -> B -> C -> D`) recovers without spurious `Conflict`.
#[test]
fn r2_finding3_multi_remount_abc_interrupted_install_recovers_without_conflict() {
    /// Stop right after `pages/a.md` is displaced into `old-0`.
    struct StopAfterDisplace {
        library_id: String,
        target: PathBuf,
    }
    impl WritePolicy for StopAfterDisplace {
        /// Revoke write admission once `target` has been displaced.
        fn current(&self) -> Result<WriteContext, StorageError> {
            Ok(WriteContext {
                library_id: self.library_id.clone(),
                revision: 1,
                text_root: "pages".into(),
                writable: self.target.exists(),
                raw_original_writes: false,
                outside_scope: Vec::new(),
            })
        }
    }

    /// Stop right after `install-0.json` is recorded in the operation recovery directory.
    struct StopAfterInstallCopy0 {
        library_id: String,
        install_proof_0: PathBuf,
    }
    impl WritePolicy for StopAfterInstallCopy0 {
        /// Revoke write admission once `install-0.json` exists.
        fn current(&self) -> Result<WriteContext, StorageError> {
            Ok(WriteContext {
                library_id: self.library_id.clone(),
                revision: 1,
                text_root: "pages".into(),
                writable: !self.install_proof_0.exists(),
                raw_original_writes: false,
                outside_scope: Vec::new(),
            })
        }
    }

    /// Stop right after `pages/a.md` is moved into place, before `pages/b.md` is installed.
    struct StopAfterFirstMoved {
        library_id: String,
        first_target: PathBuf,
    }
    impl WritePolicy for StopAfterFirstMoved {
        /// Revoke write admission once `pages/a.md` reappears in the home tree.
        fn current(&self) -> Result<WriteContext, StorageError> {
            Ok(WriteContext {
                library_id: self.library_id.clone(),
                revision: 1,
                text_root: "pages".into(),
                writable: !self.first_target.exists(),
                raw_original_writes: false,
                outside_scope: Vec::new(),
            })
        }
    }

    let _guard = ACCOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let account = shared_test_account();
    let parent = std::env::temp_dir().canonicalize().unwrap();
    let dir = tempfile::Builder::new().tempdir_in(parent).unwrap();
    let home = dir.path().join("home");
    let repo = dir.path().join("repo");
    DirBuilder::new().mode(0o700).create(&home).unwrap();
    DirBuilder::new()
        .mode(0o700)
        .create(home.join("pages"))
        .unwrap();

    let lib = "abc-remount-install-lib";
    let digest = ContentDigest::new("e".repeat(64)).unwrap();
    let key = Key {
        context: "abc-remount-install",
        library: lib,
        mount: None,
        source: MARKER,
        version: &digest,
        recipe: &digest,
        processor: &digest,
    };
    let budget = Budget {
        max_files: 64,
        max_bytes: 4 * MIB,
        max_millis: 60_000,
        max_memory_bytes: 96 * MIB,
    };
    let sub = account
        .submit(Submission {
            operation_id: "abc-remount-job",
            job_id: "abc-remount-job",
            key,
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
        scratch_bytes: 16 * MIB,
    };
    let owner = OwnerContext {
        name: "Synthetic Curator".into(),
        email: "curator@example.invalid".into(),
        agent: None,
        tool: None,
        session: None,
        mode: Mode::UnsignedExplicit,
    };
    let history = History::init(&repo, &home, "pages", owner.clone(), &claim).unwrap();
    let store = Store::open(&home, lib, "history", FixedWritePolicy(lib.into())).unwrap();

    let seed = store
        .apply(
            &history,
            &Request {
                operation_id: "seed-abc".into(),
                base: None,
                destination: Destination::Accepted,
                changes: vec![
                    Change {
                        path: "pages/a.md".into(),
                        text: Some("base a\n".into()),
                    },
                    Change {
                        path: "pages/b.md".into(),
                        text: Some("base b\n".into()),
                    },
                ],
            },
            &[
                knowledge_storage::Expected {
                    path: "pages/a.md".into(),
                    version: None,
                },
                knowledge_storage::Expected {
                    path: "pages/b.md".into(),
                    version: None,
                },
            ],
            &scope,
        )
        .unwrap();
    let base_oid = seed.prepared.unwrap().candidate.unwrap();

    let agent_history = History::open(
        &repo,
        &home,
        "pages",
        OwnerContext {
            agent: Some("agent-abc".into()),
            tool: Some("propose".into()),
            session: Some("sess-abc".into()),
            ..owner.clone()
        },
        &claim,
    )
    .unwrap();
    let typed_changes = vec![
        Change {
            path: "pages/a.md".into(),
            text: Some("abc updated a\n".into()),
        },
        Change {
            path: "pages/b.md".into(),
            text: Some("abc updated b\n".into()),
        },
    ];
    let prop = agent_history
        .prepare(
            &Request {
                operation_id: "prop-abc".into(),
                base: Some(base_oid.clone()),
                destination: Destination::Proposal {
                    proposal_id: "p-abc".into(),
                },
                changes: typed_changes.clone(),
            },
            &claim,
        )
        .unwrap();
    assert!(matches!(
        agent_history.publish("prop-abc", &claim).unwrap(),
        GitState::Published(_)
    ));
    let candidate_oid = prop.candidate.unwrap();
    let cmp = history
        .compare(Some(&base_oid), &candidate_oid, &claim)
        .unwrap();
    let confirmation = Confirmation {
        proposal_id: "p-abc".into(),
        base: base_oid,
        candidate: candidate_oid,
        diff_digest: cmp.diff_digest,
    };

    let live_dev = fs::symlink_metadata(&home).unwrap().dev();
    let dev_a = live_dev ^ 0x1_1111;
    let dev_b = live_dev ^ 0x2_2222;
    let op_dir = home
        .join("journal/recovery")
        .join(format!("{:x}", Sha256::digest(b"confirm-abc")));

    let store_a = Store::open(
        &home,
        lib,
        "history",
        StopAfterDisplace {
            library_id: lib.into(),
            target: home.join("pages/a.md"),
        },
    )
    .unwrap();
    assert!(matches!(
        store_a.apply_confirmation(&history, "confirm-abc", &confirmation, &scope),
        Err(StorageError::Context)
    ));
    rewrite_stored_devices(&repo, &home, dev_a, false);
    rewrite_confirm_intent_devices(&home, "confirm-abc", &confirmation, &typed_changes, dev_a);

    let history_b = History::open(&repo, &home, "pages", owner.clone(), &claim).unwrap();
    let store_b = Store::open(
        &home,
        lib,
        "history",
        StopAfterInstallCopy0 {
            library_id: lib.into(),
            install_proof_0: op_dir.join("install-0.json"),
        },
    )
    .unwrap();
    assert!(matches!(
        store_b.apply_confirmation(&history_b, "confirm-abc", &confirmation, &scope),
        Err(StorageError::Context)
    ));
    /// Typed view of `install-0.json` preserving `id: u128` precision across JSON rewrites.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct RawInstallCopy {
        /// Generated 128-bit copy identifier.
        id: u128,
        /// Captured file version witness.
        version: Value,
    }

    assert!(
        op_dir.join("install-0.json").is_file(),
        "install-0.json must be saved on boot B"
    );
    let mut install_0: RawInstallCopy =
        serde_json::from_slice(&fs::read(op_dir.join("install-0.json")).unwrap()).unwrap();
    install_0.version["device"] = json!(dev_b);
    fs::write(
        op_dir.join("install-0.json"),
        serde_json::to_vec(&install_0).unwrap(),
    )
    .unwrap();

    let history_c = History::open(&repo, &home, "pages", owner.clone(), &claim).unwrap();
    let store_c = Store::open(
        &home,
        lib,
        "history",
        StopAfterFirstMoved {
            library_id: lib.into(),
            first_target: home.join("pages/a.md"),
        },
    )
    .unwrap();
    let res_c = store_c.apply_confirmation(&history_c, "confirm-abc", &confirmation, &scope);
    assert!(
        matches!(res_c, Err(StorageError::Context)),
        "boot C must verify the boot-B copy without Conflict and stop only on the injected policy hook, got: {:?}",
        res_c.err()
    );
    assert_eq!(
        fs::read_to_string(home.join("pages/a.md")).unwrap(),
        "abc updated a\n"
    );

    let history_d = History::open(&repo, &home, "pages", owner, &claim).unwrap();
    let store_d = Store::open(&home, lib, "history", FixedWritePolicy(lib.into())).unwrap();
    let final_res = store_d
        .apply_confirmation(&history_d, "confirm-abc", &confirmation, &scope)
        .expect("boot D must finish multi-remount A->B->C->D install without Conflict");
    assert_eq!(final_res.phase, Phase::SavedLocal);
    assert_eq!(
        fs::read_to_string(home.join("pages/a.md")).unwrap(),
        "abc updated a\n"
    );
    assert_eq!(
        fs::read_to_string(home.join("pages/b.md")).unwrap(),
        "abc updated b\n"
    );

    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(sub.job, key).unwrap();
}

/// R2 Finding 4: parent-version (`a868203`) retained remote pull, confirmation, push, and schedule records continue working on an unchanged endpoint, while new ones use lasting identity to survive remounts.
#[test]
fn r2_finding4_retained_v1_remote_pull_confirm_push_and_schedule_work_and_new_ones_survive_remount()
{
    let _guard = ACCOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let account = shared_test_account();
    let parent = std::env::temp_dir().canonicalize().unwrap();
    let dir = tempfile::Builder::new().tempdir_in(parent).unwrap();
    let home = dir.path().join("home");
    let repo = dir.path().join("repo");
    let remote_home = dir.path().join("remote-home");
    let remote_repo = dir.path().join("remote-repo");
    for d in [&home, &remote_home] {
        DirBuilder::new().mode(0o700).create(d).unwrap();
        DirBuilder::new()
            .mode(0o700)
            .create(d.join("pages"))
            .unwrap();
    }

    let lib = "remote-compat-lib";
    let recipe = ContentDigest::new("f".repeat(64)).unwrap();
    let key = Key {
        context: "remote-compat",
        library: lib,
        mount: None,
        source: MARKER,
        version: &recipe,
        recipe: &recipe,
        processor: &recipe,
    };
    let budget = Budget {
        max_files: 100,
        max_bytes: 524_288,
        max_millis: 60_000,
        max_memory_bytes: 128 * MIB,
    };
    let sub = account
        .submit(Submission {
            operation_id: "remote-compat-job",
            job_id: "remote-compat-job",
            key,
            budget,
            reservation: History::required_resources(&budget).unwrap(),
            priority: Priority::Normal,
            max_attempts: 3,
        })
        .unwrap();
    let claim = std::sync::Arc::new(account.queue().claim(Instant::now()).unwrap().unwrap());
    let work = HistoryWork { claim: &claim, key };
    let owner_ctx = OwnerContext {
        name: "Remote Curator".into(),
        email: "remote@example.invalid".into(),
        agent: None,
        tool: None,
        session: None,
        mode: Mode::UnsignedExplicit,
    };

    let local = History::init(&repo, &home, "pages", owner_ctx.clone(), &claim).unwrap();
    let remote = History::init(&remote_repo, &remote_home, "pages", owner_ctx, &claim).unwrap();
    let remote_seed = remote
        .prepare(
            &Request {
                operation_id: "seed-remote".into(),
                base: None,
                destination: Destination::Accepted,
                changes: vec![Change {
                    path: "pages/remote.md".into(),
                    text: Some("from remote v1\n".into()),
                }],
            },
            &claim,
        )
        .unwrap();
    assert!(matches!(
        remote.publish("seed-remote", &claim).unwrap(),
        GitState::Published(_)
    ));
    let remote_commit = remote_seed.candidate.unwrap();
    let git_update = Command::new("/usr/bin/git")
        .args([
            "--git-dir",
            remote_repo.to_str().unwrap(),
            "update-ref",
            "refs/heads/main",
            remote_commit.as_str(),
        ])
        .output()
        .unwrap();
    assert!(git_update.status.success());

    let native_owner = NativeHistoryOwner::select(&local, "remote-compat", lib).unwrap();
    let consent = native_owner
        .approve_local_remote(
            &local,
            &remote_repo,
            "refs/heads/main",
            RemoteEffects::FetchAndPush,
            work,
        )
        .unwrap();

    let remote_meta = fs::symlink_metadata(&remote_repo).unwrap();
    let remote_cfg_digest = format!(
        "{:x}",
        Sha256::digest(fs::read(remote_repo.join("config")).unwrap())
    );
    let legacy_v1_fp = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "Identity {{ device: {}, inode: {} }}:{}:refs/heads/main:FetchAndPush",
                remote_meta.dev(),
                remote_meta.ino(),
                remote_cfg_digest
            )
            .as_bytes()
        )
    );

    let pulled = local.pull_remote("pull-legacy-v1", &consent, work).unwrap();
    let pull_path = repo.join("omni-state/operations/pull-legacy-v1.pull.json");
    let mut pull_json: Value = serde_json::from_slice(&fs::read(&pull_path).unwrap()).unwrap();
    let new_durable_fp = pull_json["fingerprint"].as_str().unwrap().to_owned();
    pull_json["fingerprint"] = json!(legacy_v1_fp);
    fs::write(&pull_path, serde_json::to_vec(&pull_json).unwrap()).unwrap();

    let retried_pull = local
        .pull_remote("pull-legacy-v1", &consent, work)
        .expect("retrying parent-version retained pull on unchanged endpoint must succeed");
    assert_eq!(retried_pull, pulled);

    let confirm_cap = native_owner.confirm_remote(&consent, retried_pull).unwrap();
    let confirmed_prep = local
        .prepare_remote_confirmation("confirm-legacy-v1", &confirm_cap, &consent, work)
        .expect("confirming parent-version pending pull on unchanged endpoint must succeed");
    assert!(matches!(
        local.publish("confirm-legacy-v1", &claim).unwrap(),
        GitState::Published(_) | GitState::Unchanged(_)
    ));
    let local_head = local.head(&claim).unwrap().unwrap();
    assert_eq!(Some(local_head.clone()), confirmed_prep.candidate);

    let local_next = local
        .prepare(
            &Request {
                operation_id: "local-ahead-1".into(),
                base: Some(local_head.clone()),
                destination: Destination::Accepted,
                changes: vec![Change {
                    path: "pages/local.md".into(),
                    text: Some("ahead for push\n".into()),
                }],
            },
            &claim,
        )
        .unwrap();
    assert!(matches!(
        local.publish("local-ahead-1", &claim).unwrap(),
        GitState::Published(_)
    ));
    let push_candidate = local_next.candidate.unwrap();
    let legacy_push_fp = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(&legacy_v1_fp, &push_candidate, Some(&remote_commit))).unwrap()
        )
    );
    let push_approval = native_owner
        .approve_push(
            &consent,
            "push-legacy-v1",
            &push_candidate,
            Some(&remote_commit),
        )
        .unwrap();
    let initial_push = local
        .push_remote(&push_approval, &consent, work)
        .expect("initial push to transfer objects to remote_repo must succeed");
    assert_eq!(initial_push, RemotePush::Published(push_candidate.clone()));
    fs::remove_file(repo.join("omni-state/operations/push-legacy-v1.pushed.json")).unwrap();
    fs::write(
        repo.join("omni-state/operations/push-legacy-v1.push.json"),
        serde_json::to_vec(&json!({
            "fingerprint": legacy_push_fp,
            "candidate": push_candidate.as_str(),
            "expected": remote_commit.as_str(),
        }))
        .unwrap(),
    )
    .unwrap();
    let push_res = local
        .push_remote(&push_approval, &consent, work)
        .expect("retrying parent-version interrupted push on unchanged endpoint must succeed");
    assert_eq!(push_res, RemotePush::Published(push_candidate.clone()));
    let push_complete_res = local
        .push_remote(&push_approval, &consent, work)
        .expect("retrying parent-version completed push on unchanged endpoint must succeed");
    assert_eq!(push_complete_res, RemotePush::Published(push_candidate));

    let expected_sched_op = format!(
        "schedule-{}",
        &format!("{:x}", Sha256::digest(b"s1:0"))[..40]
    );
    fs::write(
        repo.join("omni-state/schedule-s1.json"),
        serde_json::to_vec(&json!({
            "enabled": true,
            "interval_minutes": 15,
            "allow_push": false,
            "next_run_unix_millis": 1,
            "operation_id": expected_sched_op,
            "attempts": 0,
            "endpoint": legacy_v1_fp,
            "descriptor": null,
            "generation": 0,
            "base_recipe": recipe.as_str(),
        }))
        .unwrap(),
    )
    .unwrap();
    let (sched_state, sched_consent) = local
        .enable_remote_schedule("s1", &consent, 15, false, work)
        .expect("re-enabling parent-version retained schedule on unchanged endpoint must succeed");
    let sched_work_recipe = sched_state.work_recipe().unwrap();
    let sched_key = Key {
        context: "remote-compat",
        library: lib,
        mount: None,
        source: "schedule-s1",
        version: &recipe,
        recipe: &sched_work_recipe,
        processor: &recipe,
    };
    let submitted = local
        .submit_remote_schedule(
            "s1",
            &sched_consent,
            &consent,
            account.queue(),
            Submission {
                operation_id: &sched_state.operation_id,
                job_id: &sched_state.operation_id,
                key: sched_key,
                budget,
                reservation: History::required_resources(&budget).unwrap(),
                priority: Priority::Normal,
                max_attempts: 3,
            },
        )
        .expect("submitting parent-version retained schedule must succeed")
        .expect("due schedule must submit");
    let sched_claim = std::sync::Arc::new(account.queue().claim(Instant::now()).unwrap().unwrap());
    assert_eq!(sched_claim.job(), submitted.job);
    let sched_work = HistoryWork {
        claim: &sched_claim,
        key: sched_key,
    };
    local
        .run_remote_schedule("s1", &sched_consent, &consent, sched_work)
        .expect("running parent-version retained schedule must succeed");
    local
        .finish_schedule("s1", &sched_consent, sched_work)
        .expect("finishing parent-version retained schedule must succeed");
    account.queue().retire(submitted.job, sched_key).unwrap();

    assert_ne!(
        new_durable_fp, legacy_v1_fp,
        "new remote operations must use lasting endpoint identity rather than legacy device fingerprint"
    );
    let (new_sched, _) = local
        .enable_remote_schedule("s2-durable", &consent, 30, false, work)
        .unwrap();
    let s2_json: Value = serde_json::from_slice(
        &fs::read(repo.join("omni-state/schedule-s2-durable.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        s2_json["endpoint"].as_str(),
        Some(new_durable_fp.as_str()),
        "newly configured schedule must store the remount-safe durable endpoint fingerprint"
    );
    assert!(new_sched.enabled);

    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(sub.job, key).unwrap();
}

/// R2 Finding 5: diagnostics claim only proven causes for one-side legacy device changes, unavailable `birth_ns`, and accessible configured History with no published snapshot.
#[test]
fn r2_finding5_only_proven_causes_claimed_for_one_side_legacy_no_btime_and_no_head() {
    let legacy_repo = DirectoryIdentity {
        device: 41,
        inode: 100,
        volume: None,
        birth_ns: None,
    };
    let legacy_home = DirectoryIdentity {
        device: 41,
        inode: 101,
        volume: None,
        birth_ns: None,
    };
    let moved_repo = DirectoryIdentity {
        device: 52,
        inode: 100,
        volume: Some("linux-fsid:9123683e:0000000000000077".into()),
        birth_ns: Some(1_700_000_000_000_000_000),
    };
    let unmoved_home = DirectoryIdentity {
        device: 41,
        inode: 101,
        volume: Some("linux-fsid:9123683e:0000000000000001".into()),
        birth_ns: Some(1_700_000_000_000_000_000),
    };
    let one_side_diag =
        verify_binding_pair(&legacy_repo, &legacy_home, &moved_repo, &unmoved_home).unwrap_err();
    assert_ne!(
        one_side_diag,
        BindingDiagnosis::LibraryOnDifferentFilesystem,
        "one-side legacy device change must not claim LibraryOnDifferentFilesystem"
    );
    assert_ne!(
        one_side_diag,
        BindingDiagnosis::HistoryOnDifferentFilesystem,
        "one-side legacy device change must not claim HistoryOnDifferentFilesystem without stored volume"
    );
    assert!(
        one_side_diag.message().contains("history-confirm"),
        "expected confirmation guidance, got: {}",
        one_side_diag.message()
    );

    let stored_with_birth = DirectoryIdentity {
        device: 41,
        inode: 101,
        volume: Some("linux-fsid:0000ef53:aaaabbbbccccdddd".into()),
        birth_ns: Some(1_700_000_000_000_000_000),
    };
    let live_missing_birth = DirectoryIdentity {
        device: 41,
        inode: 101,
        volume: Some("linux-fsid:0000ef53:aaaabbbbccccdddd".into()),
        birth_ns: None,
    };
    let missing_birth_diag = verify_binding_pair(
        &unmoved_home,
        &stored_with_birth,
        &unmoved_home,
        &live_missing_birth,
    )
    .unwrap_err();
    assert_ne!(
        missing_birth_diag,
        BindingDiagnosis::LibraryFolderReplaced,
        "unavailable birth_ns must not claim LibraryFolderReplaced"
    );
    let birth_msg = missing_birth_diag.message().to_ascii_lowercase();
    assert!(
        !birth_msg.contains("replaced") && !birth_msg.contains("copied"),
        "unavailable birth_ns message must not claim replacement: {birth_msg}"
    );
    assert!(
        birth_msg.contains("creation time"),
        "expected creation-time explanation in: {birth_msg}"
    );

    let parent = std::env::temp_dir().canonicalize().unwrap();
    let scratch = tempfile::Builder::new().tempdir_in(parent).unwrap();
    let home = scratch.path().join("library");
    let kb = KnowledgeBase::init(&home, "Adopted baseline library").unwrap();
    let id = Uuid::parse_str(kb.config.library_id.as_deref().unwrap()).unwrap();
    let history_root = scratch.path().join("history");
    let empty_history = scratch.path().join("empty-history");
    let cache = scratch.path().join("cache");
    let repo = history_root.join(id.to_string());
    for d in [
        &history_root,
        &empty_history,
        &cache,
        &repo,
        &scratch.path().join("tmp"),
    ] {
        DirBuilder::new().mode(0o700).create(d).unwrap();
    }
    fs::create_dir(home.join("schema")).unwrap();
    fs::write(home.join(SCHEMA_PATH), scope_schema()).unwrap();
    let fixture = CliFixture {
        scratch,
        home,
        history_root,
        empty_history,
        cache,
        repo,
        id,
    };
    let _baseline = fixture.bind_baseline();

    let search_unpublished = parse_search_error(
        &fixture
            .cli(&["search", "unpublishedprobe", "--canonical"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        search_unpublished["code"], "not_found",
        "accessible bound History with no published snapshot must report not_found, not offline: {search_unpublished}"
    );

    let list_unpublished = parse_stderr_json(&fixture.cli(&["list", "--pages"]).output().unwrap());
    assert_eq!(list_unpublished["code"], "not_found", "{list_unpublished}");

    let rules_unpublished = parse_stderr_json(
        &fixture
            .cli(&["rules", "--applies-to", "remount"])
            .output()
            .unwrap(),
    );
    assert!(
        !rules_unpublished["error"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("offline"),
        "rules on accessible unpublished History must not claim Offline: {rules_unpublished}"
    );

    let health_unpublished = parse_stderr_json(&fixture.cli(&["health"]).output().unwrap());
    assert!(
        !health_unpublished["error"]
            .as_str()
            .unwrap()
            .to_ascii_lowercase()
            .contains("offline"),
        "health on accessible unpublished History must not claim Offline: {health_unpublished}"
    );
}

/// R2 Finding 6: unsupported filesystems refuse before creating any operation directory, journal line, or `omni-state`, and fresh `omni history-bind` reports the clear cause and next step.
#[cfg(target_os = "linux")]
#[test]
fn r2_finding6_unsupported_fs_refuses_before_creating_state_and_explains_fresh_bind() {
    if std::env::var_os("OMNI_FAKE_XFS_CHILD").is_some() {
        let _guard = ACCOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let account = shared_test_account();
        let fake_xfs = PathBuf::from(std::env::var_os("OMNI_TEST_FAKE_XFS_PATH").unwrap());
        let supported = PathBuf::from(std::env::var_os("OMNI_TEST_SUPPORTED_PATH").unwrap());

        let init_home = fake_xfs.join("init-home");
        DirBuilder::new().mode(0o700).create(&init_home).unwrap();
        let import_home = fake_xfs.join("import-home");
        DirBuilder::new().mode(0o700).create(&import_home).unwrap();

        let budget = Budget {
            max_files: 16,
            max_bytes: 2 * MIB,
            max_millis: 30_000,
            max_memory_bytes: 32 * MIB,
        };
        let Decision::Ready(mut holding) = account
            .reserve(
                knowledge_core::jobs::Reservation {
                    memory_bytes: 32 * MIB,
                    temporary_bytes: 2 * MIB,
                },
                Origin::BeforeVerification,
            )
            .unwrap()
        else {
            panic!("expected holding");
        };
        let preflight = Preflight {
            holding: &holding,
            budget,
        };

        let init_lib = "00000000-0000-4000-8000-000000000601";
        let init_store = Store::open(
            &init_home,
            init_lib,
            "history",
            FixedWritePolicy(init_lib.into()),
        )
        .unwrap();
        let marker_bytes = serde_json::to_vec(&json!({
            "version": 2,
            "name": "XFS Init Probe",
            "library_id": init_lib,
            "text_root": "pages",
            "mounts": [],
            "exposure": {"mode": "off", "sensitive": false, "excluded_paths": [], "transports": []},
            "convention_version": "0.2"
        }))
        .unwrap();
        let init_err = init_store
            .stage_initialization(
                "xfs-init-op",
                &[Seed {
                    path: MARKER,
                    bytes: &marker_bytes,
                }],
                &preflight,
            )
            .expect_err("stage_initialization on unsupported filesystem must fail");
        assert_eq!(
            init_err,
            StorageError::Unsupported,
            "expected StorageError::Unsupported, got {init_err:?}"
        );
        assert!(
            !init_home.join("journal").exists(),
            "stage_initialization on unsupported filesystem must not create journal/ or recovery dirs"
        );

        let import_lib = "00000000-0000-4000-8000-000000000602";
        let import_store = Store::open(
            &import_home,
            import_lib,
            "history",
            FixedWritePolicy(import_lib.into()),
        )
        .unwrap();
        let src_path = supported.join("source.txt");
        fs::write(&src_path, "hello import\n").unwrap();
        let src_file = File::open(&src_path).unwrap();
        let import_err = import_store
            .import_copy("xfs-import-op", &src_file, "raw/source.txt", &preflight)
            .err()
            .expect("import_copy on unsupported filesystem must fail");
        assert_eq!(
            import_err,
            StorageError::Unsupported,
            "expected StorageError::Unsupported, got {import_err:?}"
        );
        assert!(
            !import_home.join("journal").exists(),
            "import_copy on unsupported filesystem must not create journal/ or recovery dirs"
        );
        holding.finish().unwrap();

        let digest = ContentDigest::new("a".repeat(64)).unwrap();
        let key = Key {
            context: "xfs-history-init",
            library: init_lib,
            mount: None,
            source: MARKER,
            version: &digest,
            recipe: &digest,
            processor: &digest,
        };
        let sub = account
            .submit(Submission {
                operation_id: "xfs-history-init-job",
                job_id: "xfs-history-init-job",
                key,
                budget,
                reservation: History::required_resources(&budget).unwrap(),
                priority: Priority::Normal,
                max_attempts: 1,
            })
            .unwrap();
        let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
        let supported_home = supported.join("supported-home");
        DirBuilder::new()
            .mode(0o700)
            .create(&supported_home)
            .unwrap();
        let xfs_repo = fake_xfs.join("new-repo");
        let hist_err: HistoryError = History::init(
            &xfs_repo,
            &supported_home,
            "pages",
            OwnerContext {
                name: "Curator".into(),
                email: "curator@example.invalid".into(),
                agent: None,
                tool: None,
                session: None,
                mode: Mode::UnsignedExplicit,
            },
            &claim,
        )
        .err()
        .expect("History::init on unsupported filesystem must fail");
        assert!(
            !xfs_repo.exists(),
            "History::init must check unsupported filesystem before creating repo directory"
        );
        assert_eq!(
            format!("{hist_err:?}"),
            "UnsupportedFilesystem",
            "expected Error::UnsupportedFilesystem, got {hist_err:?}"
        );
        account
            .queue()
            .settle(&claim, key, Outcome::Completed)
            .unwrap();
        account.queue().retire(sub.job, key).unwrap();
        return;
    }

    let parent = std::env::temp_dir().canonicalize().unwrap();
    let scratch = tempfile::Builder::new().tempdir_in(parent).unwrap();
    let fake_xfs = scratch.path().join("fake-xfs");
    let supported = scratch.path().join("supported");
    DirBuilder::new().mode(0o700).create(&fake_xfs).unwrap();
    DirBuilder::new().mode(0o700).create(&supported).unwrap();

    let shim_c = scratch.path().join("fake_xfs.c");
    let shim_so = scratch.path().join("libfake_xfs.so");
    fs::write(
        &shim_c,
        r#"#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/vfs.h>
#include <unistd.h>

static int under_fake_xfs(int fd) {
    const char *prefix = getenv("OMNI_TEST_FAKE_XFS_PATH");
    if (!prefix || !*prefix) return 0;
    char proc_path[64], target[4096];
    snprintf(proc_path, sizeof(proc_path), "/proc/self/fd/%d", fd);
    ssize_t n = readlink(proc_path, target, sizeof(target) - 1);
    if (n <= 0) return 0;
    target[n] = '\0';
    size_t plen = strlen(prefix);
    return strncmp(target, prefix, plen) == 0 && (target[plen] == '\0' || target[plen] == '/');
}

int fstatfs(int fd, struct statfs *buf) {
    int (*real_fn)(int, struct statfs *) = dlsym(RTLD_NEXT, "fstatfs");
    int rc = real_fn(fd, buf);
    if (rc == 0 && under_fake_xfs(fd)) {
        buf->f_type = 0x58465342;
    }
    return rc;
}

int fstatfs64(int fd, struct statfs64 *buf) {
    int (*real_fn)(int, struct statfs64 *) = dlsym(RTLD_NEXT, "fstatfs64");
    if (!real_fn) return -1;
    int rc = real_fn(fd, buf);
    if (rc == 0 && under_fake_xfs(fd)) {
        buf->f_type = 0x58465342;
    }
    return rc;
}
"#,
    )
    .unwrap();
    let cc = Command::new("cc")
        .args([
            "-shared",
            "-fPIC",
            "-O2",
            shim_c.to_str().unwrap(),
            "-o",
            shim_so.to_str().unwrap(),
            "-ldl",
        ])
        .output()
        .unwrap();
    assert!(
        cc.status.success(),
        "compiling fake_xfs.so failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );

    let child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "r2_finding6_unsupported_fs_refuses_before_creating_state_and_explains_fresh_bind",
            "--nocapture",
        ])
        .env("OMNI_FAKE_XFS_CHILD", "1")
        .env("LD_PRELOAD", &shim_so)
        .env("OMNI_TEST_FAKE_XFS_PATH", &fake_xfs)
        .env("OMNI_TEST_SUPPORTED_PATH", &supported)
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "preloaded Storage/History child failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );

    {
        let _guard = ACCOUNT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let account = shared_test_account();
        let budget = Budget {
            max_files: 16,
            max_bytes: 2 * MIB,
            max_millis: 30_000,
            max_memory_bytes: 32 * MIB,
        };
        let Decision::Ready(mut holding) = account
            .reserve(
                knowledge_core::jobs::Reservation {
                    memory_bytes: 32 * MIB,
                    temporary_bytes: 2 * MIB,
                },
                Origin::BeforeVerification,
            )
            .unwrap()
        else {
            panic!("expected holding");
        };
        let init_lib = "00000000-0000-4000-8000-000000000601";
        let init_store = Store::open(
            &fake_xfs.join("init-home"),
            init_lib,
            "history",
            FixedWritePolicy(init_lib.into()),
        )
        .unwrap();
        let marker_bytes = serde_json::to_vec(&json!({
            "version": 2,
            "name": "XFS Init Probe",
            "library_id": init_lib,
            "text_root": "pages",
            "mounts": [],
            "exposure": {"mode": "off", "sensitive": false, "excluded_paths": [], "transports": []},
            "convention_version": "0.2"
        }))
        .unwrap();
        init_store
            .stage_initialization(
                "xfs-init-op",
                &[Seed {
                    path: MARKER,
                    bytes: &marker_bytes,
                }],
                &Preflight {
                    holding: &holding,
                    budget,
                },
            )
            .expect("same operation_id must succeed cleanly when no residue was left behind");
        holding.finish().unwrap();
    }

    let home = fake_xfs.join("bind-library");
    let kb = KnowledgeBase::init(&home, "Unsupported bind library").unwrap();
    let id = Uuid::parse_str(kb.config.library_id.as_deref().unwrap()).unwrap();
    let history_root = supported.join("history");
    let cache = supported.join("cache");
    let repo = history_root.join(id.to_string());
    for d in [&history_root, &cache, &repo, &supported.join("tmp")] {
        DirBuilder::new().mode(0o700).create(d).unwrap();
    }
    fs::create_dir(home.join("schema")).unwrap();
    fs::write(home.join(SCHEMA_PATH), scope_schema()).unwrap();

    let git = |args: &[&str]| -> String {
        let mut cmd = Command::new("/usr/bin/git");
        cmd.env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Curator")
            .env("GIT_AUTHOR_EMAIL", "curator@example.invalid")
            .env("GIT_COMMITTER_NAME", "Curator")
            .env("GIT_COMMITTER_EMAIL", "curator@example.invalid")
            .arg("--git-dir")
            .arg(&repo);
        if args.first() != Some(&"init") {
            cmd.arg("--work-tree").arg(&home);
        }
        let out = cmd
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "--bare", "--template=", "--object-format=sha1"]);
    git(&[
        "--literal-pathspecs",
        "add",
        "--",
        MARKER,
        "pages",
        SCHEMA_PATH,
    ]);
    let tree = git(&["write-tree"]);
    let base = git(&["commit-tree", &tree, "-m", "Baseline"]);
    git(&["update-ref", "refs/heads/main", &base]);

    let mut bind_cmd = Command::new(env!("CARGO_BIN_EXE_omni"));
    bind_cmd
        .env_clear()
        .current_dir(scratch.path())
        .stdin(Stdio::null())
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("HOME", &supported)
        .env("TMPDIR", supported.join("tmp"))
        .env("OMNI_HISTORY_ROOT", &history_root)
        .env("OMNI_CACHE_DIR", &cache)
        .env("LD_PRELOAD", &shim_so)
        .env("OMNI_TEST_FAKE_XFS_PATH", &fake_xfs)
        .arg("--root")
        .arg(&home)
        .arg("--json")
        .args([
            "history-bind",
            "--baseline",
            "refs/heads/main",
            "--name",
            "Curator",
            "--email",
            "curator@example.invalid",
            "--unsigned",
        ]);
    let bind_res = run_interactive_reply(&bind_cmd, scratch.path(), "approve bind");
    assert_ne!(bind_res.status, 0, "fresh bind on XFS must fail");
    assert!(
        !repo.join("omni-state").exists(),
        "fresh bind on XFS must not create omni-state"
    );
    assert!(
        !bind_res.display.contains("to confirm."),
        "fresh bind on XFS must refuse before prompting the curator: {}",
        bind_res.display
    );
    let bind_err: Value = serde_json::from_slice(&bind_res.stderr).unwrap();
    let bind_msg = bind_err["error"].as_str().unwrap().to_ascii_lowercase();
    assert!(
        bind_msg.contains("filesystem") && bind_msg.contains("supported"),
        "fresh bind on XFS must report clear unsupported-filesystem cause and next step instead of generic history Invalid: {bind_err}"
    );
}
