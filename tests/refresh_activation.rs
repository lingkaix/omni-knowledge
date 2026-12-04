//! Public refresh observations when the native tuple writer is unavailable.

use fs2::FileExt;
use knowledge_core::admission::Account;
use omni_knowledge::{KnowledgeBase, native_service::reader_settings::refresh_lexical};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

const CHILD_ROOT: &str = "OMNI_REFRESH_ACTIVATION_FIXTURE_ROOT";
const EXPIRY_TEST: &str = "activation_deadline_reports_incomplete_without_switching_the_pointer";
const WRITER_TEST: &str = "writer_open_failure_preserves_the_pointer_and_allows_retry";
// Leave time for real inventory, parsing, and tuple sealing on a shared debug test host.
// The held writer still forces the budget to expire before publication.
const LIVE_BUDGET_MILLIS: u64 = 30_000;

/// List the current tuple stage names in the fixture's single cache namespace.
fn stage_names(namespace: &Path) -> BTreeSet<OsString> {
    fs::read_dir(namespace)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.as_encoded_bytes().starts_with(b"native-corpus-"))
        .collect()
}

/// A new, parseable header proves that the real activation reached tuple preparation.
fn sealed_candidate(namespace: &Path, previous: &BTreeSet<OsString>) -> bool {
    stage_names(namespace).difference(previous).any(|name| {
        let header = namespace.join(name).join("tuple.json");
        fs::read(header)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|value| value["sources"].as_u64().is_some_and(|count| count > 0))
    })
}

/// Warms the real corpus and returns the library root and its unique cache namespace.
fn warm(fixture: &Path) -> (PathBuf, PathBuf) {
    let root = fixture.join("library");
    let cache = fixture.join("cache");
    let library = KnowledgeBase::init(&root, "Activation fixture").unwrap();
    fs::write(
        root.join("raw/initial.md"),
        "# Activation check\nA tiny source for a complete initial selection.\n",
    )
    .unwrap();
    let seeded = refresh_lexical(&library.root, 60_000).unwrap();
    assert!(seeded.complete && !seeded.embeddings);

    let namespaces: Vec<_> = fs::read_dir(&cache)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("CURRENT").is_file() && path.join("WRITER").is_file())
        .collect();
    let [namespace] = namespaces.as_slice() else {
        panic!("expected the fixture's one native tuple namespace");
    };
    (library.root, namespace.to_owned())
}

/// Reads all four observable native queue counters from the fixture's real account.
fn queue_counts() -> (usize, usize, usize, usize) {
    let queue = Account::current().unwrap().status().unwrap().queue;
    (queue.pending, queue.unsettled, queue.jobs, queue.records)
}

/// Keeps the actual selected writer held until the next refresh expires.
fn expire_waiting_for_writer(fixture: &Path) {
    let (root, namespace) = warm(fixture);
    let pointer = namespace.join("CURRENT");
    let selected = fs::read(&pointer).unwrap();
    let previous = stage_names(&namespace);
    let writer = File::options()
        .read(true)
        .write(true)
        .open(namespace.join("WRITER"))
        .unwrap();
    FileExt::lock_exclusive(&writer).unwrap();
    let mut writer = Some(writer);

    let (saw_candidate, finished_under_lock, reply) = thread::scope(|scope| {
        let refresh = scope.spawn(|| refresh_lexical(&root, LIVE_BUDGET_MILLIS));
        let cleanup_deadline = Instant::now() + Duration::from_millis(LIVE_BUDGET_MILLIS + 15_000);
        let mut saw_candidate = false;
        while !refresh.is_finished() && Instant::now() < cleanup_deadline {
            saw_candidate = saw_candidate || sealed_candidate(&namespace, &previous);
            thread::sleep(Duration::from_millis(10));
        }
        let finished_under_lock = refresh.is_finished();
        if !finished_under_lock {
            // A broken deadline must not strand the worker on the lock owned by the test.
            drop(writer.take());
        }
        (saw_candidate, finished_under_lock, refresh.join().unwrap())
    });
    assert!(
        finished_under_lock,
        "refresh waited past its deadline: {reply:?}"
    );
    assert!(
        saw_candidate,
        "refresh did not reach actual tuple preparation: {reply:?}"
    );
    assert_eq!(
        fs::read(&pointer).unwrap(),
        selected,
        "refresh switched CURRENT"
    );
    let report =
        reply.unwrap_or_else(|error| panic!("activation expiry was not incomplete: {error:#}"));
    assert!(!report.complete && !report.embeddings, "{report:?}");
    assert_eq!(stage_names(&namespace), previous, "refused draft remains");
    assert_eq!(
        queue_counts(),
        (0, 0, 0, 0),
        "refused refresh left a retained job"
    );
    drop(writer);

    let retry = refresh_lexical(&root, 60_000).unwrap();
    assert!(retry.complete && !retry.embeddings);
    assert_ne!(
        fs::read(pointer).unwrap(),
        selected,
        "retry did not publish"
    );
}

/// Refuses the actual writer open, restores its original inode, and retries in the same account.
fn fail_opening_writer(fixture: &Path) {
    let (root, namespace) = warm(fixture);
    let pointer = namespace.join("CURRENT");
    let selected = fs::read(&pointer).unwrap();
    let writer = namespace.join("WRITER");
    let saved = namespace.join("original-writer");
    fs::rename(&writer, &saved).unwrap();
    fs::create_dir(&writer).unwrap();

    let refusal = refresh_lexical(&root, 60_000).expect_err("writer cannot be a directory");
    assert!(
        refusal.chain().any(|cause| {
            cause.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::ISDIR)
                || cause
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::IsADirectory)
        }),
        "refresh lost the native writer-open cause: {refusal:#}"
    );
    drop(refusal);
    let after_refusal = queue_counts();
    assert_eq!(
        fs::read(&pointer).unwrap(),
        selected,
        "refusal switched CURRENT"
    );

    fs::remove_dir(&writer).unwrap();
    fs::rename(saved, writer).unwrap();
    let retry = refresh_lexical(&root, 60_000);
    assert_eq!(
        after_refusal,
        (0, 0, 0, 0),
        "refused writer open left a retained job, and retry returned {retry:?}"
    );
    let retry = retry.unwrap();
    assert!(retry.complete && !retry.embeddings);
    assert_ne!(
        fs::read(pointer).unwrap(),
        selected,
        "retry did not publish"
    );
    assert_eq!(queue_counts(), (0, 0, 0, 0), "retry left a retained job");
}

/// Separates each real process account and generated namespace from other test fixtures.
fn isolated(test: &str, exercise: fn(&Path)) {
    if let Some(fixture) = std::env::var_os(CHILD_ROOT) {
        exercise(Path::new(&fixture));
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let temp = fixture.path().join("tmp");
    fs::create_dir(&temp).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env(CHILD_ROOT, fixture.path())
        .env("OMNI_CACHE_DIR", fixture.path().join("cache"))
        .env("TMPDIR", temp)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated activation check failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A wall-time refusal during actual activation preserves the previous generation.
#[test]
fn activation_deadline_reports_incomplete_without_switching_the_pointer() {
    isolated(EXPIRY_TEST, expire_waiting_for_writer);
}

/// A native writer-open refusal leaves its cause visible and permits another refresh.
#[test]
fn writer_open_failure_preserves_the_pointer_and_allows_retry() {
    isolated(WRITER_TEST, fail_opening_writer);
}
