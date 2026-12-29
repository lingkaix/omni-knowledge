//! Native source identity, durable selection, monitoring and migration through Storage.
use knowledge_core::{
    admission::{Account, Configuration, Decision, Holding, Origin, Scheduling},
    backend::{Availability, Budget, Unavailable},
    jobs::Reservation,
};
use knowledge_local::{
    CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, MonitorPolicy, ReadDecision,
    TrackingMode,
};
use knowledge_storage::*;
use std::{
    fs::{self, File},
    sync::{Mutex, MutexGuard, OnceLock},
    time::Duration,
};
#[path = "tracking/readonly.rs"]
mod readonly;
const M: u64 = 1024 * 1024;
/// Serialize only this process-owned real fixture account.
static SERIAL: Mutex<()> = Mutex::new(());
/// Native selected cache remains alive while the actual process account holds its directory.
static CACHE: OnceLock<tempfile::TempDir> = OnceLock::new();
/// Explicit admitted native fixture owner; declaration data is not permission.
#[derive(Clone)]
struct Owner;
impl WritePolicy for Owner {
    /// Actual fixture admission, with no remote/transport or raw-original write grant.
    fn current(&self) -> Result<WriteContext, Error> {
        Ok(WriteContext {
            library_id: "tracking-fixture".into(),
            revision: 1,
            text_root: "pages".into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: vec![],
        })
    }
}
impl LocalReadPolicy for Owner {
    /// Ordinary selected fixture root with actual runtime-internal exclusions.
    fn decide(&self) -> ReadDecision {
        ReadDecision::Admit(CurrentAdmission {
            library_id: "tracking-fixture".into(),
            mount_id: None,
            revision: 1,
            locality: LocalityPremise::OrdinaryLocal,
            outside_scope: vec![
                knowledge_core::data::RelativePath::new("journal").unwrap(),
                knowledge_core::data::RelativePath::new(".omni").unwrap(),
            ],
        })
    }
}
/// Own exact native disposable resources; no synthetic verified original is needed for metadata scanning.
struct Fixture {
    /// Serialization lifetime.
    _serial: MutexGuard<'static, ()>,
    /// Actual canonical parent, including macOS /var alias correction.
    parent: tempfile::TempDir,
    /// Real process budget token retained through every native/result lifetime.
    holding: Holding,
    /// Actual one account.
    account: &'static Account,
}
impl Fixture {
    /// Bind native private roots and reserve before metadata/hash/candidate allocation.
    fn new() -> Self {
        Self::with_exclusions(&[])
    }

