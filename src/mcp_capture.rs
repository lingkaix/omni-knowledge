//! Capture through the local owner's terminal and the existing confined Storage writer.

use crate::mcp_native::{NativeQueryHost, holding};
use knowledge_core::{
    backend::Budget,
    data::RelativePath as StoragePath,
    jobs::Reservation,
    manifest::{ManifestDocument, ManifestLimits, TextRoot},
};
use knowledge_local::{
    CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, ReadDecision,
};
use knowledge_storage::{
    Observation, Preflight, ReconcileOptions, Schedule, Store, WriteContext, WritePolicy,
};
use omni_service::{ErrorCode, Id, RelativePath, authority::Permit};
use rustix::{
    event::{self, PollFd, PollFlags, Timespec},
    fs::{self, Mode, OFlags},
    process::getpgrp,
    termios::{QueueSelector, tcflush, tcgetpgrp},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::{IsTerminal, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};
use uuid::Uuid;

const MAX_SUMMARY_BYTES: usize = 16 * 1024;
const CAPTURE_BUDGET: Budget = Budget {
    max_files: 1000,
    max_bytes: 64 * 1024 * 1024,
    max_millis: 120_000,
    max_memory_bytes: 8 * 1024 * 1024,
};

/// Untrusted summary data. No path, consent field, or publication operation enters this request.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Capture {
    library_id: Id,
    title: String,
    content: String,
}

/// The local effect held after confirmation of the exact presented summary and destination.
struct ApprovedCapture<'a> {
    request: Capture,
    relative: RelativePath,
    stage_id: String,
    root: File,
    display_root: &'a Path,
    text_root: &'static str,
    permit: Permit,
}

/// Typed capture failure. Indeterminate operations can carry a visible Storage inspection ID.
pub(crate) struct CaptureError {
    /// Classification for the MCP domain error.
    pub code: ErrorCode,
    /// Existing operation identity when Storage inspection may be needed.
    pub operation: Option<(Id, Box<Permit>)>,
}

impl From<ErrorCode> for CaptureError {
    /// Converts a refusal that has no visible operation identity to recover.
    fn from(code: ErrorCode) -> Self {
        Self {
            code,
            operation: None,
        }
    }
}

/// Requests the real native owner's decision and installs only that confirmed capture.
/// Veto, no controlling terminal, and an unselected library have no storage effects.
pub(crate) fn register(
    host: &NativeQueryHost,
    request: Capture,
) -> Result<(Value, Permit), CaptureError> {
    if request.content.trim().is_empty()
        || request.content.len() > MAX_SUMMARY_BYTES
        || request.title.trim().is_empty()
        || request.title.len() > 256
        || request.title.chars().any(char::is_control)
        || request
            .content
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\t'))
    {
        return Err(ErrorCode::InvalidRequest.into());
    }
    let (kb, permit) = host.stdio_scope(Some(&request.library_id))?;
    let stage_id = Uuid::new_v4().to_string();
    let relative =
        RelativePath::new(format!("raw/capture-{stage_id}.md")).map_err(|_| ErrorCode::Internal)?;
    // Excluded destinations cannot produce a prompt that discloses them.
    permit.check_path(&request.library_id, &relative)?;
    permit.check_path(
        &request.library_id,
        &RelativePath::new("sources").map_err(|_| ErrorCode::Internal)?,
    )?;
    let root = permit.with_root(&request.library_id, |root| {
        root.try_clone().map_err(|_| ErrorCode::NotExposed)
    })?;
    let text_root = selected_layout(&root, &request.library_id)?;
    confirm(&kb.root, &relative, &request).map_err(|_| ErrorCode::ConfirmationRequired)?;
    let delivery = permit.clone();
    let operation_id = Id::new(stage_id.clone()).map_err(|_| ErrorCode::Internal)?;
    let receipt = ApprovedCapture {
        request,
        relative,
        stage_id,
        root,
        display_root: &kb.root,
        text_root,
        permit,
    }
    .install()
    .map_err(|code| CaptureError {
        code,
        operation: (code == ErrorCode::Indeterminate && delivery.check().is_ok())
            .then(|| (operation_id, Box::new(delivery.clone()))),
    })?;
    Ok((receipt, delivery))
}

