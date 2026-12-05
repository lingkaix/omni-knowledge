//! Public regression for refresh refusal and explicit native reconciliation of archived originals.

use omni_knowledge::native_service::reader_settings::refresh_lexical;
use serde_json::Value;
use std::fs::{self, File, FileTimes};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

const CHILD_ROOT: &str = "OMNI_REFRESH_TEST_ROOT";
const REFUSAL_TEST: &str = "refused_refresh_keeps_selected_corpus_when_pages_changed";
const WALL_MILLIS: u64 = 60_000;
const KEPT: &str = "refreshkepttoken";
const COPIED: &str = "warmarchivedtoken";
const NEW: &str = "refreshaddedtoken";

/// One initialized library with its own native cache and temporary directory.
struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    /// Initializes a synthetic library through the real CLI.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("library");
        fs::create_dir(directory.path().join("tmp")).unwrap();
        let fixture = Self { directory, root };
        checked(fixture.cli().arg("init").arg(&fixture.root));
        fixture
    }

    /// Returns the cache reserved for this fixture's native selector and corpus.
    fn cache(&self) -> PathBuf {
        self.directory.path().join("cache")
    }

    /// Configures the subprocess to use the fixture's same-volume private directories.
    fn isolate<'a>(&self, command: &'a mut Command) -> &'a mut Command {
        command
            .env("OMNI_CACHE_DIR", self.cache())
            .env("TMPDIR", self.directory.path().join("tmp"))
    }

    /// Launches the actual CLI in the same private cache as any previous query.
    fn cli(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_omni"));
        self.isolate(&mut command);
        command
    }
}

/// Runs a real command and retains its diagnostic when the fixture cannot execute.
fn checked(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?} failed with {}\n{}{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// Runs the explicit writer that reconciles current files into the native generation.
fn index(cli: &mut Command, root: &Path) {
    checked(cli.arg("--root").arg(root).arg("index").arg("--json"));
}

/// Uses inode, timestamp, and exact bytes to detect a replacement of the native selector.
#[derive(Debug, PartialEq, Eq)]
struct Selection {
    inode: u64,
    modified: SystemTime,
    contents: Vec<u8>,
}

/// Reads the one native library selector in an isolated cache.
fn selected(cache: &Path) -> Selection {
    let mut pointers = fs::read_dir(cache)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("native-tuples-")
        });
    let pointer = pointers.next().unwrap().path().join("CURRENT");
    assert!(
        pointers.next().is_none(),
        "fixture has more than one selected library"
    );
    let metadata = fs::metadata(&pointer).unwrap();
    Selection {
        inode: metadata.ino(),
        modified: metadata.modified().unwrap(),
        contents: fs::read(pointer).unwrap(),
    }
}

/// Returns the complete canonical native grep result and the sorted paths that actually matched.
fn grep(cli: &mut Command, root: &Path, token: &str) -> (String, Vec<String>) {
    let output = checked(cli.arg("--root").arg(root).args([
        "--json",
        "search",
        token,
        "--mode",
        "grep",
        "--limit",
        "8",
        "--canonical",
    ]));
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    let groups = reply["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    let group = &groups[0];
    assert_eq!(group["coverage"]["enumeration"], "complete");
    let mut paths: Vec<_> = group["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["source"]["path"].as_str().unwrap().to_owned())
        .collect();
    paths.sort();
    (group["generation_id"].as_str().unwrap().to_owned(), paths)
}

/// Exercises the public settings call in a process whose native account belongs to this fixture.
fn exercise_refusal(root: &Path) {
    let cache = PathBuf::from(std::env::var_os("OMNI_CACHE_DIR").unwrap());
    fs::write(root.join("raw/kept.md"), KEPT).unwrap();
    let indexed = refresh_lexical(root, WALL_MILLIS).unwrap();
    assert!(indexed.complete);
    assert!(!indexed.embeddings);
    let prior = selected(&cache);

    // Changing pages makes the published corpus stale before the explicit refresh.
    fs::write(root.join("pages/changed.md"), NEW).unwrap();
    fs::write(root.join("raw/added.md"), NEW).unwrap();
    let refusal = refresh_lexical(root, 0).unwrap();
    assert!(!refusal.complete);
    assert!(!refusal.embeddings);
    let after_refusal = selected(&cache);
    assert!(
        prior == after_refusal,
        "a refused page-tree refresh changed native CURRENT before any later query"
    );

    let completed = refresh_lexical(root, WALL_MILLIS).unwrap();
    assert!(completed.complete);
    assert!(!completed.embeddings);
    let advanced = selected(&cache);
    assert_ne!(prior.contents, advanced.contents);
    let (_, paths) = grep(&mut Command::new(env!("CARGO_BIN_EXE_omni")), root, NEW);
    assert_eq!(paths, ["pages/changed.md", "raw/added.md"]);
    assert!(
        advanced == selected(&cache),
        "search rebuilt the explicitly refreshed corpus"
    );
}

/// Refusal leaves the previous selector unchanged even when a page requires startup refresh.
#[test]
fn refused_refresh_keeps_selected_corpus_when_pages_changed() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        exercise_refusal(Path::new(&root));
        return;
    }
    let fixture = Fixture::new();
    let mut child = Command::new(std::env::current_exe().unwrap());
    checked(
        fixture
            .isolate(&mut child)
            .env(CHILD_ROOT, &fixture.root)
            .args(["--exact", REFUSAL_TEST, "--nocapture"]),
    );
}

/// Search uses the published generation until the explicit index writer reconciles a raw copy.
#[test]
fn grep_uses_the_published_generation_until_explicit_index() {
    let fixture = Fixture::new();
    let snapshot = fixture.directory.path().join("snapshot-raw");
    fs::create_dir(&snapshot).unwrap();
    let original = snapshot.join("older-note.txt");
    fs::write(&original, COPIED).unwrap();
    let old = SystemTime::now() - Duration::from_secs(3600);
    for path in [&original, &snapshot] {
        File::open(path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(old))
            .unwrap();
    }
    fs::write(fixture.root.join("raw/initial.txt"), COPIED).unwrap();
    index(&mut fixture.cli(), &fixture.root);
    let (warm_generation, warm_paths) = grep(&mut fixture.cli(), &fixture.root, COPIED);
    assert_eq!(warm_paths, ["raw/initial.txt"]);

    let raw = fixture.root.join("raw");
    checked(
        Command::new("cp")
            .arg("-a")
            .arg(snapshot.join("."))
            .arg(&raw),
    );
    for path in [raw.join("older-note.txt"), raw] {
        assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), old);
    }

    let (generation, paths) = grep(&mut fixture.cli(), &fixture.root, COPIED);
    assert_eq!(
        generation, warm_generation,
        "search rebuilt the published corpus"
    );
    assert_eq!(
        paths,
        ["raw/initial.txt"],
        "search included a source before explicit reconciliation"
    );

    index(&mut fixture.cli(), &fixture.root);
    let (generation, paths) = grep(&mut fixture.cli(), &fixture.root, COPIED);
    assert_eq!(
        paths,
        ["raw/initial.txt", "raw/older-note.txt"],
        "explicit index missed the timestamp-preserved original"
    );
    assert_ne!(generation, warm_generation);
}