    /// Initialize the library selection through Storage before any source is tracked.
    fn with_exclusions(excluded: &[String]) -> Self {
        let serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        let cache = CACHE.get_or_init(|| {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::Builder::new()
                .prefix("tracking-cache-")
                .tempdir_in(&tmp)
                .unwrap();
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            dir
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
                    max_records: 4096,
                    max_descriptor_bytes: 4 * M as usize,
                    per_mount: 1,
                },
            )
            .unwrap(),
        };
        let parent = tempfile::Builder::new()
            .prefix("tracking-home-")
            .tempdir_in(tmp)
            .unwrap();
        let holding = match account
            .reserve(
                Reservation {
                    memory_bytes: 32 * M,
                    temporary_bytes: 0,
                },
                Origin::BeforeVerification,
            )
            .unwrap()
        {
            Decision::Ready(h) => h,
            _ => panic!("fixture contention"),
        };
        let fixture = Self {
            _serial: serial,
            parent,
            holding,
            account,
        };
        Self::initialize_with_exclusions(fixture.root(), &fixture.preflight(), excluded);
        fixture
    }

    /// Initialize an independent home through the same owner used by the primary fixture.
    fn initialize(root: &std::path::Path, preflight: &Preflight<'_>) {
        Self::initialize_with_exclusions(root, preflight, &[]);
    }

    /// Pass the authored rules in the initial manifest so every writer sees the same library.
    fn initialize_with_exclusions(
        root: &std::path::Path,
        preflight: &Preflight<'_>,
        excluded: &[String],
    ) {
        let marker = serde_json::to_vec(&serde_json::json!({
            "version":2, "library_id":"tracking-fixture", "name":"tracking", "text_root":"pages",
            "mounts":[], "convention_version":"0.2", "index_exclude":excluded,
            "exposure":{"mode":"off","sensitive":false,"excluded_paths":[],"transports":[]}
        }))
        .unwrap();
        let seed = Seed {
            path: "omni-knowledge.json",
            bytes: &marker,
        };
        let init = Store::open(root, "tracking-fixture", "setup", Owner).unwrap();
        assert!(matches!(
            init.initialize("setup", &[seed], preflight).unwrap(),
            InitOutcome::Initialized { .. }
        ));
        fs::create_dir_all(root.join("pages")).unwrap();
    }
    /// Selected actual native home.
    fn root(&self) -> &std::path::Path {
        self.parent.path()
    }
    /// Real native writer bound to current owner.
    fn store(&self) -> Store<Owner> {
        Store::open(self.root(), "tracking-fixture", "tracking-writer", Owner).unwrap()
    }
    /// Real native read backend, not a fake metadata source.
    fn mount(&self) -> LocalMount<Owner> {
        LocalMount::open(self.root(), "tracking-fixture", None, Owner).unwrap()
    }
    /// Whole actual per-operation work plan, with separately retained real resources.
    fn preflight(&self) -> Preflight<'_> {
        Preflight {
            holding: &self.holding,
            budget: Budget {
                max_files: 10000,
                max_bytes: 16 * M,
                max_millis: 60000,
                max_memory_bytes: 32 * M,
            },
        }
    }
    /// Read only the state a fresh caller can select.
    fn snapshot(&self) -> TrackingSnapshot {
        self.store()
            .snapshot(&self.mount(), &self.preflight())
            .unwrap()
    }

    /// Require a single live owner of this name.
    fn live_id(&self, path: &str) -> String {
        let mut matches = self.snapshot().records.into_iter().filter(|r| {
            r.availability == Availability::Available && r.paths.iter().any(|p| p == path)
        });
        let row = matches.next().expect("expected live path");
        assert!(matches.next().is_none(), "a path has two owners");
        row.source_id
    }

    /// Require the old ID to survive as a tombstone with no live association.
    fn assert_deleted(&self, id: &str) {
        let mut rows = self
            .snapshot()
            .records
            .into_iter()
            .filter(|r| r.source_id == id);
        assert_eq!(
            rows.next().expect("missing tombstone").availability,
            Availability::Unavailable(Unavailable::Deleted)
        );
        assert!(rows.next().is_none(), "a deleted ID was reused");
    }

    /// Perform actual selected source verification/reconciliation.
    fn scan(&self) -> Reconciled {
        self.scan_mount(&self.mount())
    }

    /// Reconcile with the evidence available from the selected mount.
    fn scan_mount(&self, mount: &LocalMount<impl LocalReadPolicy>) -> Reconciled {
        self.store()
            .reconcile_local(
                mount,
                ReconcileOptions {
                    verify_bytes: true,
                    schedule: Schedule::StartupPeriodic,
                },
                &self.preflight(),
            )
            .unwrap()
    }
}
impl Drop for Fixture {
    /// Native methods are synchronous; settle only after their file/owned buffer lifetimes ended.
    fn drop(&mut self) {
        let _ = self.holding.finish();
    }
}
/// Moving over an occupied name retires its displaced ID without changing the earlier view.
#[test]
fn a_reader_keeps_one_view_across_replacement_by_rename() {
    let f = Fixture::new();
    let (a, b) = ("pages/a.md", "pages/b.md");
    for path in [a, b] {
        fs::write(f.root().join(path), "same bytes").unwrap();
    }
    assert!(f.scan().complete);
    let selected = f.snapshot();
    let (left, right) = (f.live_id(a), f.live_id(b));
    assert_ne!(left, right);
    let current = || {
        f.store()
            .tracking_is_current(&f.mount(), selected.generation, &f.preflight())
            .unwrap()
    };
    assert!(current());
    fs::rename(f.root().join(a), f.root().join(b)).unwrap();
    assert!(f.scan().complete);
    assert!(!current());
    assert_eq!(f.live_id(b), left);
    f.assert_deleted(&right);
    for (path, id) in [(a, left), (b, right)] {
        assert!(
            selected
                .records
                .iter()
                .any(|r| r.availability == Availability::Available
                    && r.source_id == id
                    && r.paths == [path])
        );
    }
}

/// An interrupted first write must not prevent the next ordinary scan from finding the source.
#[test]
fn first_scan_recovers_after_a_short_write() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Keep the process-wide size limit and SIGXFSZ handling private to this single test.
    if std::env::var_os("OMNI_SHORT_WRITE_CHILD").is_none() {
        let scratch = tempfile::tempdir().unwrap();
        let output = std::process::Command::new("sh")
            .args(["-c", "trap '' XFSZ; exec \"$@\"", "short-write"])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "first_scan_recovers_after_a_short_write",
                "--nocapture",
            ])
            .env("TMPDIR", scratch.path())
            .env("OMNI_SHORT_WRITE_CHILD", "1")
            .output()
            .unwrap();
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    /// Constrain subsequent writes at each admission boundary without targeting any storage layout.
    struct LimitAt(AtomicUsize);
    impl WritePolicy for LimitAt {
        /// Admit the normal operation, but let the OS interrupt writes from the selected check.
        fn current(&self) -> Result<WriteContext, Error> {
            if self.0.fetch_sub(1, Ordering::Relaxed) == 1 {
                setrlimit(
                    Resource::Fsize,
                    Rlimit {
                        current: Some(1),
                        ..getrlimit(Resource::Fsize)
                    },
                )
                .unwrap();
            }
            Owner.current()
        }
    }

    let original = getrlimit(Resource::Fsize);
    for boundary in 1.. {
        let f = Fixture::new();
        fs::write(f.root().join("pages/a.md"), "first").unwrap();
        let store = Store::open(
            f.root(),
            "tracking-fixture",
            "tracking-writer",
            LimitAt(AtomicUsize::new(boundary)),
        )
        .unwrap();
        let attempt = store.reconcile_local(
            &f.mount(),
            ReconcileOptions {
                verify_bytes: true,
                schedule: Schedule::StartupPeriodic,
            },
            &f.preflight(),
        );
        setrlimit(Resource::Fsize, original).unwrap();
        drop(store);
        if attempt.is_ok_and(|result| result.complete) {
            assert!(boundary > 1, "the fixture must exercise a short write");
            break;
        }
        let recovered = f.scan();
        assert!(recovered.complete);
        assert_eq!(recovered.verified, 1);
        let source = f.live_id("pages/a.md");
        assert!(f.scan().complete);
        assert_eq!(f.live_id("pages/a.md"), source);
    }
}

