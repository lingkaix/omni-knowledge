//! Builder functional checks against actual native files/Git and the actual shared account.
use knowledge_core::{
    admission::{Account, Configuration, Decision, Origin, Scheduling},
    backend::{Availability, Budget, Unavailable},
    data::ContentDigest,
    jobs::*,
};
use knowledge_history::{
    Change, Confirmation, Destination, History, Mode, Oid, OwnerContext, Prepared, Request,
    State as GitState,
};
use knowledge_storage::*;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};
const M: u64 = 1024 * 1024;
/// Serialize only fixture ownership of this process-global account; explicit race cases remain real races.
static SERIAL: Mutex<()> = Mutex::new(());
/// Keep the selected actual cache directory alive as long as the process-owned descriptor.
static CACHE: OnceLock<tempfile::TempDir> = OnceLock::new();
/// Fresh current native fixture owner; no manifest/wire data is interpreted as permission.
#[derive(Clone)]
struct Policy(Arc<AtomicU64>, String);
impl WritePolicy for Policy {
    /// Return the explicitly admitted fixture root context with a live revision.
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
/// Native fixture policy that revokes at the actual durable installing boundary.
struct InstallingPolicy<'a> {
    /// Current fixture approval before the installing record exists.
    context: WriteContext,
    /// Actual fixture home, inspected rather than an invented phase counter.
    home: std::path::PathBuf,
    /// The exact running worker, whose cancellation does not settle its resources.
    claim: &'a Claim,
    /// Exact admitted key.
    key: Key<'a>,
    /// Select exclusion revocation, cancellation, or an actual new child-root boundary.
    action: u8,
}
impl WritePolicy for InstallingPolicy<'_> {
    /// Change current admission only after actual journal I/O and before displacement.
    fn current(&self) -> Result<WriteContext, Error> {
        let mut context = self.context.clone();
        if fs::read_to_string(self.home.join("journal/writer-a.jsonl"))
            .unwrap_or_default()
            .contains("\"outcome\":\"installing\"")
        {
            match self.action {
                0 => {
                    context.revision += 1;
                    context.outside_scope.push("pages/a.md".into());
                }
                1 => {
                    self.claim
                        .owner()
                        .cancel(self.claim.job(), self.key)
                        .unwrap();
                }
                _ => {
                    fs::write(
                        self.home.join("pages/omni-knowledge.json"),
                        b"new child boundary\n",
                    )
                    .unwrap();
                }
            }
        }
        Ok(context)
    }
}
/// Mutable actual native fixture policy, not portable metadata authority.
#[derive(Clone)]
struct MutablePolicy(Arc<Mutex<WriteContext>>);
impl WritePolicy for MutablePolicy {
    /// Read current fixture approval; changing this value revokes the previous selection.
    fn current(&self) -> Result<WriteContext, Error> {
        Ok(self.0.lock().unwrap().clone())
    }
}
/// Own the exact temporary home/repository and actual unsettled process claim through all children/I/O.
struct Fixture {
    /// Lifetime fixture serialization guard, not production scheduling.
    _serial: MutexGuard<'static, ()>,
    /// Temporary parent retained until all Git/file work settles.
    parent: tempfile::TempDir,
    /// Verified actual marker digest for this execution key.
    version: ContentDigest,
    /// Actual fixed builder recipe bytes hashed, not a fake original digest.
    recipe: ContentDigest,
    /// Process account, never a fixture-created second pool.
    account: &'static Account,
    /// Exact current execution capability.
    claim: Claim,
    /// Current native policy provider.
    policy: Policy,
}
impl Fixture {
    /// Bind actual disposable files, reserve before hashing and claim through the one process account.
    fn new() -> Self {
        Self::with_library_id("lib")
    }
    /// Provide the UUID-backed library identity required by the published OKF profile.
    fn with_library_id(library_id: &str) -> Self {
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
            .tempdir_in(std::env::temp_dir().canonicalize().unwrap())
            .unwrap();
        fs::create_dir(parent.path().join("home")).unwrap();
        fs::write(parent.path().join("home/omni-knowledge.json"),b"{\"version\":2,\"library_id\":\"lib\",\"name\":\"fixture\",\"text_root\":\"pages\",\"mounts\":[],\"convention_version\":\"0.2\",\"exposure\":{\"mode\":\"off\",\"sensitive\":false,\"excluded_paths\":[],\"transports\":[]}}").unwrap();
        if library_id != "lib" {
            let marker = parent.path().join("home/omni-knowledge.json");
            let original = fs::read_to_string(&marker).unwrap();
            fs::write(
                marker,
                original.replace("\"lib\"", &format!("\"{library_id}\"")),
            )
            .unwrap();
        }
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
        let bytes = fs::read(parent.path().join("home/omni-knowledge.json")).unwrap();
        let version = ContentDigest::new(format!("{:x}", Sha256::digest(&bytes))).unwrap();
        drop(bytes);
        pre.finish().unwrap();
        let recipe = ContentDigest::new(format!(
            "{:x}",
            Sha256::digest(b"native storage builder functional gate")
        ))
        .unwrap();
        let context = parent.path().to_str().unwrap();
        let key = Key {
            context,
            library: library_id,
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
            policy: Policy(Arc::new(AtomicU64::new(0)), library_id.into()),
        }
    }
    /// Borrow exact existing key facts without a new digest/permission constructor.
    fn key(&self) -> Key<'_> {
        Key {
            context: self.parent.path().to_str().unwrap(),
            library: &self.policy.1,
            mount: None,
            source: "omni-knowledge.json",
            version: &self.version,
            recipe: &self.recipe,
            processor: &self.recipe,
        }
    }
    /// Lend explicit filesystem scratch from the existing admission claim.
    fn scope(&self) -> Scope<'_> {
        Scope {
            claim: &self.claim,
            key: self.key(),
            scratch_bytes: 16 * M,
        }
    }
    /// Select actual native current home.
    fn home(&self) -> std::path::PathBuf {
        self.parent.path().join("home")
    }
    /// Open the real selected store without any fake filesystem implementation.
    fn store(&self) -> Store<Policy> {
        Store::open(
            &self.home(),
            &self.policy.1,
            "writer-a",
            self.policy.clone(),
        )
        .unwrap()
    }
    /// Create a real external bare repository under explicit unsigned fixture context.
    fn history(&self) -> History {
        History::init(
            &self.parent.path().join("repo"),
            &self.home(),
            "pages",
            OwnerContext {
                name: "Fixture Owner".into(),
                email: "fixture@example.invalid".into(),
                agent: None,
                tool: None,
                session: None,
                mode: Mode::UnsignedExplicit,
            },
            &self.claim,
        )
        .unwrap()
    }
    /// Reopen the same actual History binding with explicit fixture agent or curator attribution.
    fn reopen_history(&self, agent: bool) -> History {
        History::open(
            &self.parent.path().join("repo"),
            &self.home(),
            "pages",
            OwnerContext {
                name: "Fixture Owner".into(),
                email: "fixture@example.invalid".into(),
                agent: agent.then(|| "Fixture Agent".into()),
                tool: agent.then(|| "propose".into()),
                session: agent.then(|| "fixture-session".into()),
                mode: Mode::UnsignedExplicit,
            },
            &self.claim,
        )
        .unwrap()
    }
    /// Reserve actual pre-verification work without a fabricated original digest/job key.
    fn preflight_holding(&self) -> knowledge_core::admission::Holding {
        match self
            .account
            .reserve(
                Reservation {
                    memory_bytes: 16 * M,
                    temporary_bytes: 0,
                },
                Origin::BeforeVerification,
            )
            .unwrap()
        {
            Decision::Ready(h) => h,
            _ => panic!("fixture preflight contention"),
        }
    }
}
impl Drop for Fixture {
    /// All test Git calls collect exact children synchronously; return scratch and settle before cleanup.
    fn drop(&mut self) {
        let _ = self
            .account
            .queue()
            .settle(&self.claim, self.key(), Outcome::Completed);
        let _ = self.account.queue().retire(self.claim.job(), self.key());
    }
}
/// Build a selected real Git delta without a proposal/authority shortcut.
fn request(
    id: &str,
    base: Option<knowledge_history::Oid>,
    values: &[(&str, Option<&str>)],
) -> Request {
    Request {
        operation_id: id.into(),
        base,
        destination: Destination::Accepted,
        changes: values
            .iter()
            .map(|(p, t)| Change {
                path: (*p).into(),
                text: t.map(str::to_owned),
            })
            .collect(),
    }
}

/// Save normal owner text through Storage to establish the real accepted base and file witnesses.
fn save_confirmed_merge_fixture_base(f: &Fixture, history: &History) -> Oid {
    let req = request(
        "confirmed-merge-base",
        None,
        &[
            ("pages/a.md", Some("base a\n")),
            ("pages/b.md", Some("base b\n")),
        ],
    );
    let expected = [
        Expected {
            path: "pages/a.md".into(),
            version: None,
        },
        Expected {
            path: "pages/b.md".into(),
            version: None,
        },
    ];
    let saved = f
        .store()
        .apply(history, &req, &expected, &f.scope())
        .unwrap();
    assert_eq!(saved.phase, Phase::SavedLocal);
    saved.prepared.unwrap().candidate.unwrap()
}

/// Submit a real agent proposal and use History's complete patch to bind the selected tuple.
fn draft_confirmation(
    f: &Fixture,
    curator: &History,
    proposal_id: &str,
    base: &Oid,
    values: &[(&str, Option<&str>)],
) -> Confirmation {
    let agent = f.reopen_history(true);
    let mut proposal = request(&format!("draft-{proposal_id}"), Some(base.clone()), values);
    proposal.destination = Destination::Proposal {
        proposal_id: proposal_id.into(),
    };
    let prepared = agent.prepare(&proposal, &f.claim).unwrap();
    assert_eq!(
        agent.publish(&proposal.operation_id, &f.claim).unwrap(),
        GitState::Published(prepared.clone())
    );
    assert_eq!(curator.head(&f.claim).unwrap().as_ref(), Some(base));
    let inspected = curator.proposal_diff(proposal_id, &f.claim).unwrap();
    assert_eq!(inspected.expected_base.as_ref(), Some(base));
    assert_eq!(
        Some(&inspected.proposal.candidate),
        prepared.candidate.as_ref()
    );
    assert_eq!(
        inspected.proposal.commit.attribution.agent.as_deref(),
        Some("Fixture Agent")
    );
    Confirmation {
        proposal_id: proposal_id.into(),
        base: base.clone(),
        candidate: inspected.proposal.candidate,
        diff_digest: inspected.comparison.diff_digest,
    }
}

