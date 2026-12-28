//! Delta reconciliation, device-number invariance, 64 MiB replay cap, and explicit journal compaction tests.
use knowledge_core::{
    admission::{Account, Configuration, Decision, Holding, Origin, Scheduling},
    backend::Budget,
    jobs::Reservation,
};
use knowledge_local::{
    CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, ReadDecision,
};
use knowledge_storage::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    sync::{Mutex, MutexGuard, OnceLock},
};

const M: u64 = 1024 * 1024;
static SERIAL: Mutex<()> = Mutex::new(());
static CACHE: OnceLock<tempfile::TempDir> = OnceLock::new();

#[derive(Clone)]
struct Owner;
impl WritePolicy for Owner {
    fn current(&self) -> Result<WriteContext, Error> {
        Ok(WriteContext {
            library_id: "compact-fixture".into(),
            revision: 1,
            text_root: "pages".into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: vec![],
        })
    }
}
impl LocalReadPolicy for Owner {
    fn decide(&self) -> ReadDecision {
        ReadDecision::Admit(CurrentAdmission {
            library_id: "compact-fixture".into(),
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

struct Fixture {
    _serial: MutexGuard<'static, ()>,
    parent: tempfile::TempDir,
    holding: Holding,
}

impl Fixture {
    fn new() -> Self {
        let serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let tmp = std::env::temp_dir().canonicalize().unwrap();
        let cache = CACHE.get_or_init(|| {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::Builder::new()
                .prefix("compact-cache-")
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
            .prefix("compact-home-")
            .tempdir_in(tmp)
            .unwrap();
        fs::write(
            parent.path().join("omni-knowledge.json"),
            b"{\"version\":2,\"library_id\":\"compact-fixture\",\"name\":\"compact\",\"text_root\":\"pages\",\"mounts\":[],\"convention_version\":\"0.2\",\"exposure\":{\"mode\":\"off\",\"sensitive\":false,\"excluded_paths\":[],\"transports\":[]}}",
        )
        .unwrap();
        fs::create_dir(parent.path().join("pages")).unwrap();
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
        Self {
            _serial: serial,
            parent,
            holding,
        }
    }

    fn root(&self) -> &std::path::Path {
        self.parent.path()
    }

    fn store(&self, writer: &str) -> Store<Owner> {
        Store::open(self.root(), "compact-fixture", writer, Owner).unwrap()
    }

    fn mount(&self) -> LocalMount<Owner> {
        LocalMount::open(self.root(), "compact-fixture", None, Owner).unwrap()
    }

    fn preflight(&self, max_bytes: u64) -> Preflight<'_> {
        Preflight {
            holding: &self.holding,
            budget: Budget {
                max_files: 16_384,
                max_bytes,
                max_millis: 60_000,
                max_memory_bytes: 32 * M,
            },
        }
    }

    fn scan(&self, writer: &str, verify_bytes: bool) -> Reconciled {
        self.store(writer)
            .reconcile_local(
                &self.mount(),
                ReconcileOptions {
                    verify_bytes,
                    schedule: Schedule::Manual,
                },
                &self.preflight(64 * M),
            )
            .unwrap()
    }

    fn journal_path(&self, writer: &str) -> std::path::PathBuf {
        self.root().join("journal").join(format!("{writer}.jsonl"))
    }

    fn replay_all(&self, writer: &str) -> Vec<Observation> {
        let store = self.store(writer);
        let mut offset = 0;
        let mut all = Vec::new();
        loop {
            let page = store
                .replay_tracking(offset, &self.preflight(64 * M))
                .unwrap();
            assert!(page.issue.is_none());
            all.extend(page.observations);
            if page.complete {
                break;
            }
            assert!(page.next_offset > offset);
            offset = page.next_offset;
        }
        all
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.holding.finish();
    }
}

/// Unchanged complete runs write 0 bytes; delta runs write only the k changed files + 1 checkpoint;
/// renames do not emit false tombstones on later scans; tombstones block source_id reuse.
#[test]
fn unchanged_scans_append_zero_bytes_and_delta_scans_append_only_changed_entries() {
    let f = Fixture::new();
    for i in 0..439 {
        fs::write(
            f.root().join(format!("pages/doc-{i:03}.md")),
            format!("# Doc {i}\nbody {i}\n"),
        )
        .unwrap();
    }
    let first = f.scan("native", true);
    assert!(first.complete);
    assert_eq!(first.verified, 439);
    let first_scan = first.last_complete.clone().unwrap();
    let initial_bytes = fs::metadata(f.journal_path("native")).unwrap().len();
    let initial_lines = fs::read_to_string(f.journal_path("native"))
        .unwrap()
        .lines()
        .count();
    assert_eq!(initial_lines, 440, "439 observations + 1 checkpoint");
    assert!(
        initial_bytes < 2 * M,
        "initial 439-file journal should be <= 2 MiB, got {initial_bytes}"
    );

    // Repeated unchanged FullHash and StatFirst runs append 0 bytes and reuse the same checkpoint.
    for run in 0..10 {
        let verify = run % 2 == 0;
        let again = f.scan("native", verify);
        assert!(again.complete);
        assert_eq!(again.last_complete.as_deref(), Some(first_scan.as_str()));
        assert_eq!(
            fs::metadata(f.journal_path("native")).unwrap().len(),
            initial_bytes,
            "unchanged run {run} (verify={verify}) must add 0 bytes"
        );
    }

    // Mutate exactly 4 files: 1 edit, 1 rename, 1 delete, 1 create (StatFirst -> Pending).
    let before_obs = f.replay_all("native");
    let id_of = |path: &str| {
        before_obs
            .iter()
            .rev()
            .find(|o| o.stat.path.as_str() == path)
            .unwrap()
            .source_id
            .clone()
    };
    let id_edit = id_of("pages/doc-001.md");
    let id_rename = id_of("pages/doc-002.md");
    let id_delete = id_of("pages/doc-003.md");

    fs::write(f.root().join("pages/doc-001.md"), "updated body content\n").unwrap();
    fs::rename(
        f.root().join("pages/doc-002.md"),
        f.root().join("pages/doc-002-renamed.md"),
    )
    .unwrap();
    fs::remove_file(f.root().join("pages/doc-003.md")).unwrap();
    fs::write(f.root().join("pages/doc-new.md"), "brand new file\n").unwrap();

    let delta = f.scan("native", false);
    assert!(delta.complete);
    let delta_scan = delta.last_complete.clone().unwrap();
    assert_ne!(delta_scan, first_scan);
    let after_delta_lines = fs::read_to_string(f.journal_path("native"))
        .unwrap()
        .lines()
        .count();
    assert_eq!(
        after_delta_lines - initial_lines,
        5,
        "4 delta observations (edit, rename, create, delete) + 1 checkpoint"
    );

    // Another unchanged StatFirst run adds 0 bytes and emits no false tombstone for renamed doc-002.
    let bytes_after_delta = fs::metadata(f.journal_path("native")).unwrap().len();
    let noop_after_rename = f.scan("native", false);
    assert_eq!(
        noop_after_rename.last_complete.as_deref(),
        Some(delta_scan.as_str())
    );
    assert_eq!(
        fs::metadata(f.journal_path("native")).unwrap().len(),
        bytes_after_delta
    );

    // FullHash upgrades only the 3 Pending rows (edit, rename, create) to Verified + 1 checkpoint.
    let verified_delta = f.scan("native", true);
    assert!(verified_delta.complete);
    let lines_after_verify = fs::read_to_string(f.journal_path("native"))
        .unwrap()
        .lines()
        .count();
    assert_eq!(
        lines_after_verify - after_delta_lines,
        4,
        "only the 3 Pending observations transition to Verified + 1 checkpoint"
    );
    let bytes_after_verify = fs::metadata(f.journal_path("native")).unwrap().len();
    assert_eq!(
        f.scan("native", true).last_complete,
        verified_delta.last_complete
    );
    assert_eq!(
        fs::metadata(f.journal_path("native")).unwrap().len(),
        bytes_after_verify
    );

    // Check continuity and tombstone non-inheritance.
    let obs = f.replay_all("native");
    assert_eq!(
        obs.iter()
            .rev()
            .find(|o| o.stat.path.as_str() == "pages/doc-001.md")
            .unwrap()
            .source_id,
        id_edit
    );
    assert_eq!(
        obs.iter()
            .rev()
            .find(|o| o.stat.path.as_str() == "pages/doc-002-renamed.md")
            .unwrap()
            .source_id,
        id_rename
    );
    assert!(
        !obs.iter()
            .any(|o| o.source_id == id_rename && o.change == ChangeKind::Deleted),
        "renamed file must never be tombstoned"
    );
    assert!(
        obs.iter()
            .any(|o| o.source_id == id_delete && o.change == ChangeKind::Deleted)
    );

    // Recreating at the deleted path mints a distinct source_id.
    fs::write(
        f.root().join("pages/doc-003.md"),
        "new file at deleted path\n",
    )
    .unwrap();
    assert!(f.scan("native", true).complete);
    let obs = f.replay_all("native");
    let recreated = obs
        .iter()
        .rev()
        .find(|o| o.stat.path.as_str() == "pages/doc-003.md")
        .unwrap();
    assert_ne!(recreated.source_id, id_delete);
}

/// A changed OS device number (`st_dev`) in prior journal lines preserves 100% of source_ids,
/// writes 0 bytes on unchanged scans, and writes live `(st_dev, root_ino)` on new delta lines.
#[test]
fn changed_device_number_preserves_all_source_ids_across_reboots() {
    let f = Fixture::new();
    fs::write(f.root().join("pages/alpha.md"), "alpha content\n").unwrap();
    fs::write(f.root().join("pages/beta.md"), "beta content\n").unwrap();
    let first = f.scan("native", true);
    let first_scan = first.last_complete.clone().unwrap();
    let before_obs = f.replay_all("native");
    let alpha_id = before_obs
        .iter()
        .find(|o| o.stat.path.as_str() == "pages/alpha.md")
        .unwrap()
        .source_id
        .clone();
    let beta_id = before_obs
        .iter()
        .find(|o| o.stat.path.as_str() == "pages/beta.md")
        .unwrap()
        .source_id
        .clone();

    // Rewrite stored `root.0` and `stat.file_id.volume_id` to simulate a previous boot's st_dev.
    let live_root = f.mount().root_identity().unwrap();
    let old_dev = live_root.0.wrapping_add(777);
    let journal_path = f.journal_path("native");
    let raw = fs::read_to_string(&journal_path).unwrap();
    let mut rewritten = Vec::new();
    for line in raw.lines() {
        let mut rec: serde_json::Value = serde_json::from_str(line).unwrap();
        if let Some(obs_val) = rec.get_mut("observation").filter(|v| !v.is_null()) {
            let mut obs: Observation = serde_json::from_value(obs_val.clone()).unwrap();
            obs.root.0 = old_dev;
            if let Some(fid) = &mut obs.stat.file_id {
                fid.volume_id = Some(old_dev.to_string());
            }
            let obs_bytes = serde_json::to_vec(&obs).unwrap();
            rec["intent_digest"] =
                serde_json::Value::String(format!("{:x}", Sha256::digest(&obs_bytes)));
            rec["observation"] = serde_json::to_value(&obs).unwrap();
        } else if let Some(cp_val) = rec.get_mut("checkpoint").filter(|v| !v.is_null()) {
            let mut cp: Checkpoint = serde_json::from_value(cp_val.clone()).unwrap();
            cp.root.0 = old_dev;
            let cp_bytes = serde_json::to_vec(&cp).unwrap();
            rec["intent_digest"] =
                serde_json::Value::String(format!("{:x}", Sha256::digest(&cp_bytes)));
            rec["checkpoint"] = serde_json::to_value(&cp).unwrap();
        }
        rewritten.extend(serde_json::to_vec(&rec).unwrap());
        rewritten.push(b'\n');
    }
    fs::write(&journal_path, &rewritten).unwrap();

    // Unchanged scan across changed st_dev reuses the prior checkpoint and appends 0 bytes.
    let after_reboot = f.scan("native", true);
    assert!(after_reboot.complete);
    assert_eq!(
        after_reboot.last_complete.as_deref(),
        Some(first_scan.as_str())
    );
    assert_eq!(fs::read(&journal_path).unwrap(), rewritten);

    // Renaming alpha.md after reboot preserves alpha_id and records live st_dev on the new line.
    fs::rename(
        f.root().join("pages/alpha.md"),
        f.root().join("pages/alpha-moved.md"),
    )
    .unwrap();
    let moved_scan = f.scan("native", true);
    assert!(moved_scan.complete);
    let obs = f.replay_all("native");
    let moved = obs
        .iter()
        .rev()
        .find(|o| o.stat.path.as_str() == "pages/alpha-moved.md")
        .unwrap();
    assert_eq!(moved.source_id, alpha_id);
    assert_eq!(moved.change, ChangeKind::Renamed);
    assert_eq!(moved.root, live_root);
    if let Some(fid) = &moved.stat.file_id {
        assert_eq!(
            fid.volume_id.as_deref(),
            Some(live_root.0.to_string().as_str())
        );
    }
    // beta.md kept its source_id with no new line needed.
    assert_eq!(
        obs.iter()
            .rev()
            .find(|o| o.stat.path.as_str() == "pages/beta.md")
            .unwrap()
            .source_id,
        beta_id
    );
}

/// Preview reports exact kept/dropped counts without writing; apply shrinks, retains sized backup,
/// preserves all live IDs and unrevived tombstones; undo atomically restores the exact original.
#[test]
fn compaction_preview_apply_undo_preserves_folded_state_and_exact_counts() {
    let f = Fixture::new();
    fs::write(f.root().join("pages/keep.md"), "v1\n").unwrap();
    fs::write(f.root().join("pages/move-me.md"), "move\n").unwrap();
    fs::write(f.root().join("pages/delete-me.md"), "gone\n").unwrap();
    fs::write(f.root().join("pages/replace-me.md"), "old\n").unwrap();
    f.scan("native", true);

    // Edit keep.md twice, rename move-me.md, delete delete-me.md, replace replace-me.md.
    fs::write(f.root().join("pages/keep.md"), "v2 longer\n").unwrap();
    f.scan("native", true);
    fs::write(f.root().join("pages/keep.md"), "v3 even longer\n").unwrap();
    fs::rename(
        f.root().join("pages/move-me.md"),
        f.root().join("pages/moved.md"),
    )
    .unwrap();
    fs::remove_file(f.root().join("pages/delete-me.md")).unwrap();
    fs::remove_file(f.root().join("pages/replace-me.md")).unwrap();
    f.scan("native", true);
    fs::write(f.root().join("pages/replace-me.md"), "new incarnation\n").unwrap();
    // Leave replace-me.md Pending to verify Pending observations survive compaction.
    f.scan("native", false);

    let before_obs = f.replay_all("native");
    let deleted_id = before_obs
        .iter()
        .rev()
        .find(|o| o.stat.path.as_str() == "pages/delete-me.md")
        .unwrap()
        .source_id
        .clone();
    let moved_id = before_obs
        .iter()
        .rev()
        .find(|o| o.stat.path.as_str() == "pages/moved.md")
        .unwrap()
        .source_id
        .clone();
    let keep_id = before_obs
        .iter()
        .rev()
        .find(|o| o.stat.path.as_str() == "pages/keep.md")
        .unwrap()
        .source_id
        .clone();
    let replaced_id = before_obs
        .iter()
        .rev()
        .find(|o| o.stat.path.as_str() == "pages/replace-me.md")
        .unwrap()
        .source_id
        .clone();

    let journal_path = f.journal_path("native");
    let original_bytes = fs::read(&journal_path).unwrap();

    let store = f.store("native");
    let preview = store.preview_compaction().unwrap();
    assert!(!preview.applied);
    assert_eq!(preview.bytes_before, original_bytes.len() as u64);
    assert_eq!(preview.kept_live_sources, 3, "keep, moved, replace-me");
    assert_eq!(preview.kept_tombstones, 1, "delete-me (unrevived)");
    assert_eq!(preview.kept_checkpoints, 1);
    assert_eq!(
        preview.lines_before,
        preview.lines_after
            + preview.dropped_observations
            + preview.dropped_checkpoints
            + preview.dropped_event_cursors
            + preview.dropped_operation_headers
    );
    assert!(preview.dropped_observations > 0);
    assert!(preview.dropped_checkpoints >= 3);
    assert_eq!(
        preview.backup_name,
        format!("journal/native.jsonl.orig-{}B", original_bytes.len())
    );
    // Preview made zero disk changes.
    assert_eq!(fs::read(&journal_path).unwrap(), original_bytes);
    assert!(!f.root().join(&preview.backup_name).exists());

    // Apply compaction.
    let applied = store.apply_compaction().unwrap();
    assert!(applied.applied);
    assert_eq!(applied.bytes_before, preview.bytes_before);
    assert_eq!(applied.lines_before, preview.lines_before);
    assert_eq!(applied.lines_after, preview.lines_after);
    assert_eq!(applied.kept_live_sources, 3);
    assert_eq!(applied.kept_tombstones, 1);
    assert_eq!(applied.kept_checkpoints, 1);
    assert!(applied.bytes_after < applied.bytes_before);
    assert_eq!(
        fs::metadata(&journal_path).unwrap().len(),
        applied.bytes_after
    );
    assert_eq!(
        fs::read(f.root().join(&applied.backup_name)).unwrap(),
        original_bytes
    );
    assert!(
        !f.root()
            .join("journal/.native.jsonl.compact-stage")
            .exists()
    );

    // Verify all live IDs, Pending status, and unrevived tombstone survive compaction.
    let after_obs = f.replay_all("native");
    assert_eq!(after_obs.len(), 4);
    let by_path: BTreeMap<String, &Observation> = after_obs
        .iter()
        .map(|o| (o.stat.path.as_str().to_owned(), o))
        .collect();
    assert_eq!(by_path["pages/keep.md"].source_id, keep_id);
    assert_eq!(
        by_path["pages/keep.md"].verification,
        Verification::Verified
    );
    assert_eq!(by_path["pages/moved.md"].source_id, moved_id);
    assert_eq!(by_path["pages/replace-me.md"].source_id, replaced_id);
    assert_eq!(
        by_path["pages/replace-me.md"].verification,
        Verification::Pending
    );
    assert_eq!(by_path["pages/delete-me.md"].source_id, deleted_id);
    assert_eq!(by_path["pages/delete-me.md"].change, ChangeKind::Deleted);
    assert!(!by_path.contains_key("pages/move-me.md"));

    // All compacted rows share one scan ID equal to the checkpoint scan.
    let replay_page = store.replay_tracking(0, &f.preflight(64 * M)).unwrap();
    assert_eq!(replay_page.checkpoints.len(), 1);
    let compact_scan = &replay_page.checkpoints[0].scan;
    assert!(after_obs.iter().all(|o| &o.scan == compact_scan));

    // Unchanged StatFirst scan after compaction appends 0 bytes.
    let compacted_bytes = fs::read(&journal_path).unwrap();
    assert!(f.scan("native", false).complete);
    assert_eq!(fs::read(&journal_path).unwrap(), compacted_bytes);

    // Undo restores the exact original journal byte-for-byte.
    let undo = store.undo_compaction().unwrap();
    assert_eq!(undo.restored_from, applied.backup_name);
    assert_eq!(undo.restored_bytes, original_bytes.len() as u64);
    assert_eq!(undo.displaced_compacted_bytes, compacted_bytes.len() as u64);
    assert_eq!(fs::read(&journal_path).unwrap(), original_bytes);
    assert!(!f.root().join(&applied.backup_name).exists());
}

/// Recovery proof guards: refuse when recovery pins the target writer, when an unsettled/unknown
/// recovery directory exists, when a leftover stage file exists, or when non-reconcile receipts exist;
/// allow compacting `native.jsonl` when recovery proofs only pin `history` / `import-annotations`.
#[test]
fn compaction_refuses_pinned_writer_unsettled_recovery_and_leftover_stage() {
    let f = Fixture::new();
    fs::write(f.root().join("pages/a.md"), "alpha\n").unwrap();
    f.scan("native", true);

    // Pin a separate writer ("history") with both a settled op and an open proposal in journal/recovery.
    let settled_op = f.root().join("journal/recovery/settled-history-op");
    fs::create_dir_all(&settled_op).unwrap();
    fs::write(
        settled_op.join("begin.json"),
        b"{\"writer\":\"history\",\"offset\":0,\"length\":10,\"digest\":\"aa\"}\n",
    )
    .unwrap();
    fs::write(
        settled_op.join("saved.json"),
        b"{\"writer\":\"history\",\"offset\":10,\"length\":10,\"digest\":\"bb\"}\n",
    )
    .unwrap();
    let open_proposal = f.root().join("journal/recovery/open-proposal-op");
    fs::create_dir_all(&open_proposal).unwrap();
    fs::write(
        open_proposal.join("intent.json"),
        b"{\"writer_id\":\"history\",\"proposal\":true}\n",
    )
    .unwrap();
    fs::write(
        open_proposal.join("begin.json"),
        b"{\"writer\":\"history\",\"offset\":20,\"length\":10,\"digest\":\"cc\"}\n",
    )
    .unwrap();

    // Compacting "native" succeeds while "history" is pinned and untouched.
    assert!(f.store("native").preview_compaction().is_ok());

    // Compacting "history" itself is refused as PinnedByRecovery.
    assert_eq!(
        f.store("history").preview_compaction().unwrap_err(),
        Error::CompactionRefused(CompactionRefusal::PinnedByRecovery)
    );

    // Pinning "native" in recovery refuses compaction of "native".
    let native_pin = f.root().join("journal/recovery/old-mcp-capture");
    fs::create_dir_all(&native_pin).unwrap();
    fs::write(
        native_pin.join("imported.json"),
        b"{\"proof\":{\"writer\":\"native\",\"offset\":0,\"length\":10,\"digest\":\"dd\"}}\n",
    )
    .unwrap();
    assert_eq!(
        f.store("native").preview_compaction().unwrap_err(),
        Error::CompactionRefused(CompactionRefusal::PinnedByRecovery)
    );
    assert_eq!(
        f.store("native").apply_compaction().unwrap_err(),
        Error::CompactionRefused(CompactionRefusal::PinnedByRecovery)
    );
    fs::remove_dir_all(&native_pin).unwrap();

    // Unsettled/empty recovery directory with unknown owner refuses compaction.
    let unknown_recovery = f.root().join("journal/recovery/crashed-empty-dir");
    fs::create_dir_all(&unknown_recovery).unwrap();
    assert_eq!(
        f.store("native").preview_compaction().unwrap_err(),
        Error::CompactionRefused(CompactionRefusal::UnsettledRecovery)
    );
    fs::remove_dir_all(&unknown_recovery).unwrap();

    // Interrupted compaction leaving `.native.jsonl.compact-stage` leaves live journal intact and
    // refuses apply until inspected.
    let stage = f.root().join("journal/.native.jsonl.compact-stage");
    fs::write(&stage, b"partial stage").unwrap();
    assert_eq!(
        f.store("native").apply_compaction().unwrap_err(),
        Error::CompactionRefused(CompactionRefusal::StageExists)
    );
    // Live journal still works for reconciliation despite leftover stage file.
    assert!(f.scan("native", true).complete);
    fs::remove_file(&stage).unwrap();

    // Non-reconcile operation receipt in a writer stream refuses compaction.
    let seed = f.root().join("seed.txt");
    fs::write(&seed, b"import payload").unwrap();
    let seed_file = File::open(&seed).unwrap();
    f.store("capture-import")
        .import_copy(
            "op-cap-1",
            &seed_file,
            "sources/note.md",
            &f.preflight(64 * M),
        )
        .unwrap();
    // Both recovery pin AND operation receipts protect capture-import.
    assert_eq!(
        f.store("capture-import").preview_compaction().unwrap_err(),
        Error::CompactionRefused(CompactionRefusal::PinnedByRecovery)
    );

    // Partial checkpoint after last complete checkpoint refuses compaction as IncompleteTail.
    let partial = f
        .store("native")
        .reconcile_local(
            &f.mount(),
            ReconcileOptions {
                verify_bytes: false,
                schedule: Schedule::Manual,
            },
            &Preflight {
                holding: &f.holding,
                budget: Budget {
                    max_files: 1,
                    max_bytes: 64 * M,
                    max_millis: 60_000,
                    max_memory_bytes: 32 * M,
                },
            },
        )
        .unwrap();
    assert!(!partial.complete);
    assert_eq!(
        f.store("native").preview_compaction().unwrap_err(),
        Error::CompactionRefused(CompactionRefusal::IncompleteTail)
    );
}

/// Normal replay enforces the 64 MiB cap (even under u64::MAX budget) with exact byte size and
/// compaction instructions; `omni journal-compact` streams above 64 MiB and unblocks reconciliation.
#[test]
fn replay_cap_64_mib_refuses_reconcile_with_exact_size_and_compaction_works_above_cap() {
    let f = Fixture::new();
    fs::write(f.root().join("pages/only.md"), "small file\n").unwrap();
    f.scan("native", true);

    // Synthesize a valid >64 MiB native.jsonl by repeating valid observation + checkpoint pairs.
    let journal_path = f.journal_path("native");
    let initial_lines: Vec<String> = fs::read_to_string(&journal_path)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(initial_lines.len(), 2);
    let mut obs_template: serde_json::Value = serde_json::from_str(&initial_lines[0]).unwrap();
    let mut cp_template: serde_json::Value = serde_json::from_str(&initial_lines[1]).unwrap();
    let target_bytes = MAX_JOURNAL_REPLAY_BYTES + 1024 * 1024; // 65 MiB

    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(&journal_path)
        .unwrap();
    let mut seq = 2u64;
    let mut written = fs::metadata(&journal_path).unwrap().len();
    let mut buf = Vec::with_capacity(256 * 1024);
    while written < target_bytes {
        seq += 1;
        obs_template["sequence"] = serde_json::Value::String(seq.to_string());
        obs_template["observation_id"] = serde_json::Value::String(format!(
            "{:x}",
            Sha256::digest(format!("6:native:{seq}").as_bytes())
        ));
        let line1 = serde_json::to_vec(&obs_template).unwrap();
        buf.extend_from_slice(&line1);
        buf.push(b'\n');
        written += (line1.len() + 1) as u64;

        seq += 1;
        cp_template["sequence"] = serde_json::Value::String(seq.to_string());
        cp_template["observation_id"] = serde_json::Value::String(format!(
            "{:x}",
            Sha256::digest(format!("6:native:{seq}").as_bytes())
        ));
        let line2 = serde_json::to_vec(&cp_template).unwrap();
        buf.extend_from_slice(&line2);
        buf.push(b'\n');
        written += (line2.len() + 1) as u64;

        if buf.len() >= 256 * 1024 {
            file.write_all(&buf).unwrap();
            buf.clear();
        }
    }
    if !buf.is_empty() {
        file.write_all(&buf).unwrap();
    }
    file.sync_all().unwrap();
    drop(file);

    let exact_bytes = fs::metadata(&journal_path).unwrap().len();
    assert!(exact_bytes > MAX_JOURNAL_REPLAY_BYTES);

    // Reconcile refuses even with u64::MAX budget and reports exact bytes + 64 MiB + commands.
    let err = match f.store("native").reconcile_local(
        &f.mount(),
        ReconcileOptions {
            verify_bytes: true,
            schedule: Schedule::Manual,
        },
        &f.preflight(u64::MAX),
    ) {
        Err(e) => e,
        Ok(_) => panic!("reconcile_local must refuse >64 MiB journal"),
    };
    assert_eq!(
        err,
        Error::JournalTooLarge {
            bytes: exact_bytes,
            limit: MAX_JOURNAL_REPLAY_BYTES,
        }
    );
    let msg = err.to_string();
    assert!(msg.contains(&exact_bytes.to_string()), "{msg}");
    assert!(msg.contains("64 MiB"), "{msg}");
    assert!(msg.contains("omni journal-compact"), "{msg}");
    assert!(msg.contains("omni journal-compact --apply"), "{msg}");

    // check_journal_replay_limit also fails fast with exact bytes.
    assert_eq!(
        check_journal_replay_limit(f.root()).unwrap_err(),
        Error::JournalTooLarge {
            bytes: exact_bytes,
            limit: MAX_JOURNAL_REPLAY_BYTES,
        }
    );

    // Compaction streams outside the 64 MiB cap and shrinks back to 2 lines (~1 KB).
    let applied = f.store("native").apply_compaction().unwrap();
    assert!(applied.applied);
    assert_eq!(applied.bytes_before, exact_bytes);
    assert_eq!(applied.kept_live_sources, 1);
    assert_eq!(applied.kept_checkpoints, 1);
    assert_eq!(applied.lines_after, 2);
    assert!(applied.bytes_after < 4096);

    // Reconciliation succeeds immediately after compaction and adds 0 bytes.
    let post_bytes = fs::metadata(&journal_path).unwrap().len();
    assert!(f.scan("native", true).complete);
    assert_eq!(fs::metadata(&journal_path).unwrap().len(), post_bytes);
}