/// A save keeps the existing ID until a complete listing observes the path gone.
#[test]
fn atomic_save_and_confirmed_absence_have_distinct_identity_rules() {
    let f = Fixture::new();
    let path = "pages/note.md";
    let note = f.root().join(path);
    fs::write(&note, "before").unwrap();
    assert!(f.scan().complete);
    let id = f.live_id(path);
    let replacement = tempfile::NamedTempFile::new_in(f.root()).unwrap();
    fs::write(replacement.path(), "after").unwrap();
    replacement.persist(&note).unwrap();
    assert!(f.scan().complete);
    assert_eq!(f.live_id(path), id);
    fs::remove_file(&note).unwrap();
    assert!(f.scan().complete);
    fs::write(&note, "after").unwrap();
    assert!(f.scan().complete);
    assert_ne!(f.live_id(path), id);
    f.assert_deleted(&id);
}

/// An import records the absence it saw even if the process ends before the next listing.
#[test]
fn import_after_removal_keeps_the_previous_id_deleted_on_restart() {
    let f = Fixture::new();
    let path = "raw/note.md";
    fs::create_dir_all(f.root().join("raw")).unwrap();
    fs::write(f.root().join(path), "same").unwrap();
    assert!(f.scan().complete);
    let old = f.live_id(path);
    fs::remove_file(f.root().join(path)).unwrap();
    let mut source = tempfile::NamedTempFile::new_in(f.root().parent().unwrap()).unwrap();
    std::io::Write::write_all(&mut source, b"same").unwrap();
    let imported = f
        .store()
        .import_copy("add", source.as_file(), path, &f.preflight())
        .unwrap();
    let operations = f.root().join("journal/tracking-writer.jsonl");
    let proof = fs::read(&operations).unwrap();
    let interrupted = f.snapshot();
    let previous = interrupted
        .records
        .iter()
        .find(|row| row.source_id == old)
        .unwrap();
    assert_eq!(
        previous.availability,
        Availability::Unavailable(Unavailable::Unknown)
    );
    assert!(
        !interrupted
            .records
            .iter()
            .any(|record| record.availability == Availability::Available
                && record.paths.iter().any(|name| name == path))
    );

    assert!(f.scan().complete);
    assert_ne!(f.live_id(path), old);
    f.assert_deleted(&old);
    assert_eq!(
        f.store()
            .inspect_import("add", &f.preflight())
            .unwrap()
            .version,
        imported.version
    );
    assert!(
        fs::read(operations).unwrap() == proof,
        "a listing changed import records"
    );
}

/// A home with a recorded import cannot silently start over when its state is missing.
#[test]
fn recorded_operations_require_an_existing_selection() {
    let f = Fixture::new();
    let original = tempfile::NamedTempFile::new_in(f.root().parent().unwrap()).unwrap();
    fs::write(original.path(), "original").unwrap();
    f.store()
        .import_copy(
            "initial",
            original.as_file(),
            "raw/source.txt",
            &f.preflight(),
        )
        .unwrap();
    assert!(f.scan().complete);
    // Damage only this private library after a real operation has been recorded.
    fs::remove_file(f.root().join("journal/tracking.json")).unwrap();
    let before = readonly::tree(f.root());
    let open = || Store::open(f.root(), "tracking-fixture", "tracking-writer", Owner);
    assert!(
        open()
            .and_then(|store| store.snapshot(&f.mount(), &f.preflight()))
            .is_err()
    );
    assert!(
        open()
            .and_then(|store| store.reconcile_local(
                &f.mount(),
                ReconcileOptions {
                    verify_bytes: true,
                    schedule: Schedule::Manual,
                },
                &f.preflight()
            ))
            .is_err()
    );
    assert!(readonly::tree(f.root()) == before);
}

