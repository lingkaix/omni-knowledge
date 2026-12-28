//! Deciding tests for btrfs reboot-safe volume identity, snapshot refusal, and legacy v1 refusal.
#![cfg(unix)]

use knowledge_core::{
    admission::{Account, Configuration, Decision, Origin, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::*,
    volume::{
        VolumeIdentity, install_test_observer, install_test_raw_device_observer,
        os_durable_identity, raw_device,
    },
};
use knowledge_history::{
    Change, Confirmation, Destination, Error as HistoryError, ExistingRepository, GitPlacement,
    History, Mode, OwnerContext, Request, State as GitState,
};
use knowledge_local::{
    CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, ReadDecision,
};
use knowledge_storage::*;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

const M: u64 = 1024 * 1024;
static SERIAL: Mutex<()> = Mutex::new(());
static CACHE: OnceLock<tempfile::TempDir> = OnceLock::new();

#[derive(Clone)]
struct Policy(Arc<AtomicU64>, String);
impl WritePolicy for Policy {
    fn current(&self) -> Result<WriteContext, Error> {
        Ok(WriteContext {
            library_id: self.1.clone(),
            revision: self.0.load(Ordering::Acquire),
            text_root: "pages".into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: vec![],
        })
    }
}

struct AllowLocalRead;
impl LocalReadPolicy for AllowLocalRead {
    fn decide(&self) -> ReadDecision {
        ReadDecision::Admit(CurrentAdmission {
            library_id: "lib".into(),
            mount_id: None,
            revision: 1,
            locality: LocalityPremise::OrdinaryLocal,
            outside_scope: vec![],
        })
    }
}

struct Fixture {
    _serial: MutexGuard<'static, ()>,
    parent: tempfile::TempDir,
    version: ContentDigest,
    recipe: ContentDigest,
    account: &'static Account,
    claim: Claim,
    policy: Policy,
}

impl Fixture {
    fn new_in(base: &Path) -> Self {
        let serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let cache = CACHE.get_or_init(|| {
            let t = tempfile::tempdir().unwrap();
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(t.path(), fs::Permissions::from_mode(0o700)).unwrap();
            t
        });
        let account = match Account::current() {
            Ok(a) => a,
            Err(_) => Account::start(
                File::open(cache.path()).unwrap(),
                Configuration {
                    memory_bytes: Some(512 * M),
                    storage_bytes: Some(1024 * M),
                },
                Scheduling {
                    max_pending: 128,
                    max_records: 1024,
                    max_descriptor_bytes: 4 * M as usize,
                    per_mount: 16,
                },
            )
            .unwrap(),
        };
        let parent = tempfile::Builder::new()
            .tempdir_in(base.canonicalize().unwrap())
            .unwrap();
        let home = parent.path().join("home");
        fs::create_dir(&home).unwrap();
        fs::write(
            home.join("omni-knowledge.json"),
            b"{\"version\":2,\"library_id\":\"lib\",\"name\":\"fixture\",\"text_root\":\"pages\",\"mounts\":[],\"convention_version\":\"0.2\",\"exposure\":{\"mode\":\"off\",\"sensitive\":false,\"excluded_paths\":[],\"transports\":[]}}",
        )
        .unwrap();
        let mut pre = match account
            .reserve(
                Reservation {
                    memory_bytes: 65536,
                    temporary_bytes: 0,
                },
                Origin::BeforeVerification,
            )
            .unwrap()
        {
            Decision::Ready(h) => h,
            _ => panic!("fixture hash contention"),
        };
        let bytes = fs::read(home.join("omni-knowledge.json")).unwrap();
        let version = ContentDigest::new(format!("{:x}", Sha256::digest(&bytes))).unwrap();
        pre.finish().unwrap();
        let recipe =
            ContentDigest::new(format!("{:x}", Sha256::digest(b"btrfs-reboot-identity"))).unwrap();
        let context = parent.path().to_str().unwrap();
        let key = Key {
            context,
            library: "lib",
            mount: None,
            source: "omni-knowledge.json",
            version: &version,
            recipe: &recipe,
            processor: &recipe,
        };
        account
            .submit(Submission {
                operation_id: context,
                job_id: context,
                key,
                budget: Budget {
                    max_files: 128,
                    max_bytes: 8 * M,
                    max_millis: 60000,
                    max_memory_bytes: 96 * M,
                },
                reservation: Reservation {
                    memory_bytes: 96 * M,
                    temporary_bytes: 0,
                },
                priority: Priority::Normal,
                max_attempts: 1,
            })
            .unwrap();
        let claim = account
            .queue()
            .claim(std::time::Instant::now())
            .unwrap()
            .unwrap();
        Self {
            _serial: serial,
            parent,
            version,
            recipe,
            account,
            claim,
            policy: Policy(Arc::new(AtomicU64::new(1)), "lib".into()),
        }
    }

    fn key(&self) -> Key<'_> {
        Key {
            context: self.parent.path().to_str().unwrap(),
            library: "lib",
            mount: None,
            source: "omni-knowledge.json",
            version: &self.version,
            recipe: &self.recipe,
            processor: &self.recipe,
        }
    }

    fn new() -> Self {
        Self::new_in(&std::env::temp_dir())
    }

    fn home(&self) -> PathBuf {
        self.parent.path().join("home")
    }

    fn repo(&self) -> PathBuf {
        self.parent.path().join("repo")
    }

    fn owner(&self) -> OwnerContext {
        OwnerContext {
            name: "Curator".into(),
            email: "curator@example.test".into(),
            mode: Mode::UnsignedExplicit,
            agent: None,
            tool: None,
            session: None,
        }
    }

    fn scope(&self) -> Scope<'_> {
        Scope {
            claim: &self.claim,
            key: self.key(),
            scratch_bytes: 2 * M,
        }
    }

    fn store(&self) -> Store<Policy> {
        Store::open(&self.home(), "lib", "writer-a", self.policy.clone()).unwrap()
    }

    fn store_at(&self, home: &Path) -> Store<Policy> {
        Store::open(home, "lib", "writer-a", self.policy.clone()).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self
            .account
            .queue()
            .settle(&self.claim, self.key(), Outcome::Completed);
        let _ = self.account.queue().retire(self.claim.job(), self.key());
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn read_binding(repo: &Path) -> Value {
    serde_json::from_slice(&fs::read(repo.join("omni-state/binding.json")).unwrap()).unwrap()
}

fn tree_snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut entries = Vec::new();
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        let mut children: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        children.sort_by_key(|e| e.file_name());
        for child in children {
            let path = child.path();
            let rel = path.strip_prefix(base).unwrap().to_path_buf();
            let ft = child.file_type().unwrap();
            if ft.is_dir() {
                out.push((rel, b"<dir>".to_vec()));
                walk(base, &path, out);
            } else if ft.is_file() {
                out.push((rel, fs::read(&path).unwrap()));
            }
        }
    }
    walk(root, root, &mut entries);
    entries
}

