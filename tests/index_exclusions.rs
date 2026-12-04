//! Public index and native search regression for library corpus exclusions.

use omni_knowledge::{CONFIG_FILE, MAX_TEXT_BYTES};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;

const TOKEN: &str = "omniindexexcludeprobe";
const ALLOWED: &str = "pages/keep.md";
const ALLOWED_PREFIX: &str = "logs-retained/keep.md";
const ALLOWED_JSON: &str = "pages/keep.json";
const IGNORED_LOG: &str = "logs/deep/ignored.md";
const IGNORED_JSON: &str = "wiki/deep/ignored.json";
const IGNORED_SPARSE: &str = "wiki/deep/large-ignored.json";
const IGNORED_LINK: &str = "wiki/deep/outside-link.json";

/// One private library and cache on the same volume for real CLI calls.
struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    /// Initializes the synthetic library through its public CLI.
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("library");
        fs::create_dir(directory.path().join("tmp")).unwrap();
        let fixture = Self { directory, root };
        fixture.run(fixture.command().arg("init").arg(&fixture.root));
        fixture
    }

    /// Starts the actual executable with isolated native cache and temporary paths.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_omni"));
        command
            .arg("--json")
            .env("OMNI_CACHE_DIR", self.directory.path().join("cache"))
            .env("TMPDIR", self.directory.path().join("tmp"));
        command
    }

    /// Starts the actual compatibility index for this fixture.
    fn index_command(&self) -> Command {
        let mut command = self.command();
        command.arg("--root").arg(&self.root).arg("index");
        command
    }

    /// Executes one CLI call and decodes its successful structured output.
    fn run(&self, command: &mut Command) -> Value {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "CLI failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Writes one synthetic original, creating its parent directories as needed.
    fn write(&self, relative: &str, text: &str) {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Replaces the test library's corpus rule list while preserving its marker.
    fn set_rules(&self, rules: &[&str]) {
        let path = self.root.join(CONFIG_FILE);
        let mut marker: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        marker["index_exclude"] = json!(rules);
        fs::write(path, serde_json::to_vec_pretty(&marker).unwrap()).unwrap();
    }

    /// Returns the corpus generation and exact hit set from the public native query.
    fn search(&self, mode: &str) -> (String, BTreeSet<String>) {
        let result = self.run(self.command().arg("--root").arg(&self.root).args([
            "search",
            TOKEN,
            "--mode",
            mode,
            "--limit",
            "8",
            "--canonical",
        ]));
        let group = &result["groups"][0];
        assert_eq!(group["coverage"]["enumeration"], "complete");
        let paths = group["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| hit["source"]["path"].as_str().unwrap().to_owned())
            .collect();
        (group["generation_id"].as_str().unwrap().to_owned(), paths)
    }
}

/// Converts expected paths to a set without depending on lexical rank.
fn paths(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|path| (*path).to_owned()).collect()
}

/// Checks that a real command refuses the authored rule and identifies it in the diagnostic.
fn assert_rule_refusal(command: &mut Command, rule: &str) {
    let output = command.output().unwrap();
    assert!(
        !output.status.success(),
        "{command:?} accepted the protected index_exclude rule {rule:?}: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    let diagnostic: Value = serde_json::from_slice(&output.stderr).unwrap();
    let message = diagnostic["error"].as_str().unwrap();
    assert!(
        message.contains("index_exclude") && message.contains(rule),
        "refusal does not identify index_exclude and its rule: {message}"
    );
}

/// Refusal leaves both existing query hits and the compatibility selector recoverable.
#[test]
fn excluding_declared_pages_refuses_without_replacing_the_generation() {
    let fixture = Fixture::new();
    fixture.write(ALLOWED, TOKEN);
    fixture.run(&mut fixture.index_command());
    let pointer = fixture.root.join(".omni/current.json");
    let old_pointer = fs::read(&pointer).unwrap();
    let before = fixture.search("grep");
    assert_eq!(before.1, paths(&[ALLOWED]));
    let marker = fixture.root.join(CONFIG_FILE);
    let original = fs::read(&marker).unwrap();

    fixture.set_rules(&["pages"]);
    assert_rule_refusal(&mut fixture.index_command(), "pages");
    assert_eq!(fs::read(&pointer).unwrap(), old_pointer);
    assert_rule_refusal(
        fixture.command().arg("--root").arg(&fixture.root).args([
            "search",
            TOKEN,
            "--mode",
            "grep",
            "--canonical",
        ]),
        "pages",
    );

    fs::write(&marker, original).unwrap();
    assert_eq!(fixture.search("grep"), before);
    assert_eq!(fs::read(&pointer).unwrap(), old_pointer);
}

/// A dump glob leaves Markdown traversable even inside an active wiki's matching directory.
#[test]
fn wiki_dump_glob_preserves_markdown_below_a_matching_directory() {
    let fixture = Fixture::new();
    let marker = fixture.root.join(CONFIG_FILE);
    let mut config: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    config["text_root"] = json!("wiki");
    config["index_exclude"] = json!(["wiki/**/*.json"]);
    fs::write(&marker, serde_json::to_vec_pretty(&config).unwrap()).unwrap();

    let note = "wiki/archive.json/keep.md";
    let dump = "wiki/archive.json/ignored.json";
    let dump_contents = json!({"content": TOKEN}).to_string();
    fixture.write(note, TOKEN);
    fixture.write(dump, &dump_contents);
    let index = fixture.run(&mut fixture.index_command());
    assert_eq!(index[0]["report"]["excluded"].as_u64(), Some(1));
    let (_, hits) = fixture.search("grep");
    assert_eq!(hits, paths(&[note]));
    assert_eq!(fs::read_to_string(fixture.root.join(note)).unwrap(), TOKEN);
    assert_eq!(
        fs::read_to_string(fixture.root.join(dump)).unwrap(),
        dump_contents
    );
}

/// Rules prune excluded paths before reconciliation and evict warm hits without changing originals.
#[test]
fn library_rules_prune_index_work_and_replace_the_warm_corpus() {
    let fixture = Fixture::new();
    let document = format!("# Kept note\n\n{TOKEN}\n\n[Source dump](../{IGNORED_JSON})\n");
    let dump = format!("{{\"content\":\"{TOKEN}\"}}\n");
    for (relative, text) in [
        (ALLOWED, document.as_str()),
        (ALLOWED_PREFIX, TOKEN),
        (ALLOWED_JSON, dump.as_str()),
        (IGNORED_LOG, TOKEN),
        (IGNORED_JSON, dump.as_str()),
    ] {
        fixture.write(relative, text);
    }
    let (old_generation, old_hits) = fixture.search("bm25");
    assert_eq!(
        old_hits,
        paths(&[
            ALLOWED,
            ALLOWED_PREFIX,
            ALLOWED_JSON,
            IGNORED_LOG,
            IGNORED_JSON
        ])
    );

    fixture.set_rules(&["logs", "wiki/**/*.json"]);
    // Only the marker changed. A new corpus must be selected even when all source mtimes match.
    let expected = paths(&[ALLOWED, ALLOWED_PREFIX, ALLOWED_JSON]);
    let (new_generation, new_hits) = fixture.search("bm25");
    assert_ne!(old_generation, new_generation);
    assert_eq!(new_hits, expected);

    // The native walk cannot admit symlinks. A complete query proves that the excluded
    // subtree was pruned before looking at this sentinel inside it.
    let outside = fixture.directory.path().join("outside");
    fs::write(&outside, TOKEN).unwrap();
    let deep_link = fixture.root.join("logs/deep/outside-link");
    symlink(&outside, &deep_link).unwrap();
    symlink(&outside, fixture.root.join(IGNORED_LINK)).unwrap();
    let sparse = fs::File::create(fixture.root.join(IGNORED_SPARSE)).unwrap();
    sparse.set_len(MAX_TEXT_BYTES as u64 + 1).unwrap();

    // Add an admitted file to force a native refresh with the excluded sentinels present.
    fixture.write("pages/refresh.md", "Force current source discovery.\n");
    let (refreshed_generation, grep_hits) = fixture.search("grep");
    assert_ne!(refreshed_generation, new_generation);
    assert_eq!(grep_hits, expected);

    let index = fixture.run(
        fixture
            .command()
            .arg("--root")
            .arg(&fixture.root)
            .arg("index"),
    );
    let report = &index[0]["report"];
    // Four pruned roots: logs/, two JSON originals, and the JSON symlink.
    assert_eq!(report["excluded"].as_u64(), Some(4));
    assert!(report["warnings"].as_array().unwrap().is_empty());
    let journal = fs::read_to_string(fixture.root.join("journal/native.jsonl")).unwrap();
    assert!(!journal.contains(IGNORED_SPARSE));
    assert!(!journal.contains(IGNORED_LINK));
    assert_eq!(
        fs::read_to_string(fixture.root.join(ALLOWED)).unwrap(),
        document
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join(IGNORED_JSON)).unwrap(),
        dump
    );
    assert_eq!(
        fs::read_to_string(fixture.root.join(IGNORED_LOG)).unwrap(),
        TOKEN
    );
    assert_eq!(fs::read_link(&deep_link).unwrap(), outside);
    assert_eq!(
        fs::read_link(fixture.root.join(IGNORED_LINK)).unwrap(),
        outside
    );
    assert_eq!(
        fs::metadata(fixture.root.join(IGNORED_SPARSE))
            .unwrap()
            .len(),
        MAX_TEXT_BYTES as u64 + 1
    );
}