/// A known file keeps its ID when it moves, even when another file takes its old name.
#[test]
fn file_identity_precedes_path_when_both_files_are_present() {
    let f = Fixture::new();
    let (a, b, c) = ("pages/a.md", "pages/b.md", "pages/c.md");
    fs::write(f.root().join(a), "left").unwrap();
    fs::write(f.root().join(b), "right").unwrap();
    assert!(f.scan().complete);
    let (left, right) = (f.live_id(a), f.live_id(b));
    fs::rename(f.root().join(a), f.root().join(c)).unwrap();
    fs::rename(f.root().join(b), f.root().join(a)).unwrap();
    fs::write(f.root().join(b), "replacement").unwrap();
    assert!(f.scan().complete);
    assert_eq!(f.live_id(c), left);
    assert_eq!(f.live_id(a), right);
    assert!(![left, right].contains(&f.live_id(b)));
}

/// Equal bytes alone never associate a copy with a removed source or its surviving peer.
#[test]
fn copied_content_has_its_own_identity_after_removal() {
    for duplicate in [false, true] {
        let f = Fixture::new();
        let (a, b, c) = ("pages/a.md", "pages/b.md", "pages/c.md");
        fs::write(f.root().join(a), "same").unwrap();
        if duplicate {
            fs::copy(f.root().join(a), f.root().join(b)).unwrap();
        }
        assert!(f.scan().complete);
        let removed = f.live_id(a);
        let peer = duplicate.then(|| f.live_id(b));
        fs::copy(
            f.root().join(if duplicate { b } else { a }),
            f.root().join(c),
        )
        .unwrap();
        fs::remove_file(f.root().join(a)).unwrap();
        assert!(f.scan().complete);
        let copy = f.live_id(c);
        assert_ne!(copy, removed);
        f.assert_deleted(&removed);
        if let Some(peer) = peer {
            assert_eq!(f.live_id(b), peer);
            assert_ne!(copy, peer);
        }
    }
}

/// Both names of a renamed file identify it regardless of which name is listed first.
#[test]
fn renamed_source_and_its_hard_link_share_one_identity() {
    for (name, alias) in [("pages/a.md", "pages/z.md"), ("pages/z.md", "pages/a.md")] {
        let f = Fixture::new();
        let start = "pages/start.md";
        fs::write(f.root().join(start), "shared").unwrap();
        assert!(f.scan().complete);
        let original = f.live_id(start);
        fs::rename(f.root().join(start), f.root().join(name)).unwrap();
        assert!(f.scan().complete);
        assert_eq!(f.live_id(name), original);
        fs::hard_link(f.root().join(name), f.root().join(alias)).unwrap();
        for _ in 0..2 {
            assert!(f.scan().complete);
            let records = f.snapshot().records;
            assert_eq!(records.len(), 1);
            assert_eq!(records[0].source_id, original);
            assert_eq!(records[0].availability, Availability::Available);
            assert_eq!(records[0].paths, ["pages/a.md", "pages/z.md"]);
        }
        fs::remove_file(f.root().join(name)).unwrap();
        assert!(f.scan().complete);
        assert_eq!(f.live_id(alias), original);
    }
}

/// Bind the same restricted caller on mounts with and without file birth evidence.
fn restricted_mount(f: &Fixture) -> LocalMount<impl LocalReadPolicy> {
    /// Hide one directory of the selected home during both listing and reading.
    struct Restricted;
    impl LocalReadPolicy for Restricted {
        fn decide(&self) -> ReadDecision {
            let ReadDecision::Admit(mut scope) = Owner.decide() else {
                unreachable!()
            };
            scope
                .outside_scope
                .push(knowledge_core::data::RelativePath::new("pages/hidden").unwrap());
            ReadDecision::Admit(scope)
        }
    }

    LocalMount::open(f.root(), "tracking-fixture", None, Restricted).unwrap()
}

/// Reconcile with one excluded subtree and return only what this caller may read.
fn restricted_scan(f: &Fixture) -> TrackingSnapshot {
    let mount = restricted_mount(f);
    let store = f.store();
    store
        .reconcile_local(
            &mount,
            ReconcileOptions {
                verify_bytes: true,
                schedule: Schedule::Manual,
            },
            &f.preflight(),
        )
        .unwrap();
    store.snapshot(&mount, &f.preflight()).unwrap()
}