/// Qualifies the selected root's actual manifest layout without using it as a write grant.
fn selected_layout(root: &File, library: &Id) -> Result<&'static str, ErrorCode> {
    const MAX_MANIFEST_BYTES: usize = 64 * 1024;
    let file = fs::openat(
        root,
        crate::CONFIG_FILE,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(|_| ErrorCode::NotExposed)?;
    if !file.metadata().is_ok_and(|info| info.is_file()) {
        return Err(ErrorCode::NotExposed);
    }
    let mut bytes = Vec::new();
    file.take((MAX_MANIFEST_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ErrorCode::Changed)?;
    let document = ManifestDocument::decode(
        &bytes,
        ManifestLimits {
            max_bytes: MAX_MANIFEST_BYTES,
        },
    )
    .map_err(|_| ErrorCode::Changed)?;
    let metadata = document
        .metadata()
        .filter(|metadata| metadata.library_id == library.as_str())
        .ok_or(ErrorCode::NotExposed)?;
    Ok(match metadata.text_root {
        TextRoot::Pages => "pages",
        TextRoot::Wiki => "wiki",
    })
}

/// Displays one complete intent to the foreground owner of the controlling terminal.
/// Pending terminal input and protocol stdin are never accepted as this response.
fn confirm(root: &Path, path: &RelativePath, request: &Capture) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};

    let refusal = || {
        Error::new(
            ErrorKind::PermissionDenied,
            "local capture confirmation required",
        )
    };
    if std::io::stdin().is_terminal() || std::io::stdout().is_terminal() {
        return Err(refusal());
    }
    let mut tty = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags((OFlags::NONBLOCK | OFlags::CLOEXEC).bits() as i32)
        .open("/dev/tty")?;
    if tcgetpgrp(&tty)? != getpgrp() {
        return Err(refusal());
    }
    tcflush(&tty, QueueSelector::IFlush)?;
    writeln!(
        tty,
        "\nRegister a raw summary in {:?} as {}.",
        root,
        path.as_str()
    )?;
    writeln!(tty, "A matching source pointer will be created.")?;
    writeln!(tty, "Title: {:?}", request.title)?;
    for line in request.content.split('\n') {
        writeln!(tty, "> {}", line.escape_debug())?;
    }
    let challenge = Uuid::new_v4().simple().to_string();
    let answer = format!("yes {}", &challenge[..8]);
    tcflush(&tty, QueueSelector::IFlush)?;
    write!(tty, "Type {answer} to register: ")?;
    tty.flush()?;
    let mut poll = [PollFd::new(&tty, PollFlags::IN)];
    let timeout = Timespec {
        tv_sec: 120,
        tv_nsec: 0,
    };
    if event::poll(&mut poll, Some(&timeout))? == 0 || !poll[0].revents().contains(PollFlags::IN) {
        return Err(refusal());
    }
    let mut response = [0; 32];
    let count = tty.read(&mut response)?;
    if &response[..count] == format!("{answer}\n").as_bytes() && tcgetpgrp(&tty)? == getpgrp() {
        Ok(())
    } else {
        Err(refusal())
    }
}

/// Live Storage and LocalMount policy for one confirmed effect, backed by the original read permit.
/// Only the private caller can name the generated raw destination and corresponding source pointer.
#[derive(Clone)]
struct CapturePolicy {
    permit: Permit,
    raw_path: RelativePath,
    write: WriteContext,
    read: CurrentAdmission,
}

impl WritePolicy for CapturePolicy {
    /// Rechecks the same native root and exclusions before every controlled storage effect.
    fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
        let library = Id::new(self.write.library_id.clone())
            .map_err(|_| knowledge_storage::Error::Context)?;
        self.permit
            .check_path(&library, &self.raw_path)
            .map_err(|_| knowledge_storage::Error::Context)?;
        Ok(self.write.clone())
    }
}

impl LocalReadPolicy for CapturePolicy {
    /// Supplies source admission from the same live selection, never from untrusted capture metadata.
    fn decide(&self) -> ReadDecision {
        if self.permit.check().is_ok() {
            ReadDecision::Admit(self.read.clone())
        } else {
            ReadDecision::Deny
        }
    }
}

struct CaptureBindings {
    import_store: Store<CapturePolicy>,
    tracking_store: Store<CapturePolicy>,
    mount: LocalMount<CapturePolicy>,
}

