//! Reading a selected state requires current authority over its actual home.
use super::*;
use std::os::unix::fs::MetadataExt;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// Actual read-only selection with independently revocable read authority.
#[derive(Clone, Default)]
struct Reader {
    revoked: Arc<AtomicBool>,
}
impl WritePolicy for Reader {
    fn current(&self) -> Result<WriteContext, Error> {
        let mut c = Owner.current()?;
        c.writable = false;
        Ok(c)
    }
}
impl LocalReadPolicy for Reader {
    fn decide(&self) -> ReadDecision {
        if self.revoked.load(Ordering::SeqCst) {
            ReadDecision::Deny
        } else {
            Owner.decide()
        }
    }
}
/// A read that changes admission revision on every decision must not disclose the state.
struct ChangingScope(AtomicUsize);
impl LocalReadPolicy for ChangingScope {
    fn decide(&self) -> ReadDecision {
        let ReadDecision::Admit(mut actual) = Owner.decide() else {
            unreachable!()
        };
        actual.revision = self.0.fetch_add(1, Ordering::SeqCst) as u64 + 1;
        ReadDecision::Admit(actual)
    }
}
/// Detect any creation, replacement or content change under the selected root.
pub(super) fn tree(root: &std::path::Path) -> Vec<(String, u64, u64, i64, i64, String)> {
    fn walk(
        root: &std::path::Path,
        at: &std::path::Path,
        out: &mut Vec<(String, u64, u64, i64, i64, String)>,
    ) {
        for entry in fs::read_dir(at).unwrap() {
            let entry = entry.unwrap();
            let p = entry.path();
            let m = fs::symlink_metadata(&p).unwrap();
            let hash = if m.is_file() {
                use sha2::Digest;
                format!("{:x}", sha2::Sha256::digest(fs::read(&p).unwrap()))
            } else {
                String::new()
            };
            out.push((
                p.strip_prefix(root).unwrap().to_str().unwrap().into(),
                m.ino(),
                m.len(),
                m.mtime(),
                m.mtime_nsec(),
                hash,
            ));
            if m.is_dir() {
                walk(root, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}
/// A read-only owner may select a state without writing and must honor changes of scope.
#[test]
fn readonly_snapshot_requires_current_access_to_the_selected_home() {
    let f = Fixture::new();
    fs::write(f.root().join("pages/a.md"), b"actual readonly evidence").unwrap();
    let scanned = f.scan();
    assert!(scanned.complete);
    let reader = Reader::default();
    let store = Store::from_selected_directory(
        f.root(),
        File::open(f.root()).unwrap(),
        "tracking-fixture",
        "tracking-writer",
        reader.clone(),
    )
    .unwrap();
    let mount = LocalMount::from_selected_directory(
        f.root(),
        File::open(f.root()).unwrap(),
        "tracking-fixture",
        None,
        reader.clone(),
    )
    .unwrap();
    let before = tree(f.root());
    let snapshot = store.snapshot(&mount, &f.preflight()).unwrap();
    assert_eq!(snapshot.generation, scanned.generation);
    assert!(
        snapshot
            .records
            .iter()
            .any(|r| r.availability == Availability::Available && r.paths == ["pages/a.md"])
    );
    assert!(
        store
            .reconcile_local(
                &mount,
                ReconcileOptions {
                    verify_bytes: true,
                    schedule: Schedule::Manual
                },
                &f.preflight()
            )
            .is_err()
    );
    #[cfg(target_os = "linux")]
    {
        /// Return the thread's actual read count and the cost of reading the counter itself.
        fn rchar() -> (u64, u64) {
            let data = fs::read_to_string("/proc/thread-self/io").unwrap();
            let value = data
                .lines()
                .find_map(|line| line.strip_prefix("rchar: "))
                .unwrap()
                .parse()
                .unwrap();
            (value, data.len() as u64)
        }
        let mut one = f.preflight();
        one.budget.max_bytes = 1;
        let (before_bytes, snapshot_bytes) = rchar();
        let tiny = store.snapshot(&mount, &one);
        let (after_bytes, _) = rchar();
        let actual = after_bytes - before_bytes - snapshot_bytes;
        assert!(actual <= 1, "a one-byte allowance admitted {actual} bytes");
        assert!(matches!(tiny, Err(Error::Budget)));
    }
    assert_eq!(
        tree(f.root()),
        before,
        "read path must not append, create or replace any visible source/journal node"
    );
    let changing = LocalMount::from_selected_directory(
        f.root(),
        File::open(f.root()).unwrap(),
        "tracking-fixture",
        None,
        ChangingScope(AtomicUsize::new(0)),
    )
    .unwrap();
    assert!(
        store.snapshot(&changing, &f.preflight()).is_err(),
        "a changed actual admitted read scope is not the same read context merely because permission remains Admit"
    );
    reader.revoked.store(true, Ordering::SeqCst);
    assert!(store.snapshot(&mount, &f.preflight()).is_err());
    assert!(
        store
            .tracking_is_current(&mount, scanned.generation, &f.preflight())
            .is_err()
    );
    reader.revoked.store(false, Ordering::SeqCst);
    let other = tempfile::tempdir_in(f.root().parent().unwrap()).unwrap();
    Fixture::initialize(other.path(), &f.preflight());
    let foreign = LocalMount::from_selected_directory(
        other.path(),
        File::open(other.path()).unwrap(),
        "tracking-fixture",
        None,
        Reader::default(),
    )
    .unwrap();
    assert_eq!(
        store.snapshot(&foreign, &f.preflight()).err().unwrap(),
        Error::Context,
        "same labels on an unrelated actual selected directory cannot authorize this Store"
    );
    let empty_store = Store::from_selected_directory(
        other.path(),
        File::open(other.path()).unwrap(),
        "tracking-fixture",
        "tracking-writer",
        Reader::default(),
    )
    .unwrap();
    let empty_before = tree(other.path());
    assert!(
        empty_store
            .snapshot(&foreign, &f.preflight())
            .unwrap()
            .records
            .is_empty()
    );
    assert_eq!(
        tree(other.path()),
        empty_before,
        "a read must not write to a newly initialized home"
    );
    assert_eq!(tree(f.root()), before);
}