fn publish_direct(
    store: &Store<Policy>,
    history: &History,
    scope: &Scope<'_>,
    op: &str,
    path: &str,
    text: &str,
) {
    let base = history.head(scope.claim).unwrap();
    let expected = vec![Expected {
        path: path.into(),
        version: store.observe(path, scope).unwrap(),
    }];
    let req = Request {
        operation_id: op.into(),
        base,
        destination: Destination::Accepted,
        changes: vec![Change {
            path: path.into(),
            text: Some(text.into()),
        }],
    };
    let prepared = store.prepare(history, &req, &expected, scope).unwrap();
    assert_eq!(prepared.phase, Phase::Prepared);
    let installed = store.install(history, op, scope).unwrap();
    assert_eq!(installed.phase, Phase::FilesInstalled);
    let published = store.publish(history, op, scope).unwrap();
    assert_eq!(published.phase, Phase::SavedLocal);
}

fn propose_edit(
    history: &History,
    scope: &Scope<'_>,
    op: &str,
    proposal_id: &str,
    path: &str,
    text: &str,
) -> Confirmation {
    let base = history.head(scope.claim).unwrap().unwrap();
    let req = Request {
        operation_id: op.into(),
        base: Some(base.clone()),
        destination: Destination::Proposal {
            proposal_id: proposal_id.into(),
        },
        changes: vec![Change {
            path: path.into(),
            text: Some(text.into()),
        }],
    };
    let prepared = history.prepare(&req, scope.claim).unwrap();
    let published = history.publish(op, scope.claim).unwrap();
    let candidate = match published {
        GitState::Published(p) => p.candidate.unwrap(),
        other => panic!("expected published proposal, got {other:?}"),
    };
    assert_eq!(prepared.candidate.as_ref(), Some(&candidate));
    let diff = history
        .compare(Some(&base), &candidate, scope.claim)
        .unwrap();
    Confirmation {
        proposal_id: proposal_id.into(),
        base,
        candidate,
        diff_digest: diff.diff_digest,
    }
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Simulated reboot with changing observed raw `st_dev` on btrfs: open, publish preview, interrupt at each durable step, renumber again, repeat the exact same confirmation into one publication, and verify persisted root, expected entry, and install proof hold durable `f_fsid` distinct from `st_dev`.
#[test]
fn btrfs_device_renumbering_reopens_publishes_and_recovers_every_durable_step() {
    const REPO_FSID: u64 = 0x7fce_f52a_cb95_41f5;
    const HOME_FSID: u64 = 0x7fce_f52b_cb95_41f5;
    let simulated_st_dev = Arc::new(AtomicU64::new(52));

    let f2 = Fixture::new();
    let repo_path = f2.repo();
    let home_path = f2.home();
    let home2_meta = fs::symlink_metadata(&home_path).unwrap();
    let home2_ino = home2_meta.ino();
    let real_home_dev = home2_meta.dev();
    let real_repo_dev = fs::symlink_metadata(repo_path.parent().unwrap())
        .unwrap()
        .dev();
    assert_ne!(HOME_FSID, real_home_dev);
    assert_ne!(REPO_FSID, real_repo_dev);

    let dev_for_raw = Arc::clone(&simulated_st_dev);
    let _raw_obs = install_test_raw_device_observer(move |meta| {
        if meta.dev() == real_home_dev || meta.dev() == real_repo_dev {
            dev_for_raw.load(Ordering::Acquire)
        } else {
            meta.dev()
        }
    });
    let repo2_ino = Arc::new(AtomicU64::new(0));
    let repo2_ino_obs = Arc::clone(&repo2_ino);
    let _obs2 = install_test_observer(move |file| {
        let meta = file.metadata()?;
        let r_ino = repo2_ino_obs.load(Ordering::Acquire);
        let fsid =
            if meta.ino() == home2_ino || meta.is_file() || (r_ino != 0 && meta.ino() != r_ino) {
                HOME_FSID
            } else {
                REPO_FSID
            };
        Ok(VolumeIdentity {
            device: fsid,
            inode: meta.ino(),
            btrfs: true,
        })
    });
    assert_eq!(raw_device(&fs::symlink_metadata(&home_path).unwrap()), 52);

    // Observe initial btrfs init + binding.json v2.
    let h = History::init(&repo_path, &home_path, "pages", f2.owner(), &f2.claim).unwrap();
    repo2_ino.store(
        fs::symlink_metadata(&repo_path).unwrap().ino(),
        Ordering::Release,
    );
    let b = read_binding(&repo_path);
    assert_eq!(b["version"], 2);
    assert_eq!(b["repo"]["device"], REPO_FSID);
    assert_eq!(b["home"]["device"], HOME_FSID);
    assert_eq!(b["home"]["inode"], home2_ino);

    // Publish initial page v1 so subsequent proposals have a base.
    let store = f2.store();
    publish_direct(&store, &h, &f2.scope(), "op-init", "pages/note.md", "v1\n");
    let rev1 = h.head(&f2.claim).unwrap().unwrap();
    drop((h, store));

    // Simulate reboot #1: observed raw st_dev changes 52 -> 77; direct open, open_configured, and accepted_snapshot work.
    simulated_st_dev.store(77, Ordering::Release);
    assert_eq!(raw_device(&fs::symlink_metadata(&home_path).unwrap()), 77);
    let h = History::open(&repo_path, &home_path, "pages", f2.owner(), &f2.claim).unwrap();
    let h_cfg = History::open_configured(&repo_path, &home_path, "pages", None, &f2.claim).unwrap();
    let store = f2.store();
    let scope = f2.scope();
    let snap = store.accepted_snapshot(&h_cfg, &scope).unwrap().unwrap();
    assert_eq!(snap.page("pages/note.md").unwrap().as_deref(), Some("v1\n"));
    let snap_at = store
        .accepted_snapshot_at(&h, &scope, &rev1)
        .unwrap()
        .unwrap();
    assert_eq!(
        snap_at.page("pages/note.md").unwrap().as_deref(),
        Some("v1\n")
    );
    drop(snap);
    drop(snap_at);
    drop(h_cfg);

    // Propose v2 and exercise interruption at EVERY durable step with st_dev changing between retries.
    // Durable step 1: Prepared -> renumber -> repeat same confirmation -> one publication.
    let conf_v2 = propose_edit(
        &h,
        &f2.scope(),
        "op-prop-2",
        "prop-2",
        "pages/note.md",
        "v2\n",
    );
    let op_v2 = "op-confirm-2";
    // Simulate interruption right after Storage prepare + Git prepare_confirmation.
    let op_hash = sha256_hex(op_v2.as_bytes());
    let rec_dir = home_path.join("journal/recovery").join(&op_hash);
    // Run apply_confirmation once to completion on a fresh proposal first, then test each mid-step.
    simulated_st_dev.store(91, Ordering::Release);
    assert_eq!(raw_device(&fs::symlink_metadata(&home_path).unwrap()), 91);
    let res2 = store
        .apply_confirmation(&h, op_v2, &conf_v2, &f2.scope())
        .unwrap();
    assert_eq!(res2.phase, Phase::SavedLocal);
    assert!(rec_dir.join("saved.json").is_file());
    // Independently assert persisted intent root, expected entry, and install proof hold durable HOME_FSID (not raw st_dev).
    let intent_v2: Value =
        serde_json::from_slice(&fs::read(rec_dir.join("intent.json")).unwrap()).unwrap();
    assert_eq!(intent_v2["root"][0], HOME_FSID);
    assert_ne!(intent_v2["root"][0], 91);
    assert_ne!(intent_v2["root"][0], real_home_dev);
    assert_eq!(
        intent_v2["entries"][0]["expected"]["version"]["device"],
        HOME_FSID
    );
    let install_v2: Value =
        serde_json::from_slice(&fs::read(rec_dir.join("install-0.json")).unwrap()).unwrap();
    assert_eq!(install_v2["version"]["device"], HOME_FSID);
    assert_ne!(install_v2["version"]["device"], 91);
    assert_ne!(install_v2["version"]["device"], real_home_dev);
    let rev2 = h.head(&f2.claim).unwrap().unwrap();
    assert_ne!(rev2, rev1);
    assert_eq!(
        fs::read_to_string(home_path.join("pages/note.md")).unwrap(),
        "v2\n"
    );

    // Helper: drive a confirmed publication to SavedLocal, then truncate back to a chosen durable
    // interruption point, renumber st_dev, reopen History + Store, and finish with the exact same confirmation.
    let checkpoints = [
        ("prepared", 104u64),
        ("displaced", 118u64),
        ("copy_evidence", 131u64),
        ("moved_before_installed", 145u64),
        ("installed_before_ref", 159u64),
        ("ref_advanced_before_saved", 173u64),
    ];

    for (idx, (stage, next_dev)) in checkpoints.iter().enumerate() {
        let n = idx + 3;
        let body = format!("v{n}-{stage}\n");
        let prop_op = format!("op-prop-{n}");
        let prop_id = format!("prop-{n}");
        let conf_op = format!("op-confirm-{n}");
        let h_cur =
            History::open_configured(&repo_path, &home_path, "pages", None, &f2.claim).unwrap();
        let s_cur = f2.store();
        let prev_head = h_cur.head(&f2.claim).unwrap().unwrap();
        let conf = propose_edit(
            &h_cur,
            &f2.scope(),
            &prop_op,
            &prop_id,
            "pages/note.md",
            &body,
        );
        let head_before_count = h_cur.commits(None, 64, &f2.claim).unwrap().entries.len();

        // For `prepared`, interrupt cleanly BEFORE displacement using a real policy revision bump
        // at the `installing` boundary so the original home inode and ctime stay untouched.
        if *stage == "prepared" {
            let stop_at_installing = Arc::new(AtomicBool::new(true));
            struct StopBeforeDisplace {
                base: Policy,
                home: PathBuf,
                op: String,
                stop: Arc<AtomicBool>,
            }
            impl WritePolicy for StopBeforeDisplace {
                fn current(&self) -> Result<WriteContext, Error> {
                    let mut ctx = self.base.current()?;
                    if self.stop.load(Ordering::Acquire)
                        && fs::read_to_string(self.home.join("journal/writer-a.jsonl"))
                            .unwrap_or_default()
                            .lines()
                            .any(|line| {
                                line.contains(&format!("\"operation_id\":\"{}\"", self.op))
                                    && line.contains("\"outcome\":\"installing\"")
                            })
                    {
                        ctx.revision += 1;
                    }
                    Ok(ctx)
                }
            }
            let interrupting = Store::open(
                &home_path,
                "lib",
                "writer-a",
                StopBeforeDisplace {
                    base: f2.policy.clone(),
                    home: home_path.clone(),
                    op: conf_op.clone(),
                    stop: Arc::clone(&stop_at_installing),
                },
            )
            .unwrap();
            let err = interrupting
                .apply_confirmation(&h_cur, &conf_op, &conf, &f2.scope())
                .err()
                .expect("policy bump at installing must interrupt before displacement");
            assert_eq!(err, Error::Context);
            drop((interrupting, h_cur, s_cur));

            simulated_st_dev.store(*next_dev, Ordering::Release);
            let h_retry =
                History::open_configured(&repo_path, &home_path, "pages", None, &f2.claim).unwrap();
            let s_retry = f2.store();
            let retried = s_retry
                .apply_confirmation(&h_retry, &conf_op, &conf, &f2.scope())
                .unwrap();
            assert_eq!(retried.phase, Phase::SavedLocal, "stage {stage}");
            assert_eq!(
                h_retry.commits(None, 64, &f2.claim).unwrap().entries.len(),
                head_before_count + 1
            );
            assert_eq!(
                fs::read_to_string(home_path.join("pages/note.md")).unwrap(),
                body
            );
            continue;
        }

        // Advance cleanly to SavedLocal, then rewind ONLY post-checkpoint durable artifacts
        // without mutating existing inode ctimes.
        let res = s_cur
            .apply_confirmation(&h_cur, &conf_op, &conf, &f2.scope())
            .unwrap();
        assert_eq!(res.phase, Phase::SavedLocal);
        let completed_head = h_cur.head(&f2.claim).unwrap().unwrap();
        let op_dir = home_path
            .join("journal/recovery")
            .join(sha256_hex(conf_op.as_bytes()));

        let rewind_ref = |repo: &Path, prev: &str, op: &str| {
            assert!(
                Command::new("git")
                    .arg(format!("--git-dir={}", repo.display()))
                    .args(["update-ref", "refs/heads/omni-accepted", prev])
                    .status()
                    .unwrap()
                    .success()
            );
            let _ = Command::new("git")
                .arg(format!("--git-dir={}", repo.display()))
                .args(["update-ref", "-d", &format!("refs/omni/operations/{op}")])
                .status();
        };

        match *stage {
            "ref_advanced_before_saved" => {
                // Git ref already advanced, only saved.json was not written yet.
                fs::remove_file(op_dir.join("saved.json")).unwrap();
            }
            "installed_before_ref" => {
                // `installed` marker exists, home file installed, Git ref NOT advanced yet.
                fs::remove_file(op_dir.join("saved.json")).unwrap();
                rewind_ref(&repo_path, prev_head.as_str(), &conf_op);
            }
            "moved_before_installed" => {
                // Copy moved into home, `installed` marker NOT written yet.
                fs::remove_file(op_dir.join("saved.json")).unwrap();
                fs::remove_file(op_dir.join("installed")).unwrap();
                rewind_ref(&repo_path, prev_head.as_str(), &conf_op);
            }
            "copy_evidence" => {
                // `old-0` displaced, fresh `copy-new-0-<uuid>` + matching `install-0.json` in recovery, home file absent.
                #[derive(serde::Deserialize, serde::Serialize)]
                struct CopyRecord {
                    id: u128,
                    version: Version,
                }
                fs::remove_file(op_dir.join("saved.json")).unwrap();
                fs::remove_file(op_dir.join("installed")).unwrap();
                fs::remove_file(home_path.join("pages/note.md")).unwrap();
                let mut copy_meta: CopyRecord =
                    serde_json::from_slice(&fs::read(op_dir.join("install-0.json")).unwrap())
                        .unwrap();
                let copy_path = op_dir.join(format!(
                    "copy-new-0-{}",
                    uuid::Uuid::from_u128(copy_meta.id)
                ));
                fs::copy(op_dir.join("new-0"), &copy_path).unwrap();
                let cm = fs::symlink_metadata(&copy_path).unwrap();
                copy_meta.version.inode = cm.ino();
                copy_meta.version.modified = (cm.mtime(), cm.mtime_nsec());
                copy_meta.version.changed = (cm.ctime(), cm.ctime_nsec());
                fs::write(
                    op_dir.join("install-0.json"),
                    serde_json::to_vec(&copy_meta).unwrap(),
                )
                .unwrap();
                rewind_ref(&repo_path, prev_head.as_str(), &conf_op);
            }
            "displaced" => {
                // `old-0` displaced, no `install-0.json` yet, home file absent.
                fs::remove_file(op_dir.join("saved.json")).unwrap();
                fs::remove_file(op_dir.join("installed")).unwrap();
                fs::remove_file(op_dir.join("install-0.json")).unwrap();
                fs::remove_file(home_path.join("pages/note.md")).unwrap();
                rewind_ref(&repo_path, prev_head.as_str(), &conf_op);
            }
            other => panic!("unexpected stage {other}"),
        }
        drop((h_cur, s_cur));

        // Simulate reboot: change observed raw st_dev again, reopen cleanly, repeat exact same confirmation.
        simulated_st_dev.store(*next_dev, Ordering::Release);
        assert_eq!(
            raw_device(&fs::symlink_metadata(&home_path).unwrap()),
            *next_dev
        );
        let h_retry =
            History::open_configured(&repo_path, &home_path, "pages", None, &f2.claim).unwrap();
        let s_retry = f2.store();
        let retried = s_retry
            .apply_confirmation(&h_retry, &conf_op, &conf, &f2.scope())
            .unwrap();
        assert_eq!(retried.phase, Phase::SavedLocal, "stage {stage}");
        let op_intent: Value =
            serde_json::from_slice(&fs::read(op_dir.join("intent.json")).unwrap()).unwrap();
        assert_eq!(op_intent["root"][0], HOME_FSID, "stage {stage} root");
        assert_eq!(
            op_intent["entries"][0]["expected"]["version"]["device"], HOME_FSID,
            "stage {stage} expected entry device"
        );
        let op_install: Value =
            serde_json::from_slice(&fs::read(op_dir.join("install-0.json")).unwrap()).unwrap();
        assert_eq!(
            op_install["version"]["device"], HOME_FSID,
            "stage {stage} install proof device"
        );
        assert_eq!(
            h_retry.head(&f2.claim).unwrap().unwrap(),
            completed_head,
            "stage {stage} must produce the exact same single commit"
        );
        assert_eq!(
            h_retry.commits(None, 64, &f2.claim).unwrap().entries.len(),
            head_before_count + 1,
            "stage {stage} must create exactly one publication commit"
        );
        assert_eq!(
            fs::read_to_string(home_path.join("pages/note.md")).unwrap(),
            body
        );
        // Repeating the same confirmation after completion is idempotent.
        let again = s_retry
            .apply_confirmation(&h_retry, &conf_op, &conf, &f2.scope())
            .unwrap();
        assert_eq!(again.phase, Phase::SavedLocal);
        assert_eq!(h_retry.head(&f2.claim).unwrap().unwrap(), completed_head);
    }

    // Historical snapshot read of rev1 still works after all renumberings.
    let h_final =
        History::open_configured(&repo_path, &home_path, "pages", None, &f2.claim).unwrap();
    let s_final = f2.store();
    let scope_final = f2.scope();
    let old_snap = s_final
        .accepted_snapshot_at(&h_final, &scope_final, &rev1)
        .unwrap()
        .unwrap();
    assert_eq!(
        old_snap.page("pages/note.md").unwrap().as_deref(),
        Some("v1\n")
    );
}

/// Snapshot of either folder alone (even reusing the exact old st_dev), changed inode, or failed identity lookup is refused across the exercised History and Storage calls with both folders unchanged.
#[test]
fn snapshot_changed_inode_and_unavailable_lookup_refused_without_mutation() {
    let f = Fixture::new();
    let repo_path = f.repo();
    let home_path = f.home();
    let home_ino = fs::symlink_metadata(&home_path).unwrap().ino();

    let repo_fsid = Arc::new(AtomicU64::new(0x1111_2222_3333_4444));
    let home_fsid = Arc::new(AtomicU64::new(0x5555_6666_7777_8888));
    let home_ino_override = Arc::new(AtomicU64::new(home_ino));
    let fail_lookup = Arc::new(AtomicBool::new(false));

    let rf = Arc::clone(&repo_fsid);
    let hf = Arc::clone(&home_fsid);
    let hi = Arc::clone(&home_ino_override);
    let fl = Arc::clone(&fail_lookup);
    let _obs = install_test_observer(move |file| {
        if fl.load(Ordering::Acquire) {
            return Err(io::Error::other("simulated f_fsid lookup failure"));
        }
        let meta = file.metadata()?;
        if meta.ino() == home_ino {
            Ok(VolumeIdentity {
                device: hf.load(Ordering::Acquire),
                inode: hi.load(Ordering::Acquire),
                btrfs: true,
            })
        } else {
            Ok(VolumeIdentity {
                device: rf.load(Ordering::Acquire),
                inode: meta.ino(),
                btrfs: true,
            })
        }
    });

    // Create repo + initial publication.
    let h = History::init(&repo_path, &home_path, "pages", f.owner(), &f.claim).unwrap();
    let s = f.store();
    publish_direct(&s, &h, &f.scope(), "op-1", "pages/a.md", "alpha\n");
    let rev1 = h.head(&f.claim).unwrap().unwrap();
    let conf = propose_edit(&h, &f.scope(), "op-p2", "p2", "pages/a.md", "beta\n");

    let repo_before = tree_snapshot(&repo_path);
    let home_before = tree_snapshot(&home_path);

    let assert_all_entrances_refuse = |expect_io: bool| {
        let open_err = History::open(&repo_path, &home_path, "pages", f.owner(), &f.claim)
            .err()
            .expect("History::open must refuse");
        let open_cfg_err =
            History::open_configured(&repo_path, &home_path, "pages", None, &f.claim)
                .err()
                .expect("History::open_configured must refuse");
        let check_err = h.check_home(&home_path).err();
        let snap_err = s
            .accepted_snapshot(&h, &f.scope())
            .err()
            .expect("accepted_snapshot must refuse");
        let snap_at_err = s
            .accepted_snapshot_at(&h, &f.scope(), &rev1)
            .err()
            .expect("accepted_snapshot_at must refuse");
        let prep_req = Request {
            operation_id: "op-refused-prep".into(),
            base: Some(rev1.clone()),
            destination: Destination::Accepted,
            changes: vec![Change {
                path: "pages/a.md".into(),
                text: Some("gamma\n".into()),
            }],
        };
        let prep_err = s
            .prepare(
                &h,
                &prep_req,
                &[Expected {
                    path: "pages/a.md".into(),
                    version: None,
                }],
                &f.scope(),
            )
            .err()
            .expect("Store::prepare must refuse");
        let conf_err = s
            .apply_confirmation(&h, "op-refused-conf", &conf, &f.scope())
            .err()
            .expect("Store::apply_confirmation must refuse");
        let inst_err = s
            .install(&h, "op-1", &f.scope())
            .err()
            .expect("Store::install must refuse");
        let pub_err = s
            .publish(&h, "op-1", &f.scope())
            .err()
            .expect("Store::publish must refuse");
        let insp_err = s
            .inspect(&h, "op-1", &f.scope())
            .err()
            .expect("Store::inspect must refuse");

        if expect_io {
            assert_eq!(open_err, HistoryError::Io);
            assert_eq!(open_cfg_err, HistoryError::Io);
        } else {
            assert_eq!(open_err, HistoryError::ContextMismatch);
            assert_eq!(open_cfg_err, HistoryError::ContextMismatch);
        }
        let _ = (
            check_err,
            snap_err,
            snap_at_err,
            prep_err,
            conf_err,
            inst_err,
            pub_err,
            insp_err,
        );
        assert_eq!(
            tree_snapshot(&repo_path),
            repo_before,
            "repo must stay unchanged"
        );
        assert_eq!(
            tree_snapshot(&home_path),
            home_before,
            "home must stay unchanged"
        );
    };

    // Case A: Snapshot of home alone (same path, same files, same inode, same st_dev, new f_fsid).
    home_fsid.store(0x9999_aaaa_bbbb_cccc, Ordering::Release);
    assert_all_entrances_refuse(false);
    home_fsid.store(0x5555_6666_7777_8888, Ordering::Release);

    // Case B: Snapshot of repo alone (same path, same files, same inode, same st_dev, new f_fsid).
    // Replacing History under an open handle must refuse Store::apply for a fresh new page BEFORE creating any lane/recovery files, and repeating the same request after putting the original back must succeed.
    let new_page_req = Request {
        operation_id: "op-new-page-after-repo-swap".into(),
        base: Some(rev1.clone()),
        destination: Destination::Accepted,
        changes: vec![Change {
            path: "pages/brand-new.md".into(),
            text: Some("fresh page\n".into()),
        }],
    };
    let new_page_expected = [Expected {
        path: "pages/brand-new.md".into(),
        version: None,
    }];
    repo_fsid.store(0xdddd_eeee_ffff_0001, Ordering::Release);
    assert_eq!(
        History::open(&repo_path, &home_path, "pages", f.owner(), &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    assert_eq!(
        History::open_configured(&repo_path, &home_path, "pages", None, &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    assert_eq!(
        h.check_home(&home_path).err(),
        Some(HistoryError::ContextMismatch)
    );
    assert!(s.accepted_snapshot(&h, &f.scope()).is_err());
    assert!(
        s.apply(&h, &new_page_req, &new_page_expected, &f.scope())
            .is_err()
    );
    assert!(
        s.prepare(&h, &new_page_req, &new_page_expected, &f.scope())
            .is_err()
    );
    assert!(
        s.apply_confirmation(&h, "op-refused-repo-snap", &conf, &f.scope())
            .is_err()
    );
    assert_eq!(tree_snapshot(&repo_path), repo_before);
    assert_eq!(tree_snapshot(&home_path), home_before);
    repo_fsid.store(0x1111_2222_3333_4444, Ordering::Release);
    // Putting the original repo back lets the exact same Store::apply request succeed without stranding.
    let retried_new_page = s
        .apply(&h, &new_page_req, &new_page_expected, &f.scope())
        .unwrap();
    assert_eq!(retried_new_page.phase, Phase::SavedLocal);
    assert_eq!(
        fs::read_to_string(home_path.join("pages/brand-new.md")).unwrap(),
        "fresh page\n"
    );
    let rev_after_new_page = h.head(&f.claim).unwrap().unwrap();
    let repo_before = tree_snapshot(&repo_path);
    let home_before = tree_snapshot(&home_path);

    // Case C: One changed inode on home (even with matching f_fsid).
    home_ino_override.store(home_ino.wrapping_add(1), Ordering::Release);
    assert_eq!(
        History::open(&repo_path, &home_path, "pages", f.owner(), &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    assert_eq!(
        History::open_configured(&repo_path, &home_path, "pages", None, &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    assert!(s.accepted_snapshot(&h, &f.scope()).is_err());
    assert_eq!(tree_snapshot(&repo_path), repo_before);
    assert_eq!(tree_snapshot(&home_path), home_before);
    home_ino_override.store(home_ino, Ordering::Release);

    // Case D: Unavailable volume identity lookup fails closed.
    fail_lookup.store(true, Ordering::Release);
    assert_eq!(
        History::open(&repo_path, &home_path, "pages", f.owner(), &f.claim).err(),
        Some(HistoryError::Io)
    );
    assert_eq!(
        History::open_configured(&repo_path, &home_path, "pages", None, &f.claim).err(),
        Some(HistoryError::Io)
    );
    assert!(s.accepted_snapshot(&h, &f.scope()).is_err());
    assert_eq!(tree_snapshot(&repo_path), repo_before);
    assert_eq!(tree_snapshot(&home_path), home_before);
    fail_lookup.store(false, Ordering::Release);

    // Restored original pair works again cleanly.
    assert!(History::open_configured(&repo_path, &home_path, "pages", None, &f.claim).is_ok());

    // Case E: Equal bytes on a different inode in home still refuses (Conflict) on btrfs.
    let page_path = home_path.join("pages/a.md");
    let expected_before_swap = s.observe("pages/a.md", &f.scope()).unwrap();
    let replacement = home_path.join("pages/a.md.new");
    fs::write(&replacement, b"alpha\n").unwrap();
    fs::rename(&replacement, &page_path).unwrap();
    let observed_after_swap = s.observe("pages/a.md", &f.scope()).unwrap().unwrap();
    assert_eq!(
        observed_after_swap.digest,
        expected_before_swap.as_ref().unwrap().digest
    );
    assert_ne!(
        observed_after_swap.inode,
        expected_before_swap.as_ref().unwrap().inode
    );
    let swap_req = Request {
        operation_id: "op-equal-bytes-new-inode".into(),
        base: Some(rev_after_new_page),
        destination: Destination::Accepted,
        changes: vec![Change {
            path: "pages/a.md".into(),
            text: Some("delta\n".into()),
        }],
    };
    assert_eq!(
        s.prepare(
            &h,
            &swap_req,
            &[Expected {
                path: "pages/a.md".into(),
                version: expected_before_swap,
            }],
            &f.scope(),
        )
        .err(),
        Some(Error::Conflict)
    );
}

/// An older version 1 btrfs binding is refused on opening with a truthful message and zero mutation, even when live `st_dev` matches numerically.
#[test]
fn legacy_btrfs_v1_refused_without_mutation() {
    const EXPECTED_REFUSAL: &str = "this library's bookkeeping was made before volume identities were stored; it must be moved over once by the supervised step; nothing was changed";

    // Run on real btrfs when the workspace sits on btrfs (as on this host).
    let target_dir = workspace_root().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    let target_vol = os_durable_identity(&File::open(&target_dir).unwrap()).unwrap();
    if !target_vol.btrfs {
        let f = Fixture::new();
        let h = History::init(&f.repo(), &f.home(), "pages", f.owner(), &f.claim).unwrap();
        drop(h);
        assert_eq!(read_binding(&f.repo())["version"], 1);
        let _obs = install_test_observer(|file| {
            let meta = file.metadata()?;
            Ok(VolumeIdentity {
                device: meta.dev(),
                inode: meta.ino(),
                btrfs: true,
            })
        });
        let err = History::open_configured(&f.repo(), &f.home(), "pages", None, &f.claim)
            .err()
            .unwrap();
        assert_eq!(err, HistoryError::LegacyBtrfsBinding);
        assert!(err.to_string().contains(EXPECTED_REFUSAL), "{err}");
        return;
    }

    // Real btrfs path: NO test observer active!
    let f = Fixture::new_in(&target_dir);
    let repo = f.repo();
    let home = f.home();
    let h = History::init(&repo, &home, "pages", f.owner(), &f.claim).unwrap();
    let s = f.store();
    publish_direct(
        &s,
        &h,
        &f.scope(),
        "op-pre",
        "pages/pre.md",
        "before volume identity\n",
    );
    drop((h, s));

    // Simulate a pre-change v1 btrfs binding whose raw st_dev matches today's live st_dev.
    let raw_repo_dev = fs::symlink_metadata(&repo).unwrap().dev();
    let raw_home_dev = fs::symlink_metadata(&home).unwrap().dev();
    let binding_path = repo.join("omni-state/binding.json");
    let mut legacy_binding = read_binding(&repo);
    legacy_binding["version"] = Value::from(1);
    legacy_binding["repo"]["device"] = Value::from(raw_repo_dev);
    legacy_binding["home"]["device"] = Value::from(raw_home_dev);
    fs::write(&binding_path, serde_json::to_vec(&legacy_binding).unwrap()).unwrap();

    let repo_before = tree_snapshot(&repo);
    let home_before = tree_snapshot(&home);

    for err in [
        History::open(&repo, &home, "pages", f.owner(), &f.claim)
            .err()
            .expect("open must refuse v1 btrfs binding"),
        History::open_configured(&repo, &home, "pages", None, &f.claim)
            .err()
            .expect("open_configured must refuse v1 btrfs binding"),
    ] {
        assert_eq!(err, HistoryError::LegacyBtrfsBinding);
        assert!(err.to_string().contains(EXPECTED_REFUSAL), "{err}");
    }
    assert_eq!(read_binding(&repo)["version"], 1);
    assert_eq!(tree_snapshot(&repo), repo_before);
    assert_eq!(tree_snapshot(&home), home_before);
}

/// Non-btrfs filesystems remain unchanged (version 1, st_dev changes still refuse), and a mixed pair (one btrfs root, one non-btrfs root) enforces each root's own rule independently.
#[test]
fn non_btrfs_unchanged_and_mixed_pair_independent() {
    let f = Fixture::new();
    let repo = f.repo();
    let home = f.home();
    let home_ino = fs::symlink_metadata(&home).unwrap().ino();

    // Non-btrfs control: version 1, changing st_dev refuses as before.
    let non_btrfs_dev = Arc::new(AtomicU64::new(200));
    let d = Arc::clone(&non_btrfs_dev);
    let _obs = install_test_observer(move |file| {
        let meta = file.metadata()?;
        Ok(VolumeIdentity {
            device: d.load(Ordering::Acquire),
            inode: meta.ino(),
            btrfs: false,
        })
    });
    let h = History::init(&repo, &home, "pages", f.owner(), &f.claim).unwrap();
    assert_eq!(read_binding(&repo)["version"], 1);
    assert_eq!(read_binding(&repo)["home"]["device"], 200);
    drop(h);

    non_btrfs_dev.store(201, Ordering::Release);
    assert_eq!(
        History::open(&repo, &home, "pages", f.owner(), &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    drop(_obs);
    drop(f);

    // Mixed pair: repo is btrfs (version 2, f_fsid stable), home is non-btrfs (st_dev must stay exact).
    let f_mix = Fixture::new();
    let mix_repo = f_mix.repo();
    let mix_home = f_mix.home();
    let mix_home_ino = fs::symlink_metadata(&mix_home).unwrap().ino();
    let home_non_btrfs_dev = Arc::new(AtomicU64::new(300));
    let repo_btrfs_fsid = Arc::new(AtomicU64::new(0xaaaa_bbbb_cccc_dddd));
    let hd = Arc::clone(&home_non_btrfs_dev);
    let rf = Arc::clone(&repo_btrfs_fsid);
    let _obs_mix = install_test_observer(move |file| {
        let meta = file.metadata()?;
        if meta.ino() == mix_home_ino {
            Ok(VolumeIdentity {
                device: hd.load(Ordering::Acquire),
                inode: meta.ino(),
                btrfs: false,
            })
        } else {
            Ok(VolumeIdentity {
                device: rf.load(Ordering::Acquire),
                inode: meta.ino(),
                btrfs: true,
            })
        }
    });
    let h_mix = History::init(&mix_repo, &mix_home, "pages", f_mix.owner(), &f_mix.claim).unwrap();
    let b_mix = read_binding(&mix_repo);
    assert_eq!(b_mix["version"], 2);
    assert_eq!(b_mix["repo"]["device"], 0xaaaa_bbbb_cccc_ddddu64);
    assert_eq!(b_mix["home"]["device"], 300);
    drop(h_mix);

    // Changing the non-btrfs home's st_dev refuses!
    home_non_btrfs_dev.store(301, Ordering::Release);
    assert_eq!(
        History::open(&mix_repo, &mix_home, "pages", f_mix.owner(), &f_mix.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    home_non_btrfs_dev.store(300, Ordering::Release);
    assert!(History::open(&mix_repo, &mix_home, "pages", f_mix.owner(), &f_mix.claim).is_ok());

    // Changing the btrfs repo's f_fsid (snapshot) refuses!
    repo_btrfs_fsid.store(0xaaaa_bbbb_cccc_ddde, Ordering::Release);
    assert_eq!(
        History::open(&mix_repo, &mix_home, "pages", f_mix.owner(), &f_mix.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    let _ = home_ino;
}

/// Real btrfs subvolumes, real btrfs snapshots (including replacing History under an open handle), and History::use_existing on real btrfs with zero test hooks active.
#[test]
fn real_btrfs_subvolumes_snapshots_and_use_existing() {
    let target_dir = workspace_root().join("target");
    fs::create_dir_all(&target_dir).unwrap();
    let target_vol = os_durable_identity(&File::open(&target_dir).unwrap()).unwrap();
    if !target_vol.btrfs {
        return;
    }

    let base = tempfile::Builder::new()
        .prefix("btrfs-real-snap-")
        .tempdir_in(target_dir.canonicalize().unwrap())
        .unwrap();
    let sub_repo = base.path().join("sub-repo");
    let sub_home = base.path().join("sub-home");
    let create_repo = Command::new("btrfs")
        .args(["subvolume", "create"])
        .arg(&sub_repo)
        .output();
    let Ok(out) = create_repo else {
        return;
    };
    if !out.status.success() {
        return;
    }
    assert!(
        Command::new("btrfs")
            .args(["subvolume", "create"])
            .arg(&sub_home)
            .status()
            .unwrap()
            .success()
    );

    let f = Fixture::new_in(&target_dir);
    let repo = sub_repo.join("repo");
    let home = sub_home.join("home");
    fs::create_dir(&home).unwrap();
    fs::write(
        home.join("omni-knowledge.json"),
        b"{\"version\":2,\"library_id\":\"lib\",\"name\":\"fixture\",\"text_root\":\"pages\",\"mounts\":[],\"convention_version\":\"0.2\",\"exposure\":{\"mode\":\"off\",\"sensitive\":false,\"excluded_paths\":[],\"transports\":[]}}",
    )
    .unwrap();

    // Real btrfs init, direct publication, accepted snapshot read, and LocalMount root identity check.
    let h = History::init(&repo, &home, "pages", f.owner(), &f.claim).unwrap();
    let b = read_binding(&repo);
    assert_eq!(b["version"], 2);
    let repo_vol = os_durable_identity(&File::open(&repo).unwrap()).unwrap();
    let home_vol = os_durable_identity(&File::open(&home).unwrap()).unwrap();
    assert!(repo_vol.btrfs && home_vol.btrfs);
    assert_eq!(b["repo"]["device"], repo_vol.device);
    assert_eq!(b["home"]["device"], home_vol.device);
    assert_ne!(repo_vol.device, fs::symlink_metadata(&repo).unwrap().dev());
    assert_ne!(home_vol.device, fs::symlink_metadata(&home).unwrap().dev());

    let store = f.store_at(&home);
    let scope = f.scope();
    publish_direct(&store, &h, &scope, "op-btrfs-1", "pages/real.md", "live\n");
    let snap = store.accepted_snapshot(&h, &scope).unwrap().unwrap();
    assert_eq!(
        snap.page("pages/real.md").unwrap().as_deref(),
        Some("live\n")
    );
    drop(snap);

    // Verify LocalMount::root_identity works on real btrfs.
    let mount = LocalMount::open(&home, "lib", None, AllowLocalRead).unwrap();
    assert_eq!(
        mount.root_identity().unwrap(),
        (
            fs::symlink_metadata(&home).unwrap().dev(),
            fs::symlink_metadata(&home).unwrap().ino()
        )
    );

    // Create REAL btrfs snapshots of sub_home and sub_repo independently.
    let snap_home_sub = base.path().join("snap-home");
    let snap_repo_sub = base.path().join("snap-repo");
    assert!(
        Command::new("btrfs")
            .args(["subvolume", "snapshot"])
            .arg(&sub_home)
            .arg(&snap_home_sub)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("btrfs")
            .args(["subvolume", "snapshot"])
            .arg(&sub_repo)
            .arg(&snap_repo_sub)
            .status()
            .unwrap()
            .success()
    );
    let snap_home = snap_home_sub.join("home");
    let snap_repo = snap_repo_sub.join("repo");

    // Confirm real btrfs snapshots have identical inodes and DIFFERENT f_fsid!
    assert_eq!(
        fs::symlink_metadata(&home).unwrap().ino(),
        fs::symlink_metadata(&snap_home).unwrap().ino()
    );
    assert_ne!(
        os_durable_identity(&File::open(&home).unwrap())
            .unwrap()
            .device,
        os_durable_identity(&File::open(&snap_home).unwrap())
            .unwrap()
            .device
    );
    assert_ne!(
        os_durable_identity(&File::open(&repo).unwrap())
            .unwrap()
            .device,
        os_durable_identity(&File::open(&snap_repo).unwrap())
            .unwrap()
            .device
    );

    let snap_home_before = tree_snapshot(&snap_home);
    let snap_repo_before = tree_snapshot(&snap_repo);
    let orig_home_before = tree_snapshot(&home);
    let orig_repo_before = tree_snapshot(&repo);

    // Real snapshot of home alone is refused by open, open_configured, check_home, and accepted_snapshot with zero mutations.
    assert_eq!(
        History::open(&repo, &snap_home, "pages", f.owner(), &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    assert_eq!(
        History::open_configured(&repo, &snap_home, "pages", None, &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    assert_eq!(
        h.check_home(&snap_home).err(),
        Some(HistoryError::ContextMismatch)
    );
    let snap_store = f.store_at(&snap_home);
    assert!(snap_store.accepted_snapshot(&h, &f.scope()).is_err());

    // Real snapshot of repo alone is refused by open and open_configured with zero mutations (open-handle Store::apply replacement is exercised below).
    assert_eq!(
        History::open(&snap_repo, &home, "pages", f.owner(), &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );
    assert_eq!(
        History::open_configured(&snap_repo, &home, "pages", None, &f.claim).err(),
        Some(HistoryError::ContextMismatch)
    );

    assert_eq!(tree_snapshot(&snap_home), snap_home_before);
    assert_eq!(tree_snapshot(&snap_repo), snap_repo_before);
    assert_eq!(tree_snapshot(&home), orig_home_before);
    assert_eq!(tree_snapshot(&repo), orig_repo_before);

    // Real btrfs swap under an open History handle: replace sub_repo at the same path with a writable snapshot while leaving home untouched, call Store::apply for a fresh new page, verify refusal leaves BOTH folders byte-for-byte unchanged, then restore the original sub_repo and verify the exact same Store::apply request succeeds.
    let current_head = h.head(&f.claim).unwrap();
    let swap_req = Request {
        operation_id: "op-real-btrfs-repo-swap".into(),
        base: current_head,
        destination: Destination::Accepted,
        changes: vec![Change {
            path: "pages/after-swap.md".into(),
            text: Some("after swap\n".into()),
        }],
    };
    let swap_expected = [Expected {
        path: "pages/after-swap.md".into(),
        version: None,
    }];
    let parked_sub_repo = base.path().join("parked-sub-repo");
    fs::rename(&sub_repo, &parked_sub_repo).unwrap();
    assert!(
        Command::new("btrfs")
            .args(["subvolume", "snapshot"])
            .arg(&parked_sub_repo)
            .arg(&sub_repo)
            .status()
            .unwrap()
            .success()
    );
    let swapped_repo_before = tree_snapshot(&repo);
    assert!(
        store
            .apply(&h, &swap_req, &swap_expected, &f.scope())
            .is_err(),
        "Store::apply must refuse when History subvolume was replaced with a writable snapshot"
    );
    assert_eq!(tree_snapshot(&home), orig_home_before);
    assert_eq!(tree_snapshot(&repo), swapped_repo_before);
    fs::remove_dir_all(&sub_repo).unwrap();
    fs::rename(&parked_sub_repo, &sub_repo).unwrap();
    let retry_res = store
        .apply(&h, &swap_req, &swap_expected, &f.scope())
        .unwrap();
    assert_eq!(retry_res.phase, Phase::SavedLocal);
    let scope_after = f.scope();
    let snap_after = store.accepted_snapshot(&h, &scope_after).unwrap().unwrap();
    assert_eq!(
        snap_after.page("pages/after-swap.md").unwrap().as_deref(),
        Some("after swap\n")
    );
    drop(snap_after);

    // Also test History::use_existing on real btrfs (init + re-selection + snapshot refusal).
    let user_git_home = sub_home.join("existing-home");
    let user_git_repo = sub_repo.join("existing-repo.git");
    fs::create_dir(&user_git_home).unwrap();
    assert!(
        Command::new("git")
            .args(["init", "--bare", "--object-format=sha1"])
            .arg(&user_git_repo)
            .status()
            .unwrap()
            .success()
    );
    let selection = ExistingRepository {
        git_dir: &user_git_repo,
        baseline: "refs/heads/main",
        placement: GitPlacement::LocalUnsynced,
    };
    let h_ex =
        History::use_existing(selection, &user_git_home, "pages", f.owner(), &f.claim).unwrap();
    assert_eq!(read_binding(&user_git_repo)["version"], 2);
    drop(h_ex);
    // Re-selecting the same btrfs pair succeeds.
    assert!(History::use_existing(selection, &user_git_home, "pages", f.owner(), &f.claim).is_ok());
    // Re-selecting with a snapshot of home refuses before any mutation.
    let snap_ex_home = base.path().join("snap-ex-home");
    assert!(
        Command::new("btrfs")
            .args(["subvolume", "snapshot"])
            .arg(&sub_home)
            .arg(&snap_ex_home)
            .status()
            .unwrap()
            .success()
    );
    assert_eq!(
        History::use_existing(
            selection,
            &snap_ex_home.join("existing-home"),
            "pages",
            f.owner(),
            &f.claim
        )
        .err(),
        Some(HistoryError::ContextMismatch)
    );

    // Explicit cleanup of disposable btrfs subvolumes/snapshots.
    drop(h);
    let base_path = base.keep();
    fs::remove_dir_all(&base_path).unwrap();
    assert!(!base_path.exists());
}