/// U5 A4 saves the same prepared integration with exact parents, bytes, journal proof and safe redelivery.
#[test]
fn confirmed_integration_saves_exact_commit_and_reopens_without_replay() {
    let f = Fixture::new();
    let history = f.history();
    let base = save_confirmed_merge_fixture_base(&f, &history);
    let tuple = draft_confirmation(
        &f,
        &history,
        "mixed",
        &base,
        &[
            ("pages/a.md", Some("approved a\n")),
            ("pages/b.md", None),
            ("pages/c.md", Some("approved c\n")),
        ],
    );
    assert_eq!(fs::read(f.home().join("pages/a.md")).unwrap(), b"base a\n");
    assert_eq!(fs::read(f.home().join("pages/b.md")).unwrap(), b"base b\n");
    assert!(!f.home().join("pages/c.md").exists());

    let operation = "confirm-mixed";
    let prepared = history
        .prepare_confirmation(operation, &tuple, &f.claim)
        .unwrap();
    let saved = f
        .store()
        .apply_confirmation(&history, operation, &tuple, &f.scope())
        .unwrap();
    assert_eq!(saved.phase, Phase::SavedLocal);
    assert!(saved.current_matches);
    assert_eq!(saved.prepared.as_ref(), Some(&prepared));
    let commit = prepared.candidate.unwrap();
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&commit));
    let metadata = history.version(&commit, &f.claim).unwrap();
    assert_eq!(metadata.parents, vec![base, tuple.candidate.clone()]);
    assert_eq!(
        metadata.attribution.operation_id.as_deref(),
        Some(operation)
    );
    assert_eq!(
        fs::read(f.home().join("pages/a.md")).unwrap(),
        b"approved a\n"
    );
    assert!(!f.home().join("pages/b.md").exists());
    assert_eq!(
        fs::read(f.home().join("pages/c.md")).unwrap(),
        b"approved c\n"
    );
    assert_eq!(
        history
            .version_text(&commit, "pages/a.md", &f.claim)
            .unwrap(),
        "approved a\n"
    );
    assert_eq!(
        history
            .version_text(&commit, "pages/c.md", &f.claim)
            .unwrap(),
        "approved c\n"
    );

    let before_retry = f.store().observe("pages/a.md", &f.scope()).unwrap();
    drop(history);
    let reopened = f.reopen_history(false);
    let retry = f
        .store()
        .apply_confirmation(&reopened, operation, &tuple, &f.scope())
        .unwrap();
    assert_eq!(retry.phase, Phase::SavedLocal);
    assert!(retry.current_matches);
    assert_eq!(retry.prepared.unwrap().candidate.as_ref(), Some(&commit));
    assert_eq!(reopened.head(&f.claim).unwrap().as_ref(), Some(&commit));
    assert_eq!(
        f.store().observe("pages/a.md", &f.scope()).unwrap(),
        before_retry
    );
    let proof = f.store().inspect(&reopened, operation, &f.scope()).unwrap();
    assert_eq!(proof.phase, Phase::SavedLocal);
    assert_eq!(proof.prepared.unwrap().candidate.as_ref(), Some(&commit));
    let journal = fs::read_to_string(f.home().join("journal/writer-a.jsonl")).unwrap();
    let final_records = journal
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|record| record["operation_id"] == operation && record["outcome"] == "saved_local")
        .collect::<Vec<_>>();
    assert_eq!(final_records.len(), 1);
    assert_eq!(final_records[0]["candidate"], commit.as_str());

    let mut changed = tuple;
    changed.diff_digest = "0".repeat(64);
    assert!(
        f.store()
            .apply_confirmation(&reopened, operation, &changed, &f.scope())
            .is_err()
    );
    assert_eq!(reopened.head(&f.claim).unwrap().as_ref(), Some(&commit));
}

/// Require a classified conflict from the composed Storage and History operation.
fn assert_confirmation_conflict(result: Result<Inspection, Error>) {
    match result {
        Err(Error::Conflict | Error::History(knowledge_history::Error::Conflict)) => {}
        Ok(inspection) => assert_eq!(inspection.phase, Phase::Conflict),
        Err(other) => panic!("expected confirmation conflict, got {other:?}"),
    }
}

/// A stale accepted base and independent home-byte drift both preserve winning bytes.
#[test]
fn confirmed_integration_refuses_stale_base_and_competing_home_bytes() {
    let f = Fixture::new();
    let history = f.history();
    let base = save_confirmed_merge_fixture_base(&f, &history);
    let losing = draft_confirmation(
        &f,
        &history,
        "loser",
        &base,
        &[("pages/a.md", Some("losing bytes\n"))],
    );
    let winning = draft_confirmation(
        &f,
        &history,
        "winner",
        &base,
        &[("pages/a.md", Some("winning bytes\n"))],
    );
    let installed = f
        .store()
        .apply_confirmation(&history, "winner-accepted", &winning, &f.scope())
        .unwrap();
    assert_eq!(installed.phase, Phase::SavedLocal);
    let winner = installed.prepared.unwrap().candidate.unwrap();
    assert_confirmation_conflict(f.store().apply_confirmation(
        &history,
        "stale-publish",
        &losing,
        &f.scope(),
    ));
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&winner));
    assert_eq!(
        fs::read(f.home().join("pages/a.md")).unwrap(),
        b"winning bytes\n"
    );
    assert_eq!(
        history
            .proposal_diff("loser", &f.claim)
            .unwrap()
            .proposal
            .candidate,
        losing.candidate
    );

    let next = draft_confirmation(
        &f,
        &history,
        "edit-competitor",
        &winner,
        &[("pages/a.md", Some("approved against winning bytes\n"))],
    );
    fs::write(f.home().join("pages/a.md"), b"outside edit\n").unwrap();
    assert_confirmation_conflict(f.store().apply_confirmation(
        &history,
        "home-conflict",
        &next,
        &f.scope(),
    ));
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&winner));
    assert_eq!(
        fs::read(f.home().join("pages/a.md")).unwrap(),
        b"outside edit\n"
    );
}

/// Refusing an outdated proposal on a fresh diff touches no home files, recovery journal, or refs.
#[test]
fn outdated_proposal_fresh_diff_refuses_before_storage_or_journal_writes() {
    let f = Fixture::new();
    let history = f.history();
    let base = save_confirmed_merge_fixture_base(&f, &history);

    let prop_a = draft_confirmation(
        &f,
        &history,
        "prop-a",
        &base,
        &[("pages/a.md", Some("edited a\n"))],
    );
    let prop_b = draft_confirmation(
        &f,
        &history,
        "prop-b",
        &base,
        &[("pages/b.md", Some("edited b\n"))],
    );
    let installed_b = f
        .store()
        .apply_confirmation(&history, "accept-b", &prop_b, &f.scope())
        .unwrap();
    assert_eq!(installed_b.phase, Phase::SavedLocal);
    let head_m1 = installed_b.prepared.unwrap().candidate.unwrap();
    assert_eq!(
        fs::read(f.home().join("pages/b.md")).unwrap(),
        b"edited b\n"
    );

    let fresh_diff_a = history.proposal_diff("prop-a", &f.claim).unwrap();
    assert!(fresh_diff_a.is_outdated());
    let fresh_tuple_a = Confirmation {
        proposal_id: "prop-a".into(),
        base: head_m1.clone(),
        candidate: prop_a.candidate.clone(),
        diff_digest: fresh_diff_a.comparison.diff_digest,
    };

    let journal_before = fs::read_dir(f.home().join("journal/recovery"))
        .unwrap()
        .count();
    let stream_before = fs::read(f.home().join("journal/writer-a.jsonl")).unwrap();
    assert_confirmation_conflict(f.store().apply_confirmation(
        &history,
        "accept-stale-a",
        &fresh_tuple_a,
        &f.scope(),
    ));
    let journal_after = fs::read_dir(f.home().join("journal/recovery"))
        .unwrap()
        .count();
    assert_eq!(journal_after, journal_before);
    assert_eq!(
        fs::read(f.home().join("journal/writer-a.jsonl")).unwrap(),
        stream_before
    );
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&head_m1));
    assert_eq!(fs::read(f.home().join("pages/a.md")).unwrap(), b"base a\n");
    assert_eq!(
        fs::read(f.home().join("pages/b.md")).unwrap(),
        b"edited b\n"
    );
    assert_eq!(
        history
            .proposal_diff("prop-a", &f.claim)
            .unwrap()
            .proposal
            .candidate,
        prop_a.candidate
    );
}

/// Refusing an outdated proposal on a home with no prior Storage journal leaves journal absent.
#[test]
fn outdated_proposal_refuses_before_creating_absent_home_journal() {
    let f = Fixture::new();
    let history = f.history();
    assert!(!f.home().join("journal").exists());

    let seed = Request {
        operation_id: "history-seed".into(),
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
    };
    history.prepare(&seed, &f.claim).unwrap();
    let GitState::Published(seed_pub) = history.publish("history-seed", &f.claim).unwrap() else {
        panic!("seed did not publish");
    };
    let base = seed_pub.candidate.unwrap();
    fs::create_dir_all(f.home().join("pages")).unwrap();
    fs::write(f.home().join("pages/a.md"), b"base a\n").unwrap();
    fs::write(f.home().join("pages/b.md"), b"base b\n").unwrap();

    let prop_a = draft_confirmation(
        &f,
        &history,
        "prop-a",
        &base,
        &[("pages/a.md", Some("edited a\n"))],
    );
    let advance_b = Request {
        operation_id: "history-advance-b".into(),
        base: Some(base),
        destination: Destination::Accepted,
        changes: vec![Change {
            path: "pages/b.md".into(),
            text: Some("edited b\n".into()),
        }],
    };
    history.prepare(&advance_b, &f.claim).unwrap();
    let GitState::Published(b_pub) = history.publish("history-advance-b", &f.claim).unwrap() else {
        panic!("advance b did not publish");
    };
    let head_m1 = b_pub.candidate.unwrap();
    fs::write(f.home().join("pages/b.md"), b"edited b\n").unwrap();
    assert!(!f.home().join("journal").exists());

    let fresh_diff_a = history.proposal_diff("prop-a", &f.claim).unwrap();
    assert!(fresh_diff_a.is_outdated());
    let fresh_tuple_a = Confirmation {
        proposal_id: "prop-a".into(),
        base: head_m1.clone(),
        candidate: prop_a.candidate.clone(),
        diff_digest: fresh_diff_a.comparison.diff_digest,
    };

    assert_confirmation_conflict(f.store().apply_confirmation(
        &history,
        "accept-stale-absent-journal",
        &fresh_tuple_a,
        &f.scope(),
    ));
    assert!(
        !f.home().join("journal").exists(),
        "outdated confirmation must not create home journal, lock, or recovery directories"
    );
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&head_m1));
    assert_eq!(fs::read(f.home().join("pages/a.md")).unwrap(), b"base a\n");
    assert_eq!(
        fs::read(f.home().join("pages/b.md")).unwrap(),
        b"edited b\n"
    );
}

/// Same-account agent attribution never confers curator confirmation or accepted home effects.
#[test]
fn confirmed_integration_refuses_agent_tagged_history() {
    let f = Fixture::new();
    let history = f.history();
    let base = save_confirmed_merge_fixture_base(&f, &history);
    let tuple = draft_confirmation(
        &f,
        &history,
        "self",
        &base,
        &[("pages/a.md", Some("agent candidate\n"))],
    );
    let agent = f.reopen_history(true);
    assert!(matches!(
        f.store()
            .apply_confirmation(&agent, "self-approval", &tuple, &f.scope()),
        Err(Error::Context | Error::History(knowledge_history::Error::ContextMismatch))
    ));
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&base));
    assert_eq!(fs::read(f.home().join("pages/a.md")).unwrap(), b"base a\n");
    assert_eq!(
        history
            .proposal_diff("self", &f.claim)
            .unwrap()
            .proposal
            .candidate,
        tuple.candidate
    );
}

/// A provably installed operation can finish after reopening with the same tuple and candidate.
#[test]
fn confirmed_integration_resumes_after_durable_file_install() {
    /// Revoke current write admission only after the chosen operation records its file install.
    struct InterruptAfterInstall {
        /// Ordinary native fixture context before the interruption.
        context: WriteContext,
        /// Selected visible writer stream, which contains the actual installed phase.
        journal: std::path::PathBuf,
    }
    impl WritePolicy for InterruptAfterInstall {
        /// Preserve the real installed phase while refusing the next effect.
        fn current(&self) -> Result<WriteContext, Error> {
            let mut context = self.context.clone();
            let journal = fs::read_to_string(&self.journal).map_err(|_| Error::Io)?;
            context.writable = !journal.lines().any(|line| {
                let record: serde_json::Value = serde_json::from_str(line).unwrap();
                record["operation_id"] == "resume-confirmation"
                    && record["outcome"] == "files_installed"
            });
            Ok(context)
        }
    }

    let f = Fixture::new();
    let history = f.history();
    let base = save_confirmed_merge_fixture_base(&f, &history);
    let tuple = draft_confirmation(
        &f,
        &history,
        "resume",
        &base,
        &[("pages/a.md", Some("interrupted candidate\n"))],
    );
    let interrupted = Store::open(
        &f.home(),
        "lib",
        "writer-a",
        InterruptAfterInstall {
            context: f.policy.current().unwrap(),
            journal: f.home().join("journal/writer-a.jsonl"),
        },
    )
    .unwrap();
    let operation = "resume-confirmation";
    let attempted = interrupted.apply_confirmation(&history, operation, &tuple, &f.scope());
    assert!(!matches!(attempted, Ok(result) if result.phase == Phase::SavedLocal));
    drop(interrupted);
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&base));
    let bytes = f.store().observe("pages/a.md", &f.scope()).unwrap();
    assert_eq!(
        fs::read(f.home().join("pages/a.md")).unwrap(),
        b"interrupted candidate\n"
    );
    let initial = f.store().inspect(&history, operation, &f.scope()).unwrap();
    assert_eq!(initial.phase, Phase::FilesInstalled);
    let exact_prepared = initial.prepared.unwrap();
    drop(history);

    let reopened = f.reopen_history(false);
    // Simulate loss of the independently retained History intent after valid preparation and install.
    let history_intent = f
        .parent
        .path()
        .join("repo/omni-state/operations")
        .join(format!("{operation}.json"));
    let retained_intent = history_intent.with_extension("retained");
    fs::rename(&history_intent, &retained_intent).unwrap();
    assert!(
        f.store()
            .apply_confirmation(&reopened, operation, &tuple, &f.scope())
            .is_err()
    );
    assert!(!history_intent.exists());
    assert_eq!(reopened.head(&f.claim).unwrap().as_ref(), Some(&base));
    fs::rename(&retained_intent, &history_intent).unwrap();

    let done = f
        .store()
        .apply_confirmation(&reopened, operation, &tuple, &f.scope())
        .unwrap();
    assert_eq!(done.phase, Phase::SavedLocal);
    assert_eq!(done.prepared.as_ref(), Some(&exact_prepared));
    assert_eq!(reopened.head(&f.claim).unwrap(), exact_prepared.candidate);
    assert_eq!(f.store().observe("pages/a.md", &f.scope()).unwrap(), bytes);
}

