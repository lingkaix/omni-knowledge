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
    ExistingRepository, ExternalBatchState, ExternalText, GitPlacement, History, HistoryWork, Mode,
    NativeHistoryOwner, OwnerContext, Prepared, Request, State as GitState, external_batch_version,
    verify_binding_pair,
};
use knowledge_local::{
    CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, ReadDecision,
};
use knowledge_storage::{Error as StorageError, Phase, Scope, Store, WriteContext, WritePolicy};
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

/// After a reboot changes `st_dev`, existing version-1 and upgraded bindings still open, list, search, batch, reselect, and publish.
#[test]
fn same_folders_with_changed_stored_device_numbers_open_read_and_publish() {
    let (fixture, base) = CliFixture::bound_with_published_page("remountsurvivesalpha");
    let live_dev = fs::symlink_metadata(&fixture.home).unwrap().dev();
    let prior_boot_dev = live_dev ^ 0x1_0001;

    // Simulate a pre-reboot version-1 binding and published recovery intent carrying the old mount's device number.
    rewrite_stored_devices(&fixture.repo, &fixture.home, prior_boot_dev, true);

    let list_out = fixture.cli(&["list", "--pages"]).output().unwrap();
    assert!(
        list_out.status.success(),
        "list --pages after device change failed: {}",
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
        "governed search after device change failed: {}",
        String::from_utf8_lossy(&search_out.stderr)
    );
    let search_json: Value = serde_json::from_slice(&search_out.stdout).unwrap();
    assert_eq!(
        search_json["groups"][0]["files"][0]["source"]["path"],
        FIRST_PAGE
    );

    // Opening for reads must not rewrite binding.json before an accepted publish.
    let before_publish_binding: Value =
        serde_json::from_slice(&fs::read(fixture.repo.join("omni-state/binding.json")).unwrap())
            .unwrap();
    assert!(
        before_publish_binding["repo"].get("volume").is_none(),
        "read-only open must not rewrite legacy v1 binding.json: {before_publish_binding}"
    );

    // Publishing after the reboot succeeds and upgrades binding.json with lasting volume + birth_ns.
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

    // Live mount is on `live_dev` (D3 != D1 and D3 != D2). Current list, current read, historical read on D1, search, and a new publish all succeed.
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
