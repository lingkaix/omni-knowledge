//! Explicit, recovery-safe streaming compaction and atomic undo for source-tracking journals.
use crate::{
    ChangeKind, Checkpoint, Error, EventCursor, Observation, Store, WritePolicy, component,
    journal::{
        CompactPayload, ParsedLine, encode_compact_line, parse_and_validate_line,
        validate_file_tail,
    },
    native,
};
use fs2::FileExt;
use knowledge_core::backend::BackendIdentity;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Write},
    os::unix::fs::MetadataExt,
};

/// Maximum size of a single JSON control file read while inspecting `journal/recovery/*`.
const MAX_RECOVERY_JSON_BYTES: u64 = 1024 * 1024;
/// Maximum size of a single JSONL line during compaction streaming.
const MAX_COMPACT_LINE_BYTES: usize = 4 * 1024 * 1024;

/// Fixed refusal classification for `omni journal-compact` without disclosing paths or content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionRefusal {
    /// A recovery proof in `journal/recovery/*` pins byte offsets in this writer's journal.
    PinnedByRecovery,
    /// An unsettled, unreadable, or non-directory entry exists in `journal/recovery/*`.
    UnsettledRecovery,
    /// The target journal contains non-reconcile operation receipts that must remain untouched.
    OperationReceiptsPresent,
    /// The target journal has no complete checkpoint to compact.
    NoCompleteCheckpoint,
    /// The target journal has observations or a partial checkpoint after its last complete checkpoint.
    IncompleteTail,
    /// The target `journal/<writer>.jsonl.orig-<bytes>B` backup already exists.
    BackupExists,
    /// A leftover `.<writer>.jsonl.compact-stage` file exists from an interrupted compaction.
    StageExists,
    /// Multiple kept `.orig-*B` backups exist for this writer, making undo ambiguous.
    AmbiguousBackup,
}

impl std::fmt::Display for CompactionRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PinnedByRecovery => f.write_str(
                "compaction refused: this journal writer is referenced by a recovery proof in journal/recovery",
            ),
            Self::UnsettledRecovery => f.write_str(
                "compaction refused: an unsettled or unreadable recovery directory exists in journal/recovery",
            ),
            Self::OperationReceiptsPresent => f.write_str(
                "compaction refused: journal contains non-reconcile operation receipts that cannot be dropped",
            ),
            Self::NoCompleteCheckpoint => {
                f.write_str("compaction refused: journal has no complete checkpoint to compact")
            }
            Self::IncompleteTail => f.write_str(
                "compaction refused: journal has observations or a partial checkpoint after its last complete checkpoint",
            ),
            Self::BackupExists => f.write_str(
                "compaction refused: kept original backup already exists; remove it or run `omni journal-compact --undo` first",
            ),
            Self::StageExists => f.write_str(
                "compaction refused: leftover compact stage file exists; inspect and remove it before retrying",
            ),
            Self::AmbiguousBackup => f.write_str(
                "undo refused: multiple kept original backups exist for this writer",
            ),
        }
    }
}

/// Exact preview or completed compaction report naming every kept and dropped record bucket.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompactionReport {
    /// Compacted writer stream name (e.g. `"native"`).
    pub writer: String,
    /// True only when `--apply` atomically replaced the live journal.
    pub applied: bool,
    /// Exact byte size of `journal/<writer>.jsonl` before compaction.
    pub bytes_before: u64,
    /// Exact byte size of the compacted journal stream.
    pub bytes_after: u64,
    /// Exact line count of `journal/<writer>.jsonl` before compaction.
    pub lines_before: u64,
    /// Exact line count of the compacted journal stream.
    pub lines_after: u64,
    /// Retained live source observations (including `Renamed` and `Pending`).
    pub kept_live_sources: u64,
    /// Retained unrevived `Deleted` tombstones.
    pub kept_tombstones: u64,
    /// Retained complete checkpoints (one per `(root.1, backend)` partition).
    pub kept_checkpoints: u64,
    /// Retained valid post-inventory native event cursors.
    pub kept_event_cursors: u64,
    /// Dropped superseded source observations.
    pub dropped_observations: u64,
    /// Dropped superseded or partial checkpoints.
    pub dropped_checkpoints: u64,
    /// Dropped superseded native event cursors.
    pub dropped_event_cursors: u64,
    /// Dropped unreferenced reconcile headers (`reconcile_started` / `reconcile_unavailable`).
    pub dropped_operation_headers: u64,
    /// Relative path where `--apply` retains the original journal (`journal/<writer>.jsonl.orig-<bytes>B`).
    pub backup_name: String,
}