const INTERRUPTED_OPERATION: &str = "confirm-mid-install";
const APPROVED_FIRST: &str = "approved first page\n";
const APPROVED_SECOND: &str = "approved second page\n";

/// Real file states at which the fixture withdraws its current write admission.
#[derive(Clone, Copy)]
enum InstallBoundary<'a> {
    /// The first path is displaced or contains the selected candidate bytes.
    FirstPage(Option<&'a str>),
    /// A disposable install copy has begun receiving candidate bytes.
    PartialCopy,
}

/// Selects the actual recovery directory for a confirmation in this disposable home.
fn confirmed_recovery(f: &Fixture) -> PathBuf {
    let operation_hash = format!("{:x}", Sha256::digest(INTERRUPTED_OPERATION.as_bytes()));
    f.home().join("journal/recovery").join(operation_hash)
}

/// Finds a real nonempty first-page copy, including a retry-specific scratch filename.
fn first_install_copy(recovery: &Path) -> Option<PathBuf> {
    let entries = match fs::read_dir(recovery) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => panic!("cannot inspect fixture recovery state: {error}"),
    };
    entries.map(Result::unwrap).find_map(|entry| {
        let path = entry.path();
        let is_copy = entry
            .file_name()
            .to_string_lossy()
            .starts_with("copy-new-0");
        (is_copy
            && entry
                .metadata()
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0))
        .then_some(path)
    })
}

/// Interrupts a real two-file integration at a selected on-disk boundary.
/// Returns the original base, approval, and Git preparation for reopening.
fn interrupt_confirmed_install(
    f: &Fixture,
    history: &History,
    approved_first: &str,
    stop_at: InstallBoundary<'_>,
) -> (Oid, Confirmation, Prepared) {
    /// A native owner that revokes write admission after observing the selected first-path state.
    struct InterruptInstall<'a> {
        context: WriteContext,
        path: PathBuf,
        recovery: PathBuf,
        boundary: InstallBoundary<'a>,
    }
    impl WritePolicy for InterruptInstall<'_> {
        /// Derives the interruption boundary from actual home or install-copy state.
        fn current(&self) -> Result<WriteContext, Error> {
            let mut context = self.context.clone();
            context.writable = match self.boundary {
                InstallBoundary::FirstPage(bytes) => {
                    let current = match fs::read_to_string(&self.path) {
                        Ok(text) => Some(text),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                        Err(_) => return Err(Error::Io),
                    };
                    current.as_deref() != bytes
                }
                InstallBoundary::PartialCopy => first_install_copy(&self.recovery).is_none(),
            };
            Ok(context)
        }
    }

    let base = save_confirmed_merge_fixture_base(f, history);
    let confirmation = draft_confirmation(
        f,
        history,
        "mid-install",
        &base,
        &[
            ("pages/a.md", Some(approved_first)),
            ("pages/b.md", Some(APPROVED_SECOND)),
        ],
    );
    let first = f.home().join("pages/a.md");
    let interrupted = Store::open(
        &f.home(),
        "lib",
        "writer-a",
        InterruptInstall {
            context: f.policy.current().unwrap(),
            path: first.clone(),
            recovery: confirmed_recovery(f),
            boundary: stop_at,
        },
    )
    .unwrap();
    assert!(matches!(
        interrupted.apply_confirmation(history, INTERRUPTED_OPERATION, &confirmation, &f.scope()),
        Err(Error::Context)
    ));
    match stop_at {
        InstallBoundary::FirstPage(Some(text)) => {
            assert_eq!(fs::read_to_string(&first).unwrap(), text);
        }
        InstallBoundary::FirstPage(None) => assert_eq!(
            fs::metadata(&first).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        ),
        InstallBoundary::PartialCopy => match fs::read_to_string(&first) {
            Ok(text) => assert_eq!(text, "base a\n"),
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::NotFound),
        },
    }
    assert_eq!(fs::read(f.home().join("pages/b.md")).unwrap(), b"base b\n");
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&base));
    let retained = f
        .store()
        .inspect(history, INTERRUPTED_OPERATION, &f.scope())
        .unwrap();
    let Some(GitState::Prepared(prepared)) = retained.git else {
        panic!("interruption must retain the original Git preparation");
    };
    (base, confirmation, prepared)
}

/// Reopens both owners and proves the exact original integration reaches saved-local.
fn assert_resumed_confirmation(
    f: &Fixture,
    confirmation: &Confirmation,
    prepared: &Prepared,
    approved_first: &str,
) {
    let reopened_history = f.reopen_history(false);
    let reopened_store = f.store();
    let resumed = reopened_store
        .apply_confirmation(
            &reopened_history,
            INTERRUPTED_OPERATION,
            confirmation,
            &f.scope(),
        )
        .unwrap();
    assert_eq!(resumed.phase, Phase::SavedLocal);
    assert!(resumed.current_matches);
    assert_eq!(resumed.prepared.as_ref(), Some(prepared));
    assert_eq!(reopened_history.head(&f.claim).unwrap(), prepared.candidate);
    for (path, text) in [
        ("pages/a.md", approved_first),
        ("pages/b.md", APPROVED_SECOND),
    ] {
        assert_eq!(fs::read_to_string(f.home().join(path)).unwrap(), text);
    }
}

/// The approved operation can fill its displaced path and finish under its original ID.
#[test]
fn confirmed_integration_resumes_after_first_page_displacement() {
    let f = Fixture::new();
    let history = f.history();
    let (base, confirmation, prepared) = interrupt_confirmed_install(
        &f,
        &history,
        APPROVED_FIRST,
        InstallBoundary::FirstPage(None),
    );
    assert_confirmation_conflict(f.store().apply_confirmation(
        &history,
        "different-integration",
        &confirmation,
        &f.scope(),
    ));
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&base));
    assert!(
        f.store()
            .observe("pages/a.md", &f.scope())
            .unwrap()
            .is_none()
    );
    drop(history);

    assert_resumed_confirmation(&f, &confirmation, &prepared, APPROVED_FIRST);
}

/// The retry keeps the first installed page's native version while installing the next page.
#[test]
fn confirmed_integration_resumes_after_first_page_install() {
    let f = Fixture::new();
    let history = f.history();
    let (_, confirmation, prepared) = interrupt_confirmed_install(
        &f,
        &history,
        APPROVED_FIRST,
        InstallBoundary::FirstPage(Some(APPROVED_FIRST)),
    );
    let first = f
        .store()
        .observe("pages/a.md", &f.scope())
        .unwrap()
        .unwrap();
    drop(history);

    assert_resumed_confirmation(&f, &confirmation, &prepared, APPROVED_FIRST);
    assert_eq!(
        f.store().observe("pages/a.md", &f.scope()).unwrap(),
        Some(first)
    );
}

/// Recovery checks the entire affected set before changing a partially installed home.
#[test]
fn confirmed_integration_refuses_unowned_later_page_before_resuming() {
    let f = Fixture::new();
    let history = f.history();
    let (base, confirmation, _) = interrupt_confirmed_install(
        &f,
        &history,
        APPROVED_FIRST,
        InstallBoundary::FirstPage(None),
    );
    let later = f.home().join("pages/b.md");
    fs::write(&later, b"external edit\n").unwrap();

    assert_confirmation_conflict(f.store().apply_confirmation(
        &history,
        INTERRUPTED_OPERATION,
        &confirmation,
        &f.scope(),
    ));
    assert!(
        f.store()
            .observe("pages/a.md", &f.scope())
            .unwrap()
            .is_none()
    );
    assert_eq!(fs::read(later).unwrap(), b"external edit\n");
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&base));
}

/// Byte equality cannot attribute an independently replaced live inode to the confirmed install.
#[test]
fn confirmed_integration_refuses_identical_bytes_on_competing_inode() {
    let f = Fixture::new();
    let history = f.history();
    let (base, confirmation, _) = interrupt_confirmed_install(
        &f,
        &history,
        APPROVED_FIRST,
        InstallBoundary::FirstPage(Some(APPROVED_FIRST)),
    );
    let path = f.home().join("pages/a.md");
    let displaced = f.parent.path().join("displaced-candidate.md");
    fs::rename(&path, &displaced).unwrap();
    fs::write(&path, APPROVED_FIRST).unwrap();
    let store = f.store();
    let competing_version = store.observe("pages/a.md", &f.scope()).unwrap().unwrap();

    assert_confirmation_conflict(store.apply_confirmation(
        &history,
        INTERRUPTED_OPERATION,
        &confirmation,
        &f.scope(),
    ));
    assert_eq!(
        store.observe("pages/a.md", &f.scope()).unwrap(),
        Some(competing_version)
    );
    assert_eq!(fs::read_to_string(displaced).unwrap(), APPROVED_FIRST);
    assert_eq!(fs::read(f.home().join("pages/b.md")).unwrap(), b"base b\n");
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&base));
}

/// A partial disposable copy is retained while the same operation completes from its intact stage.
#[test]
fn confirmed_integration_resumes_after_partial_install_copy() {
    let f = Fixture::new();
    let history = f.history();
    let approved_first = "Approved first page.\n".repeat(1024);
    let (_, confirmation, prepared) =
        interrupt_confirmed_install(&f, &history, &approved_first, InstallBoundary::PartialCopy);
    let copy = first_install_copy(&confirmed_recovery(&f)).unwrap();
    let partial = fs::read(&copy).unwrap();
    assert!(
        partial.len() < approved_first.len() && approved_first.as_bytes().starts_with(&partial)
    );
    drop(history);

    assert_resumed_confirmation(&f, &confirmation, &prepared, &approved_first);
    assert_eq!(fs::read(copy).unwrap(), partial);
}