/// Without file birth evidence, a hidden save cannot acquire the other name's ID or notes.
#[test]
fn linked_names_keep_separate_notes_without_birth_evidence() {
    let f = Fixture::new();
    let visible = "pages/first.md";
    let hidden = "pages/hidden/second.md";
    fs::create_dir(f.root().join("pages/hidden")).unwrap();
    fs::write(f.root().join(visible), "original").unwrap();
    fs::hard_link(f.root().join(visible), f.root().join(hidden)).unwrap();
    let full = || f.mount().without_file_birth_for_test();
    assert!(f.scan_mount(&full()).complete);
    let first = f.live_id(visible);
    let second = f.live_id(hidden);
    let notes = b"---\ntags: [retained]\n---\n";
    let mut source = tempfile::tempfile_in(f.root()).unwrap();
    std::io::Write::write_all(&mut source, notes).unwrap();
    let pointer = format!("sources/{first}.md");
    f.store()
        .import_copy("notes", &source, &pointer, &f.preflight())
        .unwrap();

    let save = tempfile::NamedTempFile::new_in(f.root()).unwrap();
    fs::write(save.path(), "independent save").unwrap();
    save.persist(f.root().join(hidden)).unwrap();
    assert!(
        f.scan_mount(&restricted_mount(&f).without_file_birth_for_test())
            .complete
    );
    let after_restriction = (f.live_id(visible), f.live_id(hidden));
    assert!(f.scan_mount(&full()).complete);
    assert_eq!(f.live_id(visible), first);
    assert_eq!(f.live_id(hidden), second);
    assert_ne!(first, second);
    assert_eq!(after_restriction.0, first);
    assert_eq!(after_restriction.1, second);
    assert_eq!(fs::read(f.root().join(pointer)).unwrap(), notes);
    assert!(!f.root().join(format!("sources/{second}.md")).exists());
}

/// Exclusions hide a source without turning it into a deletion or exposing a hidden link.
#[test]
fn excluded_names_remain_private_and_keep_their_identity() {
    let f = Fixture::new();
    let hidden = "pages/hidden/only.md";
    let alias = "pages/hidden/alias.md";
    let visible = "pages/public.md";
    fs::create_dir(f.root().join("pages/hidden")).unwrap();
    fs::write(f.root().join(hidden), "private").unwrap();
    fs::write(f.root().join(visible), "shared").unwrap();
    fs::hard_link(f.root().join(visible), f.root().join(alias)).unwrap();
    assert!(f.scan().complete);
    let (private, shared) = (f.live_id(hidden), f.live_id(visible));
    let before = f.snapshot().generation;
    let view = restricted_scan(&f);
    assert_eq!(view.generation, before);
    assert_eq!(view.records.len(), 1);
    let row = &view.records[0];
    assert_eq!(row.paths, [visible]);
    assert_eq!(row.stat.path.as_str(), visible);
    assert_eq!(row.source_id, shared);
    assert_eq!(f.live_id(hidden), private);
    assert_eq!(f.live_id(alias), shared);
    assert!(f.scan().complete);
    assert_eq!(f.live_id(hidden), private);

    // The hidden sibling reserves the original ID when a save splits the two names.
    let save = tempfile::NamedTempFile::new_in(f.root()).unwrap();
    fs::write(save.path(), "independent").unwrap();
    save.persist(f.root().join(visible)).unwrap();
    let restricted = restricted_scan(&f);
    let [replacement] = restricted.records.as_slice() else {
        panic!("only the visible file belongs in the restricted view");
    };
    assert_eq!(replacement.paths, [visible]);
    assert_eq!(replacement.availability, Availability::Available);
    assert_ne!(replacement.source_id, shared);
    assert!(f.scan().complete);
    assert_eq!(f.live_id(alias), shared);
    assert_eq!(f.live_id(visible), replacement.source_id);
}

/// An observed vacancy bars path inheritance even while the moved original is outside this view.
#[test]
fn a_restricted_move_preserves_only_the_original_file_identity() {
    let f = Fixture::new();
    let visible = "pages/public.md";
    let moved = "pages/hidden/moved.md";
    fs::create_dir(f.root().join("pages/hidden")).unwrap();
    fs::write(f.root().join(visible), "same bytes").unwrap();
    assert!(f.scan().complete);
    let original = f.live_id(visible);
    let qualified = f.snapshot().records[0].stat.file_id.is_some();
    fs::rename(f.root().join(visible), f.root().join(moved)).unwrap();
    drop(restricted_scan(&f));
    let reopened = f.snapshot();
    let previous = reopened
        .records
        .iter()
        .find(|row| row.source_id == original)
        .unwrap();
    assert_eq!(
        previous.availability,
        Availability::Unavailable(Unavailable::Unknown)
    );

    fs::write(f.root().join(visible), "same bytes").unwrap();
    drop(restricted_scan(&f));
    let replacement = f.live_id(visible);
    assert_ne!(replacement, original);
    assert!(f.scan().complete);
    assert_eq!(f.live_id(visible), replacement);
    if qualified {
        assert_eq!(f.live_id(moved), original);
    } else {
        assert_ne!(f.live_id(moved), original);
        f.assert_deleted(&original);
    }
}

