//! Contract tests for source preservation, general metadata, and lexical retrieval.
use omni_knowledge as fixture_library;
#[path = "support/canonical.rs"]
mod canonical;
use canonical::pointer_paths;
#[path = "support/retained.rs"]
mod retained;
use retained::legacy_init;

use omni_knowledge::status::{FolderState, StatusProbe, StatusReport};
use omni_knowledge::{IndexOptions, KnowledgeBase, SearchMode, SearchOptions};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Returns the current manifest path without altering the published pointer.
fn manifest_path(root: &Path) -> PathBuf {
    let generation: String =
        serde_json::from_slice(&fs::read(root.join(".omni/current.json")).unwrap()).unwrap();
    root.join(".omni/indexes")
        .join(generation)
        .join("manifest.json")
}

/// Removes new identity fields to reproduce an actual legacy marker and manifest.
fn make_legacy(root: &Path) {
    for path in [root.join("omni-knowledge.json"), manifest_path(root)] {
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value.as_object_mut().unwrap().remove("library_id");
        fs::write(path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    }
}

/// Copies a disposable regular-file fixture without reinitializing its root identity.
fn copy_tree(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let target = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            assert!(entry.file_type().unwrap().is_file());
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// Serves exactly one semantic query on loopback with a fixed compatible identity and finite deadlines.
fn portable_query_service() -> (
    omni_knowledge::embedding::EmbeddingConfig,
    std::thread::JoinHandle<Vec<String>>,
) {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let config = omni_knowledge::embedding::EmbeddingConfig {
        endpoint: format!("http://{}", listener.local_addr().unwrap()),
        timeout_seconds: 2,
        ..Default::default()
    };
    let identity = config.clone();
    let thread = std::thread::spawn(move || {
        let mut observed = vec![];
        for expected in ["GET /health", "GET /v1/models", "POST /v1/embeddings"] {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut stream = loop {
                if let Ok((stream, _)) = listener.accept() {
                    break stream;
                }
                assert!(
                    Instant::now() < deadline,
                    "semantic request was not received"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut headers = vec![];
            let mut byte = [0_u8; 1];
            while !headers.ends_with(b"\r\n\r\n") {
                assert!(headers.len() < 8192);
                stream.read_exact(&mut byte).unwrap();
                headers.push(byte[0]);
            }
            let headers = String::from_utf8(headers).unwrap();
            let first = headers.lines().next().unwrap();
            assert_eq!(first, format!("{expected} HTTP/1.1"));
            observed.push(expected.to_owned());
            let length = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            assert!(length < 65536);
            let mut input = vec![0; length];
            stream.read_exact(&mut input).unwrap();
            let reply = if expected == "GET /health" {
                serde_json::json!({"status":"ready", "backend":"mock", "package_fingerprint":identity.package_fingerprint})
            } else if expected == "GET /v1/models" {
                serde_json::json!({"data":[{"id":identity.model,"dimension":identity.dimension,"embedding_space":identity.embedding_space}]})
            } else {
                let payload: serde_json::Value = serde_json::from_slice(&input).unwrap();
                assert_eq!(payload["input"], "relocated vector question");
                let mut vector = vec![0.0; identity.dimension];
                vector[0] = 1.0;
                serde_json::json!({"model":identity.model,"data":[{"index":0,"embedding":vector}],"indexed":{"dimension":identity.dimension,"embedding_space":identity.embedding_space}})
            };
            let body = serde_json::to_vec(&reply).unwrap();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            stream.write_all(&body).unwrap();
        }
        observed
    });
    (config, thread)
}

/// Creates an explicit v1 fixture for retained metadata/index API component checks.
fn library() -> (tempfile::TempDir, KnowledgeBase) {
    let directory = tempfile::tempdir().unwrap();
    let kb = legacy_init(directory.path(), "Test Library").unwrap();
    (directory, kb)
}

/// Proves initialization preserves existing files and refuses repeat initialization.
#[test]
fn initialization_preserves_existing_content() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("personal.txt"), "keep me").unwrap();
    KnowledgeBase::init(dir.path(), "Personal").unwrap();
    assert_eq!(
        fs::read_to_string(dir.path().join("personal.txt")).unwrap(),
        "keep me"
    );
    assert!(KnowledgeBase::init(dir.path(), "Again").is_err());
    assert!(dir.path().join("pages/sources/llm-wiki.md").exists());
    assert!(
        dir.path()
            .join("pages/sources/open-knowledge-format.md")
            .exists()
    );
}

/// Detects exact-tag leakage and verifies arbitrary binary metadata retrieval.
#[test]
fn binary_metadata_and_exact_tags_are_searchable() {
    let (_dir, kb) = library();
    fs::write(kb.root.join("raw/firmware.unknown"), [0, 255, 1, 0]).unwrap();
    kb.set_metadata(
        "raw/firmware.unknown",
        &["hardware".into()],
        Some("device recovery image"),
    )
    .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    let options = SearchOptions {
        query: "recovery".into(),
        tags: vec!["hardware".into()],
        ..Default::default()
    };
    assert_eq!(kb.search(&options).unwrap()[0].path, "raw/firmware.unknown");
    assert!(
        kb.search(&SearchOptions {
            tags: vec!["hard".into()],
            ..options
        })
        .unwrap()
        .is_empty()
    );
    assert_eq!(
        kb.list()
            .unwrap()
            .iter()
            .find(|r| r.path.ends_with("firmware.unknown"))
            .unwrap()
            .status,
        "metadata-only"
    );
}

/// Checks Chinese BM25 tokenization and grep source lines independently.
#[test]
fn chinese_bm25_and_grep_return_source_evidence() {
    let (_dir, kb) = library();
    fs::write(
        kb.root.join("wiki/test.md"),
        "---\ntype: Note\ntags: [研究]\n---\n# 研究笔记\n苹果芯片上的知识检索实验\n",
    )
    .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    let hits = kb
        .search(&SearchOptions {
            query: "知识检索".into(),
            tags: vec!["研究".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits[0].path, "wiki/test.md");
    let grep = kb
        .search(&SearchOptions {
            query: "知识检索".into(),
            mode: SearchMode::Grep,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(grep[0].line, Some(6));
}

/// Detects stale documents after the published index is reconciled.
#[test]
fn reconciliation_updates_and_removes_content() {
    let (_dir, kb) = library();
    let path = kb.root.join("raw/note.txt");
    fs::write(&path, "uniqueoldword").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    fs::write(&path, "uniquenewword").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert!(
        kb.search(&SearchOptions {
            query: "uniqueoldword".into(),
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );
    assert_eq!(
        kb.search(&SearchOptions {
            query: "uniquenewword".into(),
            ..Default::default()
        })
        .unwrap()
        .len(),
        1
    );
    fs::remove_file(path).unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert!(
        kb.search(&SearchOptions {
            query: "uniquenewword".into(),
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );
}

/// Proves nested root ownership and path escape rejection.
#[test]
fn nested_roots_and_path_containment() {
    let (_dir, parent) = library();
    let child = legacy_init(&parent.root.join("child"), "Child").unwrap();
    fs::write(child.root.join("raw/child.txt"), "childonlytoken").unwrap();
    parent.index(&IndexOptions::default()).unwrap();
    child.index(&IndexOptions::default()).unwrap();
    assert!(
        parent
            .search(&SearchOptions {
                query: "childonlytoken".into(),
                ..Default::default()
            })
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        KnowledgeBase::open(&child.root.join("raw")).unwrap().root,
        child.root
    );
    assert!(parent.resolve("../private").is_err());
    assert!(parent.resolve("child/raw/child.txt").is_err());
}

/// Proves import keeps originals and does not overwrite name collisions.
#[test]
fn import_preserves_sources_and_rejects_collisions() {
    let directory = tempfile::tempdir().unwrap();
    let kb = KnowledgeBase::init(directory.path(), "Current import fixture").unwrap();
    let external = tempfile::tempdir().unwrap();
    let source = external.path().join("a.bin");
    fs::write(&source, [4, 0, 9]).unwrap();
    assert_eq!(kb.import(&source, &["asset".into()]).unwrap(), "raw/a.bin");
    assert!(kb.import(&source, &[]).is_err());
    assert_eq!(fs::read(source).unwrap(), vec![4, 0, 9]);
}

/// Verifies symlinks cannot bring files outside a library into its index.
#[test]
#[cfg(unix)]
fn symlink_sources_and_state_are_rejected() {
    let (_dir, kb) = library();
    let external = tempfile::tempdir().unwrap();
    fs::write(external.path().join("secret.txt"), "escapedsecret").unwrap();
    std::os::unix::fs::symlink(
        external.path().join("secret.txt"),
        kb.root.join("raw/link.txt"),
    )
    .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert!(!kb.list().unwrap().iter().any(|r| r.path == "raw/link.txt"));
    assert!(kb.resolve("raw/link.txt").is_err());
    assert!(kb.set_metadata("raw/link.txt", &[], None).is_err());
}

/// Proves short literal patterns do not lose matches to trigram candidate filtering.
#[test]
fn grep_short_patterns_and_regex_alternatives() {
    let (_dir, kb) = library();
    fs::write(kb.root.join("raw/grep.txt"), "ab\nalpha\nBETA\n").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    for query in ["ab", "alpha|beta", "^BETA$"] {
        assert!(
            !kb.search(&SearchOptions {
                query: query.into(),
                mode: SearchMode::Grep,
                ..Default::default()
            })
            .unwrap()
            .is_empty()
        );
    }
}

/// Detects stale transcriptions after a recording sidecar changes or disappears.
#[test]
fn transcript_reconciliation_tracks_external_sidecar() {
    let (_dir, kb) = library();
    fs::write(kb.root.join("raw/talk.wav"), [0, 1, 2]).unwrap();
    let transcript = kb.root.join("raw/talk.wav.transcript.json");
    fs::write(
        &transcript,
        r#"{"segments":[{"start":0,"end":1,"text":"oldspokenword"}]}"#,
    )
    .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert!(
        kb.search(&SearchOptions {
            query: "oldspokenword".into(),
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|hit| hit.path == "raw/talk.wav")
    );
    fs::write(
        &transcript,
        r#"{"segments":[{"start":0,"end":1,"text":"newspokenword"}]}"#,
    )
    .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert!(
        !kb.search(&SearchOptions {
            query: "oldspokenword".into(),
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|hit| hit.path == "raw/talk.wav")
    );
    assert!(
        kb.search(&SearchOptions {
            query: "newspokenword".into(),
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|hit| hit.path == "raw/talk.wav")
    );
    fs::remove_file(transcript).unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert!(
        !kb.search(&SearchOptions {
            query: "newspokenword".into(),
            ..Default::default()
        })
        .unwrap()
        .iter()
        .any(|hit| hit.path == "raw/talk.wav")
    );
}

/// A provider failure must preserve the previously published lexical generation.
#[test]
fn provider_failure_preserves_published_index() {
    let (_dir, mut kb) = library();
    fs::write(kb.root.join("raw/alive.txt"), "previousgenerationword").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    let current = fs::read(kb.root.join(".omni/current.json")).unwrap();
    kb.config.embedding.as_mut().unwrap().endpoint = "http://127.0.0.1:1".into();
    assert!(
        kb.index(&IndexOptions {
            embeddings: true,
            force: true
        })
        .is_err()
    );
    assert_eq!(
        fs::read(kb.root.join(".omni/current.json")).unwrap(),
        current
    );
    assert_eq!(
        kb.search(&SearchOptions {
            query: "previousgenerationword".into(),
            ..Default::default()
        })
        .unwrap()
        .len(),
        1
    );
}

/// A concurrent mutation cannot acquire a second writer or replace an active generation.
#[test]
fn second_writer_is_rejected() {
    use fs2::FileExt;
    let (_dir, kb) = library();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(kb.root.join(".omni/write.lock"))
        .unwrap();
    lock.lock_exclusive().unwrap();
    assert!(kb.index(&IndexOptions::default()).is_err());
}

/// Import must reject a raw directory owned by a child root before creating any destination.
#[test]
fn import_cannot_write_into_child_owned_raw() {
    let directory = tempfile::tempdir().unwrap();
    let kb = KnowledgeBase::init(directory.path(), "Current import fixture").unwrap();
    legacy_init(&kb.root.join("raw"), "Child raw").unwrap();
    let external = tempfile::tempdir().unwrap();
    let source = external.path().join("payload.bin");
    fs::write(&source, [0, 3, 9]).unwrap();
    assert!(kb.import(&source, &[]).is_err());
    assert!(!kb.root.join("raw/payload.bin").exists());
    assert!(source.exists());
}

/// Missing optional ASR tools cannot disable ordinary text reconciliation.
#[test]
fn missing_asr_does_not_block_lexical_index() {
    let (_dir, mut kb) = library();
    kb.config.whisper_executable = Some(kb.root.join("missing-recognizer"));
    kb.config.whisper_model = Some(kb.root.join("missing-model"));
    fs::write(kb.root.join("raw/note.txt"), "lexicalsurvivesasr").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert_eq!(
        kb.search(&SearchOptions {
            query: "lexicalsurvivesasr".into(),
            ..Default::default()
        })
        .unwrap()
        .len(),
        1
    );
}

/// A marker-named ordinary asset cannot hide existing raw sources from their parent library.
#[test]
fn import_aliases_reserved_root_marker_name() {
    let directory = tempfile::tempdir().unwrap();
    let kb = KnowledgeBase::init(directory.path(), "Current import fixture").unwrap();
    fs::write(kb.root.join("raw/note.txt"), "muststaysearchable").unwrap();
    let external = tempfile::tempdir().unwrap();
    let source = external.path().join("omni-knowledge.json");
    fs::write(&source, r#"{"ordinary":"asset"}"#).unwrap();
    assert_eq!(
        kb.import(&source, &[]).unwrap(),
        "raw/omni-knowledge.asset.json"
    );
    kb.index(&IndexOptions::default()).unwrap();
    assert_eq!(
        kb.search(&SearchOptions {
            query: "muststaysearchable".into(),
            ..Default::default()
        })
        .unwrap()
        .len(),
        1
    );
}

/// Speech grep and BM25 must return recording times instead of invented binary source lines.
#[test]
fn lexical_speech_hits_return_recording_times() {
    let (_dir, kb) = library();
    fs::write(kb.root.join("raw/talk.wav"), [0, 1, 2]).unwrap();
    fs::write(
        kb.root.join("raw/talk.wav.transcript.json"),
        r#"{"segments":[{"start":3,"end":8,"text":"spokenlocationword"}]}"#,
    )
    .unwrap();
    kb.set_metadata("raw/talk.wav", &["recording".into()], None)
        .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    for mode in [SearchMode::Grep, SearchMode::Bm25] {
        let hits = kb
            .search(&SearchOptions {
                query: "spokenlocationword".into(),
                mode,
                tags: vec!["recording".into()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hits[0].line, None);
        assert_eq!(hits[0].start_seconds, Some(3.0));
        assert_eq!(hits[0].end_seconds, Some(8.0));
    }
}

/// New libraries ignore the journal writer lock so committed journal records can stay in git.
#[test]
fn init_gitignore_covers_journal_write_lock() {
    let directory = tempfile::tempdir().unwrap();
    let kb = KnowledgeBase::init(directory.path(), "Journal lock ignore").unwrap();
    let text = fs::read_to_string(kb.root.join(".gitignore")).unwrap();
    assert!(
        text.lines().any(|line| line == "journal/.write.lock"),
        "gitignore missing journal lock"
    );
}

/// Untagged import still records one source pointer, and search can find the original.
#[test]
fn untagged_import_writes_a_source_pointer_and_search_finds_it() {
    let directory = tempfile::tempdir().unwrap();
    let kb = KnowledgeBase::init(directory.path(), "Untagged pointer").unwrap();
    let external = tempfile::tempdir().unwrap();
    let source = external.path().join("plain-note.md");
    fs::write(&source, "untaggedpointertoken appears once\n").unwrap();
    assert_eq!(kb.import(&source, &[]).unwrap(), "raw/plain-note.md");
    assert_eq!(pointer_paths(&kb.root).len(), 1);
    kb.index(&IndexOptions::default()).unwrap();
    let hits = kb
        .search(&SearchOptions {
            query: "untaggedpointertoken".into(),
            ..Default::default()
        })
        .unwrap();
    assert!(hits.iter().any(|hit| hit.path == "raw/plain-note.md"));
}

/// A metadata write can start the process account before any index. Status must still read the
/// directory that index publishes, including when this test is the first account user in the process.
#[test]
fn status_reads_the_cache_a_metadata_write_started() {
    let (_dir, kb) = library();
    fs::write(kb.root.join("raw/note.txt"), "account boundary token\n").unwrap();
    kb.set_metadata("raw/note.txt", &["boundary".into()], Some("kept"))
        .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert_index_current(&StatusProbe::default().inspect(&kb.root));
}

/// A current native index stays current when a worktree git file appears, and the detail is visible.
fn assert_index_current(report: &StatusReport) {
    assert_eq!(
        report.folder.state,
        FolderState::Current,
        "{}",
        report.folder.detail
    );
    assert_eq!(report.folder.added, 0, "{}", report.folder.detail);
}

/// A regular worktree git file is not a source and does not mark a fresh index stale.
#[test]
fn worktree_git_file_stays_outside_the_index() {
    let directory = tempfile::tempdir().unwrap();
    let kb = KnowledgeBase::init(directory.path(), "Worktree git file").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    assert_index_current(&StatusProbe::default().inspect(&kb.root));
    fs::write(kb.root.join(".git"), "gitdir: /tmp/omni-u0-not-used\n").unwrap();
    assert_index_current(&StatusProbe::default().inspect(&kb.root));
    assert!(kb.list().unwrap().iter().all(|record| {
        !record
            .path
            .split('/')
            .any(|part| part == ".git" || part == ".omni")
    }));
}

/// Repeated reconciliation retains only two recognized generations and preserves unexpected content.
#[test]
fn generations_are_bounded_without_deleting_unrecognized_data() {
    let (_dir, kb) = library();
    for _ in 0..4 {
        kb.index(&IndexOptions::default()).unwrap();
    }
    let count = fs::read_dir(kb.root.join(".omni/indexes")).unwrap().count();
    assert_eq!(count, 2);
    let orphan = kb.root.join(".omni/indexes/gen-000-unrecognized");
    fs::create_dir(&orphan).unwrap();
    fs::write(orphan.join("personal.txt"), "preserve me").unwrap();
    let report = kb.index(&IndexOptions::default()).unwrap();
    assert!(orphan.join("personal.txt").exists());
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("gen-000-unrecognized"))
    );
}

/// High-sorting unknown directories must not displace the actual previously published generation.
#[test]
fn retention_uses_actual_previous_pointer() {
    let (_dir, kb) = library();
    kb.index(&IndexOptions::default()).unwrap();
    let prior: String =
        serde_json::from_slice(&fs::read(kb.root.join(".omni/current.json")).unwrap()).unwrap();
    let unknown = kb.root.join(".omni/indexes/gen-z");
    fs::create_dir(&unknown).unwrap();
    fs::write(unknown.join("personal.txt"), "preserve me").unwrap();
    let report = kb.index(&IndexOptions::default()).unwrap();
    assert!(kb.root.join(".omni/indexes").join(prior).exists());
    assert!(unknown.join("personal.txt").exists());
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("gen-z"))
    );
}

/// Unexpected content inside Tantivy state must be preserved just like top-level retained content.
#[test]
fn retention_preserves_unexpected_nested_files() {
    let (_dir, kb) = library();
    kb.index(&IndexOptions::default()).unwrap();
    let prior: String =
        serde_json::from_slice(&fs::read(kb.root.join(".omni/current.json")).unwrap()).unwrap();
    let path = kb
        .root
        .join(".omni/indexes")
        .join(prior)
        .join("tantivy/personal.txt");
    fs::write(&path, "keep nested data").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    let report = kb.index(&IndexOptions::default()).unwrap();
    assert_eq!(fs::read_to_string(path).unwrap(), "keep nested data");
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("unexpected retained files"))
    );
}

/// Cleanup must reject a symlinked inventory before reading or echoing external JSON content.
#[test]
#[cfg(unix)]
fn retirement_never_reads_symlinked_inventory() {
    let (_dir, kb) = library();
    kb.index(&IndexOptions::default()).unwrap();
    let prior: String =
        serde_json::from_slice(&fs::read(kb.root.join(".omni/current.json")).unwrap()).unwrap();
    let inventory = kb
        .root
        .join(".omni/indexes")
        .join(prior)
        .join("owned-files.json");
    fs::remove_file(&inventory).unwrap();
    let external = tempfile::tempdir().unwrap();
    let outside = external.path().join("private.json");
    fs::write(&outside, r#""EXTERNAL_PRIVATE_SENTINEL""#).unwrap();
    std::os::unix::fs::symlink(&outside, &inventory).unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    let report = kb.index(&IndexOptions::default()).unwrap();
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains("symlink"))
    );
    assert!(
        !report
            .warnings
            .iter()
            .any(|warning| warning.contains("EXTERNAL_PRIVATE_SENTINEL"))
    );
    assert!(inventory.is_symlink());
}

/// Case-sensitive literal trigram candidates must retain both Unicode and ASCII true matches.
#[test]
fn literal_trigram_candidates_are_verified_without_false_negatives() {
    let (_dir, kb) = library();
    fs::write(kb.root.join("raw/trigram.txt"), "AlphaBeta中文检索\n").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    for query in ["AlphaBeta", "中文检索"] {
        let hits = kb
            .search(&SearchOptions {
                query: query.into(),
                mode: SearchMode::Grep,
                case_sensitive: true,
                ..Default::default()
            })
            .unwrap();
        assert!(
            hits.iter()
                .any(|hit| hit.path == "raw/trigram.txt" && hit.line == Some(1))
        );
    }
    assert!(
        kb.search(&SearchOptions {
            query: "AlphaOther".into(),
            mode: SearchMode::Grep,
            case_sensitive: true,
            ..Default::default()
        })
        .unwrap()
        .is_empty()
    );
}

/// Restoring authoritative files without derived index directories must remain rebuildable.
#[test]
fn missing_derived_index_directory_is_recreated() {
    let (_dir, kb) = library();
    fs::write(kb.root.join("raw/restore.txt"), "restoredsourceword").unwrap();
    kb.set_metadata("raw/restore.txt", &["preserved".into()], None)
        .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    fs::remove_dir_all(kb.root.join(".omni/indexes")).unwrap();
    let reopened = KnowledgeBase::open(&kb.root).unwrap();
    reopened.index(&IndexOptions::default()).unwrap();
    let hits = reopened
        .search(&SearchOptions {
            query: "restoredsourceword".into(),
            tags: vec!["preserved".into()],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits[0].path, "raw/restore.txt");
}

/// Moving a complete library must preserve all lexical modes without creating a generation.
#[test]
fn moved_library_uses_existing_index_and_current_source_root() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original");
    let kb = legacy_init(&original, "Portable").unwrap();
    fs::write(kb.root.join("raw/portable.txt"), "portableevidenceword\n").unwrap();
    kb.set_metadata(
        "raw/portable.txt",
        &["travel".into()],
        Some("portable description"),
    )
    .unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    let pointer = fs::read(kb.root.join(".omni/current.json")).unwrap();
    let manifest = fs::read(manifest_path(&kb.root)).unwrap();
    let destination = directory.path().join("moved");
    fs::rename(&original, &destination).unwrap();
    let moved = KnowledgeBase::open(&destination).unwrap();
    assert_eq!(moved.config.library_id, kb.config.library_id);
    assert!(moved.config.library_id.is_some());
    for mode in [SearchMode::Bm25, SearchMode::Grep, SearchMode::Files] {
        let hits = moved
            .search(&SearchOptions {
                query: if matches!(mode, SearchMode::Files) {
                    "portable description"
                } else {
                    "portableevidenceword"
                }
                .into(),
                mode,
                tags: vec!["travel".into()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].root, destination.canonicalize().unwrap());
        assert_eq!(hits[0].path, "raw/portable.txt");
        assert_eq!(
            fs::read_to_string(moved.resolve(&hits[0].path).unwrap()).unwrap(),
            "portableevidenceword\n"
        );
    }
    assert_eq!(
        fs::read(destination.join(".omni/current.json")).unwrap(),
        pointer
    );
    assert_eq!(fs::read(manifest_path(&destination)).unwrap(), manifest);
    for _ in 0..3 {
        moved.index(&IndexOptions::default()).unwrap();
    }
    assert_eq!(
        fs::read_dir(destination.join(".omni/indexes"))
            .unwrap()
            .count(),
        2
    );
}

/// A relocated semantic query uses cached source vectors and returns the new root with unchanged evidence.
#[test]
fn moved_library_preserves_cached_vector_evidence() {
    let directory = tempfile::tempdir().unwrap();
    let original_path = directory.path().join("original");
    let kb = legacy_init(&original_path, "Vectors").unwrap();
    fs::write(kb.root.join("raw/note.txt"), "cachedvectorword").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    let (config, service) = portable_query_service();
    let marker_path = kb.root.join("omni-knowledge.json");
    let mut marker: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
    marker["embedding"] = serde_json::to_value(&config).unwrap();
    fs::write(marker_path, serde_json::to_vec(&marker).unwrap()).unwrap();
    let path = manifest_path(&kb.root);
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut vector = vec![0.0_f32; config.dimension];
    vector[0] = 1.0;
    manifest["embedding"] = serde_json::to_value(&config).unwrap();
    manifest["vectors"] = serde_json::json!([{"path":"raw/note.txt","text":"cached source fragment","line":Some(1),"start_seconds":None::<f64>,"end_seconds":None::<f64>,"vector":vector}]);
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let moved_path = directory.path().join("moved");
    fs::rename(original_path, &moved_path).unwrap();
    let moved = KnowledgeBase::open(&moved_path).unwrap();
    let pointer = fs::read(moved.root.join(".omni/current.json")).unwrap();
    let result = moved.search(&SearchOptions {
        query: "relocated vector question".into(),
        mode: SearchMode::Semantic,
        ..Default::default()
    });
    let requests = service.join().unwrap();
    let hits = result.unwrap();
    assert_eq!(
        requests
            .iter()
            .filter(|request| request.starts_with("POST"))
            .count(),
        1
    );
    assert_eq!(hits[0].root, moved.root);
    assert_eq!(hits[0].path, "raw/note.txt");
    assert_eq!(hits[0].line, Some(1));
    assert_eq!(hits[0].snippet, "cached source fragment");
    assert_eq!(
        fs::read(moved.root.join(".omni/current.json")).unwrap(),
        pointer
    );
    let report = moved.index(&IndexOptions::default()).unwrap();
    assert_eq!(report.vectors, 1);
    let after: serde_json::Value =
        serde_json::from_slice(&fs::read(manifest_path(&moved.root)).unwrap()).unwrap();
    assert_eq!(after["vectors"], manifest["vectors"]);
    assert_eq!(after["embedding"], manifest["embedding"]);
}

/// Whole-folder copies retain lineage, but another same-name initialized root rejects foreign state.
#[test]
fn copied_library_identity_is_distinct_from_an_independent_root() {
    let directory = tempfile::tempdir().unwrap();
    let original = legacy_init(&directory.path().join("original"), "Same name").unwrap();
    fs::write(original.root.join("raw/note.txt"), "copiedlineageword").unwrap();
    original.index(&IndexOptions::default()).unwrap();
    let copied_path = directory.path().join("copy");
    copy_tree(&original.root, &copied_path);
    let copied = KnowledgeBase::open(&copied_path).unwrap();
    assert_eq!(copied.config.library_id, original.config.library_id);
    let hits = copied
        .search(&SearchOptions {
            query: "copiedlineageword".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(hits[0].root, copied.root);
    let independent = legacy_init(&directory.path().join("independent"), "Same name").unwrap();
    assert_ne!(independent.config.library_id, original.config.library_id);
    copy_tree(
        &original.root.join(".omni"),
        &independent.root.join(".omni"),
    );
    assert!(independent.list().is_err());
    assert!(
        independent
            .search(&SearchOptions {
                query: "copiedlineageword".into(),
                ..Default::default()
            })
            .is_err()
    );
}

/// Opening or reading a legacy root must preserve its marker and require its recorded path.
#[test]
fn legacy_open_is_read_only_until_explicit_index_upgrade() {
    let directory = tempfile::tempdir().unwrap();
    let original_path = directory.path().join("legacy");
    let kb = legacy_init(&original_path, "Legacy").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    make_legacy(&kb.root);
    let marker = fs::read(kb.root.join("omni-knowledge.json")).unwrap();
    let legacy = KnowledgeBase::open(&kb.root).unwrap();
    assert!(legacy.config.library_id.is_none());
    legacy.list().unwrap();
    legacy.status().unwrap();
    assert_eq!(
        fs::read(kb.root.join("omni-knowledge.json")).unwrap(),
        marker
    );
    let moved_path = directory.path().join("moved-legacy");
    fs::rename(original_path, &moved_path).unwrap();
    assert!(KnowledgeBase::open(&moved_path).unwrap().list().is_err());
    assert_eq!(
        fs::read(moved_path.join("omni-knowledge.json")).unwrap(),
        marker
    );
}

/// An explicit upgrade preserves unknown marker fields and works through a previously opened handle.
#[test]
fn legacy_index_upgrade_assigns_portable_identity_without_losing_settings() {
    let directory = tempfile::tempdir().unwrap();
    let original_path = directory.path().join("legacy");
    let kb = legacy_init(&original_path, "Legacy").unwrap();
    fs::write(kb.root.join("raw/note.txt"), "upgradedportableword").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    make_legacy(&kb.root);
    let marker_path = kb.root.join("omni-knowledge.json");
    let mut marker: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
    marker["custom_field"] = serde_json::json!({"preserve": true});
    marker["whisper_model"] = serde_json::json!("/other-machine/model.bin");
    fs::write(&marker_path, serde_json::to_vec_pretty(&marker).unwrap()).unwrap();
    let legacy = KnowledgeBase::open(&kb.root).unwrap();
    legacy.index(&IndexOptions::default()).unwrap();
    assert!(legacy.config.library_id.is_none());
    legacy.list().unwrap();
    legacy.status().unwrap();
    let upgraded: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
    assert!(
        uuid::Uuid::parse_str(upgraded["library_id"].as_str().unwrap())
            .unwrap()
            .get_version_num()
            == 4
    );
    assert_eq!(upgraded["custom_field"], marker["custom_field"]);
    assert_eq!(upgraded["whisper_model"], marker["whisper_model"]);
    let pointer = fs::read(kb.root.join(".omni/current.json")).unwrap();
    let moved_path = directory.path().join("moved");
    fs::rename(original_path, &moved_path).unwrap();
    let moved = KnowledgeBase::open(&moved_path).unwrap();
    assert_eq!(
        moved
            .search(&SearchOptions {
                query: "upgradedportableword".into(),
                ..Default::default()
            })
            .unwrap()[0]
            .root,
        moved.root
    );
    assert_eq!(
        fs::read(moved.root.join(".omni/current.json")).unwrap(),
        pointer
    );
}

/// A failed legacy build can assign an identity without invalidating the last good path-bound snapshot.
#[test]
fn failed_legacy_upgrade_keeps_previous_generation_readable() {
    use sha2::{Digest, Sha256};
    let (_directory, kb) = library();
    fs::write(kb.root.join("raw/good.txt"), "lastgoodlegacyword").unwrap();
    kb.index(&IndexOptions::default()).unwrap();
    make_legacy(&kb.root);
    let legacy = KnowledgeBase::open(&kb.root).unwrap();
    let pointer = fs::read(kb.root.join(".omni/current.json")).unwrap();
    fs::write(kb.root.join("raw/bad.txt"), "bad metadata").unwrap();
    legacy.set_metadata("raw/bad.txt", &[], None).unwrap();
    let metadata = kb.root.join(".omni/metadata").join(format!(
        "{}.json",
        hex::encode(Sha256::digest(b"raw/bad.txt"))
    ));
    fs::write(metadata, r#"{"version":2,"path":"raw/bad.txt"}"#).unwrap();
    assert!(legacy.index(&IndexOptions::default()).is_err());
    assert!(
        KnowledgeBase::open(&kb.root)
            .unwrap()
            .config
            .library_id
            .is_some()
    );
    assert_eq!(
        fs::read(kb.root.join(".omni/current.json")).unwrap(),
        pointer
    );
    assert_eq!(
        legacy
            .search(&SearchOptions {
                query: "lastgoodlegacyword".into(),
                ..Default::default()
            })
            .unwrap()
            .len(),
        1
    );
}

/// Malformed or changed marker identities must be checked even by an already open handle.
#[test]
fn current_marker_identity_controls_snapshot_ownership() {
    let (_directory, kb) = library();
    kb.index(&IndexOptions::default()).unwrap();
    let marker = kb.root.join("omni-knowledge.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    value["library_id"] = serde_json::json!(uuid::Uuid::new_v4().to_string());
    fs::write(&marker, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(kb.list().is_err());
    value["library_id"] = serde_json::json!("Same display name");
    fs::write(&marker, serde_json::to_vec(&value).unwrap()).unwrap();
    assert!(KnowledgeBase::open(&kb.root).is_err());
    assert!(kb.list().is_err());
}

/// Any marker entry isolates a subtree even when its target is absent and sources are deeper descendants.
#[cfg(unix)]
#[test]
fn dangling_child_marker_blocks_parent_index_and_deeper_path_management() {
    let (_directory, parent) = library();
    let child = parent.root.join("marked-child");
    fs::create_dir_all(child.join("grandchild")).unwrap();
    fs::write(child.join("grandchild/note.txt"), "isolatedchildtoken").unwrap();
    std::os::unix::fs::symlink(
        parent.root.join("missing-child-configuration"),
        child.join("omni-knowledge.json"),
    )
    .unwrap();
    assert!(KnowledgeBase::open(&child).is_err());
    assert!(KnowledgeBase::open(&child.join("grandchild")).is_err());
    assert!(KnowledgeBase::open(&child.join("grandchild/note.txt")).is_err());
    assert!(parent.resolve("marked-child/grandchild/note.txt").is_err());
    assert!(
        parent
            .set_metadata("marked-child/grandchild/note.txt", &[], None)
            .is_err()
    );
    parent.index(&IndexOptions::default()).unwrap();
    assert!(
        !parent
            .list()
            .unwrap()
            .iter()
            .any(|record| record.path.starts_with("marked-child/"))
    );
    assert!(
        parent
            .search(&SearchOptions {
                query: "isolatedchildtoken".into(),
                ..Default::default()
            })
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        fs::read_to_string(child.join("grandchild/note.txt")).unwrap(),
        "isolatedchildtoken"
    );
}

/// One public CLI process, with its cache and temporary files beside the fixture.
fn omni(home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_omni"));
    command
        .env("HOME", home.join("home"))
        .env("XDG_CACHE_HOME", home.join("xdg"))
        .env("TMPDIR", home.join("temporary"))
        .env("OMNI_CACHE_DIR", home.join("cache"));
    command
}

/// Initialize a version-2 library through the public CLI.
fn init_public(home: &Path) -> PathBuf {
    for name in ["home", "temporary"] {
        fs::create_dir(home.join(name)).unwrap();
    }
    let cache = home.join("cache");
    fs::create_dir(&cache).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let root = home.join("library");
    let output = omni(home)
        .arg("init")
        .arg(&root)
        .args(["--name", "Import fixture", "--json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "init: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    root
}

/// Run `omni add` and return the process status without printing file bodies.
fn add_public(home: &Path, root: &Path, source: &Path) -> std::process::ExitStatus {
    let added = omni(home)
        .arg("--root")
        .arg(root)
        .arg("add")
        .arg(source)
        .output()
        .unwrap();
    if !added.status.success() {
        eprintln!("add: {}", String::from_utf8_lossy(&added.stderr));
    }
    added.status
}

/// Stream a SHA-256 without retaining the body.
fn sha256_file(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut file = fs::File::open(path).unwrap();
    let mut hash = Sha256::new();
    let mut buffer = [0_u8; 65536];
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer).unwrap();
        if read == 0 {
            break;
        }
        hash.update(&buffer[..read]);
    }
    hex::encode(hash.finalize())
}

/// An import above 64 MiB installs the complete original and one annotation.
#[test]
fn public_add_above_64_mib_writes_one_pointer() {
    let home = tempfile::tempdir().unwrap();
    let root = init_public(home.path());
    let source = home.path().join("large.bin");
    let length = 65 * 1024 * 1024;
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&source)
        .unwrap()
        .set_len(length)
        .unwrap();
    let status = add_public(home.path(), &root, &source);
    assert!(status.success(), "add of a {}-byte original failed", length);
    assert_eq!(
        fs::metadata(root.join("raw/large.bin")).unwrap().len(),
        length
    );
    assert_eq!(
        sha256_file(&source),
        sha256_file(&root.join("raw/large.bin"))
    );
    assert_eq!(pointer_paths(&root).len(), 1);
}

/// An explicit add completes the copy and its annotation among more than a thousand originals.
#[test]
fn public_add_completes_in_a_populated_library() {
    let home = tempfile::tempdir().unwrap();
    let root = init_public(home.path());
    let raw = root.join("raw");
    for index in 0..1_001 {
        fs::write(raw.join(format!("item-{index}.txt")), "existing").unwrap();
    }
    let source = home.path().join("arrival.txt");
    fs::write(&source, "incoming").unwrap();
    let added = omni(home.path())
        .arg("--root")
        .arg(&root)
        .arg("add")
        .arg(&source)
        .args(["--tag", "Incoming", "--json"])
        .output()
        .unwrap();
    assert!(
        added.status.success(),
        "add: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    assert_eq!(fs::read(raw.join("arrival.txt")).unwrap(), b"incoming");
    let (_, annotation) = canonical::pointer(&root);
    assert_eq!(annotation["tags"][0], "Incoming");
}

/// Record a real original and prepare an unrelated external source for the next add.
fn prepare_unrelated_add(home: &Path, old: &Path) -> (PathBuf, PathBuf) {
    let root = init_public(home);
    let tracked = root.join(old);
    fs::create_dir_all(tracked.parent().unwrap()).unwrap();
    fs::write(&tracked, "original").unwrap();
    let scan = omni(home)
        .arg("--root")
        .arg(&root)
        .arg("index")
        .output()
        .unwrap();
    assert!(scan.status.success(), "{scan:?}");
    let incoming = home.join("arrival.txt");
    fs::write(&incoming, "independent").unwrap();
    (root, incoming)
}

/// A previously tracked name can become inaccessible without blocking an independent add.
#[test]
fn public_add_continues_past_an_unreadable_folder() {
    let home = tempfile::tempdir().unwrap();
    let (root, incoming) = prepare_unrelated_add(home.path(), Path::new("raw/folder/inside.txt"));
    let folder = root.join("raw/folder");
    let permissions = folder.metadata().unwrap().permissions();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    let denied = fs::read_dir(&folder).is_err();
    let added = add_public(home.path(), &root, &incoming);
    fs::set_permissions(&folder, permissions).unwrap();
    assert!(denied, "fixture directory remained readable");
    assert!(added.success());
    assert_eq!(
        fs::read(root.join("raw/arrival.txt")).unwrap(),
        b"independent"
    );
    assert_eq!(pointer_paths(&root).len(), 1);
}

/// A symbolic link at a former source name is left untouched by an unrelated add.
#[test]
fn public_add_continues_past_a_symbolic_link() {
    let home = tempfile::tempdir().unwrap();
    let relative = Path::new("raw/old.txt");
    let (root, incoming) = prepare_unrelated_add(home.path(), relative);
    let old = root.join(relative);
    let outside = home.path().join("outside.txt");
    fs::rename(&old, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &old).unwrap();
    assert!(add_public(home.path(), &root, &incoming).success());
    assert_eq!(fs::read_link(old).unwrap(), outside);
    assert_eq!(fs::read(outside).unwrap(), b"original");
    assert_eq!(pointer_paths(&root).len(), 1);
}

/// A blocked annotation directory refuses before any original is published, and retry completes.
#[test]
fn public_add_retries_after_pointer_obstruction() {
    let home = tempfile::tempdir().unwrap();
    let root = init_public(home.path());
    fs::remove_dir_all(root.join("sources")).unwrap();
    fs::write(root.join("sources"), "obstruction\n").unwrap();
    let source = home.path().join("note.md");
    fs::write(&source, "twenty-byte-import!!\n").unwrap();
    assert!(!add_public(home.path(), &root, &source).success());
    assert!(
        !root.join("raw/note.md").exists(),
        "refusal published the original"
    );
    fs::remove_file(root.join("sources")).unwrap();
    assert!(add_public(home.path(), &root, &source).success());
    assert_eq!(pointer_paths(&root).len(), 1);
    let indexed = omni(home.path())
        .args(["--root"])
        .arg(&root)
        .arg("index")
        .output()
        .unwrap();
    assert!(
        indexed.status.success(),
        "index: {}",
        String::from_utf8_lossy(&indexed.stderr)
    );
    assert_eq!(pointer_paths(&root).len(), 1);
}

/// An add that saw the previous file gone must finish with its own annotation after restart.
#[test]
#[cfg(unix)]
fn public_add_finishes_a_matching_interrupted_import() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let home = tempfile::tempdir().unwrap();
    let root = init_public(home.path());
    let source = home.path().join("note.md");
    let published = root.join("raw/note.md");
    fs::write(&source, "earlier body").unwrap();
    assert!(add_public(home.path(), &root, &source).success());
    let (previous, _) = canonical::pointer(&root);
    let original = fs::read(&previous).unwrap();
    fs::remove_file(&published).unwrap();
    fs::set_permissions(root.join("sources"), fs::Permissions::from_mode(0o555)).unwrap();
    let body = "interrupted-import-body\n";
    fs::write(&source, body).unwrap();
    assert!(!add_public(home.path(), &root, &source).success());
    assert_eq!(fs::read_to_string(&published).unwrap(), body);
    let inode = fs::metadata(&published).unwrap().ino();
    fs::set_permissions(root.join("sources"), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(add_public(home.path(), &root, &source).success());
    assert_eq!(fs::metadata(&published).unwrap().ino(), inode);
    assert_eq!(fs::read_to_string(&published).unwrap(), body);
    assert_eq!(fs::read(previous).unwrap(), original);
    assert_eq!(
        pointer_paths(&root).len(),
        2,
        "add observed an absent destination before the interruption"
    );
}

/// An independently authored raw file is not replaced and does not gain a pointer.
#[test]
fn public_add_does_not_claim_an_independent_raw_file() {
    let home = tempfile::tempdir().unwrap();
    let root = init_public(home.path());
    fs::write(root.join("raw/note.md"), "authored-locally\n").unwrap();
    let source = home.path().join("note.md");
    fs::write(&source, "different-external\n").unwrap();
    let output = omni(home.path())
        .arg("--root")
        .arg(&root)
        .arg("add")
        .arg(&source)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("File exists"),
        "stderr did not report the existing destination"
    );
    assert_eq!(
        fs::read_to_string(root.join("raw/note.md")).unwrap(),
        "authored-locally\n"
    );
    assert!(pointer_paths(&root).is_empty());
}

/// The first file of one add is complete when a later file cannot be published.
#[test]
fn public_add_keeps_an_earlier_file_complete() {
    let home = tempfile::tempdir().unwrap();
    let root = init_public(home.path());
    fs::write(root.join("raw/second.md"), "independent-second\n").unwrap();
    let first = home.path().join("first.md");
    let second = home.path().join("second.md");
    fs::write(&first, "first-import-token\n").unwrap();
    fs::write(&second, "would-replace-second\n").unwrap();
    let output = omni(home.path())
        .arg("--root")
        .arg(&root)
        .arg("add")
        .arg(&first)
        .arg(&second)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert_eq!(
        fs::read_to_string(root.join("raw/first.md")).unwrap(),
        "first-import-token\n"
    );
    assert_eq!(
        fs::read_to_string(root.join("raw/second.md")).unwrap(),
        "independent-second\n"
    );
    let (pointer, _) = canonical::pointer(&root);
    let run = |args: &[&str]| {
        let output = omni(home.path())
            .arg("--root")
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    run(&["index", "--json"]);
    let reply = run(&[
        "search",
        "first-import-token",
        "--mode",
        "literal",
        "--canonical",
        "--json",
    ]);
    let hits: omni_service::SearchResult = serde_json::from_slice(&reply).unwrap();
    let files = &hits.groups[0].files;
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].source.path.as_str(), "raw/first.md");
    assert_eq!(
        root.join(files[0].source.annotation_path.as_ref().unwrap().as_str()),
        pointer
    );
}

/// Names of derived-cache directories created directly inside one fixture parent.
fn derived_cache_names(directory: &Path) -> Vec<String> {
    let mut names = Vec::new();
    if directory.is_dir() {
        for entry in fs::read_dir(directory).unwrap() {
            let name = entry.unwrap().file_name();
            let name = name.to_string_lossy();
            if name.starts_with("omni-knowledge-derived-") {
                names.push(name.into_owned());
            }
        }
    }
    names.sort();
    names
}

/// A metadata write must refuse a derived cache inside the authored library before creating it.
#[test]
fn rev_probe_home_exclusion_on_metadata_first() {
    if std::env::var_os("OMNI_REV_HOME_EXCL").is_some() {
        let root = PathBuf::from(std::env::var_os("OMNI_REV_LIB").unwrap());
        let kb = KnowledgeBase::open(&root).unwrap();
        match kb.set_metadata("raw/note.txt", &["t".into()], Some("d")) {
            Ok(()) => eprintln!("HOME_EXCL_CHILD_RESULT: Ok(())"),
            Err(error) => {
                eprintln!("HOME_EXCL_CHILD_RESULT: Err({error:#})");
                std::process::exit(1);
            }
        }
        return;
    }
    for alias in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let lib = directory.path().join("lib");
        fs::create_dir(&lib).unwrap();
        let kb = legacy_init(&lib, "Home exclusion").unwrap();
        fs::write(kb.root.join("raw/note.txt"), "note\n").unwrap();
        let parent = if alias {
            let link = directory.path().join("alias");
            std::os::unix::fs::symlink(&kb.root, &link).unwrap();
            link
        } else {
            kb.root.clone()
        };
        let cache = parent.join("derived-inside");
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rev_probe_home_exclusion_on_metadata_first",
                "--nocapture",
            ])
            .env("OMNI_REV_HOME_EXCL", "1")
            .env("OMNI_REV_LIB", &kb.root)
            .env("OMNI_CACHE_DIR", &cache)
            .env("TMPDIR", directory.path())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !cache.exists(),
            "HOME_EXCL_EXISTS=true alias={alias} cache={}\n{stderr}",
            cache.display()
        );
        assert!(
            !output.status.success(),
            "HOME_EXCL_CHILD_RESULT: Ok(()) alias={alias}\n{stderr}"
        );
        assert!(
            stderr.contains("HOME_EXCL_CHILD_RESULT: Err"),
            "alias={alias} stderr did not refuse: {stderr}"
        );
    }
}

/// Metadata-first and index-first must select one cache, on the library volume.
#[test]
fn rev_probe_two_volume_metadata_first_vs_index_first() {
    if let Some(mode) = std::env::var_os("OMNI_REV_VOLUME_MODE") {
        let root = PathBuf::from(std::env::var_os("OMNI_REV_LIB").unwrap());
        let kb = KnowledgeBase::open(&root).unwrap();
        if mode == "metadata-first" {
            kb.set_metadata("raw/note.txt", &["t".into()], Some("d"))
                .unwrap();
        }
        kb.index(&IndexOptions::default()).unwrap();
        let report = StatusProbe::default().inspect(&kb.root);
        assert_eq!(
            report.folder.state,
            FolderState::Current,
            "{}",
            report.folder.detail
        );
        return;
    }
    let workspace_temp = Path::new(env!("CARGO_MANIFEST_DIR")).join("temp");
    fs::create_dir_all(&workspace_temp).unwrap();
    let high = tempfile::tempdir_in(&workspace_temp).unwrap();
    let high_dev = fs::metadata(high.path()).unwrap().dev();
    let low_parent = ["/dev/shm", "/tmp"]
        .into_iter()
        .find(|candidate| {
            let path = Path::new(candidate);
            let Ok(probe) = tempfile::tempdir_in(path) else {
                return false;
            };
            fs::metadata(probe.path()).unwrap().dev() != high_dev
        })
        .unwrap_or("/tmp");
    let low = tempfile::tempdir_in(low_parent).unwrap();
    let low_dev = fs::metadata(low.path()).unwrap().dev();
    let distinct = low_dev != high_dev;
    eprintln!(
        "rev_probe volume branch: {} low_dev={low_dev} high_dev={high_dev}",
        if distinct {
            "two-volume"
        } else {
            "single-volume"
        }
    );
    let mut selected = Vec::new();
    for mode in ["index-first", "metadata-first"] {
        let lib = low.path().join(mode);
        fs::create_dir(&lib).unwrap();
        let kb = legacy_init(&lib, mode).unwrap();
        fs::write(kb.root.join("raw/note.txt"), "volume\n").unwrap();
        let temporary = low.path().join(format!("{mode}-tmp"));
        let xdg = high.path().join(mode);
        fs::create_dir(&temporary).unwrap();
        fs::set_permissions(&temporary, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(&xdg).unwrap();
        fs::set_permissions(&xdg, fs::Permissions::from_mode(0o700)).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "rev_probe_two_volume_metadata_first_vs_index_first",
                "--nocapture",
            ])
            .env("OMNI_REV_VOLUME_MODE", mode)
            .env("OMNI_REV_LIB", &kb.root)
            .env_remove("OMNI_CACHE_DIR")
            .env("XDG_CACHE_HOME", &xdg)
            .env("HOME", high.path())
            .env("TMPDIR", &temporary)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "mode={mode} exit {}\n{stderr}",
            output.status
        );
        // Linux uses XDG_CACHE_HOME. macOS uses ~/Library/Caches and never reads XDG_CACHE_HOME.
        let os_cache = if cfg!(target_os = "macos") {
            high.path().join("Library/Caches")
        } else {
            xdg.clone()
        };
        let os_entries = derived_cache_names(&os_cache);
        let tmp_entries = derived_cache_names(&temporary);
        let chosen = if distinct {
            assert!(
                os_entries.is_empty(),
                "mode={mode} os_entries={os_entries:?}"
            );
            assert_eq!(
                tmp_entries.len(),
                1,
                "mode={mode} tmp_entries={tmp_entries:?} os_entries={os_entries:?}"
            );
            tmp_entries[0].clone()
        } else {
            assert_eq!(
                os_entries.len() + tmp_entries.len(),
                1,
                "mode={mode} tmp_entries={tmp_entries:?} os_entries={os_entries:?}"
            );
            os_entries
                .into_iter()
                .chain(tmp_entries)
                .next()
                .expect("one selected cache")
        };
        selected.push(chosen);
    }
    assert_eq!(
        selected[0], selected[1],
        "index-first and metadata-first selected different caches: {selected:?}"
    );
}

/// An explicit OMNI_CACHE_DIR on a different volume from the library must be rejected cleanly.
#[test]
#[cfg(unix)]
fn split_device_rejects_invalid_volume_for_metadata_and_index() {
    if let Some(mode) = std::env::var_os("OMNI_INVALID_VOLUME_MODE") {
        let root = PathBuf::from(std::env::var_os("OMNI_INVALID_VOLUME_LIB").unwrap());
        let kb = KnowledgeBase::open(&root).unwrap();
        let error = if mode == "metadata-first" {
            kb.set_metadata("raw/note.txt", &["t".into()], Some("d"))
                .unwrap_err()
        } else {
            kb.index(&IndexOptions::default()).unwrap_err()
        };
        assert!(
            format!("{error:#}").contains("actual target volume"),
            "mode={mode:?} unexpected error: {error:#}"
        );
        assert!(
            knowledge_core::admission::Account::current().is_err(),
            "mode={mode:?} started account on an invalid volume"
        );
        assert!(!kb.root.join(".omni/current.json").exists());
        return;
    }

    let workspace_temp = Path::new(env!("CARGO_MANIFEST_DIR")).join("temp");
    fs::create_dir_all(&workspace_temp).unwrap();
    let high = tempfile::tempdir_in(&workspace_temp).unwrap();
    let high_dev = fs::metadata(high.path()).unwrap().dev();
    let low_parent = ["/dev/shm", "/tmp"]
        .into_iter()
        .find(|candidate| {
            tempfile::tempdir_in(candidate)
                .ok()
                .and_then(|probe| fs::metadata(probe.path()).ok())
                .is_some_and(|meta| meta.dev() != high_dev)
        })
        .unwrap_or("/tmp");
    let low = tempfile::tempdir_in(low_parent).unwrap();
    let low_dev = fs::metadata(low.path()).unwrap().dev();
    let distinct = low_dev != high_dev;
    eprintln!(
        "split_device_invalid_volume: {} low_dev={low_dev} high_dev={high_dev}",
        if distinct {
            "two-volume"
        } else {
            "single-volume"
        }
    );
    if !distinct {
        return;
    }

    for mode in ["metadata-first", "index-first"] {
        let lib = low.path().join(mode);
        fs::create_dir(&lib).unwrap();
        let kb = legacy_init(&lib, mode).unwrap();
        fs::write(kb.root.join("raw/note.txt"), "invalid-volume\n").unwrap();
        let wrong_cache = high.path().join(format!("{mode}-wrong-cache"));
        fs::create_dir(&wrong_cache).unwrap();
        fs::set_permissions(&wrong_cache, fs::Permissions::from_mode(0o700)).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "split_device_rejects_invalid_volume_for_metadata_and_index",
                "--nocapture",
            ])
            .env("OMNI_INVALID_VOLUME_MODE", mode)
            .env("OMNI_INVALID_VOLUME_LIB", &kb.root)
            .env("OMNI_CACHE_DIR", &wrong_cache)
            .env("TMPDIR", low.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "mode={mode} exit {}: {stdout}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            stdout.contains("running 1 test"),
            "mode={mode} child did not run exact test: {stdout}"
        );
    }
}