/// Two real snapshots overlap under independent admitted claims and History owners.
#[test]
fn accepted_snapshot_joins_shared_read_lane() {
    /// Blocks the first reader at the final policy check while it verifies a publication receipt.
    struct HoldSnapshot {
        context: WriteContext,
        lock_path: PathBuf,
        entered: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl WritePolicy for HoldSnapshot {
        /// Uses native lock contention to locate the overlapping reader window.
        fn current(&self) -> Result<WriteContext, Error> {
            let probe = File::options()
                .read(true)
                .write(true)
                .open(&self.lock_path)
                .unwrap();
            match fs2::FileExt::try_lock_exclusive(&probe) {
                Ok(()) => fs2::FileExt::unlock(&probe).unwrap(),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    self.entered.send(()).map_err(|_| Error::Io)?;
                    self.release
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(15))
                        .map_err(|_| Error::Io)?;
                }
                Err(_) => return Err(Error::Io),
            }
            Ok(self.context.clone())
        }
    }
    /// Settles only the second reader's independent claim after its real Git calls finish.
    struct ReaderClaim<'a> {
        claim: Claim,
        key: Key<'a>,
    }
    impl Drop for ReaderClaim<'_> {
        /// Retires the separately admitted test job after its borrowers have dropped.
        fn drop(&mut self) {
            let owner = self.claim.owner();
            let _ = owner.settle(&self.claim, self.key, Outcome::Completed);
            let _ = owner.retire(self.claim.job(), self.key);
        }
    }

    let f = Fixture::new();
    let history = f.history();
    let base = save_confirmed_merge_fixture_base(&f, &history);
    let confirmation = draft_confirmation(
        &f,
        &history,
        "shared-snapshot",
        &base,
        &[("pages/a.md", Some(APPROVED_FIRST))],
    );
    let store = f.store();
    let scope = f.scope();
    let saved = store
        .apply_confirmation(&history, "confirm-shared-snapshot", &confirmation, &scope)
        .unwrap();
    assert_eq!(saved.phase, Phase::SavedLocal);
    let revision = saved.prepared.unwrap().candidate.unwrap();
    let storage_lock_path = f.home().join("journal/.write.lock");
    let history_lock_path = f.parent.path().join("repo/omni-state/writer.lock");
    let second_history = f.reopen_history(false);
    let second_context = format!("{}/snapshot-reader", f.key().context);
    let second_key = Key {
        context: &second_context,
        ..f.key()
    };
    let budget = f.claim.budget();
    f.account
        .submit(Submission {
            operation_id: &second_context,
            job_id: &second_context,
            key: second_key,
            budget,
            reservation: Reservation {
                memory_bytes: budget.max_memory_bytes,
                temporary_bytes: 0,
            },
            priority: Priority::Normal,
            max_attempts: 1,
        })
        .unwrap();
    let second = ReaderClaim {
        claim: f
            .account
            .queue()
            .claim(std::time::Instant::now())
            .unwrap()
            .unwrap(),
        key: second_key,
    };
    let second_scope = Scope {
        claim: &second.claim,
        key: second.key,
        scratch_bytes: scope.scratch_bytes,
    };
    let (entered, first_is_reading) = mpsc::channel();
    let (release_first, release) = mpsc::channel();
    let first_store = Store::open(
        &f.home(),
        "lib",
        "writer-a",
        HoldSnapshot {
            context: f.policy.current().unwrap(),
            lock_path: storage_lock_path.clone(),
            entered,
            release: Mutex::new(release),
        },
    )
    .unwrap();

    let (first_read, second_read) = std::thread::scope(|threads| {
        let first = threads.spawn(move || {
            first_store
                .accepted_snapshot(&history, &scope)
                .map(|snapshot| snapshot.map(|snapshot| snapshot.revision().clone()))
        });
        let second = first_is_reading
            .recv_timeout(Duration::from_secs(15))
            .map(|()| store.accepted_snapshot(&second_history, &second_scope));
        let _ = release_first.send(());
        (first.join().unwrap(), second)
    });
    assert_eq!(first_read.unwrap().as_ref(), Some(&revision));
    let snapshot = second_read.unwrap().unwrap().unwrap();
    assert_eq!(snapshot.revision(), &revision);
    assert_eq!(
        snapshot.page("pages/a.md").unwrap().as_deref(),
        Some(APPROVED_FIRST)
    );

    let history_reader = File::open(history_lock_path).unwrap();
    fs2::FileExt::try_lock_shared(&history_reader).unwrap();
    assert_eq!(
        store
            .accepted_snapshot(&second_history, &second_scope)
            .unwrap()
            .unwrap()
            .revision(),
        &revision
    );
    drop(history_reader);

    let writer = File::options()
        .read(true)
        .write(true)
        .open(storage_lock_path)
        .unwrap();
    fs2::FileExt::try_lock_exclusive(&writer).unwrap();
    assert!(matches!(
        store.accepted_snapshot(&second_history, &second_scope),
        Err(Error::Busy)
    ));
}

/// Read the published schema and pages from the same accepted revision despite later home edits.
#[test]
fn accepted_snapshot_pins_published_pages_paths_and_scope_schema() {
    const SCHEMA_PATH: &str = "schema/scope-schema.yaml";
    const APPROVED_PAGE: &str = "# Approved page\n";
    const APPROVED_SCHEMA: &str =
        "schema_version: openkit-scope-knowledge-schema-v1\nallowed_types: [Entity]\n";
    let f = Fixture::new();
    let history = f.history();
    let mut read_context = f.policy.current().unwrap();
    read_context.writable = false;
    let reader = Store::open(
        &f.home(),
        "lib",
        "reader",
        MutablePolicy(Arc::new(Mutex::new(read_context))),
    )
    .unwrap();
    let scope = f.scope();
    assert!(
        reader
            .accepted_snapshot(&history, &scope)
            .unwrap()
            .is_none()
    );
    let base = save_confirmed_merge_fixture_base(&f, &history);
    let tuple = draft_confirmation(
        &f,
        &history,
        "snapshot",
        &base,
        &[
            ("pages/a.md", Some(APPROVED_PAGE)),
            (SCHEMA_PATH, Some(APPROVED_SCHEMA)),
        ],
    );
    let before = reader.accepted_snapshot(&history, &scope).unwrap().unwrap();
    assert_eq!(before.revision(), &base);
    assert_eq!(
        before.page("pages/a.md").unwrap().as_deref(),
        Some("base a\n")
    );
    assert_eq!(before.scope_schema().unwrap(), None);

    let accepted = f
        .store()
        .apply_confirmation(&history, "snapshot-published", &tuple, &scope)
        .unwrap();
    assert_eq!(accepted.phase, Phase::SavedLocal);
    let commit = accepted.prepared.unwrap().candidate.unwrap();
    let snapshot = reader.accepted_snapshot(&history, &scope).unwrap().unwrap();
    assert_eq!(snapshot.library_id(), "lib");
    assert_eq!(snapshot.revision(), &commit);
    assert_eq!(
        fs::read_to_string(f.home().join(SCHEMA_PATH)).unwrap(),
        APPROVED_SCHEMA
    );
    fs::write(f.home().join("pages/a.md"), b"unpublished home edit\n").unwrap();
    fs::write(f.home().join(SCHEMA_PATH), b"unpublished schema edit\n").unwrap();
    fs::write(
        f.home().join("pages/unpublished.md"),
        b"unpublished addition\n",
    )
    .unwrap();

    assert_eq!(
        snapshot
            .page_bounded("pages/a.md", APPROVED_PAGE.len() as u64)
            .unwrap()
            .as_deref(),
        Some(APPROVED_PAGE)
    );
    assert_eq!(
        snapshot.page_bounded("pages/a.md", APPROVED_PAGE.len() as u64 - 1),
        Err(Error::Budget)
    );
    assert_eq!(
        snapshot
            .scope_schema_bounded(APPROVED_SCHEMA.len() as u64)
            .unwrap()
            .as_deref(),
        Some(APPROVED_SCHEMA)
    );
    assert_eq!(snapshot.scope_schema_bounded(0), Err(Error::Budget));
    assert_eq!(
        snapshot.page_paths().unwrap(),
        vec!["pages/a.md", "pages/b.md"]
    );
    assert_eq!(snapshot.page("pages/unpublished.md").unwrap(), None);
    assert_eq!(
        before.page("pages/a.md").unwrap().as_deref(),
        Some("base a\n")
    );
    assert_eq!(before.scope_schema().unwrap(), None);
}

/// Hidden conflict directives expose only admitted targets whose accepted bytes match the pin.
#[test]
fn hidden_conflicts_match_the_pinned_target_and_obey_current_child_boundaries() {
    const ID: &str = "3615329f-98aa-4041-a10f-aa26532ce75d";
    let f = Fixture::with_library_id(ID);
    let history = f.history();
    let target = "# Accepted target\n";
    let pin = format!("{:x}", Sha256::digest(target.as_bytes()));
    let workspace = okf::workspace_id(uuid::Uuid::parse_str(ID).unwrap());
    let reference = |object| {
        format!(
            "openkit:page/workspace/{workspace}/kb_018fd2fb-90e5-7000-8000-000000000001/{object}"
        )
    };
    let directive = format!(
        "---\ntype: Observation\ntitle: Hidden\nschema_version: openkit-scope-knowledge-schema-v1\nopenkit_status: draft\nstatus: draft\n\
         scope: {{kind: workspace, workspaceId: {workspace}}}\nrequired_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
         source_refs: []\nreview_state: user-authored\nsensitivity: normal\nfreshness: current\n\
         created_at: 2000-01-01T00:00:00Z\nupdated_at: 2000-01-01T00:00:00Z\nconflict_status: unresolved\n\
         subject_refs: ['{}@sha256:{pin}', '{}']\n---\n# Hidden directive\n",
        reference("target"),
        reference("private"),
    );
    let publish = |operation, base, changes: &[(&str, Option<&str>)]| {
        let store = f.store();
        let scope = f.scope();
        let expected: Vec<_> = changes
            .iter()
            .map(|(path, _)| Expected {
                path: (*path).into(),
                version: store.observe(path, &scope).unwrap(),
            })
            .collect();
        let saved = store
            .apply(
                &history,
                &request(operation, base, changes),
                &expected,
                &scope,
            )
            .unwrap();
        assert_eq!(saved.phase, Phase::SavedLocal);
        saved.prepared.unwrap().candidate.unwrap()
    };
    let base = publish(
        "hidden-base",
        None,
        &[
            ("pages/target.md", Some(target)),
            ("pages/private.md", Some("# Hidden target\n")),
            ("pages/directives/hidden.md", Some(&directive)),
        ],
    );
    let mut context = f.policy.current().unwrap();
    context.outside_scope = vec![
        "pages/directives/hidden.md".into(),
        "pages/private.md".into(),
    ];
    let reader = Store::open(
        &f.home(),
        ID,
        "reader",
        MutablePolicy(Arc::new(Mutex::new(context))),
    )
    .unwrap();
    let scope = f.scope();
    let visible = std::collections::BTreeSet::from(["pages/target.md".into()]);
    let check = |expected| {
        let snapshot = reader.accepted_snapshot(&history, &scope).unwrap().unwrap();
        assert_eq!(
            snapshot
                .hidden_conflict_targets(&visible, 8 * M, |_, _| Ok(()))
                .unwrap(),
            expected
        );
    };
    check(visible.clone());
    fs::write(f.home().join("pages/target.md"), "# Unpublished move\n").unwrap();
    check(visible.clone());
    let child = f.home().join("pages/directives/omni-knowledge.json");
    fs::write(&child, "{}").unwrap();
    check(Default::default());
    fs::remove_file(child).unwrap();
    publish(
        "hidden-next",
        Some(base),
        &[("pages/target.md", Some("# New accepted bytes\n"))],
    );
    check(Default::default());
}

/// Actual preparation/install/publication/reopen proves bytes AND Git AND the visible saved record.
#[test]
fn actual_saved_reopens_and_duplicate_delivery_does_not_reinstall() {
    let f = Fixture::new();
    let store = f.store();
    let history = f.history();
    let scope = f.scope();
    let req = request("first", None, &[("pages/a.md", Some("one\n"))]);
    let expected = [Expected {
        path: "pages/a.md".into(),
        version: None,
    }];
    assert_eq!(
        store
            .prepare(&history, &req, &expected, &scope)
            .unwrap()
            .phase,
        Phase::Prepared
    );
    assert!(!f.home().join("pages/a.md").exists());
    assert_eq!(
        store.install(&history, "first", &scope).unwrap().phase,
        Phase::FilesInstalled
    );
    assert_eq!(
        store.publish(&history, "first", &scope).unwrap().phase,
        Phase::SavedLocal
    );
    assert_eq!(fs::read(f.home().join("pages/a.md")).unwrap(), b"one\n");
    assert_eq!(
        store
            .prepare(&history, &req, &expected, &scope)
            .unwrap()
            .phase,
        Phase::SavedLocal
    );
    assert_eq!(
        f.store().inspect(&history, "first", &scope).unwrap().phase,
        Phase::SavedLocal
    );
    assert_eq!(f.account.status().unwrap().reserved.memory_bytes, 96 * M);
    assert_eq!(f.account.status().unwrap().holdings, 0);
}

/// Locate the operation's visible recovery evidence for interruption and damage checks.
fn receipt_path(home: &Path, operation: &str, name: &str) -> PathBuf {
    home.join("journal/recovery")
        .join(format!("{:x}", Sha256::digest(operation.as_bytes())))
        .join(name)
}