/// A different writer's removal respects the library's exclusions for both identity and work.
#[test]
fn library_exclusions_apply_during_removal() {
    let rules = ["archive".to_owned()];
    let f = Fixture::with_exclusions(&rules);
    let filter =
        knowledge_local::CorpusFilter::compile(&rules, knowledge_core::manifest::TextRoot::Pages)
            .unwrap();
    let scan = || {
        assert!(
            f.scan_mount(&f.mount().with_corpus_filter(filter.clone()))
                .complete
        )
    };
    let archive = f.root().join("archive");
    fs::create_dir(&archive).unwrap();
    let page = "pages/first.md";
    let original = f.root().join(page);
    fs::write(&original, "retained").unwrap();
    scan();
    let id = f.live_id(page);
    let record = || {
        f.snapshot()
            .records
            .into_iter()
            .find(|row| row.source_id == id)
            .unwrap()
    };
    let qualified = record().stat.file_id.is_some();
    let outside = tempfile::tempdir_in(f.root().parent().unwrap()).unwrap();
    let moved = outside.path().join("moved.md");
    fs::rename(&original, &moved).unwrap();
    scan();
    let withdrawn = Availability::Unavailable(Unavailable::Unknown);
    assert_eq!(record().availability, withdrawn);

    // Each new target requires the action owner to reconcile before moving the held file.
    let remove = |name: &str| {
        let relative = format!("pages/{name}");
        let path = f.root().join(&relative);
        fs::write(&path, "unrelated").unwrap();
        let writer = Store::open(f.root(), "tracking-fixture", "actions", Owner).unwrap();
        writer.with_tracking_effect(&relative, true, || {
            fs::rename(path, outside.path().join(name)).map_err(|_| Error::Io)
        })
    };
    remove("other.md").unwrap();
    let after = record().availability;
    fs::rename(moved, &original).unwrap();
    scan();
    let returned = f.live_id(page);

    // The excluded directory alone exceeds the work a removal can admit.
    for n in 0..20_000 {
        File::create(archive.join(n.to_string())).unwrap();
    }
    scan();
    let removal = remove("last.md");
    assert_eq!(
        after, withdrawn,
        "removal with the large exclusion: {removal:?}"
    );
    if qualified {
        assert_eq!(returned, id);
    }
    removal.unwrap();
    assert!(outside.path().join("last.md").is_file());
}

/// The parent cannot serve a newly child-owned name or write a deletion for it.
#[test]
fn a_child_boundary_hides_the_parent_entry_without_a_write() {
    let f = Fixture::new();
    let child = f.root().join("pages/nested");
    fs::create_dir(&child).unwrap();
    fs::write(child.join("note.md"), "child text").unwrap();
    assert!(f.scan().complete);
    let id = f.live_id("pages/nested/note.md");
    let generation = f.snapshot().generation;
    Fixture::initialize(&child, &f.preflight());
    let hidden = || assert!(f.snapshot().records.iter().all(|r| r.source_id != id));
    hidden();
    let report = f.scan();
    assert!(report.complete);
    assert_eq!(report.generation, generation);
    hidden();
}

/// Neither an incomplete replacement scan nor a lost home can publish a deletion.
#[test]
fn partial_and_unavailable_never_emit_false_tombstones() {
    let f = Fixture::new();
    let missing = "pages/absent.md";
    fs::write(f.root().join(missing), "old").unwrap();
    let paths = (0..5).map(|i| format!("pages/{i}.md")).collect::<Vec<_>>();
    for path in &paths {
        fs::write(f.root().join(path), "original").unwrap();
    }
    assert!(f.scan().complete);
    let before = f.snapshot();
    let absent_id = f.live_id(missing);
    fs::remove_file(f.root().join(missing)).unwrap();
    for path in &paths {
        let save = tempfile::NamedTempFile::new_in(f.root()).unwrap();
        fs::write(save.path(), "replacement").unwrap();
        save.persist(f.root().join(path)).unwrap();
    }
    let check_selection = || {
        let selected = f.snapshot();
        assert_eq!(selected.generation, before.generation);
        assert_eq!(selected.records.len(), before.records.len());
        for row in &before.records {
            assert!(
                selected
                    .records
                    .iter()
                    .any(|r| r.availability == Availability::Available
                        && r.source_id == row.source_id
                        && r.paths == row.paths
                        && r.version == row.version)
            );
        }
    };
    let options = || ReconcileOptions {
        verify_bytes: true,
        schedule: Schedule::Manual,
    };
    let mut limited = f.preflight();
    limited.budget.max_files = 3;
    let partial = f
        .store()
        .reconcile_local(&f.mount(), options(), &limited)
        .unwrap();
    assert!(!partial.complete);
    check_selection();

    let store = f.store();
    let mount = f.mount();
    let sibling = tempfile::tempdir_in(f.root().parent().unwrap()).unwrap();
    let detached = sibling.path().join("detached");
    fs::rename(f.root(), &detached).unwrap();
    let lost = store.reconcile_local(&mount, options(), &f.preflight());
    fs::rename(detached, f.root()).unwrap();
    assert!(lost.is_err());
    check_selection();

    let removed = f.live_id(&paths[0]);
    fs::remove_file(f.root().join(&paths[0])).unwrap();
    assert!(f.scan().complete);
    f.assert_deleted(&absent_id);
    f.assert_deleted(&removed);
    for path in &paths[1..] {
        let row = before
            .records
            .iter()
            .find(|r| r.paths.contains(path))
            .unwrap();
        assert_eq!(f.live_id(path), row.source_id);
    }
}

