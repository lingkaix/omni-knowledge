//! Native home bytes, visible journals and no-clobber recovery; neither transport authority nor Git.
#![cfg(any(target_os = "linux", target_os = "macos"))]
#![forbid(unsafe_code)]
#![deny(missing_docs)]
mod auxiliary;
mod bootstrap;
mod migration;
mod snapshot;
mod tracking;
pub use auxiliary::{JsonSize, start_resources};
pub use migration::{MigrationInventory, MigrationItem, MigrationKind};
pub use snapshot::AcceptedSnapshot;
pub use tracking::{
    ChangeKind, Checkpoint, EventCursor, Observation, ReconcileOptions, Reconciled, Replay,
    Schedule, Verification,
};
mod journal;
mod native;
pub mod okf;
pub use bootstrap::{ImportResult, InitOutcome, Preflight, Seed};
use fs2::FileExt;
use knowledge_core::{
    admission::{Account, Holding},
    jobs::{Claim, Key, Reservation},
};
use knowledge_history::{
    Change, Confirmation, Destination, History, Prepared, Request, State as GitState,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    time::Instant,
};

/// Errors never disclose rejected content, native paths or Git stderr.
/// A retained native History error can own unsettled resources and is deliberately not Copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Invalid normalized input or unsupported durable encoding.
    Invalid,
    /// Current native root/library/policy does not match; data declarations are not grants.
    Context,
    /// Current selected file/ref differs or an exclusive destination already exists.
    Conflict,
    /// Native syscall or sync failed before a proven complete outcome.
    Io,
    /// Native expected node was absent.
    Missing,
    /// Native file kind/platform/selected operation is unsupported.
    Unsupported,
    /// Finite admitted work/scratch/deadline does not fit.
    Budget,
    /// The exact running claim has a stop request; no settlement or rollback is implied.
    Stopped(knowledge_core::jobs::Cancellation),
    /// The execution claim/key/generation is no longer live.
    Claim(knowledge_core::jobs::JobError),
    /// A writer already owns this home operation lane.
    Busy,
    /// Malformed/truncated/contradictory evidence is retained for inspection.
    Recovery,
    /// Some effects may have happened; never infer rollback or replay automatically.
    Indeterminate,
    /// The one existing process resource account refused admission.
    Admission(knowledge_core::admission::Error),
    /// Actual source backend refusal, never an empty successful observation.
    Backend(knowledge_core::backend::BackendError),
    /// Actual shared-account contention without a retry loop or partial promise.
    Waiting(knowledge_core::admission::Waiting),
    /// The independently owned local Git seam refused the operation.
    History(knowledge_history::Error),
}
impl std::fmt::Display for Error {
    /// Format only a fixed classification.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "storage {self:?}")
    }
}
impl std::error::Error for Error {}
impl From<knowledge_core::admission::Error> for Error {
    /// Preserve typed memory/wait/account errors without input reflection.
    fn from(e: knowledge_core::admission::Error) -> Self {
        Self::Admission(e)
    }
}
impl From<knowledge_history::Error> for Error {
    /// Preserve Git failure without treating it as filesystem success.
    fn from(e: knowledge_history::Error) -> Self {
        Self::History(e)
    }
}

/// Actual regular-file byte version, not portable asset identity or permission.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Version {
    /// Native device qualified by the selected home.
    pub device: u64,
    /// Native inode, never by itself rename/reuse proof.
    pub inode: u64,
    /// Complete hashed length.
    pub length: u64,
    /// Native seconds/nanoseconds modification observation.
    pub modified: (i64, i64),
    /// Native seconds/nanoseconds change observation.
    pub changed: (i64, i64),
    /// SHA-256 of complete actually read bytes.
    pub digest: String,
}
/// Fresh trusted native owner facts; constructing them is not an authorization grant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteContext {
    /// Selected library identity, not root discovery.
    pub library_id: String,
    /// Native owner policy revision; checked before/after effects.
    pub revision: u64,
    /// Exactly pages or wiki, never a second authored tree.
    pub text_root: String,
    /// Current native writable admission, supplied only by the actual owner.
    pub writable: bool,
    /// Default false; raw-original replacement is never implied by text write access.
    pub raw_original_writes: bool,
    /// Current exclusions and child-owned scopes, including descendants.
    pub outside_scope: Vec<String>,
}
/// Narrow current native write owner, not a generic permission registry or wire implementation.
pub trait WritePolicy: Send + Sync {
    /// Supply current validated context, or refuse when authority cannot be established.
    fn current(&self) -> Result<WriteContext, Error>;
}
/// Existing process claim and an explicit FS scratch portion, separate from unchanged work maxima.
///
/// M6/native consumers pass their actual owner, Git instance and live SAME-account claim:
/// ```no_run
/// use knowledge_core::jobs::{Claim, Key};
/// use knowledge_history::History;
/// use knowledge_storage::{Error, Inspection, Scope, Store, WritePolicy};
/// fn publish_current<'a, P: WritePolicy>(
///     store: &Store<P>, history: &History, operation: &str,
///     claim: &'a Claim, key: Key<'a>, scratch_bytes: u64,
/// ) -> Result<Inspection, Error> {
///     if let Some(stop) = claim.stop_requested(key).map_err(Error::Claim)? {
///         return Err(Error::Stopped(stop));
///     }
///     store.publish(history, operation, &Scope { claim, key, scratch_bytes })
/// }
/// ```
/// A stop result retains recovery evidence and does not settle the worker or release its mount slot.
pub struct Scope<'a> {
    /// Actual SAME-account unsettled execution; Git child collection borrows it too.
    pub claim: &'a Claim,
    /// Exact retained claim facts, not a fabricated pre-verification digest.
    pub key: Key<'a>,
    /// Explicit filesystem scratch memory already included in the claim's reservation.
    /// Caller-owned arguments/results and Git costs remain covered by the parent's remainder.
    pub scratch_bytes: u64,
}
/// Expected current bytes per selected path; None requires exclusive creation.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expected {
    /// Normalized home-relative selected path.
    pub path: String,
    /// Exact full digest/stat witness, or absence.
    pub version: Option<Version>,
}
/// Local durable phase; SavedLocal requires verified bytes, Git and a synchronized visible record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// Visible intent/candidates/Git preparation are retained; installation is explicit.
    Prepared,
    /// All selected home bytes were installed; Git/final journal are not yet proven complete.
    FilesInstalled,
    /// Bytes/Git/final journal matched at completion; inspect current_matches separately later.
    SavedLocal,
    /// A proposal affected Git only, never home bytes.
    Proposal,
    /// Another native writer won; all recovery versions remain.
    Conflict,
    /// Facts require inspection and fresh explicit owner action, never blind retry.
    Indeterminate,
}
/// Read-only operation count summary returned before interactive `omni history-confirm`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageConfirmationSummary {
    /// Total operation directories verified under `journal/recovery`.
    pub total_operations: usize,
    /// Subset of verified operation directories written before per-operation `root.json` existed.
    pub legacy_operations: usize,
}