/// Exact result of atomically restoring a kept original journal via `--undo`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UndoReport {
    /// Restored writer stream name.
    pub writer: String,
    /// Relative path of the kept original backup that was swapped back in.
    pub restored_from: String,
    /// Exact byte size of the restored original journal.
    pub restored_bytes: u64,
    /// Byte size of the displaced compacted journal removed after atomic restore.
    pub displaced_compacted_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PartitionKey {
    root_ino: u64,
    backend_key: String,
}

struct PartitionFold {
    by_source: HashMap<String, (u64, Observation)>,
    path_owner: HashMap<String, String>,
    latest_complete_checkpoint: Option<Checkpoint>,
    latest_event_cursor: Option<EventCursor>,
    has_trailing_uncheckpointed: bool,
}

impl PartitionFold {
    fn new() -> Self {
        Self {
            by_source: HashMap::new(),
            path_owner: HashMap::new(),
            latest_complete_checkpoint: None,
            latest_event_cursor: None,
            has_trailing_uncheckpointed: false,
        }
    }

    fn apply_observation(&mut self, seq: u64, obs: Observation) {
        self.has_trailing_uncheckpointed = true;
        let path = obs.stat.path.as_str().to_owned();
        if let Some((_, existing)) = self.by_source.get(&obs.source_id) {
            let old_path = existing.stat.path.as_str().to_owned();
            if old_path != path
                && self.path_owner.get(&old_path).map(String::as_str)
                    == Some(obs.source_id.as_str())
            {
                self.path_owner.remove(&old_path);
            }
        }
        if obs.change == ChangeKind::Deleted {
            let overwritten_by_live = self.path_owner.get(&path).is_some_and(|owner| {
                owner != &obs.source_id
                    && self
                        .by_source
                        .get(owner)
                        .is_some_and(|(_, o)| o.change != ChangeKind::Deleted)
            });
            if overwritten_by_live {
                self.by_source.remove(&obs.source_id);
            } else {
                if let Some(prev) = self.path_owner.insert(path, obs.source_id.clone())
                    && prev != obs.source_id
                {
                    self.by_source.remove(&prev);
                }
                self.by_source.insert(obs.source_id.clone(), (seq, obs));
            }
        } else {
            if let Some(prev) = self.path_owner.insert(path, obs.source_id.clone())
                && prev != obs.source_id
            {
                self.by_source.remove(&prev);
            }
            self.by_source.insert(obs.source_id.clone(), (seq, obs));
        }
    }

    fn apply_checkpoint(&mut self, cp: Checkpoint) {
        if cp.complete {
            self.latest_complete_checkpoint = Some(cp);
            self.has_trailing_uncheckpointed = false;
        } else {
            self.has_trailing_uncheckpointed = true;
        }
    }

    fn apply_event_cursor(&mut self, cursor: EventCursor) {
        if self
            .latest_complete_checkpoint
            .as_ref()
            .is_some_and(|cp| cp.scan == cursor.scan)
        {
            self.latest_event_cursor = Some(cursor);
        }
    }
}

/// Normalized folded state independent of `scan` UUIDs and record timestamps, used to prove
/// exact pre/post-compaction equivalence before atomic swap.
#[derive(Debug, PartialEq, Eq)]
struct NormalizedState {
    partitions: BTreeMap<PartitionKey, NormalizedPartition>,
}

#[derive(Debug, PartialEq, Eq)]
struct NormalizedPartition {
    sources: BTreeMap<String, NormalizedObservation>,
    checkpoint: NormalizedCheckpoint,
    event_cursor: Option<NormalizedEventCursor>,
}