/// Actual polling is an explicit reduced-capability choice and performs bounded metadata, never fake events.
#[test]
fn explicit_budgeted_polling_and_native_capacity_fallback() {
    let f = Fixture::new();
    fs::write(f.root().join("pages/a.md"), b"source").unwrap();
    let mount = f.mount();
    let baseline = f.account.status().unwrap().reserved.memory_bytes;
    let budget = Budget {
        max_memory_bytes: M,
        ..f.preflight().budget
    };
    let mut monitor = mount
        .monitor(
            budget,
            MonitorPolicy {
                allow_poll_fallback: true,
                polling_only: true,
                poll_interval: Duration::from_secs(60),
            },
        )
        .unwrap();
    let s = monitor.poll().unwrap();
    assert_eq!(s.mode, TrackingMode::Polling);
    assert!(s.hints.reconciliation_required && s.hints.coverage_complete);
    assert!(!s.durable_event_replay);
    assert!(s.native_failure.is_none());
    assert!(monitor.poll().unwrap().hints.reconciliation_required);
    assert!(f.scan().complete);
    assert!(
        !monitor
            .acknowledge_reconciliation(s.hints.epoch)
            .unwrap()
            .hints
            .reconciliation_required
    );
    assert!(!monitor.poll().unwrap().hints.reconciliation_required);
    drop(monitor);
    assert_eq!(f.account.status().unwrap().reserved.memory_bytes, baseline);
    let mut actual = mount
        .monitor(
            Budget {
                max_memory_bytes: 16 * M,
                ..budget
            },
            MonitorPolicy {
                allow_poll_fallback: true,
                polling_only: false,
                poll_interval: Duration::from_secs(60),
            },
        )
        .unwrap();
    let status = actual.poll().unwrap();
    if status.mode == TrackingMode::Polling {
        assert!(status.native_failure.is_some());
    }
    assert!(status.hints.reconciliation_required);
    drop(actual);
    assert_eq!(f.account.status().unwrap().reserved.memory_bytes, baseline);
}
/// Actual legacy inventory preserves unknown bytes and reports conflicting authored trees without migration.
#[test]
fn migration_inventory_is_readonly_and_conflict_preserving() {
    let f = Fixture::new();
    fs::create_dir_all(f.root().join(".omni/metadata")).unwrap();
    fs::create_dir_all(f.root().join("wiki/sources")).unwrap();
    fs::write(
        f.root().join(".omni/metadata/source.json"),
        b"{\"tags\":[\"Authored\"],\"unknown\":1e2}",
    )
    .unwrap();
    fs::write(
        f.root().join(".omni/unknown.bin"),
        b"unknown original state",
    )
    .unwrap();
    let before = fs::read(f.root().join(".omni/metadata/source.json")).unwrap();
    let result = f.store().migration_inventory(&f.preflight()).unwrap();
    assert!(result.complete && result.conflicting_text_roots);
    assert!(
        result
            .items
            .iter()
            .any(|i| i.kind == MigrationKind::LegacyAnnotation)
    );
    assert!(
        result
            .items
            .iter()
            .any(|i| i.kind == MigrationKind::UnknownLegacyState)
    );
    assert_eq!(
        fs::read(f.root().join(".omni/metadata/source.json")).unwrap(),
        before
    );
    assert_eq!(
        fs::read(f.root().join(".omni/unknown.bin")).unwrap(),
        b"unknown original state"
    );
}
/// Real FSEvents source binding, confirmed runtime exit and event delivery; compiled/run only by native macOS CI.
#[cfg(target_os = "macos")]
#[test]
fn actual_fsevents_native_delivery_and_resource_settlement() {
    let f = Fixture::new();
    fs::write(f.root().join("pages/a.md"), b"before").unwrap();
    let mount = f.mount();
    let before = f.account.status().unwrap().reserved.memory_bytes;
    let mut monitor = mount
        .monitor(
            Budget {
                max_memory_bytes: 16 * M,
                ..f.preflight().budget
            },
            MonitorPolicy {
                allow_poll_fallback: false,
                polling_only: false,
                poll_interval: Duration::from_secs(60),
            },
        )
        .unwrap();
    let initial = monitor.poll().unwrap();
    assert_eq!(initial.mode, TrackingMode::Fsevents);
    assert!(initial.hints.reconciliation_required);
    assert!(f.scan().complete);
    monitor
        .acknowledge_reconciliation(initial.hints.epoch)
        .unwrap();
    fs::write(f.root().join("pages/a.md"), b"after").unwrap();
    let start = std::time::Instant::now();
    let mut delivered = false;
    while start.elapsed() < Duration::from_secs(5) {
        let status = monitor.poll().unwrap();
        if status.hints.epoch > initial.hints.epoch {
            assert!(status.hints.reconciliation_required);
            delivered = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        delivered,
        "native FSEvents did not deliver the actual source change"
    );
    drop(monitor);
    assert_eq!(f.account.status().unwrap().reserved.memory_bytes, before);
}

/// A partial listing, a restart and a lost burst of events each require reconciliation.
#[cfg(target_os = "macos")]
#[test]
fn restart_and_lost_events_require_a_complete_listing() {
    let f = Fixture::new();
    assert!(f.scan().complete);
    let mount = f.mount();
    let store = f.store();
    let watch_budget = Budget {
        max_memory_bytes: 16 * M,
        ..f.preflight().budget
    };
    let mut watch = mount.watch(watch_budget).unwrap();
    assert!(watch.poll().unwrap().reconciliation_required);
    fs::write(f.root().join("pages/native.md"), b"actual native source").unwrap();
    let partial = store
        .reconcile_watched(
            &mut watch,
            ReconcileOptions {
                verify_bytes: false,
                schedule: Schedule::StartupPeriodic,
            },
            &Preflight {
                budget: Budget {
                    max_files: 1,
                    ..f.preflight().budget
                },
                ..f.preflight()
            },
        )
        .unwrap();
    assert!(!partial.complete);
    assert!(watch.poll().unwrap().reconciliation_required);
    let complete = store
        .reconcile_watched(
            &mut watch,
            ReconcileOptions {
                verify_bytes: true,
                schedule: Schedule::StartupPeriodic,
            },
            &f.preflight(),
        )
        .unwrap();
    assert!(complete.complete);
    let native_id = f.live_id("pages/native.md");
    watch.close().unwrap();
    drop(store);
    fs::remove_file(f.root().join("pages/native.md")).unwrap();
    let mut restarted = mount.watch(watch_budget).unwrap();
    assert!(restarted.poll().unwrap().reconciliation_required);
    let store = f.store();
    let caught_up = store
        .reconcile_watched(
            &mut restarted,
            ReconcileOptions {
                verify_bytes: true,
                schedule: Schedule::StartupPeriodic,
            },
            &f.preflight(),
        )
        .unwrap();
    assert!(caught_up.complete);
    f.assert_deleted(&native_id);
    restarted.close().unwrap();

    fs::write(f.root().join("pages/gap-old.md"), b"known descendant").unwrap();
    assert!(f.scan().complete);
    let old = f.live_id("pages/gap-old.md");
    let mut limited = mount
        .watch(Budget {
            max_files: 2,
            ..watch_budget
        })
        .unwrap();
    fs::remove_file(f.root().join("pages/gap-old.md")).unwrap();
    for i in 0..8 {
        fs::write(
            f.root().join(format!("pages/storm-{i}.md")),
            b"actual native hint",
        )
        .unwrap();
    }
    let start = std::time::Instant::now();
    loop {
        match limited.poll() {
            Err(_) => break,
            Ok(h) if !h.coverage_complete => {
                assert!(h.reconciliation_required);
                break;
            }
            _ => (),
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "native work loss was not exposed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    if let Ok(h) = limited.acknowledge_reconciliation(0) {
        assert!(h.reconciliation_required);
    }
    let reconciled = store
        .reconcile_local(
            &mount,
            ReconcileOptions {
                verify_bytes: true,
                schedule: Schedule::StartupPeriodic,
            },
            &f.preflight(),
        )
        .unwrap();
    assert!(reconciled.complete);
    f.assert_deleted(&old);
    f.live_id("pages/storm-7.md");
    limited.close().unwrap();
}

/// Different callers must reuse an unchanged selection without touching any library file.
#[test]
fn unchanged_listings_from_different_callers_write_nothing() {
    let f = Fixture::new();
    let path = "pages/a.md";
    fs::write(f.root().join(path), "same").unwrap();
    // An unverified body stays unknown across call budgets until a reader can pay for it.
    let large = f.root().join("pages/large.txt");
    File::create(&large)
        .unwrap()
        .set_len(f.preflight().budget.max_bytes + 1)
        .unwrap();
    let first = f.scan();
    assert!(first.complete);
    let id = f.live_id(path);
    let before = readonly::tree(f.root());
    let other = Store::open(f.root(), "tracking-fixture", "writer-next", Owner).unwrap();
    for verify_bytes in [true, false, true] {
        let second = other
            .reconcile_local(
                &f.mount(),
                ReconcileOptions {
                    verify_bytes,
                    schedule: Schedule::Manual,
                },
                &f.preflight(),
            )
            .unwrap();
        assert!(second.complete);
        assert_eq!(second.generation, first.generation);
    }
    assert_eq!(
        other
            .snapshot(&f.mount(), &f.preflight())
            .unwrap()
            .generation,
        first.generation
    );
    assert_eq!(f.scan().generation, first.generation);
    assert_eq!(f.live_id(path), id);
    assert!(
        readonly::tree(f.root()) == before,
        "an unchanged caller wrote to the library"
    );
}