/// Install an approved page through Storage and return the immutable candidate for publication.
fn install_receipt_page(f: &Fixture, history: &History, operation: &str) -> Oid {
    let store = f.store();
    let req = request(operation, None, &[("pages/a.md", Some("approved\n"))]);
    let expected = [Expected {
        path: "pages/a.md".into(),
        version: None,
    }];
    let prepared = store.prepare(history, &req, &expected, &f.scope()).unwrap();
    assert_eq!(
        store.install(history, operation, &f.scope()).unwrap().phase,
        Phase::FilesInstalled
    );
    prepared.prepared.unwrap().candidate.unwrap()
}

/// Stop after the visible journal result, then check that recovery exposes only a complete receipt.
#[test]
fn saved_receipt_becomes_visible_complete_on_explicit_recovery() {
    /// Withdraw the first writer's authority at the visible save and observe recovery with fresh authority.
    struct PublicationPolicy<'a> {
        context: WriteContext,
        journal: PathBuf,
        receipt: PathBuf,
        observed: Option<&'a OnceLock<Vec<u8>>>,
    }
    impl WritePolicy for PublicationPolicy<'_> {
        /// Require stable final bytes from first visibility through inspection, independent of staging names.
        fn current(&self) -> Result<WriteContext, Error> {
            if let Some(observed) = self.observed {
                match fs::read(&self.receipt) {
                    Ok(bytes) => {
                        assert_eq!(
                            observed.get_or_init(|| bytes.clone()),
                            &bytes,
                            "incomplete saved.json exposed"
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(_) => return Err(Error::Io),
                }
            } else if fs::read_to_string(&self.journal)
                .unwrap()
                .lines()
                .any(|line| {
                    serde_json::from_str::<serde_json::Value>(line)
                        .is_ok_and(|record| record["outcome"] == "saved_local")
                })
            {
                return Err(Error::Context);
            }
            Ok(self.context.clone())
        }
    }
    let f = Fixture::new();
    let history = f.history();
    let operation = "publish-page";
    let candidate = install_receipt_page(&f, &history, operation);
    let path = receipt_path(&f.home(), operation, "saved.json");
    let observed = OnceLock::new();
    let writer = |observation| {
        Store::open(
            &f.home(),
            "lib",
            "writer-a",
            PublicationPolicy {
                context: f.policy.current().unwrap(),
                journal: f.home().join("journal/writer-a.jsonl"),
                receipt: path.clone(),
                observed: observation,
            },
        )
        .unwrap()
    };
    assert!(matches!(
        writer(None).publish(&history, operation, &f.scope()),
        Err(Error::Context)
    ));
    assert!(!path.try_exists().unwrap());
    let history = f.reopen_history(false);
    let scope = f.scope();
    let store = f.store();
    let published = history.inspect(operation, &f.claim).unwrap();
    assert!(matches!(published, GitState::Published(_)));
    assert_eq!(history.head(&f.claim).unwrap().as_ref(), Some(&candidate));
    assert_ne!(
        store.inspect(&history, operation, &scope).unwrap().phase,
        Phase::SavedLocal
    );
    assert!(matches!(
        store.accepted_snapshot(&history, &scope),
        Err(Error::Indeterminate)
    ));

    let store = writer(Some(&observed));
    let saved = store.publish(&history, operation, &scope).unwrap();
    assert_eq!(saved.phase, Phase::SavedLocal);
    let inspected = store.inspect(&history, operation, &scope).unwrap();
    assert_eq!(inspected.phase, Phase::SavedLocal);
    assert!(inspected.current_matches);
    assert_eq!(inspected.git, Some(published));
    let snapshot = store.accepted_snapshot(&history, &scope).unwrap().unwrap();
    assert_eq!(snapshot.revision(), &candidate);
    let installed = fs::read_to_string(f.home().join("pages/a.md")).unwrap();
    assert_eq!(installed, "approved\n");
    assert_eq!(snapshot.page("pages/a.md").unwrap(), Some(installed));
    assert_eq!(observed.get(), Some(&fs::read(path).unwrap()));
}

/// Reopening a damaged proof must preserve its bytes and refuse publication success.
#[test]
fn damaged_saved_receipt_refuses_publication() {
    let f = Fixture::new();
    let history = f.history();
    let operation = "publish-page";
    let candidate = install_receipt_page(&f, &history, operation);
    assert_eq!(
        f.store()
            .publish(&history, operation, &f.scope())
            .unwrap()
            .phase,
        Phase::SavedLocal
    );
    let path = receipt_path(&f.home(), operation, "saved.json");
    fs::write(&path, b"{").unwrap();
    let store = f.store();
    let history = f.reopen_history(false);
    let scope = f.scope();
    assert!(matches!(
        store.inspect(&history, operation, &scope),
        Err(Error::Recovery)
    ));
    assert!(matches!(
        store.accepted_snapshot(&history, &scope),
        Err(Error::Recovery)
    ));
    let result = store.publish(&history, operation, &scope);
    assert_eq!(fs::read(path).unwrap(), b"{");
    assert_eq!(history.head(&f.claim).unwrap(), Some(candidate));
    assert_eq!(result.map(|s| s.phase), Err(Error::Recovery));
}

/// A changed History binding leaves the write uncertain at two phases with opposite home effects.
#[test]
fn uncertain_apply_reports_the_failed_phase_and_history_cause() {
    /// Replace only the selected repository directory after a visible writer outcome.
    struct ReplaceRepository<'a> {
        root: &'a Path,
        policy: &'a Policy,
        after: &'static str,
    }
    impl WritePolicy for ReplaceRepository<'_> {
        /// Preserve admission while the real History owner detects the new directory identity.
        fn current(&self) -> Result<WriteContext, Error> {
            let saved = self.root.join("retained");
            if !saved.exists()
                && fs::read_to_string(self.root.join("home/journal/writer-a.jsonl")).is_ok_and(
                    |log| {
                        log.lines().any(|line| {
                            serde_json::from_str::<serde_json::Value>(line)
                                .is_ok_and(|row| row["outcome"] == self.after)
                        })
                    },
                )
            {
                let repo = self.root.join("repo");
                fs::rename(&repo, saved).unwrap();
                fs::create_dir(repo).unwrap();
            }
            self.policy.current()
        }
    }

    let outcomes = ["prepared", "files_installed"].map(|after| {
        let f = Fixture::new();
        let history = f.history();
        let policy = ReplaceRepository {
            root: f.parent.path(),
            policy: &f.policy,
            after,
        };
        let store = Store::open(&f.home(), "lib", "writer-a", policy).unwrap();
        let path = "pages/sample-note.md";
        let req = request("sample-change", None, &[(path, Some("sample body"))]);
        let expected = [Expected {
            path: path.into(),
            version: None,
        }];
        let Err(error) = store.apply(&history, &req, &expected, &f.scope()) else {
            panic!("a replaced repository cannot confirm a save");
        };
        assert_eq!(
            history.check_home(&f.home()),
            Err(knowledge_history::Error::ContextMismatch)
        );
        if after == "prepared" {
            assert!(!f.home().join(path).try_exists().unwrap());
        } else {
            assert_eq!(fs::read(f.home().join(path)).unwrap(), b"sample body");
        }
        error
    });
    for (phase, error) in [ApplyPhase::Install, ApplyPhase::Publish]
        .into_iter()
        .zip(outcomes)
    {
        let Error::ApplyIndeterminate {
            phase: failed,
            cause,
        } = &error
        else {
            panic!("the operation still needs inspection");
        };
        assert_eq!(*failed, phase);
        assert!(matches!(
            cause.as_ref(),
            Error::History(knowledge_history::Error::ContextMismatch)
        ));
        let storage = std::error::Error::source(&error).unwrap();
        assert_eq!(storage.downcast_ref::<Error>(), Some(cause.as_ref()));
        assert_eq!(
            storage
                .source()
                .unwrap()
                .downcast_ref::<knowledge_history::Error>(),
            Some(&knowledge_history::Error::ContextMismatch)
        );
        let phase = format!("{phase:?}").to_ascii_lowercase();
        for report in [format!("{error:?}"), error.to_string()] {
            let report = report.to_ascii_lowercase();
            assert!(!report.contains("sample") && !report.contains("fixture@example.invalid"));
            for category in [phase.as_str(), "history", "context", "mismatch"] {
                assert!(report.contains(category), "missing {category}");
            }
        }
    }
}

/// A real competing destination after preparation is preserved with the exact candidate untouched.
#[test]
fn competing_create_is_not_clobbered() {
    let f = Fixture::new();
    let store = f.store();
    let history = f.history();
    let scope = f.scope();
    let req = request("compete", None, &[("pages/a.md", Some("candidate\n"))]);
    let expected = [Expected {
        path: "pages/a.md".into(),
        version: None,
    }];
    store.prepare(&history, &req, &expected, &scope).unwrap();
    fs::create_dir(f.home().join("pages")).unwrap();
    fs::write(f.home().join("pages/a.md"), b"competitor\n").unwrap();
    assert!(matches!(
        store.install(&history, "compete", &scope),
        Err(Error::Conflict)
    ));
    assert_eq!(
        fs::read(f.home().join("pages/a.md")).unwrap(),
        b"competitor\n"
    );
    assert!(history.head(&f.claim).unwrap().is_none());
}
/// Full expected digest/stat catches an actual edit after observation and before preparation.
#[test]
fn stale_expected_does_not_replace_changed_original() {
    let f = Fixture::new();
    let store = f.store();
    let history = f.history();
    let scope = f.scope();
    fs::create_dir(f.home().join("pages")).unwrap();
    fs::write(f.home().join("pages/a.md"), b"old\n").unwrap();
    let old = store.observe("pages/a.md", &scope).unwrap();
    fs::write(f.home().join("pages/a.md"), b"new outside\n").unwrap();
    let req = request("stale", None, &[("pages/a.md", Some("candidate\n"))]);
    assert!(matches!(
        store.prepare(
            &history,
            &req,
            &[Expected {
                path: "pages/a.md".into(),
                version: old
            }],
            &scope
        ),
        Err(Error::Conflict)
    ));
    assert_eq!(
        fs::read(f.home().join("pages/a.md")).unwrap(),
        b"new outside\n"
    );
}
/// An actual second-path failure leaves first-path bytes inspectable and explicit resume completes safely.
#[test]
fn interrupted_multi_file_install_reopens_without_rollback() {
    let f = Fixture::new();
    let store = f.store();
    let history = f.history();
    let scope = f.scope();
    let req = request(
        "partial",
        None,
        &[("pages/a.md", Some("a\n")), ("pages/z/b.md", Some("b\n"))],
    );
    let expected = [
        Expected {
            path: "pages/a.md".into(),
            version: None,
        },
        Expected {
            path: "pages/z/b.md".into(),
            version: None,
        },
    ];
    store.prepare(&history, &req, &expected, &scope).unwrap();
    fs::create_dir(f.home().join("pages")).unwrap();
    fs::write(f.home().join("pages/z"), b"blocking outside file").unwrap();
    assert!(store.install(&history, "partial", &scope).is_err());
    assert_eq!(
        store.inspect(&history, "partial", &scope).unwrap().phase,
        Phase::Indeterminate
    );
    assert_eq!(fs::read(f.home().join("pages/a.md")).unwrap(), b"a\n");
    fs::rename(
        f.home().join("pages/z"),
        f.home().join("retained-outside-file"),
    )
    .unwrap();
    let reopened = f.store();
    assert_eq!(
        reopened.install(&history, "partial", &scope).unwrap().phase,
        Phase::FilesInstalled
    );
    assert_eq!(
        reopened.publish(&history, "partial", &scope).unwrap().phase,
        Phase::SavedLocal
    );
    assert_eq!(
        fs::read(f.home().join("retained-outside-file")).unwrap(),
        b"blocking outside file"
    );
}
/// Known mutable-v2 bytes retain opaque fields exactly, never a lossy metadata projection.
const MARKER:&[u8]=b"{\"version\":2,\"library_id\":\"lib\",\"name\":\"new\",\"text_root\":\"pages\",\"mounts\":[],\"convention_version\":\"0.2\",\"exposure\":{\"mode\":\"off\",\"sensitive\":false,\"excluded_paths\":[],\"transports\":[]},\"opaque\":{\"exact\":1e2}}";
/// A real competing parent after staging causes a partial UNMARKED root; explicit reopen resumes safely.
#[test]
fn initializer_marker_last_and_explicit_recovery_preserve_competitor() {
    let f = Fixture::new();
    let root = f.parent.path().join("new-home");
    fs::create_dir(&root).unwrap();
    let store = Store::open(&root, "lib", "writer-a", f.policy.clone()).unwrap();
    let mut holding = f.preflight_holding();
    let pre = Preflight {
        holding: &holding,
        budget: f.claim.budget(),
    };
    let seeds = [
        Seed {
            path: "omni-knowledge.json",
            bytes: MARKER,
        },
        Seed {
            path: "pages/a.md",
            bytes: b"first\n",
        },
        Seed {
            path: "pages/z/b.md",
            bytes: b"second\n",
        },
    ];
    store.stage_initialization("init", &seeds, &pre).unwrap();
    assert!(!root.join("omni-knowledge.json").exists());
    fs::create_dir(root.join("pages")).unwrap();
    fs::write(root.join("pages/z"), b"competing file").unwrap();
    match store.resume_initialization("init", &pre).unwrap() {
        InitOutcome::Partial {
            marker_present,
            confirmed_installed,
            ..
        } => {
            assert_eq!(marker_present, Some(false));
            assert!(confirmed_installed.contains(&"pages/a.md".into()));
        }
        _ => panic!("unexpected complete initialization"),
    }
    assert!(!root.join("omni-knowledge.json").exists());
    fs::rename(root.join("pages/z"), root.join("retained-competitor")).unwrap();
    assert!(matches!(
        store.resume_initialization("init", &pre).unwrap(),
        InitOutcome::Initialized { .. }
    ));
    assert_eq!(fs::read(root.join("omni-knowledge.json")).unwrap(), MARKER);
    assert_eq!(
        fs::read(root.join("retained-competitor")).unwrap(),
        b"competing file"
    );
    assert!(matches!(
        store.inspect_initialization("init", &pre).unwrap(),
        InitOutcome::Initialized { .. }
    ));
    holding.finish().unwrap();
}
/// Resuming initialization must preserve a damaged proof and refuse a completed outcome.
#[test]
fn damaged_initialization_receipt_refuses_completion() {
    let f = Fixture::new();
    let root = f.parent.path().join("new-home");
    fs::create_dir(&root).unwrap();
    let store = Store::open(&root, "lib", "writer-a", f.policy.clone()).unwrap();
    let mut holding = f.preflight_holding();
    let pre = Preflight {
        holding: &holding,
        budget: f.claim.budget(),
    };
    let seeds = [Seed {
        path: "omni-knowledge.json",
        bytes: MARKER,
    }];
    assert!(matches!(
        store.initialize("init", &seeds, &pre).unwrap(),
        InitOutcome::Initialized { .. }
    ));
    let path = receipt_path(&root, "init", "initialized.json");
    fs::write(&path, b"{").unwrap();
    assert!(matches!(
        store.inspect_initialization("init", &pre),
        Err(Error::Recovery)
    ));
    let outcome = store.resume_initialization("init", &pre);
    holding.finish().unwrap();
    assert_eq!(fs::read(path).unwrap(), b"{");
    match outcome {
        Ok(InitOutcome::Initialized { .. }) => panic!("damaged receipt reported Initialized"),
        Ok(InitOutcome::Partial { cause, .. }) | Err(cause) => assert_eq!(cause, Error::Recovery),
    }
}