#[derive(Debug, PartialEq, Eq)]
struct NormalizedObservation {
    format_version: u32,
    root: (u64, u64),
    source_id: String,
    identity_ambiguous: bool,
    stat: knowledge_core::backend::StatSnapshot,
    version: Option<knowledge_core::backend::ExpectedVersion>,
    verification: crate::Verification,
    change: ChangeKind,
    availability: knowledge_core::backend::Availability,
}

#[derive(Debug, PartialEq, Eq)]
struct NormalizedCheckpoint {
    format_version: u32,
    root: (u64, u64),
    backend: BackendIdentity,
    read_scope: String,
    complete: bool,
    schedule: crate::Schedule,
}

#[derive(Debug, PartialEq, Eq)]
struct NormalizedEventCursor {
    root: (u64, u64),
    backend: BackendIdentity,
    read_scope: String,
    volume: [u8; 16],
    event_id: u64,
}

struct StreamFold {
    bytes: u64,
    lines: u64,
    total_observations: u64,
    total_checkpoints: u64,
    total_event_cursors: u64,
    total_operation_headers: u64,
    partitions: BTreeMap<PartitionKey, PartitionFold>,
}

impl StreamFold {
    fn normalized(&self) -> Result<NormalizedState, Error> {
        let mut partitions = BTreeMap::new();
        for (key, part) in &self.partitions {
            let Some(cp) = &part.latest_complete_checkpoint else {
                return Err(Error::CompactionRefused(
                    CompactionRefusal::NoCompleteCheckpoint,
                ));
            };
            if part.has_trailing_uncheckpointed {
                return Err(Error::CompactionRefused(CompactionRefusal::IncompleteTail));
            }
            let mut sources = BTreeMap::new();
            for (source_id, (_, obs)) in &part.by_source {
                sources.insert(
                    source_id.clone(),
                    NormalizedObservation {
                        format_version: obs.format_version,
                        root: obs.root,
                        source_id: obs.source_id.clone(),
                        identity_ambiguous: obs.identity_ambiguous,
                        stat: obs.stat.clone(),
                        version: obs.version.clone(),
                        verification: obs.verification,
                        change: obs.change,
                        availability: obs.availability,
                    },
                );
            }
            let event_cursor = part
                .latest_event_cursor
                .as_ref()
                .filter(|c| c.scan == cp.scan)
                .map(|c| NormalizedEventCursor {
                    root: c.root,
                    backend: c.backend.clone(),
                    read_scope: c.read_scope.clone(),
                    volume: c.volume,
                    event_id: c.event_id,
                });
            partitions.insert(
                key.clone(),
                NormalizedPartition {
                    sources,
                    checkpoint: NormalizedCheckpoint {
                        format_version: cp.format_version,
                        root: cp.root,
                        backend: cp.backend.clone(),
                        read_scope: cp.read_scope.clone(),
                        complete: cp.complete,
                        schedule: cp.schedule,
                    },
                    event_cursor,
                },
            );
        }
        if partitions.is_empty() {
            return Err(Error::CompactionRefused(
                CompactionRefusal::NoCompleteCheckpoint,
            ));
        }
        Ok(NormalizedState { partitions })
    }
}