/// Honest inspection of retained evidence and CURRENT bytes, without replay.
pub struct Inspection {
    /// True only for this call's freshly prepared operation; duplicates are inspected, never replayed.
    pub newly_prepared: bool,
    /// Recorded/proven local phase, not a claim of cross-filesystem atomicity.
    pub phase: Phase,
    /// Whether actual current home bytes still match this historical operation's intended result.
    pub current_matches: bool,
    /// Immutable Git preparation, when available.
    pub prepared: Option<Prepared>,
    /// Actual independently inspected Git state.
    pub git: Option<GitState>,
}
/// One bound home; local cooperating writers serialize but external edits still require witnesses.
pub struct Store<P: WritePolicy> {
    /// Selected absolute path, revalidated rather than falling back to an ancestor.
    path: PathBuf,
    /// Captured native root.
    root: File,
    /// Selected stable library data identity.
    library: String,
    /// Visible stream writer identity.
    writer: String,
    /// Current native authority owner.
    policy: P,
}
/// Fixed metadata of one staged selected file; no source body is journal data.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    /// Exact expected selected path/version.
    expected: Expected,
    /// Intended resulting digest, null for a selected deletion.
    digest: Option<String>,
}
/// Synchronized identity of the independent copy before its no-replace move.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallCopy {
    /// Generated component used to derive the operation-local filename.
    id: u128,
    /// Exact verified bytes and native inode of that copy.
    version: Version,
}
impl InstallCopy {
    /// Derive the fixed operation-local copy name without accepting a stored pathname.
    fn name(index: usize, id: u128) -> String {
        format!("copy-new-{index}-{}", uuid::Uuid::from_u128(id))
    }
}
/// Proven state of one selected home entry before an install effect.
#[derive(Clone, Copy, PartialEq, Eq)]
enum InstallState {
    /// The live expected entry is intact and there is no displaced version.
    Unstarted,
    /// This operation retains the expected old inode and the home entry is absent.
    Displaced,
    /// The selected deletion or verified no-replace move is already complete.
    Installed,
}
/// Current entry state and the retained source for a pending install.
struct InstallEntry {
    /// Current proven relationship between the home and recovery names.
    state: InstallState,
    /// Immutable candidate witness, absent for a deletion.
    staged: Option<Version>,
    /// Independent copy witness when one was durably recorded.
    copy: Option<InstallCopy>,
}
/// Immutable visible recovery recipe, never an authority or second annotation store.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    /// Explicit durable encoding version.
    format_version: u32,
    /// Stable operation id.
    operation_id: String,
    /// Selected writer identity.
    writer_id: String,
    /// Captured root device/inode.
    root: (u64, u64),
    /// Selected library id.
    library_id: String,
    /// Policy revision observed at preparation, retained only as evidence.
    revision: u64,
    /// Canonical complete normalized intent fingerprint.
    fingerprint: String,
    /// Proposal operations never install home files.
    proposal: bool,
    /// Exact immutable Git base used by the independently validated operation intent.
    base: Option<knowledge_history::Oid>,
    /// Exact accepted/proposal destination, not an authority declaration.
    destination: Destination,
    /// Exact approval tuple for a confirmed integration, absent in ordinary operation receipts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    confirmation: Option<Confirmation>,
    /// Normalized path records, not text bodies.
    entries: Vec<Entry>,
}
/// Synchronous filesystem scratch lifetime; all buffers/owned I/O end before this guard.
struct Work<'a> {
    /// Parent execution remains charged across synchronous phase loans.
    claim: &'a Claim,
    /// Exact parent key facts for checked return, not a new grant.
    key: Key<'a>,
    /// SAME-account portion split from the existing claim, not a separate pool.
    holding: Holding,
    /// Earliest actual host deadline.
    deadline: Instant,
    /// Explicit finite I/O limit for native observations/control data.
    bytes: u64,
    /// Scratch bytes admitted before allocations.
    memory: u64,
}
impl<'a> Work<'a> {
    /// Split before any operation-controlled metadata/buffer allocation.
    fn new(scope: &Scope<'a>) -> Result<Self, Error> {
        if let Some(stop) = scope
            .claim
            .stop_requested(scope.key)
            .map_err(Error::Claim)?
        {
            return Err(Error::Stopped(stop));
        }
        let budget = scope.claim.budget();
        if scope.scratch_bytes < 32768
            || scope.scratch_bytes > budget.max_memory_bytes
            || budget.max_files == 0
            || budget.max_bytes == 0
            || budget.max_millis == 0
        {
            return Err(Error::Budget);
        }
        let holding = Account::current()?.split_claim(
            scope.claim,
            scope.key,
            Reservation {
                memory_bytes: scope.scratch_bytes,
                temporary_bytes: 0,
            },
        )?;
        Ok(Self {
            holding,
            claim: scope.claim,
            key: scope.key,
            deadline: scope.claim.deadline(),
            bytes: scope.claim.budget().max_bytes,
            memory: scope.scratch_bytes,
        })
    }
    /// Observe exact claim cancellation/supersession and deadline between controllable steps.
    /// No check settles the worker, its mount slot or any outstanding resource owner.
    fn check(&self) -> Result<(), Error> {
        if let Some(stop) = self.claim.stop_requested(self.key).map_err(Error::Claim)? {
            return Err(Error::Stopped(stop));
        }
        if Instant::now() >= self.deadline {
            Err(Error::Budget)
        } else {
            Ok(())
        }
    }
    /// Bound parser-owned control input by its declared schema expansion allowance before allocation.
    fn control_limit(&self) -> u64 {
        self.bytes.min(self.memory.saturating_sub(32768) / 64)
    }
    /// Decode bounded control metadata without continuing parser reads after a stop request.
    fn control<T: serde::de::DeserializeOwned>(&self, dir: &File, name: &str) -> Result<T, Error> {
        native::control_checked(dir, name, self.control_limit(), || self.check())
    }
    /// Hash actual bytes with live-claim checks before each bounded native read.
    fn version(&self, file: File) -> Result<Version, Error> {
        native::version_checked(file, self.bytes, self.deadline, || self.check())
    }
    /// Observe a selected native file under the same live execution and fixed scratch plan.
    fn observe(&self, root: &File, path: &str) -> Result<Option<Version>, Error> {
        self.check()?;
        let (parent, name) = match native::parent(root, path, false) {
            Ok(p) => p,
            Err(Error::Missing) => return Ok(None),
            Err(e) => return Err(e),
        };
        native::regular(&parent, &name)?
            .map(|f| self.version(f))
            .transpose()
    }
}
impl Drop for Work<'_> {
    /// Return the loan without a charge gap; a stale parent conservatively leaves the holding charged.
    /// Git reaps its own children and the executor remains responsible for final whole-claim settlement.
    fn drop(&mut self) {
        if let Ok(account) = Account::current() {
            let _ = account.rejoin_claim(&mut self.holding, self.claim, self.key);
        }
    }
}
/// The process that acquired a home lock owns its release.
struct LaneLock {
    file: File,
    owner: u32,
}

impl LaneLock {
    /// Acquire the requested reader or writer lock, returning Busy on contention.
    fn take(file: File, acquire: fn(&File) -> std::io::Result<()>) -> Result<Self, Error> {
        acquire(&file).map_err(|_| Error::Busy)?;
        Ok(Self {
            file,
            owner: std::process::id(),
        })
    }
}

impl Drop for LaneLock {
    /// A concurrent fork can keep this open file description alive until exec.
    /// Only the acquiring process may release its lock before closing the file.
    fn drop(&mut self) {
        if self.owner == std::process::id() {
            let _ = FileExt::unlock(&self.file);
        }
    }
}

/// Native publication lock and visible bookkeeping directories.
struct Lane {
    /// Lifetime lock, released only after synchronous effects finish.
    _lock: LaneLock,
    /// Visible journal directory.
    journal: File,
    /// Visible same-filesystem recovery directory.
    recovery: File,
}

impl<P: WritePolicy> Store<P> {
    /// Bind one already selected home without creating files or discovering authority.
    /// The caller must reserve constructor/native-owner overhead in its startup/runtime costs.
    pub fn open(path: &Path, library: &str, writer: &str, policy: P) -> Result<Self, Error> {
        if library.is_empty() || !component(writer) {
            return Err(Error::Invalid);
        }
        let root = native::bind(path)?;
        Self::from_selected_directory(path, root, library, writer, policy)
    }
    /// Retain the native owner's actual already selected directory, never substitute a path reopen.
    /// `path` is a current-namespace qualifier only; the live write policy still supplies authority.
    /// The caller prepays this constructor and every descriptor/context lifetime before inspection.
    pub fn from_selected_directory(
        path: &Path,
        root: File,
        library: &str,
        writer: &str,
        policy: P,
    ) -> Result<Self, Error> {
        if library.is_empty() || !component(writer) {
            return Err(Error::Invalid);
        }
        native::bound(path, &root)?;
        Ok(Self {
            path: path.to_owned(),
            root,
            library: library.to_owned(),
            writer: writer.to_owned(),
            policy,
        })
    }
    /// Obtain the trusted current root and scope, including for admitted read-only callers.
    fn context(&self) -> Result<WriteContext, Error> {
        native::bound(&self.path, &self.root)?;
        let c = self.policy.current()?;
        if c.library_id != self.library || !matches!(c.text_root.as_str(), "pages" | "wiki") {
            return Err(Error::Context);
        }
        Ok(c)
    }
    /// Validate current native write admission before every durable effect.
    fn gate(&self) -> Result<WriteContext, Error> {
        let context = self.context()?;
        if !context.writable {
            return Err(Error::Context);
        }
        Ok(context)
    }
    /// Recheck the exact current native context; a changed revision/scope never inherits old approval.
    fn live(&self, context: &WriteContext) -> Result<(), Error> {
        if self.gate()? != *context {
            return Err(Error::Context);
        }
        Ok(())
    }
    /// Check lexical confinement, selected text/raw mode and all exclusion boundaries.
    fn selected(&self, path: &str, c: &WriteContext) -> Result<(), Error> {
        knowledge_core::data::RelativePath::new(path.to_owned()).map_err(|_| Error::Invalid)?;
        if c.outside_scope
            .iter()
            .any(|p| path == p || path.strip_prefix(p).is_some_and(|s| s.starts_with('/')))
        {
            return Err(Error::Context);
        }
        let authored = path.starts_with(&format!("{}/", c.text_root))
            || path.starts_with("sources/")
            || matches!(
                path,
                "omni-knowledge.json"
                    | "AGENTS.md"
                    | "schema.yaml"
                    | okf::SCHEMA_PATH
                    | "index.md"
                    | "log.md"
            );
        if !authored && !(c.raw_original_writes && path.starts_with("raw/")) {
            return Err(Error::Context);
        }
        Ok(())
    }
    /// Acquire the real native home writer lock before journal/transaction mutation.
    fn lane(&self) -> Result<Lane, Error> {
        let journal = native::private_child(&self.root, "journal")?;
        let lock = native::append_file(&journal, ".write.lock")?;
        let lock = LaneLock::take(lock, FileExt::try_lock_exclusive)?;
        let recovery = native::private_child(&journal, "recovery")?;
        Ok(Lane {
            _lock: lock,
            journal,
            recovery,
        })
    }
    /// Recheck native approval and the exact claim immediately before lane bookkeeping effects.
    fn checked_lane(&self, context: &WriteContext, work: &Work<'_>) -> Result<Lane, Error> {
        self.live(context)?;
        work.check()?;
        self.lane()
    }
    /// Open retained evidence without creating files during inspection.
    fn existing_lane(&self) -> Result<Lane, Error> {
        self.lock_existing_lane(FileExt::try_lock_exclusive)
    }