/// Colliding templates refuse before any payload or manifest is installed; original data survives.
#[test]
fn initializer_preflight_refuses_existing_destination() {
    let f = Fixture::new();
    let root = f.parent.path().join("collision-home");
    fs::create_dir_all(root.join("pages")).unwrap();
    fs::write(root.join("pages/a.md"), b"authored").unwrap();
    let store = Store::open(&root, "lib", "writer-a", f.policy.clone()).unwrap();
    let mut holding = f.preflight_holding();
    let pre = Preflight {
        holding: &holding,
        budget: f.claim.budget(),
    };
    assert!(matches!(
        store.initialize(
            "init-collision",
            &[
                Seed {
                    path: "omni-knowledge.json",
                    bytes: MARKER
                },
                Seed {
                    path: "pages/a.md",
                    bytes: b"candidate"
                }
            ],
            &pre
        ),
        Err(Error::Conflict)
    ));
    assert_eq!(fs::read(root.join("pages/a.md")).unwrap(), b"authored");
    assert!(!root.join("omni-knowledge.json").exists());
    assert!(!root.join("journal").exists());
    holding.finish().unwrap();
}
/// Actual copy verifies destination bytes, corrects marker naming and never deletes/mutates its source.
#[test]
fn import_copies_original_and_renames_reserved_marker() {
    let f = Fixture::new();
    let store = f.store();
    let source = f.parent.path().join("original.json");
    fs::write(&source, b"original bytes\n").unwrap();
    let source_file = File::open(&source).unwrap();
    let mut holding = f.preflight_holding();
    let pre = Preflight {
        holding: &holding,
        budget: f.claim.budget(),
    };
    let imported = store
        .import_copy(
            "copy",
            &source_file,
            "raw/managed/omni-knowledge.json",
            &pre,
        )
        .unwrap();
    assert_eq!(imported.path, "raw/managed/omni-knowledge.asset.json");
    assert_eq!(
        fs::read(f.home().join(&imported.path)).unwrap(),
        b"original bytes\n"
    );
    assert_eq!(fs::read(&source).unwrap(), b"original bytes\n");
    assert_eq!(
        store.inspect_import("copy", &pre).unwrap().version,
        imported.version
    );
    assert!(matches!(
        store.import_copy("copy-other", &source_file, &imported.path, &pre),
        Err(Error::Conflict)
    ));
    holding.finish().unwrap();
}

/// Explicit current native read owner for this already selected disposable home.
struct ReadOwner(Arc<AtomicU64>);
impl knowledge_local::LocalReadPolicy for ReadOwner {
    /// Real selected ordinary-local facts, never a manifest/wire grant.
    fn decide(&self) -> knowledge_local::ReadDecision {
        knowledge_local::ReadDecision::Admit(knowledge_local::CurrentAdmission {
            library_id: "lib".into(),
            mount_id: None,
            revision: self.0.load(Ordering::Acquire),
            locality: knowledge_local::LocalityPremise::OrdinaryLocal,
            outside_scope: vec![knowledge_core::data::RelativePath::new("journal").unwrap()],
        })
    }
}
/// Read the selected records on a fresh handle, optionally reconciling the listing first.
fn selected_sources(f: &Fixture, pre: &Preflight<'_>, reconcile: bool) -> TrackingSnapshot {
    let mount =
        knowledge_local::LocalMount::open(&f.home(), "lib", None, ReadOwner(f.policy.0.clone()))
            .unwrap();
    if reconcile {
        let report = f
            .store()
            .reconcile_local(
                &mount,
                ReconcileOptions {
                    verify_bytes: true,
                    schedule: Schedule::Manual,
                },
                pre,
            )
            .unwrap();
        assert!(report.complete);
    }
    f.store().snapshot(&mount, pre).unwrap()
}

/// Install deletes two names. Only the file that lost its last name loses its live claim.
#[test]
fn installed_deletion_preserves_other_links_across_restart() {
    let f = Fixture::new();
    let history = f.history();
    let base = save_confirmed_merge_fixture_base(&f, &history);
    let (a, b, kept) = ("pages/a.md", "pages/b.md", "pages/kept.md");
    fs::hard_link(f.home().join(b), f.home().join(kept)).unwrap();
    let mut holding = f.preflight_holding();
    let pre = Preflight {
        holding: &holding,
        budget: Budget {
            max_memory_bytes: 16 * M,
            ..f.claim.budget()
        },
    };
    let before = selected_sources(&f, &pre, true);
    let owner = |name: &str| {
        before
            .records
            .iter()
            .find(|r| r.paths.iter().any(|path| path == name))
            .unwrap()
            .source_id
            .clone()
    };
    let (single, linked) = (owner(a), owner(b));
    assert_eq!(owner(kept), linked);
    let expected = [a, b].map(|path| Expected {
        path: path.into(),
        version: f.store().observe(path, &f.scope()).unwrap(),
    });
    let request = request("remove", Some(base), &[(a, None), (b, None)]);
    f.store()
        .prepare(&history, &request, &expected, &f.scope())
        .unwrap();

    /// Revoke while the replacement is staged. A reader must leave recovery to the next writer.
    struct StopBeforeReplacement {
        policy: Policy,
        journal: PathBuf,
        existing: usize,
    }
    impl WritePolicy for StopBeforeReplacement {
        /// Stop before the new state becomes visible, without assuming a scratch filename.
        fn current(&self) -> Result<WriteContext, Error> {
            if fs::read_dir(&self.journal).unwrap().count() > self.existing {
                return Err(Error::Context);
            }
            self.policy.current()
        }
    }
    let journal = f.home().join("journal");
    let existing = fs::read_dir(&journal).unwrap().count();
    let interrupted = Store::open(
        &f.home(),
        "lib",
        "writer-a",
        StopBeforeReplacement {
            policy: f.policy.clone(),
            journal: journal.clone(),
            existing,
        },
    )
    .unwrap();
    assert!(matches!(
        interrupted.install(&history, "remove", &f.scope()),
        Err(Error::Context)
    ));
    drop(interrupted);
    assert_eq!(fs::read(f.home().join(a)).unwrap(), b"base a\n");
    assert_eq!(fs::read(f.home().join(b)).unwrap(), b"base b\n");
    assert_eq!(
        selected_sources(&f, &pre, false).generation,
        before.generation
    );
    assert!(fs::read_dir(&journal).unwrap().count() > existing);
    let installed = f.store().install(&history, "remove", &f.scope()).unwrap();
    assert_eq!(installed.phase, Phase::FilesInstalled);
    assert!(!f.home().join(a).exists() && !f.home().join(b).exists());
    assert_eq!(fs::read(f.home().join(kept)).unwrap(), b"base b\n");
    let check_links = |view: &TrackingSnapshot| {
        let survivor = view.records.iter().find(|r| r.source_id == linked).unwrap();
        assert_eq!(survivor.availability, Availability::Available);
        assert_eq!(survivor.paths, [kept]);
        assert_eq!(survivor.stat.path.as_str(), kept);
    };
    let stopped = selected_sources(&f, &pre, false);
    check_links(&stopped);
    let withdrawn = stopped
        .records
        .iter()
        .find(|r| r.source_id == single)
        .unwrap();
    assert_eq!(
        withdrawn.availability,
        Availability::Unavailable(Unavailable::Unknown)
    );
    assert!(
        !stopped
            .records
            .iter()
            .any(|r| r.availability == Availability::Available
                && r.paths.iter().any(|name| name == a || name == b))
    );

    fs::write(f.home().join(a), "replacement").unwrap();
    let current = selected_sources(&f, &pre, true);
    check_links(&current);
    assert!(
        current
            .records
            .iter()
            .any(|r| r.source_id == single && r.deleted())
    );
    let replacement = current
        .records
        .iter()
        .find(|r| r.availability == Availability::Available && r.paths == [a])
        .unwrap();
    assert_ne!(replacement.source_id, single);
    assert_ne!(replacement.source_id, linked);
    drop((before, stopped, current));
    holding.finish().unwrap();
}