/// Inspect every entry under `journal/recovery/*` and refuse compaction if any recovery proof
/// references `target_writer` or any recovery directory is unsettled/unreadable without an owner.
fn check_recovery_pins(recovery_dir: &File, target_writer: &str) -> Result<(), Error> {
    let fd = rustix::fs::openat(
        recovery_dir,
        ".",
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| Error::Io)?;
    for entry in rustix::fs::Dir::read_from(fd).map_err(|_| Error::Io)? {
        let entry = entry.map_err(|_| Error::Io)?;
        let name = entry.file_name().to_str().map_err(|_| Error::Recovery)?;
        if name == "." || name == ".." {
            continue;
        }
        let op_dir = match native::directory(recovery_dir, name) {
            Ok(dir) => dir,
            Err(_) => {
                return Err(Error::CompactionRefused(
                    CompactionRefusal::UnsettledRecovery,
                ));
            }
        };
        let op_fd = rustix::fs::openat(
            &op_dir,
            ".",
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|_| Error::Io)?;
        let mut found_any_writer = false;
        for child in rustix::fs::Dir::read_from(op_fd).map_err(|_| Error::Io)? {
            let child = child.map_err(|_| Error::Io)?;
            let child_name = child.file_name().to_str().map_err(|_| Error::Recovery)?;
            if child_name == "." || child_name == ".." {
                continue;
            }
            let is_json = child_name.ends_with(".json")
                || (child_name.starts_with('.') && child_name.contains(".json"));
            if !is_json {
                continue;
            }
            let Some(file) = native::regular(&op_dir, child_name)? else {
                return Err(Error::CompactionRefused(
                    CompactionRefusal::UnsettledRecovery,
                ));
            };
            let len = file.metadata().map_err(|_| Error::Io)?.len();
            if len > MAX_RECOVERY_JSON_BYTES {
                return Err(Error::CompactionRefused(
                    CompactionRefusal::UnsettledRecovery,
                ));
            }
            let mut buf = Vec::new();
            file.take(MAX_RECOVERY_JSON_BYTES + 1)
                .read_to_end(&mut buf)
                .map_err(|_| Error::Io)?;
            let value: serde_json::Value = serde_json::from_slice(&buf)
                .map_err(|_| Error::CompactionRefused(CompactionRefusal::UnsettledRecovery))?;
            for candidate in [
                value.get("writer").and_then(|v| v.as_str()),
                value.get("writer_id").and_then(|v| v.as_str()),
                value
                    .get("proof")
                    .and_then(|p| p.get("writer"))
                    .and_then(|v| v.as_str()),
            ]
            .into_iter()
            .flatten()
            {
                found_any_writer = true;
                if candidate == target_writer {
                    return Err(Error::CompactionRefused(
                        CompactionRefusal::PinnedByRecovery,
                    ));
                }
            }
        }
        if !found_any_writer {
            return Err(Error::CompactionRefused(
                CompactionRefusal::UnsettledRecovery,
            ));
        }
    }
    Ok(())
}

/// Stream one `journal/<writer>.jsonl` file line-by-line outside the 64 MiB replay cap and fold it.
fn fold_stream(file: File, writer: &str) -> Result<StreamFold, Error> {
    let bytes = file.metadata().map_err(|_| Error::Io)?.len();
    let mut reader = BufReader::with_capacity(256 * 1024, file);
    let mut buf = Vec::with_capacity(4096);
    let mut seq = 0u64;
    let mut read_bytes = 0u64;
    let mut total_observations = 0u64;
    let mut total_checkpoints = 0u64;
    let mut total_event_cursors = 0u64;
    let mut total_operation_headers = 0u64;
    let mut partitions: BTreeMap<PartitionKey, PartitionFold> = BTreeMap::new();
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).map_err(|_| Error::Io)?;
        if n == 0 {
            break;
        }
        if n > MAX_COMPACT_LINE_BYTES {
            return Err(Error::Budget);
        }
        read_bytes = read_bytes.checked_add(n as u64).ok_or(Error::Budget)?;
        seq = seq.checked_add(1).ok_or(Error::Budget)?;
        match parse_and_validate_line(writer, seq, &buf)? {
            ParsedLine::Observation(obs) => {
                total_observations += 1;
                let key = PartitionKey {
                    root_ino: obs.root.1,
                    backend_key: serde_json::to_string(&obs.stat.backend)
                        .map_err(|_| Error::Invalid)?,
                };
                partitions
                    .entry(key)
                    .or_insert_with(PartitionFold::new)
                    .apply_observation(seq, *obs);
            }
            ParsedLine::Checkpoint(cp) => {
                total_checkpoints += 1;
                let key = PartitionKey {
                    root_ino: cp.root.1,
                    backend_key: serde_json::to_string(&cp.backend).map_err(|_| Error::Invalid)?,
                };
                partitions
                    .entry(key)
                    .or_insert_with(PartitionFold::new)
                    .apply_checkpoint(cp);
            }
            ParsedLine::EventCursor(cursor) => {
                total_event_cursors += 1;
                let key = PartitionKey {
                    root_ino: cursor.root.1,
                    backend_key: serde_json::to_string(&cursor.backend)
                        .map_err(|_| Error::Invalid)?,
                };
                partitions
                    .entry(key)
                    .or_insert_with(PartitionFold::new)
                    .apply_event_cursor(cursor);
            }
            ParsedLine::ReconcileHeader => {
                total_operation_headers += 1;
            }
            ParsedLine::OperationReceipt => {
                return Err(Error::CompactionRefused(
                    CompactionRefusal::OperationReceiptsPresent,
                ));
            }
        }
    }
    if read_bytes != bytes {
        return Err(Error::Recovery);
    }
    Ok(StreamFold {
        bytes,
        lines: seq,
        total_observations,
        total_checkpoints,
        total_event_cursors,
        total_operation_headers,
        partitions,
    })
}