impl ApprovedCapture<'_> {
    /// Binds Storage and M1 to clones of the original selected directory for one native approval.
    /// Import receipts use `"capture-import"` so recovery proofs never pin `"native"`.
    fn open(&self) -> Result<CaptureBindings, ErrorCode> {
        let id = &self.request.library_id;
        let policy = self
            .permit
            .with_selected_context(id, |_, actual, revision| {
                let exclusions: Vec<_> = actual
                    .excluded_paths
                    .iter()
                    .map(|path| path.as_str().to_owned())
                    .collect();
                let mut outside = exclusions
                    .iter()
                    .map(StoragePath::new)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| ErrorCode::NotExposed)?;
                for path in [".omni", ".git", "journal", "sources"] {
                    outside.push(StoragePath::new(path).map_err(|_| ErrorCode::Internal)?);
                }
                Ok(CapturePolicy {
                    permit: self.permit.clone(),
                    raw_path: self.relative.clone(),
                    write: WriteContext {
                        library_id: id.as_str().to_owned(),
                        revision,
                        text_root: self.text_root.into(),
                        writable: true,
                        raw_original_writes: false,
                        outside_scope: exclusions,
                    },
                    read: CurrentAdmission {
                        library_id: id.as_str().to_owned(),
                        mount_id: None,
                        revision,
                        locality: LocalityPremise::OrdinaryLocal,
                        outside_scope: outside,
                    },
                })
            })?;
        let root = || self.root.try_clone().map_err(|_| ErrorCode::Changed);
        let import_store = Store::from_selected_directory(
            self.display_root,
            root()?,
            id.as_str(),
            "capture-import",
            policy.clone(),
        )
        .map_err(storage_error)?;
        let tracking_store = Store::from_selected_directory(
            self.display_root,
            root()?,
            id.as_str(),
            "native",
            policy.clone(),
        )
        .map_err(storage_error)?;
        let mount = LocalMount::from_selected_directory(
            self.display_root,
            root()?,
            id.as_str(),
            None,
            policy,
        )
        .map_err(|_| ErrorCode::Changed)?;
        Ok(CaptureBindings {
            import_store,
            tracking_store,
            mount,
        })
    }

    /// Installs the exclusive raw file and completes its M1 pointer before issuing a receipt.
    fn install(self) -> Result<Value, ErrorCode> {
        let mut credit = holding(Reservation {
            memory_bytes: CAPTURE_BUDGET.max_memory_bytes,
            temporary_bytes: 16 * 1024 * 1024,
        })
        .map_err(|_| ErrorCode::Busy)?;
        let preflight = Preflight {
            holding: &credit,
            budget: CAPTURE_BUDGET,
        };
        let result = self.install_with(&preflight);
        credit.finish().map_err(|_| ErrorCode::Indeterminate)?;
        result
    }

    /// Applies the approved bytes through the existing bounded Storage and M1 operations.
    fn install_with(self, preflight: &Preflight<'_>) -> Result<Value, ErrorCode> {
        let id = &self.request.library_id;
        self.permit.check_path(id, &self.relative)?;
        let CaptureBindings {
            import_store,
            tracking_store,
            mount,
        } = self.open()?;
        let scratch = crate::admitted::tempdir().map_err(|_| ErrorCode::Busy)?;
        let bytes = self.request.content.as_bytes();
        let source = staging_file(scratch.path(), bytes)?;
        let imported = import_store
            .import_copy(&self.stage_id, &source, self.relative.as_str(), preflight)
            .map_err(|_| ErrorCode::Indeterminate)?;
        let finish = || -> Result<Value, ErrorCode> {
            let scan = tracking_store
                .reconcile_local(
                    &mount,
                    ReconcileOptions {
                        verify_bytes: false,
                        schedule: Schedule::Manual,
                    },
                    preflight,
                )
                .map_err(storage_error)?;
            if !scan.complete {
                return Err(ErrorCode::Indeterminate);
            }
            let scan = scan.last_complete.ok_or(ErrorCode::Indeterminate)?;
            let observed = observation(&tracking_store, &mount, &scan, &imported.path, preflight)?;
            let source_id = Uuid::parse_str(&observed.source_id)
                .map_err(|_| ErrorCode::Indeterminate)?
                .to_string();
            let raw_path = StoragePath::new(&imported.path).map_err(|_| ErrorCode::Internal)?;
            let confirmed = mount
                .verify(
                    &raw_path,
                    Budget {
                        max_files: 1,
                        max_bytes: 64 * 1024,
                        ..preflight.budget
                    },
                    preflight.holding,
                )
                .map_err(|_| ErrorCode::Changed)?;
            if confirmed.digest.as_str() != imported.version.digest
                || confirmed.snapshot != observed.stat
                || import_store
                    .inspect_import(&self.stage_id, preflight)
                    .map_err(storage_error)?
                    .version
                    != imported.version
            {
                return Err(ErrorCode::Changed);
            }
            let pointer_path = format!("sources/{source_id}.md");
            self.permit.check_path(
                id,
                &RelativePath::new(&pointer_path).map_err(|_| ErrorCode::Internal)?,
            )?;
            let data = json!({
                "mount_id":null, "path":imported.path, "digest_state":"verified", "digest":imported.version.digest,
                "size_bytes":imported.version.length, "media_type":"text/markdown",
                "file_id":null, "availability":"available", "title":self.request.title,
                "description":"Captured summary", "tags":["capture"]
            });
            let yaml = serde_yaml::to_string(&data).map_err(|_| ErrorCode::Internal)?;
            let pointer = staging_file(scratch.path(), format!("---\n{yaml}---\n").as_bytes())?;
            let pointer_operation = format!("{}-pointer", self.stage_id);
            let installed_pointer = import_store
                .import_copy(&pointer_operation, &pointer, &pointer_path, preflight)
                .map_err(storage_error)?;
            if import_store
                .inspect_import(&self.stage_id, preflight)
                .map_err(storage_error)?
                .version
                != imported.version
                || import_store
                    .inspect_import(&pointer_operation, preflight)
                    .map_err(storage_error)?
                    .version
                    != installed_pointer.version
            {
                return Err(ErrorCode::Changed);
            }
            self.permit.check()?;
            Ok(json!({
                "libraryId":id, "sourceId":source_id, "path":imported.path, "pointerPath":pointer_path,
                "digest":format!("sha256:{}", imported.version.digest),
            }))
        };
        finish().map_err(|_| ErrorCode::Indeterminate)
    }
}