/// Real pre-verification holding enables full hashing; settled holding refuses reuse.
#[test]
fn actual_local_verification_needs_no_fabricated_digest() {
    use knowledge_core::{
        backend::{BackendError, ByteRange, MountBackend},
        data::RelativePath,
    };
    let f = Fixture::new();
    fs::create_dir(f.home().join("pages")).unwrap();
    fs::write(f.home().join("pages/a.md"), b"source bytes").unwrap();
    let mount =
        knowledge_local::LocalMount::open(&f.home(), "lib", None, ReadOwner(f.policy.0.clone()))
            .unwrap();
    let mut holding = f.preflight_holding();
    let budget = Budget {
        max_memory_bytes: 8 * M,
        ..f.claim.budget()
    };
    let path = RelativePath::new("pages/a.md").unwrap();
    let stat = mount.stat(&path, budget).unwrap().snapshot.unwrap();
    let version = mount.verify(&path, budget, &holding).unwrap();
    for evidence in [&stat, &version.snapshot] {
        if let Some(file) = &evidence.file_id {
            assert!(
                file.volume_id.is_none(),
                "a source version must survive a device renumbering"
            );
        }
    }
    assert_eq!(
        version.digest.as_str(),
        format!(
            "{:x}",
            Sha256::digest(fs::read(f.home().join("pages/a.md")).unwrap())
        )
    );
    assert_eq!(
        mount
            .open_range(&version, ByteRange::new(0, 6).unwrap(), budget)
            .unwrap()
            .bytes,
        b"source"
    );
    holding.finish().unwrap();
    assert!(matches!(
        mount.verify(&path, budget, &holding),
        Err(BackendError::InvalidRequest)
    ));
}
/// Actual Linux inotify: startup/new-directory gaps require scans; close settles exact native resources.
#[cfg(target_os = "linux")]
#[test]
fn native_watch_is_hint_only_and_retains_actual_process_memory() {
    use knowledge_core::backend::{Enumeration, MountBackend};
    let f = Fixture::new();
    fs::create_dir(f.home().join("pages")).unwrap();
    fs::write(f.home().join("pages/a.md"), b"old").unwrap();
    let mount =
        knowledge_local::LocalMount::open(&f.home(), "lib", None, ReadOwner(f.policy.0.clone()))
            .unwrap();
    let baseline = f.account.status().unwrap().reserved.memory_bytes;
    let budget = Budget {
        max_memory_bytes: M,
        ..f.claim.budget()
    };
    let mut watch = mount.watch(budget).unwrap();
    assert_eq!(
        f.account.status().unwrap().reserved.memory_bytes,
        baseline + M
    );
    let initial = watch.poll().unwrap();
    assert!(initial.reconciliation_required && initial.coverage_complete);
    let actual = mount.list(None, budget).unwrap();
    assert!(matches!(actual, Enumeration::Complete { .. }));
    let mut inventory = File::create(f.parent.path().join("durable-watch-inventory.json")).unwrap();
    serde_json::to_writer(&mut inventory, &actual).unwrap();
    inventory.sync_all().unwrap();
    drop(inventory);
    assert!(
        !watch
            .acknowledge_reconciliation(initial.epoch)
            .unwrap()
            .reconciliation_required
    );
    fs::write(f.home().join("pages/a.md"), b"outside changed").unwrap();
    let changed = watch.poll().unwrap();
    assert!(changed.epoch > initial.epoch && changed.reconciliation_required);
    fs::create_dir(f.home().join("pages/new-directory")).unwrap();
    let gap = watch.poll().unwrap();
    assert!(!gap.coverage_complete && gap.reconciliation_required);
    assert!(
        watch
            .acknowledge_reconciliation(gap.epoch)
            .unwrap()
            .reconciliation_required
    );
    drop(watch);
    assert_eq!(f.account.status().unwrap().reserved.memory_bytes, baseline);
}

/// Git publication alone proves neither a local save nor an admitted published snapshot.
#[test]
fn git_published_alone_does_not_prove_saved_local() {
    let f = Fixture::new();
    let store = f.store();
    let history = f.history();
    let scope = f.scope();
    let req = request("git-only", None, &[("pages/a.md", Some("candidate\n"))]);
    let p = store
        .prepare(
            &history,
            &req,
            &[Expected {
                path: "pages/a.md".into(),
                version: None,
            }],
            &scope,
        )
        .unwrap();
    assert!(p.newly_prepared);
    history.publish("git-only", &f.claim).unwrap();
    let observed = store.inspect(&history, "git-only", &scope).unwrap();
    assert_ne!(observed.phase, Phase::SavedLocal);
    assert!(!observed.current_matches);
    assert!(!f.home().join("pages/a.md").exists());
    assert!(matches!(
        store.accepted_snapshot(&history, &scope),
        Err(Error::Indeterminate)
    ));
}
/// Actual replacement preserves displaced original bytes in visible same-filesystem recovery.
#[test]
fn replacement_preserves_actual_original_and_immutable_git() {
    let f = Fixture::new();
    let store = f.store();
    let history = f.history();
    let scope = f.scope();
    fs::create_dir(f.home().join("pages")).unwrap();
    fs::write(f.home().join("pages/a.md"), b"original\n").unwrap();
    let mut holding = f.preflight_holding();
    let pre = Preflight {
        holding: &holding,
        budget: Budget {
            max_memory_bytes: 16 * M,
            ..f.claim.budget()
        },
    };
    let original_id = selected_sources(&f, &pre, true)
        .records
        .into_iter()
        .find(|r| r.paths == ["pages/a.md"])
        .unwrap()
        .source_id;
    let expected = [Expected {
        path: "pages/a.md".into(),
        version: store.observe("pages/a.md", &scope).unwrap(),
    }];
    let req = request("replace", None, &[("pages/a.md", Some("replacement\n"))]);
    assert_eq!(
        store
            .apply(&history, &req, &expected, &scope)
            .unwrap()
            .phase,
        Phase::SavedLocal
    );
    assert_eq!(
        fs::read(f.home().join("pages/a.md")).unwrap(),
        b"replacement\n"
    );
    let lane = format!("{:x}", Sha256::digest(b"replace"));
    assert_eq!(
        fs::read(f.home().join("journal/recovery").join(lane).join("old-0")).unwrap(),
        b"original\n"
    );
    // An ordinary listing between publication and retry must preserve every saved receipt.
    let journal = f.home().join("journal/writer-a.jsonl");
    let original = fs::read(&journal).unwrap();
    let selected = selected_sources(&f, &pre, true);
    assert!(
        selected
            .records
            .iter()
            .any(|r| r.availability == Availability::Available
                && r.paths == ["pages/a.md"]
                && r.source_id == original_id)
    );
    drop(selected);
    holding.finish().unwrap();
    assert!(
        fs::read(journal).unwrap() == original,
        "a listing changed publication records"
    );
    assert_eq!(
        store
            .apply(&history, &req, &expected, &scope)
            .unwrap()
            .phase,
        Phase::SavedLocal
    );
}
/// Malformed native tail remains byte-for-byte retained; no new payload or false saved result is emitted.
#[test]
fn malformed_tail_is_reported_without_discard_or_repair() {
    use std::io::Write;
    let f = Fixture::new();
    let store = f.store();
    let history = f.history();
    let scope = f.scope();
    let req = request("before-tail", None, &[("pages/a.md", Some("saved\n"))]);
    let saved = store
        .apply(
            &history,
            &req,
            &[Expected {
                path: "pages/a.md".into(),
                version: None,
            }],
            &scope,
        )
        .unwrap();
    assert_eq!(saved.phase, Phase::SavedLocal);
    let path = f.home().join("journal/writer-a.jsonl");
    let mut outside = fs::OpenOptions::new().append(true).open(&path).unwrap();
    outside.write_all(b"{truncated").unwrap();
    outside.sync_all().unwrap();
    drop(outside);
    let damaged = fs::read(&path).unwrap();
    assert!(matches!(
        store.inspect(&history, "before-tail", &scope),
        Err(Error::Recovery)
    ));
    let later = request(
        "after-tail",
        history.head(&f.claim).unwrap(),
        &[("pages/b.md", Some("must not install\n"))],
    );
    assert!(matches!(
        store.prepare(
            &history,
            &later,
            &[Expected {
                path: "pages/b.md".into(),
                version: None
            }],
            &scope
        ),
        Err(Error::Recovery)
    ));
    assert_eq!(fs::read(&path).unwrap(), damaged);
    assert_eq!(fs::read(f.home().join("pages/a.md")).unwrap(), b"saved\n");
    assert!(!f.home().join("pages/b.md").exists());
}

/// Synchronous scratch returns preserve aggregate charge and refuse adoption by a later reconnect generation.
#[test]
fn synchronous_loan_rejoins_only_original_live_generation() {
    use knowledge_core::admission::Error as AdmissionError;
    let f = Fixture::new();
    let baseline = f.account.status().unwrap().reserved.memory_bytes;
    let mut loan = f
        .account
        .split_claim(
            &f.claim,
            f.key(),
            Reservation {
                memory_bytes: M,
                temporary_bytes: 0,
            },
        )
        .unwrap();
    assert_eq!(f.account.status().unwrap().reserved.memory_bytes, baseline);
    f.account
        .rejoin_claim(&mut loan, &f.claim, f.key())
        .unwrap();
    assert!(matches!(loan.remaining(), Err(AdmissionError::Stale)));
    assert_eq!(f.account.status().unwrap().reserved.memory_bytes, baseline);
    let recipe = ContentDigest::new(format!(
        "{:x}",
        Sha256::digest(b"actual scratch reconnect test recipe")
    ))
    .unwrap();
    let key = Key {
        recipe: &recipe,
        processor: &recipe,
        ..f.key()
    };
    f.account
        .submit(Submission {
            operation_id: "loan-reconnect",
            job_id: "loan-reconnect",
            key,
            budget: Budget {
                max_memory_bytes: 2 * M,
                ..f.claim.budget()
            },
            reservation: Reservation {
                memory_bytes: 2 * M,
                temporary_bytes: 0,
            },
            priority: Priority::Normal,
            max_attempts: 2,
        })
        .unwrap();
    let old = f
        .account
        .queue()
        .claim(std::time::Instant::now())
        .unwrap()
        .unwrap();
    let mut loan = f
        .account
        .split_claim(
            &old,
            key,
            Reservation {
                memory_bytes: M,
                temporary_bytes: 0,
            },
        )
        .unwrap();
    f.account
        .queue()
        .settle(&old, key, Outcome::Offline)
        .unwrap();
    f.account.queue().reconnect(old.job(), key).unwrap();
    let new = f
        .account
        .queue()
        .claim(std::time::Instant::now())
        .unwrap()
        .unwrap();
    let before = f.account.status().unwrap().reserved;
    assert_eq!(old.stop_requested(key), Err(JobError::StaleClaim));
    assert_eq!(new.stop_requested(key), Ok(None));
    assert_eq!(
        new.stop_requested(Key {
            context: "other-native-context",
            ..key
        }),
        Err(JobError::Context)
    );
    assert!(matches!(
        f.account.rejoin_claim(&mut loan, &new, key),
        Err(AdmissionError::Stale)
    ));
    assert_eq!(f.account.status().unwrap().reserved, before);
    assert_eq!(loan.remaining().unwrap().memory_bytes, M);
    // No payload/worker was ever allocated for this promise-only contract case.
    loan.finish().unwrap();
    f.account
        .queue()
        .settle(&new, key, Outcome::Completed)
        .unwrap();
    f.account.queue().retire(new.job(), key).unwrap();
    assert_eq!(f.account.status().unwrap().reserved.memory_bytes, baseline);
}

/// Publication re-admits retained accepted/proposal paths under current exclusions and text-root.
#[test]
fn publication_readmits_current_exclusions_and_text_root() {
    for mode in 0..3 {
        let f = Fixture::new();
        let policy = MutablePolicy(Arc::new(Mutex::new(f.policy.current().unwrap())));
        let store = Store::open(&f.home(), "lib", "writer-a", policy.clone()).unwrap();
        let history = f.history();
        let path = "pages/a.md";
        let mut req = request("revoke-publish", None, &[(path, Some("approved\n"))]);
        if mode == 1 {
            req.destination = Destination::Proposal {
                proposal_id: "proposal-revoke".into(),
            };
        }
        let expected = [Expected {
            path: path.into(),
            version: None,
        }];
        store
            .prepare(&history, &req, &expected, &f.scope())
            .unwrap();
        if mode != 1 {
            store
                .install(&history, &req.operation_id, &f.scope())
                .unwrap();
        }
        let before = history.inspect(&req.operation_id, &f.claim).unwrap();
        let journal = fs::read(f.home().join("journal/writer-a.jsonl")).unwrap();
        {
            let mut current = policy.0.lock().unwrap();
            current.revision += 1;
            match mode {
                0 | 1 => current.outside_scope.push("pages".into()),
                _ => current.text_root = "wiki".into(),
            }
        }
        assert!(matches!(
            store.publish(&history, &req.operation_id, &f.scope()),
            Err(Error::Context)
        ));
        assert_eq!(
            history.inspect(&req.operation_id, &f.claim).unwrap(),
            before
        );
        assert_eq!(
            fs::read(f.home().join("journal/writer-a.jsonl")).unwrap(),
            journal
        );
    }
}