struct EmitStats {
    bytes_after: u64,
    lines_after: u64,
    kept_live_sources: u64,
    kept_tombstones: u64,
    kept_checkpoints: u64,
    kept_event_cursors: u64,
}

/// Emit the compacted stream for `fold` into any `Write` sink (counting sink for preview, staged file for apply).
fn emit_compacted<W: Write>(
    fold: &StreamFold,
    writer: &str,
    observed_at: &str,
    mut out: W,
) -> Result<EmitStats, Error> {
    let mut seq = 0u64;
    let mut bytes_after = 0u64;
    let mut kept_live_sources = 0u64;
    let mut kept_tombstones = 0u64;
    let mut kept_checkpoints = 0u64;
    let mut kept_event_cursors = 0u64;

    for part in fold.partitions.values() {
        let Some(cp) = &part.latest_complete_checkpoint else {
            return Err(Error::CompactionRefused(
                CompactionRefusal::NoCompleteCheckpoint,
            ));
        };
        if part.has_trailing_uncheckpointed {
            return Err(Error::CompactionRefused(CompactionRefusal::IncompleteTail));
        }
        let compact_scan = uuid::Uuid::new_v4().to_string();
        let mut retained: Vec<(u64, &Observation)> =
            part.by_source.values().map(|(s, o)| (*s, o)).collect();
        retained.sort_by_key(|(s, _)| *s);
        for (_, obs) in retained {
            let mut stamped = obs.clone();
            stamped.scan = compact_scan.clone();
            seq = seq.checked_add(1).ok_or(Error::Budget)?;
            let line = encode_compact_line(
                writer,
                seq,
                observed_at,
                CompactPayload::Observation(&stamped),
            )?;
            out.write_all(&line).map_err(|_| Error::Io)?;
            bytes_after = bytes_after
                .checked_add(line.len() as u64)
                .ok_or(Error::Budget)?;
            if stamped.change == ChangeKind::Deleted {
                kept_tombstones += 1;
            } else {
                kept_live_sources += 1;
            }
        }
        let mut stamped_cp = cp.clone();
        stamped_cp.scan = compact_scan.clone();
        seq = seq.checked_add(1).ok_or(Error::Budget)?;
        let cp_line = encode_compact_line(
            writer,
            seq,
            observed_at,
            CompactPayload::Checkpoint(&stamped_cp),
        )?;
        out.write_all(&cp_line).map_err(|_| Error::Io)?;
        bytes_after = bytes_after
            .checked_add(cp_line.len() as u64)
            .ok_or(Error::Budget)?;
        kept_checkpoints += 1;

        if let Some(cursor) = &part.latest_event_cursor
            && cursor.scan == cp.scan
        {
            let mut stamped_cursor = cursor.clone();
            stamped_cursor.scan = compact_scan;
            seq = seq.checked_add(1).ok_or(Error::Budget)?;
            let cursor_line = encode_compact_line(
                writer,
                seq,
                observed_at,
                CompactPayload::EventCursor(&stamped_cursor),
            )?;
            out.write_all(&cursor_line).map_err(|_| Error::Io)?;
            bytes_after = bytes_after
                .checked_add(cursor_line.len() as u64)
                .ok_or(Error::Budget)?;
            kept_event_cursors += 1;
        }
    }
    out.flush().map_err(|_| Error::Io)?;
    Ok(EmitStats {
        bytes_after,
        lines_after: seq,
        kept_live_sources,
        kept_tombstones,
        kept_checkpoints,
        kept_event_cursors,
    })
}