/// Stages bytes in the existing private working directory after the native owner confirms.
fn staging_file(directory: &Path, bytes: &[u8]) -> Result<File, ErrorCode> {
    let mut file = tempfile::tempfile_in(directory).map_err(|_| ErrorCode::Busy)?;
    file.write_all(bytes).map_err(|_| ErrorCode::Internal)?;
    Ok(file)
}

/// Finds the exact new path's observation in the completed native scan.
/// The retained import receipt covers its inode and bytes, independently of rename continuity.
fn observation(
    store: &Store<CapturePolicy>,
    mount: &LocalMount<CapturePolicy>,
    scan: &str,
    path: &str,
    preflight: &Preflight<'_>,
) -> Result<Observation, ErrorCode> {
    let deadline = Instant::now() + Duration::from_millis(preflight.budget.max_millis);
    let mut offset = 0;
    let mut remaining = preflight.budget.max_bytes;
    let mut latest = None;
    let mut reached_checkpoint = false;
    while Instant::now() < deadline && remaining != 0 {
        let page = store
            .replay_tracking_readonly(
                mount,
                offset,
                &Preflight {
                    holding: preflight.holding,
                    budget: Budget {
                        max_files: 64,
                        max_bytes: remaining,
                        ..preflight.budget
                    },
                },
            )
            .map_err(storage_error)?;
        if page.issue.is_some() {
            return Err(ErrorCode::Indeterminate);
        }
        let checkpoint_cut = page
            .checkpoints
            .iter()
            .zip(page.checkpoint_offsets().iter())
            .find(|(cp, _)| cp.scan == scan && cp.complete)
            .map(|(_, &off)| off);
        let obs_offsets = page.observation_offsets().to_vec();
        for (row, row_offset) in page.observations.into_iter().zip(obs_offsets) {
            if checkpoint_cut.is_some_and(|cut| row_offset >= cut) {
                break;
            }
            if row.stat.path.as_str() == path {
                latest = (row.change != knowledge_storage::ChangeKind::Deleted).then_some(row);
            }
        }
        if checkpoint_cut.is_some() {
            reached_checkpoint = true;
            break;
        }
        if page.complete || page.next_offset <= offset {
            break;
        }
        remaining = remaining.saturating_sub(page.read_bytes);
        offset = page.next_offset;
    }
    if reached_checkpoint {
        latest.ok_or(ErrorCode::Indeterminate)
    } else {
        Err(ErrorCode::Indeterminate)
    }
}

/// Projects Storage failures without exposing paths or saved input.
fn storage_error(error: knowledge_storage::Error) -> ErrorCode {
    use knowledge_storage::Error;
    match error {
        Error::Conflict => ErrorCode::Conflict,
        Error::Context => ErrorCode::NotExposed,
        Error::Budget | Error::JournalTooLarge { .. } => ErrorCode::BudgetExhausted,
        Error::Busy | Error::Waiting(_) => ErrorCode::Busy,
        _ => ErrorCode::Indeterminate,
    }
}