/// Raw selection is freshly gated; the text-only Git owner independently refuses raw history.
#[test]
fn raw_policy_revocation_and_text_history_prerequisite() {
    let f = Fixture::new();
    let policy = MutablePolicy(Arc::new(Mutex::new(f.policy.current().unwrap())));
    policy.0.lock().unwrap().raw_original_writes = true;
    let store = Store::open(&f.home(), "lib", "writer-a", policy.clone()).unwrap();
    let history = f.history();
    let ordinary = "ordinary.txt";
    let outside = request("outside", None, &[(ordinary, Some("text\n"))]);
    let absent = [Expected {
        path: ordinary.into(),
        version: None,
    }];
    assert!(matches!(
        store.prepare(&history, &outside, &absent, &f.scope()),
        Err(Error::Context)
    ));
    assert!(store.observe("raw/a.md", &f.scope()).unwrap().is_none());
    let req = request("raw-not-text", None, &[("raw/a.md", Some("raw\n"))]);
    let expected = [Expected {
        path: "raw/a.md".into(),
        version: None,
    }];
    assert!(matches!(
        store.prepare(&history, &req, &expected, &f.scope()),
        Err(Error::History(knowledge_history::Error::Invalid))
    ));
    policy.0.lock().unwrap().raw_original_writes = false;
    assert!(matches!(
        store.observe("raw/a.md", &f.scope()),
        Err(Error::Context)
    ));
    assert!(!f.home().join("raw/a.md").exists());
}

/// Policy, stop, and actual child-root changes after journal/hash work stop before displacement.
#[test]
fn displacement_rechecks_policy_and_stop_after_installing_record() {
    for action in 0..3 {
        let f = Fixture::new();
        let history = f.history();
        fs::create_dir(f.home().join("pages")).unwrap();
        fs::write(f.home().join("pages/a.md"), b"owned original\n").unwrap();
        let expected = [Expected {
            path: "pages/a.md".into(),
            version: f.store().observe("pages/a.md", &f.scope()).unwrap(),
        }];
        let store = Store::open(
            &f.home(),
            "lib",
            "writer-a",
            InstallingPolicy {
                context: f.policy.current().unwrap(),
                home: f.home(),
                claim: &f.claim,
                key: f.key(),
                action,
            },
        )
        .unwrap();
        let req = request(
            "at-displacement",
            None,
            &[("pages/a.md", Some("replacement\n"))],
        );
        store
            .prepare(&history, &req, &expected, &f.scope())
            .unwrap();
        let before = f.account.status().unwrap().reserved;
        assert!(
            store
                .install(&history, &req.operation_id, &f.scope())
                .is_err()
        );
        assert_eq!(
            fs::read(f.home().join("pages/a.md")).unwrap(),
            b"owned original\n"
        );
        let op = format!("{:x}", Sha256::digest(req.operation_id.as_bytes()));
        assert!(
            !f.home()
                .join("journal/recovery")
                .join(op)
                .join("old-0")
                .exists()
        );
        assert_eq!(f.account.status().unwrap().reserved, before);
    }
}

/// Cancellation during controlled serialization stops before more writes or Git effects, retaining partial evidence.
#[test]
fn cancellation_during_control_write_retains_partial_evidence_without_settlement() {
    /// Actual owner requests a stop when the exclusive native intent has received its first byte.
    struct ControlPolicy<'a> {
        /// Normal current native fixture context.
        context: WriteContext,
        /// Actual selected intent file, not a synthetic progress counter.
        intent: std::path::PathBuf,
        /// Exact live execution and original full key.
        scope: Scope<'a>,
    }
    impl WritePolicy for ControlPolicy<'_> {
        /// Request cancellation at the actual native serialization boundary without releasing resources.
        fn current(&self) -> Result<WriteContext, Error> {
            if fs::metadata(&self.intent).is_ok_and(|m| m.len() > 0) {
                self.scope
                    .claim
                    .owner()
                    .cancel(self.scope.claim.job(), self.scope.key)
                    .unwrap();
            }
            Ok(self.context.clone())
        }
    }
    let f = Fixture::new();
    let history = f.history();
    let req = request("control-stop", None, &[("pages/a.md", Some("approved\n"))]);
    let expected = [Expected {
        path: "pages/a.md".into(),
        version: None,
    }];
    let op = format!("{:x}", Sha256::digest(req.operation_id.as_bytes()));
    let dir = f.home().join("journal/recovery").join(op);
    let store = Store::open(
        &f.home(),
        "lib",
        "writer-a",
        ControlPolicy {
            context: f.policy.current().unwrap(),
            intent: dir.join("intent.json"),
            scope: f.scope(),
        },
    )
    .unwrap();
    let before = f.account.status().unwrap().reserved;
    assert!(matches!(
        store.prepare(&history, &req, &expected, &f.scope()),
        Err(Error::Stopped(Cancellation::Requested))
    ));
    let partial = fs::read(dir.join("intent.json")).unwrap();
    assert!(!partial.is_empty());
    assert!(serde_json::from_slice::<serde_json::Value>(&partial).is_err());
    assert!(!dir.join("prepared.json").exists());
    assert!(!f.home().join("pages/a.md").exists());
    assert_eq!(f.account.status().unwrap().reserved, before);
    assert!(matches!(
        f.account
            .queue()
            .status(f.claim.job(), f.key())
            .unwrap()
            .state,
        State::Unsettled {
            cancellation: Some(Cancellation::Requested)
        }
    ));
}

/// Refuse the complete metadata/copy work plan before creating native bookkeeping or returning a loan.
#[test]
fn complete_scratch_and_copy_plan_precedes_effects() {
    let f = Fixture::new();
    let history = f.history();
    let store = f.store();
    let req = Request {
        operation_id: "preflight-metadata".into(),
        base: None,
        destination: Destination::Accepted,
        changes: (0..128)
            .map(|n| Change {
                path: format!("pages/{n}.md"),
                text: Some("x".into()),
            })
            .collect(),
    };
    let expected: Vec<_> = req
        .changes
        .iter()
        .map(|c| Expected {
            path: c.path.clone(),
            version: None,
        })
        .collect();
    let before = f.account.status().unwrap().reserved;
    let scope = Scope {
        scratch_bytes: 65536,
        ..f.scope()
    };
    assert!(matches!(
        store.prepare(&history, &req, &expected, &scope),
        Err(Error::Budget)
    ));
    assert!(!f.home().join("journal").exists());
    assert_eq!(f.account.status().unwrap().reserved, before);
    let req = request(
        "preflight-copies",
        None,
        &[("pages/large.md", Some(&"a".repeat(5 * M as usize)))],
    );
    let expected = [Expected {
        path: "pages/large.md".into(),
        version: None,
    }];
    assert!(matches!(
        store.prepare(&history, &req, &expected, &f.scope()),
        Err(Error::Budget)
    ));
    assert!(!f.home().join("journal").exists());
    assert_eq!(f.account.status().unwrap().reserved, before);
}

/// Changed evidence after staging/hash work cannot become unapproved installed bytes.
#[test]
fn changed_candidate_is_rejected_before_independent_copy_publication() {
    /// Change an owned candidate only after the real installing journal record exists.
    struct CandidatePolicy {
        /// Actual native approval remains unchanged; byte identity must still be checked at use.
        context: WriteContext,
        /// Actual selected disposable home.
        home: std::path::PathBuf,
        /// Exact operation-qualified evidence directory.
        evidence: std::path::PathBuf,
    }
    impl WritePolicy for CandidatePolicy {
        /// Inject actual in-place candidate drift during the displacement boundary.
        fn current(&self) -> Result<WriteContext, Error> {
            if fs::read_to_string(self.home.join("journal/writer-a.jsonl"))
                .unwrap_or_default()
                .contains("\"outcome\":\"installing\"")
            {
                fs::write(self.evidence.join("new-0"), b"not the approved candidate\n").unwrap();
            }
            Ok(self.context.clone())
        }
    }
    let f = Fixture::new();
    let history = f.history();
    fs::create_dir(f.home().join("pages")).unwrap();
    fs::write(f.home().join("pages/a.md"), b"owned original\n").unwrap();
    let expected = [Expected {
        path: "pages/a.md".into(),
        version: f.store().observe("pages/a.md", &f.scope()).unwrap(),
    }];
    let req = request(
        "candidate-drift",
        None,
        &[("pages/a.md", Some("approved candidate\n"))],
    );
    let op = format!("{:x}", Sha256::digest(req.operation_id.as_bytes()));
    let evidence = f.home().join("journal/recovery").join(op);
    let store = Store::open(
        &f.home(),
        "lib",
        "writer-a",
        CandidatePolicy {
            context: f.policy.current().unwrap(),
            home: f.home(),
            evidence: evidence.clone(),
        },
    )
    .unwrap();
    store
        .prepare(&history, &req, &expected, &f.scope())
        .unwrap();
    assert!(matches!(
        store.install(&history, &req.operation_id, &f.scope()),
        Err(Error::Recovery)
    ));
    assert!(fs::read(f.home().join("pages/a.md")).is_err());
    assert_eq!(
        fs::read(evidence.join("old-0")).unwrap(),
        b"owned original\n"
    );
    assert_eq!(
        fs::read(evidence.join("new-0")).unwrap(),
        b"not the approved candidate\n"
    );
}

/// In-place home editing must not mutate historical candidate and receipt evidence.
#[test]
fn saved_operation_survives_in_place_home_edit() {
    let f = Fixture::new();
    let store = f.store();
    let history = f.history();
    let req = request("immutable", None, &[("pages/a.md", Some("original\n"))]);
    let expected = [Expected {
        path: "pages/a.md".into(),
        version: None,
    }];
    assert_eq!(
        store
            .apply(&history, &req, &expected, &f.scope())
            .unwrap()
            .phase,
        Phase::SavedLocal
    );
    fs::write(f.home().join("pages/a.md"), b"external in-place edit\n").unwrap();
    let inspected = store.inspect(&history, "immutable", &f.scope()).unwrap();
    assert_eq!(inspected.phase, Phase::SavedLocal);
    assert!(!inspected.current_matches);
    assert_eq!(
        fs::read(f.home().join("pages/a.md")).unwrap(),
        b"external in-place edit\n"
    );
}

/// Cancellation and supersession stop the next phase without settling a live worker.
#[test]
fn stopped_claim_cannot_start_prepare_install_or_publish() {
    for phase in 0..3 {
        for superseded in [false, true] {
            let f = Fixture::new();
            let store = f.store();
            let history = f.history();
            let req = request("stop", None, &[("pages/a.md", Some("new bytes\n"))]);
            let expected = [Expected {
                path: "pages/a.md".into(),
                version: None,
            }];
            if phase > 0 {
                store
                    .prepare(&history, &req, &expected, &f.scope())
                    .unwrap();
            }
            if phase > 1 {
                store.install(&history, "stop", &f.scope()).unwrap();
            }
            if superseded {
                let replacement = Key {
                    version: &f.recipe,
                    ..f.key()
                };
                f.account
                    .queue()
                    .supersede(f.claim.job(), f.key(), replacement)
                    .unwrap();
            } else {
                f.account.queue().cancel(f.claim.job(), f.key()).unwrap();
            }
            let before = f.account.status().unwrap().reserved;
            let old = fs::read(f.home().join("journal/writer-a.jsonl")).ok();
            let result = match phase {
                0 => store.prepare(&history, &req, &expected, &f.scope()),
                1 => store.install(&history, "stop", &f.scope()),
                _ => store.publish(&history, "stop", &f.scope()),
            };
            assert!(result.is_err(), "stopped phase {phase} continued");
            assert_eq!(fs::read(f.home().join("journal/writer-a.jsonl")).ok(), old);
            assert_eq!(f.account.status().unwrap().reserved, before);
            assert!(matches!(
                f.account
                    .queue()
                    .status(f.claim.job(), f.key())
                    .unwrap()
                    .state,
                State::Unsettled {
                    cancellation: Some(_)
                }
            ));
        }
    }
}