    /// Hold the existing native lane in the requested mode while reading its retained evidence.
    fn lock_existing_lane(
        &self,
        take_lock: fn(&File) -> std::io::Result<()>,
    ) -> Result<Lane, Error> {
        let journal = native::directory(&self.root, "journal")?;
        let lock = native::regular(&journal, ".write.lock")?.ok_or(Error::Recovery)?;
        let lock = LaneLock::take(lock, take_lock)?;
        let recovery = native::directory(&journal, "recovery")?;
        Ok(Lane {
            _lock: lock,
            journal,
            recovery,
        })
    }
    /// Match actual cost attribution to the selected library before borrowing a claim portion.
    fn work<'a>(&self, scope: &Scope<'a>) -> Result<Work<'a>, Error> {
        if scope.key.library != self.library {
            return Err(Error::Context);
        }
        Work::new(scope)
    }
    /// Observe actual complete selected bytes under current native admission and a real shared claim.
    pub fn observe(&self, path: &str, scope: &Scope<'_>) -> Result<Option<Version>, Error> {
        let work = self.work(scope)?;
        work.check()?;
        let c = self.gate()?;
        observe_supported_root(&self.root)?;
        if path.len() as u64 > work.control_limit() / 8 {
            return Err(Error::Budget);
        }
        self.selected(path, &c)?;
        let v = work.observe(&self.root, path)?;
        self.live(&c)?;
        Ok(v)
    }
    /// Check a current selected path and its existing ancestors without reading mutable content.
    /// The native caller holds the claim and applies any further read or write permission separately.
    pub fn check_path(&self, path: &str, scope: &Scope<'_>) -> Result<(), Error> {
        let work = self.work(scope)?;
        let context = self.context()?;
        self.check_path_context(path, &context)?;
        if self.context()? != context {
            return Err(Error::Context);
        }
        work.check()
    }
    /// A missing live ancestor cannot grant outside-scope access or revoke accepted immutable bytes.
    fn check_path_context(&self, path: &str, context: &WriteContext) -> Result<(), Error> {
        self.selected(path, context)?;
        match native::parent(&self.root, path, false) {
            Ok(_) | Err(Error::Missing) => Ok(()),
            Err(error) => Err(error),
        }
    }
    /// Execute a NEW admitted operation in prepare/install/publish order; duplicates only inspect.
    /// After possible home effects, failures require explicit inspection, never blind rollback/replay.
    pub fn apply(
        &self,
        history: &History,
        request: &Request,
        expected: &[Expected],
        scope: &Scope<'_>,
    ) -> Result<Inspection, Error> {
        let prepared = self.prepare(history, request, expected, scope)?;
        if !prepared.newly_prepared {
            return Ok(prepared);
        }
        if matches!(request.destination, Destination::Proposal { .. }) {
            return self.publish(history, &request.operation_id, scope);
        }
        match self.install(history, &request.operation_id, scope) {
            Ok(_) => {}
            Err(Error::Conflict) => {
                return Ok(Inspection {
                    newly_prepared: false,
                    phase: Phase::Conflict,
                    current_matches: false,
                    prepared: prepared.prepared,
                    git: None,
                });
            }
            Err(_) => return Err(Error::Indeterminate),
        }
        self.publish(history, &request.operation_id, scope)
            .map_err(|_| Error::Indeterminate)
    }
    /// Persist visible normalized intent/candidates and prepare real Git BEFORE any home replacement.
    /// An existing operation is inspected rather than replayed; differing normalized intent refuses.
    pub fn prepare(
        &self,
        history: &History,
        request: &Request,
        expected: &[Expected],
        scope: &Scope<'_>,
    ) -> Result<Inspection, Error> {
        let work = self.work(scope)?;
        work.check()?;
        let c = self.gate()?;
        observe_supported_root(&self.root)?;
        if request.changes.len() as u64 > scope.claim.budget().max_files
            || request.changes.len() != expected.len()
        {
            return Err(Error::Budget);
        }
        // Size the complete simultaneous metadata plan before any collect, sort, clone or serialization.
        let mut metadata = [
            request.operation_id.len(),
            self.writer.len(),
            self.library.len(),
            match &request.destination {
                Destination::Proposal { proposal_id } => proposal_id.len(),
                _ => 0,
            },
        ]
        .into_iter()
        .try_fold(4096u64, |n, len| {
            n.checked_add((len as u64).checked_mul(6)?)
        })
        .ok_or(Error::Budget)?;
        if metadata > work.control_limit() {
            return Err(Error::Budget);
        }
        let mut input_bytes = 0u64;
        for change in &request.changes {
            if change.path.len() as u64 > work.control_limit() / 8 {
                return Err(Error::Budget);
            }
            work.check()?;
            let e = expected
                .iter()
                .find(|e| e.path == change.path)
                .ok_or(Error::Invalid)?;
            let bytes = change.text.as_ref().map_or(0, |s| s.len() as u64);
            input_bytes = input_bytes.checked_add(bytes).ok_or(Error::Budget)?;
            if input_bytes > work.bytes {
                return Err(Error::Budget);
            }
            if change.path == "omni-knowledge.json" && change.text.is_none() {
                return Err(Error::Context);
            }
            metadata = metadata
                .checked_add(change.path.len() as u64 * 8 + 1024)
                .ok_or(Error::Budget)?;
            if metadata > work.control_limit() {
                return Err(Error::Budget);
            }
            if e.version.as_ref().is_some_and(|v| !digest_valid(&v.digest)) {
                return Err(Error::Invalid);
            }
        }
        let vectors = (request.changes.len() as u64)
            .checked_mul(
                (std::mem::size_of::<&knowledge_history::Change>() + std::mem::size_of::<Entry>())
                    as u64,
            )
            .ok_or(Error::Budget)?;
        if metadata
            .checked_mul(32)
            .and_then(|n| n.checked_add(vectors))
            .is_none_or(|n| n > work.memory.saturating_sub(16384))
            || input_bytes.checked_mul(2).is_none_or(|n| n > work.bytes)
        {
            return Err(Error::Budget);
        }
        let mut changes = request.changes.iter().collect::<Vec<_>>();
        changes.sort_unstable_by(|a, b| a.path.cmp(&b.path));
        if changes.windows(2).any(|w| w[0].path == w[1].path) {
            return Err(Error::Invalid);
        }
        let mut entries = Vec::with_capacity(changes.len());
        for change in &changes {
            work.check()?;
            self.selected(&change.path, &c)?;
            let e = expected
                .iter()
                .find(|e| e.path == change.path)
                .ok_or(Error::Invalid)?;
            entries.push(Entry {
                expected: e.clone(),
                digest: change.text.as_ref().map(|t| hash(t.as_bytes())),
            });
        }
        let fingerprint = fingerprint(request, &entries, &changes, None)?;
        let intent = Intent {
            format_version: 1,
            operation_id: request.operation_id.clone(),
            writer_id: self.writer.clone(),
            root: native::identity(&self.root)?,
            library_id: self.library.clone(),
            revision: c.revision,
            fingerprint,
            proposal: matches!(request.destination, Destination::Proposal { .. }),
            base: request.base.clone(),
            destination: request.destination.clone(),
            confirmation: None,
            entries,
        };
        self.admit_intent(&intent, &c, &work)?;
        let lane = self.checked_lane(&c, &work)?;
        let op = hash(request.operation_id.as_bytes());
        match native::directory(&lane.recovery, &op) {
            Ok(dir) => {
                let old: Intent = work.control(&dir, "intent.json")?;
                if old.fingerprint != intent.fingerprint || old.operation_id != intent.operation_id
                {
                    return Err(Error::Conflict);
                }
                let inspection =
                    self.inspect_in_lane(history, &request.operation_id, scope, &lane, &c, &work)?;
                if !old.proposal && inspection.phase == Phase::SavedLocal {
                    self.sync_saved_operation_device(history, &lane, &dir, old, scope, &c, &work)?;
                }
                return Ok(inspection);
            }
            Err(Error::Missing) => {}
            Err(e) => return Err(e),
        }
        for e in &intent.entries {
            if work.observe(&self.root, &e.expected.path)? != e.expected.version {
                return Err(Error::Conflict);
            }
        }
        self.admit_intent(&intent, &c, &work)?;
        self.retain_prepared(&lane, &op, &intent, &changes, &c, &work, || {
            Ok(history.prepare(request, scope.claim)?)
        })
    }

    /// Retain the exact curator-confirmed History operation, install its delta and finish the journal.
    /// The approved tuple supplies the immutable Git data. Current home bytes must still match its base.
    /// A duplicate can continue its own proven partial install with the same tuple and Git preparation.
    /// Contradictory file or recovery evidence refuses without adopting another writer's changes.
    pub fn apply_confirmation(
        &self,
        history: &History,
        operation: &str,
        confirmation: &Confirmation,
        scope: &Scope<'_>,
    ) -> Result<Inspection, Error> {
        let work = self.work(scope)?;
        work.check()?;
        let context = self.gate()?;
        observe_supported_root(&self.root)?;
        history.check_home(&self.path)?;
        history.check_confirmation_context()?;
        match history.check_confirmation_eligible(operation, confirmation, scope.claim) {
            Ok(()) => {}
            Err(knowledge_history::Error::Conflict) => return Err(Error::Conflict),
            Err(error) => return Err(Error::History(error)),
        }
        let lane = self.checked_lane(&context, &work)?;
        let op = hash(operation.as_bytes());
        let phase = match native::directory(&lane.recovery, &op) {
            Ok(dir) => {
                let old: Intent = work.control(&dir, "intent.json")?;
                if old.confirmation.as_ref() != Some(confirmation) {
                    return Err(Error::Conflict);
                }
                let inspection = self
                    .inspect_in_lane(history, operation, scope, &lane, &context, &work)
                    .map_err(install_conflict)?;
                match (inspection.phase, &inspection.git) {
                    (Phase::Prepared | Phase::Indeterminate, Some(GitState::Prepared(_))) => {
                        Phase::Prepared
                    }
                    (
                        Phase::FilesInstalled,
                        Some(
                            GitState::Prepared(_) | GitState::Published(_) | GitState::Unchanged(_),
                        ),
                    ) => Phase::FilesInstalled,
                    (Phase::SavedLocal, _) => {
                        self.sync_saved_operation_device(
                            history, &lane, &dir, old, scope, &context, &work,
                        )?;
                        return Ok(inspection);
                    }
                    _ => return Ok(inspection),
                }
            }
            Err(Error::Missing) => {
                let prepared = prepare_confirmation(history, operation, confirmation, scope.claim)?;
                let (request, entries) = self.confirmed_changes(
                    history,
                    confirmation,
                    &prepared,
                    scope,
                    &context,
                    &work,
                )?;
                let fingerprint =
                    fingerprint(&request, &entries, &request.changes, Some(confirmation))?;
                let intent = Intent {
                    format_version: 1,
                    operation_id: operation.to_owned(),
                    writer_id: self.writer.clone(),
                    root: native::identity(&self.root)?,
                    library_id: self.library.clone(),
                    revision: context.revision,
                    fingerprint,
                    proposal: false,
                    base: request.base.clone(),
                    destination: Destination::Accepted,
                    confirmation: Some(confirmation.clone()),
                    entries,
                };
                let changes: Vec<_> = request.changes.iter().collect();
                self.retain_prepared(&lane, &op, &intent, &changes, &context, &work, || {
                    Ok(prepared)
                })?;
                Phase::Prepared
            }
            Err(error) => return Err(error),
        };
        drop(work);

        // Keep the same home lock from staging through Git publication.
        if phase == Phase::Prepared {
            let work = self.work(scope)?;
            self.install_in_lane(history, operation, scope, &lane, &context, &work)?;
        }
        let work = self.work(scope)?;
        self.publish_in_lane(history, operation, scope, &lane, &context, &work)
    }

    /// Derive the exact bounded candidate delta and capture native witnesses matching the approved base.
    fn confirmed_changes(
        &self,
        history: &History,
        confirmation: &Confirmation,
        prepared: &Prepared,
        scope: &Scope<'_>,
        context: &WriteContext,
        work: &Work<'_>,
    ) -> Result<(Request, Vec<Entry>), Error> {
        let mut changes = Vec::new();
        let mut entries = Vec::new();
        let mut total = 0u64;
        let mut metadata = 4096u64;
        if prepared.affected_paths.len() as u64
            > work.control_limit().saturating_sub(metadata) / 1024
        {
            return Err(Error::Budget);
        }
        let mut paths: Vec<_> = prepared.affected_paths.iter().collect();
        paths.sort_unstable();
        for path in paths {
            work.check()?;
            self.selected(path, context)?;
            metadata = metadata
                .checked_add(path.len() as u64 * 8 + 1024)
                .ok_or(Error::Budget)?;
            if metadata > work.control_limit() {
                return Err(Error::Budget);
            }
            let base = history
                .read_optional_text(&confirmation.base, path, scope.claim)?
                .map(|text| hash(text.as_bytes()));
            let version = work.observe(&self.root, path)?;
            if version.as_ref().map(|v| &v.digest) != base.as_ref() {
                return Err(Error::Conflict);
            }
            let text = history.read_optional_text(&confirmation.candidate, path, scope.claim)?;
            if path == "omni-knowledge.json" && text.is_none() {
                return Err(Error::Context);
            }
            total = total
                .checked_add(text.as_ref().map_or(0, |text| text.len() as u64))
                .ok_or(Error::Budget)?;
            if total > work.bytes / 2 || total + metadata > work.memory.saturating_sub(32768) / 2 {
                return Err(Error::Budget);
            }
            entries.push(Entry {
                expected: Expected {
                    path: path.clone(),
                    version,
                },
                digest: text.as_ref().map(|text| hash(text.as_bytes())),
            });
            changes.push(Change {
                path: path.clone(),
                text,
            });
        }
        Ok((
            Request {
                operation_id: prepared.operation_id.clone(),
                base: Some(confirmation.base.clone()),
                destination: Destination::Accepted,
                changes,
            },
            entries,
        ))
    }

    /// Stage one normalized recipe and exact candidate using the existing visible journal and recovery lane.
    #[allow(clippy::too_many_arguments)]
    fn retain_prepared(
        &self,
        lane: &Lane,
        op: &str,
        intent: &Intent,
        changes: &[&Change],
        c: &WriteContext,
        work: &Work<'_>,
        prepare: impl FnOnce() -> Result<Prepared, Error>,
    ) -> Result<Inspection, Error> {
        let root_identity = observe_supported_root(&self.root)?;
        self.admit_intent(intent, c, work)?;
        let dir = native::new_child(&lane.recovery, op)?.ok_or(Error::Conflict)?;
        let mut journal =
            journal::Journal::open(&lane.journal, &self.writer, work.control_limit())?;
        self.admit_intent(intent, c, work)?;
        let begin = journal.append_checked(
            &intent.operation_id,
            &intent.fingerprint,
            None,
            "intent",
            || {
                self.live(c)?;
                work.check()
            },
        )?;
        self.admit_intent(intent, c, work)?;
        native::control_new_checked(&dir, "intent.json", intent, || {
            self.live(c)?;
            work.check()
        })?;
        self.admit_intent(intent, c, work)?;
        native::control_new_checked(&dir, "begin.json", &begin, || {
            self.live(c)?;
            work.check()
        })?;
        self.admit_intent(intent, c, work)?;
        native::control_new_checked(&dir, "root.json", &root_identity, || {
            self.live(c)?;
            work.check()
        })?;
        self.live(c)?;
        work.check()?;
        let prepared = prepare()?;
        self.admit_intent(intent, c, work)?;
        native::control_new_checked(&dir, "prepared.json", &prepared, || {
            self.live(c)?;
            work.check()
        })?;
        for (n, change) in changes.iter().enumerate() {
            self.admit_intent(intent, c, work)?;
            if let Some(text) = &change.text {
                native::create_checked(&dir, &format!("new-{n}"), text.as_bytes(), || {
                    self.live(c)?;
                    work.check()
                })?;
            }
        }
        self.admit_intent(intent, c, work)?;
        journal.append_checked(
            &intent.operation_id,
            &intent.fingerprint,
            prepared.candidate.as_ref().map(|o| o.as_str()),
            "prepared",
            || {
                self.live(c)?;
                work.check()
            },
        )?;
        self.live(c)?;
        Ok(Inspection {
            newly_prepared: true,
            phase: Phase::Prepared,
            current_matches: false,
            prepared: Some(prepared),
            git: None,
        })
    }
    /// Install explicitly after preparation; preserve displaced/competing/candidate bytes on every failure.
    /// No automatic rollback, unconditional rename, multi-file atomicity or worker-stop claim occurs.
    pub fn install(
        &self,
        history: &History,
        operation: &str,
        scope: &Scope<'_>,
    ) -> Result<Inspection, Error> {
        let work = self.work(scope)?;
        work.check()?;
        let c = self.gate()?;
        observe_supported_root(&self.root)?;
        work.check()?;
        let lane = self.existing_lane()?;
        self.install_in_lane(history, operation, scope, &lane, &c, &work)
    }

    /// Run the install phase under the current operation's home writer lane.
    fn install_in_lane(
        &self,
        history: &History,
        operation: &str,
        scope: &Scope<'_>,
        lane: &Lane,
        c: &WriteContext,
        work: &Work<'_>,
    ) -> Result<Inspection, Error> {
        let dir = native::directory(&lane.recovery, &hash(operation.as_bytes()))?;
        let intent: Intent = work.control(&dir, "intent.json")?;
        self.intent(&lane.recovery, &dir, &intent, operation, work)?;
        self.begin(lane, &dir, &intent, work)?;
        if intent.proposal {
            return Err(Error::Context);
        }
        self.admit_intent(&intent, c, work)?;
        let prepared = self.verify_prepared(history, &dir, &intent, scope, work, c, true)?;
        let installed = Self::installed(&dir, work)?;
        let confirmed = intent.confirmation.is_some();
        let live_root_dev = native::identity(&self.root)?.0;
        // A previously completed install with changed home facts must not become a fresh install.
        if confirmed && installed && !self.matches(&intent, work)? {
            return Err(Error::Conflict);
        }
        // Prove the whole set first so a conflict on a later path leaves earlier paths alone.
        // Ordinary explicit install retains its existing per-entry progress semantics.
        let strict = confirmed && !installed;
        if confirmed {
            for (n, entry) in intent.entries.iter().enumerate() {
                self.install_entry(&dir, n, entry, strict, live_root_dev, work)
                    .map_err(install_conflict)?;
            }
        }
        let mut journal =
            journal::Journal::open(&lane.journal, &self.writer, work.control_limit())?;
        for (n, entry) in intent.entries.iter().enumerate() {
            work.check()?;
            self.live(c)?;
            let path = &entry.expected.path;
            let mut pending = self.install_entry(&dir, n, entry, strict, live_root_dev, work)?;
            let state = pending.state;
            if state == InstallState::Installed {
                continue;
            }
            self.admit_intent(&intent, c, work)?;
            let (parent, name) = native::parent(&self.root, path, true)?;
            self.admit_intent(&intent, c, work)?;
            journal.append_checked(
                operation,
                &intent.fingerprint,
                prepared.candidate.as_ref().map(|o| o.as_str()),
                "installing",
                || {
                    self.live(c)?;
                    work.check()
                },
            )?;
            // Recheck bytes after journal I/O, then policy and native ancestry at the last effect boundary.
            if confirmed {
                pending = self
                    .install_entry(&dir, n, entry, strict, live_root_dev, work)
                    .map_err(install_conflict)?;
                if pending.state != state {
                    return Err(Error::Conflict);
                }
            } else if state == InstallState::Unstarted
                && !same_optional_home_version(
                    entry.expected.version.as_ref(),
                    work.observe(&self.root, path)?.as_ref(),
                    live_root_dev,
                )
            {
                return Err(Error::Conflict);
            }
            self.admit_intent(&intent, c, work)?;
            self.parent_live(path, &parent, &name, work)?;
            if state == InstallState::Unstarted
                && let Some(expected) = &entry.expected.version
            {
                native::displace(&parent, &name, &dir, &format!("old-{n}"))?;
                let old = work
                    .version(native::regular(&dir, &format!("old-{n}"))?.ok_or(Error::Recovery)?)?;
                if !same_home_displaced(expected, &old, live_root_dev) {
                    return Err(Error::Conflict);
                }
            }
            self.live(c)?;
            if let Some(staged) = pending.staged {
                let check = || {
                    self.live(c)?;
                    self.parent_live(path, &parent, &name, work)
                };
                let copy = match pending.copy {
                    Some(copy) => copy,
                    None => {
                        let id = uuid::Uuid::new_v4().as_u128();
                        let version = native::copy_evidence(
                            &dir,
                            &format!("new-{n}"),
                            &InstallCopy::name(n, id),
                            &staged,
                            work.bytes,
                            check,
                        )?;
                        let copy = InstallCopy { id, version };
                        let evidence = serde_json::to_vec(&copy).map_err(|_| Error::Io)?;
                        native::create_atomic_checked(
                            &dir,
                            &format!("install-{n}.json"),
                            &evidence,
                            check,
                        )?;
                        copy
                    }
                };
                let name_in_recovery = InstallCopy::name(n, copy.id);
                let verified = native::regular(&dir, &name_in_recovery)?
                    .map(|file| work.version(file))
                    .transpose()?;
                if !verified
                    .as_ref()
                    .is_some_and(|live| same_home_version(&copy.version, live, live_root_dev))
                {
                    return Err(Error::Conflict);
                }
                check()?;
                native::displace(&dir, &name_in_recovery, &parent, &name)?;
            }
        }
        self.live(c)?;
        if !self.matches(&intent, work)? {
            return Err(Error::Indeterminate);
        }
        self.admit_intent(&intent, c, work)?;
        if !installed {
            self.admit_intent(&intent, c, work)?;
            native::create_atomic_checked(&dir, "installed", b"1\n", || {
                self.live(c)?;
                work.check()
            })?;
        }
        self.admit_intent(&intent, c, work)?;
        journal.append_checked(
            operation,
            &intent.fingerprint,
            prepared.candidate.as_ref().map(|o| o.as_str()),
            "files_installed",
            || {
                self.live(c)?;
                work.check()
            },
        )?;
        Ok(Inspection {
            newly_prepared: false,
            phase: Phase::FilesInstalled,
            current_matches: true,
            prepared: Some(prepared),
            git: None,
        })
    }

    /// Check all home and recovery facts for a single install entry across any number of remount device changes.
    /// A confirmed mid-install retry needs the copy's native identity for an already moved result.
    fn install_entry(
        &self,
        dir: &File,
        n: usize,
        entry: &Entry,
        strict: bool,
        live_root_dev: u64,
        work: &Work<'_>,
    ) -> Result<InstallEntry, Error> {
        let current = work.observe(&self.root, &entry.expected.path)?;
        let old = native::regular(dir, &format!("old-{n}"))?
            .map(|file| work.version(file))
            .transpose()?;
        let staged = native::regular(dir, &format!("new-{n}"))?
            .map(|file| work.version(file))
            .transpose()?;
        if staged.as_ref().map(|version| &version.digest) != entry.digest.as_ref()
            || old.as_ref().is_some_and(|old| {
                !entry
                    .expected
                    .version
                    .as_ref()
                    .is_some_and(|expected| same_home_displaced(expected, old, live_root_dev))
            })
        {
            return Err(if strict {
                Error::Conflict
            } else {
                Error::Recovery
            });
        }
        let proof_name = format!("install-{n}.json");
        let copy: Option<InstallCopy> = if native::regular(dir, &proof_name)?.is_some() {
            Some(
                work.control(dir, &proof_name)
                    .map_err(|error| match error {
                        Error::Recovery | Error::Missing => Error::Conflict,
                        other => other,
                    })?,
            )
        } else {
            None
        };
        let copy_present = if let Some(copy) = &copy {
            if !staged.as_ref().is_some_and(|version| {
                version.digest == copy.version.digest && version.length == copy.version.length
            }) {
                return Err(Error::Conflict);
            }
            if let Some(file) = native::regular(dir, &InstallCopy::name(n, copy.id))? {
                if !same_home_version(&copy.version, &work.version(file)?, live_root_dev) {
                    return Err(Error::Conflict);
                }
                true
            } else {
                false
            }
        } else {
            false
        };
        let old_displaced = old.is_some();
        let old_accounts_for_install = entry.expected.version.is_some() == old_displaced;
        let already = old_accounts_for_install
            && match (&current, &staged, &copy) {
                (None, None, None) => true,
                (Some(now), Some(_), Some(copy)) => {
                    !copy_present && same_home_displaced(&copy.version, now, live_root_dev)
                }
                (Some(now), Some(new), None) if !strict => {
                    now.length == new.length && now.digest == new.digest
                }
                _ => false,
            };
        let state = if already {
            InstallState::Installed
        } else if copy.is_some() && !copy_present {
            return Err(Error::Conflict);
        } else if !old_displaced
            && same_optional_home_version(
                entry.expected.version.as_ref(),
                current.as_ref(),
                live_root_dev,
            )
        {
            InstallState::Unstarted
        } else if old_displaced && current.is_none() {
            InstallState::Displaced
        } else {
            return Err(Error::Conflict);
        };
        Ok(InstallEntry {
            state,
            staged,
            copy,
        })
    }

    /// Recognize only a complete synchronized installation marker.
    fn installed(dir: &File, work: &Work<'_>) -> Result<bool, Error> {
        let Some(file) = native::regular(dir, "installed")? else {
            return Ok(false);
        };
        if file.metadata().map_err(|_| Error::Io)?.len() != 2
            || native::text_checked(dir, "installed", 2, || work.check())? != "1\n"
        {
            return Err(Error::Conflict);
        }
        Ok(true)
    }
    /// Publish real Git only after matching installed bytes, then prove the final visible saved record.
    pub fn publish(
        &self,
        history: &History,
        operation: &str,
        scope: &Scope<'_>,
    ) -> Result<Inspection, Error> {
        let work = self.work(scope)?;
        work.check()?;
        let c = self.gate()?;
        observe_supported_root(&self.root)?;
        work.check()?;
        let lane = self.existing_lane()?;
        self.publish_in_lane(history, operation, scope, &lane, &c, &work)
    }

    /// Run the publish phase under the current operation's home writer lane.
    fn publish_in_lane(
        &self,
        history: &History,
        operation: &str,
        scope: &Scope<'_>,
        lane: &Lane,
        c: &WriteContext,
        work: &Work<'_>,
    ) -> Result<Inspection, Error> {
        let dir = native::directory(&lane.recovery, &hash(operation.as_bytes()))?;
        let intent: Intent = work.control(&dir, "intent.json")?;
        self.intent(&lane.recovery, &dir, &intent, operation, work)?;
        self.admit_intent(&intent, c, work)?;
        self.begin(lane, &dir, &intent, work)?;
        let prepared = self.verify_prepared(history, &dir, &intent, scope, work, c, false)?;
        if !intent.proposal && (!Self::installed(&dir, work)? || !self.matches(&intent, work)?) {
            return Err(Error::Conflict);
        }
        if intent.confirmation.is_some() {
            let live_root_dev = native::identity(&self.root)?.0;
            for (n, entry) in intent.entries.iter().enumerate() {
                if self
                    .install_entry(&dir, n, entry, false, live_root_dev, work)?
                    .state
                    != InstallState::Installed
                {
                    return Err(Error::Conflict);
                }
            }
        }
        self.admit_intent(&intent, c, work)?;
        let git = history.publish(operation, scope.claim)?;
        self.admit_intent(&intent, c, work)?;
        let mut journal =
            journal::Journal::open(&lane.journal, &self.writer, work.control_limit())?;
        if !matches!(git, GitState::Published(_) | GitState::Unchanged(_)) {
            return Ok(Inspection {
                newly_prepared: false,
                phase: Phase::Indeterminate,
                current_matches: false,
                prepared: Some(prepared),
                git: Some(git),
            });
        }
        if intent.proposal {
            self.admit_intent(&intent, c, work)?;
            journal.append_checked(
                operation,
                &intent.fingerprint,
                prepared.candidate.as_ref().map(|o| o.as_str()),
                "proposal",
                || {
                    self.live(c)?;
                    work.check()
                },
            )?;
            return Ok(Inspection {
                newly_prepared: false,
                phase: Phase::Proposal,
                current_matches: false,
                prepared: Some(prepared),
                git: Some(git),
            });
        }
        if !self.matches(&intent, work)? || history.head(scope.claim)? != prepared.candidate {
            return Err(Error::Indeterminate);
        }
        self.admit_intent(&intent, c, work)?;
        let proof = journal.append_checked(
            operation,
            &intent.fingerprint,
            prepared.candidate.as_ref().map(|o| o.as_str()),
            "saved_local",
            || {
                self.live(c)?;
                work.check()
            },
        )?;
        if native::regular(&dir, "saved.json")?.is_none() {
            self.admit_intent(&intent, c, work)?;
            native::control_new_checked(&dir, "saved.json", &proof, || {
                self.live(c)?;
                work.check()
            })?;
        }
        self.sync_saved_operation_device(history, lane, &dir, intent, scope, c, work)?;
        Ok(Inspection {
            newly_prepared: false,
            phase: Phase::SavedLocal,
            current_matches: true,
            prepared: Some(prepared),
            git: Some(git),
        })
    }
    /// Inspect actual retained home/Git/journal facts without reinstalling, deleting or publishing anything.
    pub fn inspect(
        &self,
        history: &History,
        operation: &str,
        scope: &Scope<'_>,
    ) -> Result<Inspection, Error> {
        let work = self.work(scope)?;
        work.check()?;
        let c = self.gate()?;
        observe_supported_root(&self.root)?;
        let lane = self.existing_lane()?;
        self.inspect_in_lane(history, operation, scope, &lane, &c, &work)
    }

    /// Run the inspect phase under the current operation's home writer lane.
    fn inspect_in_lane(
        &self,
        history: &History,
        operation: &str,
        scope: &Scope<'_>,
        lane: &Lane,
        c: &WriteContext,
        work: &Work<'_>,
    ) -> Result<Inspection, Error> {
        let dir = native::directory(&lane.recovery, &hash(operation.as_bytes()))?;
        let intent: Intent = work.control(&dir, "intent.json")?;
        self.intent(&lane.recovery, &dir, &intent, operation, work)?;
        self.begin(lane, &dir, &intent, work)?;
        for e in &intent.entries {
            self.selected(&e.expected.path, c)?;
        }
        let _request = self.restored_request(&dir, &intent, work)?;
        let prepared: Prepared = work.control(&dir, "prepared.json")?;
        let git = if let Some(confirmation) = &intent.confirmation {
            history
                .inspect_confirmation(operation, confirmation, scope.claim)?
                .ok_or(Error::Recovery)?
        } else {
            history.inspect(operation, scope.claim)?
        };
        let actual = match &git {
            GitState::Prepared(p)
            | GitState::Published(p)
            | GitState::Unchanged(p)
            | GitState::Conflict(p)
            | GitState::Indeterminate(p) => p,
        };
        if actual != &prepared {
            return Err(Error::Recovery);
        }
        let current_matches = match self.matches(&intent, work) {
            Ok(matches) => matches,
            Err(Error::Io | Error::Missing | Error::Unsupported | Error::Conflict) => false,
            Err(e) => return Err(e),
        };
        let phase = if self.saved_proof(lane, &dir, &intent, &prepared, work)? {
            if !matches!(git, GitState::Published(_) | GitState::Unchanged(_)) {
                Phase::Indeterminate
            } else {
                Phase::SavedLocal
            }
        } else if intent.proposal && matches!(git, GitState::Published(_) | GitState::Unchanged(_))
        {
            Phase::Proposal
        } else if matches!(git, GitState::Conflict(_)) {
            Phase::Conflict
        } else if Self::installed(&dir, work)? && current_matches {
            Phase::FilesInstalled
        } else if matches!(git, GitState::Indeterminate(_))
            || self.progressed(&dir, &intent, work)?
        {
            Phase::Indeterminate
        } else {
            Phase::Prepared
        };
        self.live(c)?;
        Ok(Inspection {
            newly_prepared: false,
            phase,
            current_matches,
            prepared: Some(prepared),
            git: Some(git),
        })
    }
    /// Bind the synchronized saved record to the exact retained operation and Git candidate.
    fn saved_proof(
        &self,
        lane: &Lane,
        dir: &File,
        intent: &Intent,
        prepared: &Prepared,
        work: &Work<'_>,
    ) -> Result<bool, Error> {
        if native::regular(dir, "saved.json")?.is_none() {
            return Ok(false);
        }
        let proof: journal::Proof = work.control(dir, "saved.json")?;
        let mut journal =
            journal::Journal::read(&lane.journal, &proof.writer, work.control_limit())?;
        journal.verify_saved(
            &proof,
            &intent.operation_id,
            &intent.fingerprint,
            prepared
                .candidate
                .as_ref()
                .map(|candidate| candidate.as_str()),
        )?;
        Ok(true)
    }
    /// Reconstruct only bounded staged bytes and ask the actual Git owner to validate its immutable intent.
    /// A forged recovery entry cannot authorize a different deletion/body or manufacture matching Git facts.
    /// Confirmed installation requires Git to remain prepared at this check.
    #[allow(clippy::too_many_arguments)]
    fn verify_prepared(
        &self,
        history: &History,
        dir: &File,
        intent: &Intent,
        scope: &Scope<'_>,
        work: &Work<'_>,
        context: &WriteContext,
        installing: bool,
    ) -> Result<Prepared, Error> {
        let stored: Prepared = work.control(dir, "prepared.json")?;
        let request = self.restored_request(dir, intent, work)?;
        self.admit_intent(intent, context, work)?;
        let actual = if let Some(confirmation) = &intent.confirmation {
            history.check_home(&self.path)?;
            let prepared = match history
                .inspect_confirmation(&intent.operation_id, confirmation, scope.claim)?
                .ok_or(Error::Recovery)?
            {
                GitState::Prepared(prepared) => prepared,
                GitState::Published(prepared) | GitState::Unchanged(prepared) if !installing => {
                    prepared
                }
                GitState::Conflict(_) | GitState::Published(_) | GitState::Unchanged(_) => {
                    return Err(Error::Conflict);
                }
                GitState::Indeterminate(_) => return Err(Error::Indeterminate),
            };
            let mut affected_paths: Vec<_> = prepared.affected_paths.iter().collect();
            affected_paths.sort_unstable();
            if !affected_paths
                .into_iter()
                .eq(intent.entries.iter().map(|entry| &entry.expected.path))
            {
                return Err(Error::Recovery);
            }
            // The confirmation fingerprint in History does not contain Storage's staged file digests.
            // Rebind both sides to the actual immutable trees before any recovery effect.
            for entry in &intent.entries {
                work.check()?;
                let path = &entry.expected.path;
                let old = history
                    .read_optional_text(&confirmation.base, path, scope.claim)?
                    .map(|text| hash(text.as_bytes()));
                let new = history
                    .read_optional_text(&confirmation.candidate, path, scope.claim)?
                    .map(|text| hash(text.as_bytes()));
                if old.as_ref()
                    != entry
                        .expected
                        .version
                        .as_ref()
                        .map(|version| &version.digest)
                    || new != entry.digest
                {
                    return Err(Error::Recovery);
                }
            }
            prepared
        } else {
            let prepared = history.prepare(&request, scope.claim)?;
            match history.inspect(&intent.operation_id, scope.claim)? {
                GitState::Conflict(_) => return Err(Error::Conflict),
                GitState::Indeterminate(_) => return Err(Error::Indeterminate),
                _ => {}
            }
            prepared
        };
        self.admit_intent(intent, context, work)?;
        if actual != stored {
            return Err(Error::Recovery);
        }
        Ok(actual)
    }
    /// Reconstruct and verify bounded native metadata/body intent WITHOUT Git mutation during inspection.
    fn restored_request(
        &self,
        dir: &File,
        intent: &Intent,
        work: &Work<'_>,
    ) -> Result<Request, Error> {
        work.check()?;
        let mut total = 0u64;
        for (n, e) in intent.entries.iter().enumerate() {
            work.check()?;
            if e.digest.is_some() {
                let f = native::regular(dir, &format!("new-{n}"))?.ok_or(Error::Recovery)?;
                total = total
                    .checked_add(f.metadata().map_err(|_| Error::Io)?.len())
                    .ok_or(Error::Budget)?;
            }
        }
        // Control/parser expansion uses at most half scratch; bodies and their containers use the rest.
        let destination_bytes = match &intent.destination {
            Destination::Proposal { proposal_id } => proposal_id.len() as u64,
            Destination::Accepted => 0,
        };
        let containers = (intent.operation_id.len() as u64)
            .checked_add(destination_bytes)
            .and_then(|n| n.checked_add(std::mem::size_of::<Request>() as u64 + 128))
            .and_then(|n| {
                intent.entries.iter().try_fold(n, |n, e| {
                    n.checked_add(e.expected.path.len() as u64)?
                        .checked_add(std::mem::size_of::<knowledge_history::Change>() as u64)
                })
            })
            .ok_or(Error::Budget)?;
        if total.checked_mul(2).is_none_or(|n| n > work.bytes)
            || total
                .checked_add(containers)
                .is_none_or(|n| n > work.memory.saturating_sub(32768) / 2)
        {
            return Err(Error::Budget);
        }
        let mut changes = Vec::with_capacity(intent.entries.len());
        let mut remaining = total;
        for (n, e) in intent.entries.iter().enumerate() {
            work.check()?;
            let text = if let Some(digest) = &e.digest {
                let t = native::text_checked(dir, &format!("new-{n}"), remaining, || work.check())?;
                remaining = remaining.checked_sub(t.len() as u64).ok_or(Error::Budget)?;
                if hash(t.as_bytes()) != *digest {
                    return Err(Error::Recovery);
                }
                Some(t)
            } else {
                None
            };
            changes.push(knowledge_history::Change {
                path: e.expected.path.clone(),
                text,
            });
        }
        let request = Request {
            operation_id: intent.operation_id.clone(),
            base: intent.base.clone(),
            destination: intent.destination.clone(),
            changes,
        };
        if fingerprint(
            &request,
            &intent.entries,
            &request.changes,
            intent.confirmation.as_ref(),
        )? != intent.fingerprint
        {
            return Err(Error::Recovery);
        }
        Ok(request)
    }
    /// Detect possible retained filesystem progress; never label partial effects as merely unstarted.
    fn progressed(&self, dir: &File, intent: &Intent, work: &Work<'_>) -> Result<bool, Error> {
        for (n, e) in intent.entries.iter().enumerate() {
            work.check()?;
            if native::regular(dir, &format!("old-{n}"))?.is_some() {
                return Ok(true);
            }
            if let Some(staged) = native::regular(dir, &format!("new-{n}"))?
                && let Some(current) = work.observe(&self.root, &e.expected.path)?
                && work.version(staged)?.digest == current.digest
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Anchor immutable intent to actual synchronized visible evidence, never declarations alone.
    fn begin(
        &self,
        lane: &Lane,
        dir: &File,
        intent: &Intent,
        work: &Work<'_>,
    ) -> Result<(), Error> {
        let proof: journal::Proof = work.control(dir, "begin.json")?;
        if proof.writer != intent.writer_id {
            return Err(Error::Recovery);
        }
        let mut journal =
            journal::Journal::read(&lane.journal, &proof.writer, work.control_limit())?;
        journal.verify(&proof, &intent.operation_id, &intent.fingerprint, "intent")?;
        if let Some(issue) = journal.issue() {
            return Err(issue);
        }
        Ok(())
    }
    /// Refresh `binding.json`, `intent.root`, and equal-device legacy `root.json` records after an accepted publish or already-published retry.
    #[allow(clippy::too_many_arguments)]
    fn sync_saved_operation_device(
        &self,
        history: &History,
        lane: &Lane,
        dir: &File,
        mut intent: Intent,
        scope: &Scope<'_>,
        c: &WriteContext,
        work: &Work<'_>,
    ) -> Result<(), Error> {
        history.sync_accepted_binding(scope.claim)?;
        let actual = observe_supported_root(&self.root)?;
        if native::regular(dir, "root.json")?.is_none() {
            native::control_new_checked(dir, "root.json", &actual, || {
                self.live(c)?;
                work.check()
            })?;
        }
        if !intent.proposal && intent.root.1 == actual.inode && intent.root.0 != actual.device {
            intent.root.0 = actual.device;
            native::replace_control_checked(dir, "intent.json", &intent, || {
                self.live(c)?;
                work.check()
            })?;
        }
        self.upgrade_equal_device_recovery_roots(&lane.recovery, &actual, work.control_limit())?;
        Ok(())
    }

    /// Record `root.json` for older legacy operation directories in `recovery` that match the live `(device, inode)` pair.
    fn upgrade_equal_device_recovery_roots(
        &self,
        recovery: &File,
        actual: &knowledge_history::DirectoryIdentity,
        control_limit: u64,
    ) -> Result<(), Error> {
        #[derive(Deserialize)]
        struct MinimalOpRoot {
            library_id: String,
            root: (u64, u64),
        }

        let iter_fd = rustix::fs::openat(
            recovery,
            ".",
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|_| Error::Io)?;
        for entry in rustix::fs::Dir::read_from(iter_fd).map_err(|_| Error::Io)? {
            let entry = entry.map_err(|_| Error::Io)?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if name == "." || name == ".." {
                continue;
            }
            let Ok(op_dir) = native::directory(recovery, name) else {
                continue;
            };
            if native::regular(&op_dir, "root.json")?.is_some() {
                continue;
            }
            for candidate in ["intent.json", "init.json", "import.json"] {
                if native::regular(&op_dir, candidate)?.is_some() {
                    if let Ok(header) =
                        native::control::<MinimalOpRoot>(&op_dir, candidate, control_limit)
                        && header.library_id == self.library
                        && header.root == (actual.device, actual.inode)
                    {
                        let _ = native::control_new(&op_dir, "root.json", actual);
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    /// Read-only inspection of `journal/recovery` and the accepted revision receipt before interactive `omni history-confirm`.
    pub fn inspect_for_confirmation(
        &self,
        accepted_operation: Option<(&str, &knowledge_history::Oid)>,
        preflight: &Preflight<'_>,
    ) -> Result<StorageConfirmationSummary, Error> {
        #[derive(Deserialize)]
        struct MinimalOpRoot {
            library_id: String,
            root: (u64, u64),
        }

        let b = bootstrap::Bounds::new(preflight)?;
        let c = self.gate()?;
        let actual = observe_supported_root(&self.root)?;
        let lane = match self.lock_existing_lane(FileExt::try_lock_shared) {
            Ok(lane) => lane,
            Err(Error::Missing) => {
                if accepted_operation.is_some() {
                    return Err(Error::Recovery);
                }
                self.live(&c)?;
                return Ok(StorageConfirmationSummary {
                    total_operations: 0,
                    legacy_operations: 0,
                });
            }
            Err(err) => return Err(err),
        };
        if native::regular(&lane.recovery, "confirmed-root.json")?.is_some() {
            let confirmed: knowledge_history::DirectoryIdentity =
                native::control(&lane.recovery, "confirmed-root.json", b.control())?;
            if confirmed.volume.is_none() || actual.matches_stored(&confirmed).is_err() {
                return Err(Error::Context);
            }
        }
        let iter_fd = rustix::fs::openat(
            &lane.recovery,
            ".",
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|_| Error::Io)?;
        let mut total_operations = 0usize;
        let mut legacy_operations = 0usize;
        for entry in rustix::fs::Dir::read_from(iter_fd).map_err(|_| Error::Io)? {
            b.check()?;
            let entry = entry.map_err(|_| Error::Io)?;
            let name = entry.file_name().to_str().map_err(|_| Error::Unsupported)?;
            if name == "." || name == ".." {
                continue;
            }
            let stat =
                rustix::fs::statat(&lane.recovery, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)
                    .map_err(|_| Error::Io)?;
            if rustix::fs::FileType::from_raw_mode(stat.st_mode) != rustix::fs::FileType::Directory
            {
                continue;
            }
            let op_dir = native::directory(&lane.recovery, name)?;
            let mut found_header = None;
            for candidate in ["intent.json", "init.json", "import.json"] {
                if native::regular(&op_dir, candidate)?.is_some() {
                    found_header = Some(native::control::<MinimalOpRoot>(
                        &op_dir,
                        candidate,
                        b.control(),
                    )?);
                    break;
                }
            }
            let Some(header) = found_header else {
                return Err(Error::Recovery);
            };
            if header.library_id != self.library || header.root.1 != actual.inode {
                return Err(Error::Context);
            }
            if native::regular(&op_dir, "root.json")?.is_some() {
                let stored: knowledge_history::DirectoryIdentity =
                    native::control(&op_dir, "root.json", b.control())?;
                if stored.volume.is_none() || actual.matches_stored(&stored).is_err() {
                    return Err(Error::Context);
                }
            } else {
                legacy_operations += 1;
            }
            total_operations += 1;
        }
        if let Some((op_id, expected_oid)) = accepted_operation {
            let head_dir = native::directory(&lane.recovery, &hash(op_id.as_bytes()))
                .map_err(|_| Error::Recovery)?;
            let head_intent: Intent = native::control(&head_dir, "intent.json", b.control())?;
            if head_intent.format_version != 1
                || head_intent.operation_id != op_id
                || head_intent.library_id != self.library
                || head_intent.root.1 != actual.inode
                || head_intent.proposal
            {
                return Err(Error::Recovery);
            }
            let head_prepared: Prepared = native::control(&head_dir, "prepared.json", b.control())?;
            if head_prepared.candidate.as_ref() != Some(expected_oid) {
                return Err(Error::Recovery);
            }
            let saved: journal::Proof = native::control(&head_dir, "saved.json", b.control())?;
            journal::Journal::read(&lane.journal, &saved.writer, b.control())?.verify_saved(
                &saved,
                &head_intent.operation_id,
                &head_intent.fingerprint,
                Some(expected_oid.as_str()),
            )?;
        }
        self.live(&c)?;
        Ok(StorageConfirmationSummary {
            total_operations,
            legacy_operations,
        })
    }

    /// Record the operator-confirmed home [`knowledge_history::DirectoryIdentity`] under `journal/recovery/confirmed-root.json`.
    pub fn record_confirmed_root(
        &self,
        accepted_operation: Option<&str>,
        preflight: &Preflight<'_>,
    ) -> Result<(), Error> {
        let b = bootstrap::Bounds::new(preflight)?;
        let c = self.gate()?;
        let actual = observe_supported_root(&self.root)?;
        if matches!(
            native::directory(&self.root, "journal"),
            Err(Error::Missing)
        ) {
            self.live(&c)?;
            return Ok(());
        }
        let lane = self.lane()?;
        native::replace_control_checked(&lane.recovery, "confirmed-root.json", &actual, || {
            self.live(&c)?;
            b.check()
        })?;
        if let Some(op_id) = accepted_operation
            && let Ok(head_dir) = native::directory(&lane.recovery, &hash(op_id.as_bytes()))
            && native::regular(&head_dir, "intent.json")?.is_some()
        {
            let mut head_intent: Intent = native::control(&head_dir, "intent.json", b.control())?;
            if !head_intent.proposal
                && head_intent.root.1 == actual.inode
                && head_intent.root.0 != actual.device
            {
                head_intent.root.0 = actual.device;
                native::replace_control_checked(&head_dir, "intent.json", &head_intent, || {
                    self.live(&c)?;
                    b.check()
                })?;
            }
        }
        self.live(&c)?;
        Ok(())
    }

    /// Verify the bound home directory against `root.json` or an equal-device / explicitly confirmed legacy root.
    pub(crate) fn check_operation_root(
        &self,
        recovery: &File,
        dir: &File,
        legacy_root: (u64, u64),
        control_limit: u64,
        check: impl Fn() -> Result<(), Error>,
    ) -> Result<(), Error> {
        check()?;
        let actual = observe_supported_root(&self.root).map_err(|err| match err {
            Error::Io => Error::Io,
            _ => Error::Recovery,
        })?;
        if native::regular(dir, "root.json")?.is_some() {
            let stored: knowledge_history::DirectoryIdentity =
                native::control_checked(dir, "root.json", control_limit, check)?;
            if stored.volume.is_none() || actual.matches_stored(&stored).is_err() {
                return Err(Error::Recovery);
            }
            return Ok(());
        }
        if actual.inode != legacy_root.1 {
            return Err(Error::Recovery);
        }
        if actual.device == legacy_root.0 {
            return Ok(());
        }
        if native::regular(recovery, "confirmed-root.json")?.is_some() {
            let confirmed: knowledge_history::DirectoryIdentity =
                native::control_checked(recovery, "confirmed-root.json", control_limit, check)?;
            if confirmed.volume.is_some() && actual.matches_stored(&confirmed).is_ok() {
                return Ok(());
            }
        }
        Err(Error::Recovery)
    }

    /// Validate recovery scope, not declarations as authority; current policy is checked separately.
    fn intent(
        &self,
        recovery: &File,
        dir: &File,
        intent: &Intent,
        operation: &str,
        work: &Work<'_>,
    ) -> Result<(), Error> {
        self.check_operation_root(recovery, dir, intent.root, work.control_limit(), || {
            work.check()
        })?;
        if intent.format_version != 1
            || intent.operation_id != operation
            || !component(&intent.writer_id)
            || intent.library_id != self.library
            || intent.confirmation.as_ref().is_some_and(|confirmation| {
                intent.proposal
                    || intent.destination != Destination::Accepted
                    || intent.base.as_ref() != Some(&confirmation.base)
            })
        {
            return Err(Error::Recovery);
        }
        Ok(())
    }
    /// Re-admit every retained path before effects; immutable intent never grants current access.
    fn admit_intent(
        &self,
        intent: &Intent,
        context: &WriteContext,
        work: &Work<'_>,
    ) -> Result<(), Error> {
        work.check()?;
        self.live(context)?;
        for entry in &intent.entries {
            work.check()?;
            self.selected(&entry.expected.path, context)?;
        }
        work.check()
    }
    /// Re-resolve actual child/root boundaries after policy callbacks and immediately before native effects.
    /// A captured parent FD or unchanged policy snapshot cannot grant a newly child-owned path.
    /// Returns native/path errors, Context on parent/name drift, or the exact live-claim stop error.
    fn parent_live(
        &self,
        path: &str,
        parent: &File,
        name: &str,
        work: &Work<'_>,
    ) -> Result<(), Error> {
        work.check()?;
        let (current_parent, current_name) = native::parent(&self.root, path, false)?;
        if native::identity(&current_parent)? != native::identity(parent)? || current_name != name {
            return Err(Error::Context);
        }
        work.check()
    }
    /// Compare CURRENT actual file digests, including explicit absence for selected deletions.
    fn matches(&self, intent: &Intent, work: &Work<'_>) -> Result<bool, Error> {
        for e in &intent.entries {
            work.check()?;
            let v = work.observe(&self.root, &e.expected.path)?;
            if v.as_ref().map(|v| &v.digest) != e.digest.as_ref() {
                return Ok(false);
            }
        }
        Ok(true)
    }
}
/// Map an actual stale History tuple to the corresponding Storage conflict.
fn prepare_confirmation(
    history: &History,
    operation: &str,
    confirmation: &Confirmation,
    claim: &Claim,
) -> Result<Prepared, Error> {
    match history.prepare_confirmation(operation, confirmation, claim) {
        Ok(prepared) => Ok(prepared),
        Err(knowledge_history::Error::Conflict) => Err(Error::Conflict),
        Err(error) => Err(error.into()),
    }
}

/// Report a competing nonregular entry as a conflict during confirmed recovery.
/// Keep operational, authority, and incomplete control-record errors distinct.
fn install_conflict(error: Error) -> Error {
    match error {
        Error::Unsupported => Error::Conflict,
        other => other,
    }
}

/// Observe the held home root's supported lasting identity before creating durable state.
pub(crate) fn observe_supported_root(
    root: &File,
) -> Result<knowledge_history::DirectoryIdentity, Error> {
    match knowledge_history::DirectoryIdentity::observe_file(root) {
        Ok(id) => Ok(id),
        Err(knowledge_history::Error::UnsupportedFilesystem) => Err(Error::Unsupported),
        Err(knowledge_history::Error::Io) => Err(Error::Io),
        Err(_) => Err(Error::Context),
    }
}

/// Compare a persisted home file version against a live observation on the validated home mount across any number of remounts.
pub(crate) fn same_home_version(stored: &Version, live: &Version, live_root_dev: u64) -> bool {
    live.device == live_root_dev
        && stored.inode == live.inode
        && stored.length == live.length
        && stored.modified == live.modified
        && stored.changed == live.changed
        && stored.digest == live.digest
}

/// Compare optional persisted and live home file versions across remount device changes.
fn same_optional_home_version(
    stored: Option<&Version>,
    live: Option<&Version>,
    live_root_dev: u64,
) -> bool {
    match (stored, live) {
        (None, None) => true,
        (Some(stored), Some(live)) => same_home_version(stored, live, live_root_dev),
        _ => false,
    }
}

/// Preserve full byte/version evidence across rename's expected ctime change and any number of remount device changes.
fn same_home_displaced(stored: &Version, live: &Version, live_root_dev: u64) -> bool {
    live.device == live_root_dev
        && stored.inode == live.inode
        && stored.length == live.length
        && stored.modified == live.modified
        && stored.digest == live.digest
}

/// Preserve full byte/version evidence across rename's expected ctime change; body drift still refuses.
fn same_displaced(a: &Version, b: &Version) -> bool {
    a.device == b.device
        && a.inode == b.inode
        && a.length == b.length
        && a.modified == b.modified
        && a.digest == b.digest
}
/// Require only a native single component, never a UUID/identity-format quota.
fn component(s: &str) -> bool {
    !s.is_empty() && s != "." && s != ".." && !s.contains(['/', '\\', '\0'])
}
/// Check native witness spelling without allocating another digest string.
fn digest_valid(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
/// Hash complete actual metadata/body bytes, never synthesize a verified original digest.
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
/// Hash already normalized borrowed changes and witnesses without another vector or serialization tree.
/// Prepare supplies its prepaid sorted references; restoration supplies changes in exact intent order.
fn fingerprint(
    request: &Request,
    entries: &[Entry],
    changes: &impl Serialize,
    confirmation: Option<&Confirmation>,
) -> Result<String, Error> {
    let mut sink = HashWriter(Sha256::new());
    match confirmation {
        Some(confirmation) => serde_json::to_writer(&mut sink, &(confirmation, changes, entries)),
        None => serde_json::to_writer(
            &mut sink,
            &(&request.base, &request.destination, changes, entries),
        ),
    }
    .map_err(|_| Error::Invalid)?;
    Ok(format!("{:x}", sink.0.finalize()))
}
/// Feed canonical borrowed serialization directly into a digest without copying request bodies.
struct HashWriter(Sha256);
impl Write for HashWriter {
    /// Hash every supplied serialized byte; no output buffer/tree is retained.
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    /// There is no buffered external output to flush.
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A fork can retain the same open file description until exec closes it.
/// Each active reader or writer excludes a new writer only for its own lifetime.
#[test]
fn finished_lane_releases_lock_despite_inherited_descriptor() {
    /// Exercise only the lock without admitting a home edit.
    struct UnusedPolicy;
    impl WritePolicy for UnusedPolicy {
        /// Refuse unexpected policy calls in this lock-only fixture.
        fn current(&self) -> Result<WriteContext, Error> {
            unreachable!("only the native lane is exercised")
        }
    }
    let root = tempfile::tempdir().unwrap();
    let store = Store::open(
        &root.path().canonicalize().unwrap(),
        "library",
        "writer",
        UnusedPolicy,
    )
    .unwrap();
    let writer = store.lane().unwrap();
    let inherited_writer = writer._lock.file.try_clone().unwrap();
    assert!(matches!(store.existing_lane(), Err(Error::Busy)));
    drop(writer);
    let reader = store.lock_existing_lane(FileExt::try_lock_shared).unwrap();
    let inherited_reader = reader._lock.file.try_clone().unwrap();
    assert!(matches!(store.existing_lane(), Err(Error::Busy)));
    drop(reader);
    let next = store.existing_lane().unwrap();
    drop((inherited_writer, inherited_reader));
    assert!(matches!(store.existing_lane(), Err(Error::Busy)));
    drop(next);
}