fn build_report(
    writer: &str,
    applied: bool,
    fold: &StreamFold,
    stats: &EmitStats,
    backup_file_name: &str,
) -> Result<CompactionReport, Error> {
    let kept_obs = stats.kept_live_sources + stats.kept_tombstones;
    let dropped_observations = fold
        .total_observations
        .checked_sub(kept_obs)
        .ok_or(Error::Recovery)?;
    let dropped_checkpoints = fold
        .total_checkpoints
        .checked_sub(stats.kept_checkpoints)
        .ok_or(Error::Recovery)?;
    let dropped_event_cursors = fold
        .total_event_cursors
        .checked_sub(stats.kept_event_cursors)
        .ok_or(Error::Recovery)?;
    Ok(CompactionReport {
        writer: writer.to_owned(),
        applied,
        bytes_before: fold.bytes,
        bytes_after: stats.bytes_after,
        lines_before: fold.lines,
        lines_after: stats.lines_after,
        kept_live_sources: stats.kept_live_sources,
        kept_tombstones: stats.kept_tombstones,
        kept_checkpoints: stats.kept_checkpoints,
        kept_event_cursors: stats.kept_event_cursors,
        dropped_observations,
        dropped_checkpoints,
        dropped_event_cursors,
        dropped_operation_headers: fold.total_operation_headers,
        backup_name: format!("journal/{backup_file_name}"),
    })
}

fn find_single_backup(journal_dir: &File, writer: &str) -> Result<String, Error> {
    let prefix = format!("{writer}.jsonl.orig-");
    let fd = rustix::fs::openat(
        journal_dir,
        ".",
        rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::DIRECTORY | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map_err(|_| Error::Io)?;
    let mut matches = Vec::new();
    for entry in rustix::fs::Dir::read_from(fd).map_err(|_| Error::Io)? {
        let entry = entry.map_err(|_| Error::Io)?;
        let name = entry.file_name().to_str().map_err(|_| Error::Recovery)?;
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let Some(digits) = rest.strip_suffix('B') else {
            continue;
        };
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            matches.push(name.to_owned());
        }
    }
    match matches.len() {
        0 => Err(Error::Missing),
        1 => Ok(matches.pop().expect("single backup")),
        _ => Err(Error::CompactionRefused(CompactionRefusal::AmbiguousBackup)),
    }
}

impl<P: WritePolicy> Store<P> {
    /// Preview compaction of this store's writer stream without modifying any file on disk.
    /// Streams line-by-line outside the 64 MiB replay limit and inspects `journal/recovery/*` first.
    pub fn preview_compaction(&self) -> Result<CompactionReport, Error> {
        if !component(&self.writer) {
            return Err(Error::Invalid);
        }
        let _context = self.context()?;
        let lane = self.lock_existing_lane(FileExt::try_lock_shared)?;
        check_recovery_pins(&lane.recovery, &self.writer)?;
        let live_name = format!("{}.jsonl", self.writer);
        let file = native::regular(&lane.journal, &live_name)?.ok_or(Error::Missing)?;
        let fold = fold_stream(file, &self.writer)?;
        let _normalized = fold.normalized()?;
        let observed_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|_| Error::Io)?;
        let stats = emit_compacted(&fold, &self.writer, &observed_at, std::io::sink())?;
        let backup_file_name = format!("{}.jsonl.orig-{}B", self.writer, fold.bytes);
        build_report(&self.writer, false, &fold, &stats, &backup_file_name)
    }

    /// Explicitly compact this store's writer stream, verifying folded state equality on the staged
    /// file before atomically exchanging it with `<writer>.jsonl` and keeping the sized original.
    pub fn apply_compaction(&self) -> Result<CompactionReport, Error> {
        if !component(&self.writer) {
            return Err(Error::Invalid);
        }
        let context = self.gate()?;
        let lane = self.existing_lane()?;
        check_recovery_pins(&lane.recovery, &self.writer)?;
        let live_name = format!("{}.jsonl", self.writer);
        let stage_name = format!(".{}.jsonl.compact-stage", self.writer);
        if native::regular(&lane.journal, &stage_name)?.is_some() {
            return Err(Error::CompactionRefused(CompactionRefusal::StageExists));
        }
        let file = native::regular(&lane.journal, &live_name)?.ok_or(Error::Missing)?;
        let meta = file.metadata().map_err(|_| Error::Io)?;
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(Error::Context);
        }
        let fold = fold_stream(file, &self.writer)?;
        let before_state = fold.normalized()?;
        let backup_file_name = format!("{}.jsonl.orig-{}B", self.writer, fold.bytes);
        if native::regular(&lane.journal, &backup_file_name)?.is_some() {
            return Err(Error::CompactionRefused(CompactionRefusal::BackupExists));
        }
        let observed_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|_| Error::Io)?;
        let stage_file = native::create_file(&lane.journal, &stage_name)?;
        let stats = {
            let mut buffered = BufWriter::with_capacity(64 * 1024, stage_file);
            let stats = emit_compacted(&fold, &self.writer, &observed_at, &mut buffered)?;
            let inner = buffered.into_inner().map_err(|_| Error::Io)?;
            inner.sync_all().map_err(|_| Error::Io)?;
            stats
        };
        lane.journal.sync_all().map_err(|_| Error::Io)?;

        // Replay the staged file from disk and prove exact folded state equality before touching the live journal.
        let verify_file = native::regular(&lane.journal, &stage_name)?.ok_or(Error::Recovery)?;
        let after_fold = fold_stream(verify_file, &self.writer)?;
        let after_state = after_fold.normalized()?;
        if after_state != before_state
            || after_fold.bytes != stats.bytes_after
            || after_fold.lines != stats.lines_after
        {
            return Err(Error::Recovery);
        }

        self.live(&context)?;
        // Atomic exchange keeps `nlink == 1` and non-absent at every instant.
        native::exchange(&lane.journal, &stage_name, &live_name)?;
        // Retain the displaced original under its sized `.orig-<bytes>B` name without clobbering.
        native::displace(&lane.journal, &stage_name, &lane.journal, &backup_file_name)?;
        build_report(&self.writer, true, &fold, &stats, &backup_file_name)
    }

    /// Atomically swap the kept `journal/<writer>.jsonl.orig-<bytes>B` backup back into `<writer>.jsonl`.
    pub fn undo_compaction(&self) -> Result<UndoReport, Error> {
        if !component(&self.writer) {
            return Err(Error::Invalid);
        }
        let context = self.gate()?;
        let lane = self.existing_lane()?;
        check_recovery_pins(&lane.recovery, &self.writer)?;
        let live_name = format!("{}.jsonl", self.writer);
        let backup_file_name = find_single_backup(&lane.journal, &self.writer)?;
        let mut backup =
            native::regular(&lane.journal, &backup_file_name)?.ok_or(Error::Missing)?;
        let backup_meta = backup.metadata().map_err(|_| Error::Io)?;
        if !backup_meta.is_file()
            || backup_meta.nlink() != 1
            || backup_meta.uid() != rustix::process::geteuid().as_raw()
        {
            return Err(Error::Context);
        }
        validate_file_tail(&mut backup, &self.writer, MAX_COMPACT_LINE_BYTES as u64)?;
        let restored_bytes = backup_meta.len();
        let live = native::regular(&lane.journal, &live_name)?.ok_or(Error::Missing)?;
        let displaced_compacted_bytes = live.metadata().map_err(|_| Error::Io)?.len();
        drop(backup);
        drop(live);

        self.live(&context)?;
        native::exchange(&lane.journal, &backup_file_name, &live_name)?;
        // Original is now durably restored at `<writer>.jsonl`; remove the displaced compacted file.
        native::unlink_file(&lane.journal, &backup_file_name)?;
        Ok(UndoReport {
            writer: self.writer.clone(),
            restored_from: format!("journal/{backup_file_name}"),
            restored_bytes,
            displaced_compacted_bytes,
        })
    }
}
