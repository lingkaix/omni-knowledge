//! One library-wide file state. Only this module reads or replaces it, never the operation streams.
use crate::{bootstrap::Bounds, *};
use knowledge_core::{
    admission::{Decision, Origin},
    backend::*,
    data::{ContentDigest, RelativePath},
};
use knowledge_local::{
    CorpusFilter, CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, ReadDecision,
    TrackingName,
};
use std::{
    collections::{BTreeMap, HashMap},
    io::{BufReader, BufWriter, Read},
    time::SystemTime,
};

/// Listing allowance for explicit original imports and removals. It excludes retained state
/// memory and does not increase automatic refresh or governed query limits.
pub const ORIGINAL_BUDGET: Budget = Budget {
    max_files: 16_384,
    max_bytes: 64 * 1024 * 1024,
    max_millis: 120_000,
    max_memory_bytes: 64 * 1024 * 1024,
};

const STATE: &str = "tracking.json";
const SCRATCH: &str = ".tracking.next";
const DELETED: Availability = Availability::Unavailable(Unavailable::Deleted);
const WITHDRAWN: Availability = Availability::Unavailable(Unavailable::Unknown);

/// Digest knowledge at the current stat. Only a current run can report a failed body check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verification {
    /// Body work deferred.
    Pending,
    /// Complete admitted bytes verified.
    Verified,
    /// Per-run refusal for the native inventory, never a stored file fact.
    Failed(BackendError),
}
impl Verification {
    /// The stored status depends only on the presence of a digest at this stat.
    fn stored(digest: &Option<ContentDigest>) -> Self {
        if digest.is_some() {
            Self::Verified
        } else {
            Self::Pending
        }
    }
}

/// Metadata for one source in a selected immutable view. It is not read authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedSource {
    /// Asset identity, independent of bytes and location.
    pub source_id: String,
    /// Sorted admitted names, or last-known names when unavailable.
    pub paths: Vec<String>,
    /// Metadata at the first admitted name.
    pub stat: StatSnapshot,
    /// Last verified version at this stat, when known.
    pub version: Option<ExpectedVersion>,
    /// Outcome of body work.
    pub verification: Verification,
    /// Only available rows own names. Unknown means the last claim was withdrawn.
    pub availability: Availability,
}
impl TrackedSource {
    /// Return true only after a complete reconciliation proved loss of every name.
    pub fn deleted(&self) -> bool {
        self.availability == DELETED
    }
}

/// Identify a currently held descriptor, never a persisted source across restarts.
fn held_id(file: &File) -> Result<(u64, u64), Error> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata().map_err(|_| Error::Io)?;
    Ok((m.dev(), m.ino()))
}

/// A complete, scoped view. Retain this owner while paging by record ordinal.
pub struct TrackingSnapshot {
    /// Library-wide state version, not a run counter.
    pub generation: u64,
    /// One record per visible ID, including known deletions.
    pub records: Vec<TrackedSource>,
    file: Option<File>,
    _memory: Credit,
}
impl TrackingSnapshot {
    /// Return the input extent charged once when opening this immutable state.
    pub fn read_bytes(&self) -> Result<u64, Error> {
        self.file.as_ref().map_or(Ok(0), |f| {
            f.metadata().map(|m| m.len()).map_err(|_| Error::Io)
        })
    }
    /// Check this pinned file against the selected root without reopening a different view.
    pub fn is_current(&self, root: &File) -> Result<bool, Error> {
        Ok(match (&self.file, existing(root)?) {
            (Some(a), Some(b)) => held_id(a)? == held_id(&b)?,
            (None, None) => true,
            _ => false,
        })
    }
}

/// Control data only: the first name lives in stat, and a digest never duplicates stat.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    source_id: String,
    stat: StatSnapshot,
    links: Vec<RelativePath>,
    availability: Availability,
    digest: Option<ContentDigest>,
    verification: Verification,
}
impl Record {
    /// Visit the primary and secondary names in their canonical order.
    fn names(&self) -> impl Iterator<Item = &RelativePath> {
        std::iter::once(&self.stat.path).chain(&self.links)
    }

    /// Test a current live home claim, not a mount-relative or last-known location.
    fn owns(&self, path: &str) -> bool {
        self.stat.backend.mount_id.is_none()
            && self.availability == Availability::Available
            && self.names().any(|p| p.as_str() == path)
    }

    /// Remove one claim without deleting the last known location or reviving another ID.
    fn withdraw(&mut self, path: &str) {
        if self.stat.path.as_str() == path {
            if self.links.is_empty() {
                self.availability = WITHDRAWN;
            } else {
                self.stat.path = self.links.remove(0);
            }
        } else {
            self.links.retain(|p| p.as_str() != path);
        }
    }

    /// Project only admitted names. A hidden primary never escapes via version metadata.
    fn visible<R: LocalReadPolicy>(
        mut self,
        mount: &LocalMount<R>,
    ) -> Result<Option<TrackedSource>, Error> {
        let mut paths = Vec::new();
        for p in self.names() {
            if !matches!(
                mount.tracking_name(p).map_err(Error::Backend)?,
                TrackingName::Unobserved
            ) {
                paths.push(p.as_str().to_owned());
            }
        }
        let Some(first) = paths.first() else {
            return Ok(None);
        };
        self.stat.path = RelativePath::new(first.clone()).map_err(|_| Error::Recovery)?;
        Ok(Some(TrackedSource {
            source_id: self.source_id,
            paths,
            availability: self.availability,
            verification: self.verification,
            version: self.digest.map(|digest| ExpectedVersion {
                digest,
                snapshot: self.stat.clone(),
            }),
            stat: self.stat,
        }))
    }
}

/// One committed state. Keep the memory reservation through conversion to a pinned view.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    format: u32,
    library: String,
    generation: u64,
    records: Vec<Record>,
    #[serde(skip)]
    memory: Credit,
}
/// The state may outlive its caller's scratch loan. Pay for it from the same account.
#[derive(Default)]
struct Credit(Option<Holding>);
impl Credit {
    /// Reserve the independent cost of a view or stat walk. Never wait under the writer lock.
    fn reserve(memory_bytes: u64) -> Result<Self, Error> {
        if memory_bytes == 0 {
            return Ok(Self::default());
        }
        let need = Reservation {
            memory_bytes,
            temporary_bytes: 0,
        };
        match Account::current()?.reserve(need, Origin::BeforeVerification)? {
            Decision::Ready(h) => Ok(Self(Some(h))),
            Decision::Waiting(reason) => Err(Error::Waiting(reason)),
        }
    }
}
impl Drop for Credit {
    /// Return only the independent credit. The consumer retains its own prepaid context.
    fn drop(&mut self) {
        if let Some(holding) = &mut self.0 {
            let _ = holding.finish();
        }
    }
}

/// Missing state is valid only before the first operation stream is created.
fn open_state(dir: &File) -> Result<Option<File>, Error> {
    if let Some(file) = native::regular(dir, STATE)? {
        return Ok(Some(file));
    }
    for entry in rustix::fs::Dir::read_from(dir).map_err(|_| Error::Io)? {
        let entry = entry.map_err(|_| Error::Io)?;
        if entry.file_name().to_bytes().ends_with(b".jsonl") {
            let name = entry.file_name().to_str().map_err(|_| Error::OldTracking)?;
            if native::regular(dir, name)?
                .ok_or(Error::Conflict)?
                .metadata()
                .map_err(|_| Error::Io)?
                .len()
                != 0
            {
                return Err(Error::OldTracking);
            }
        }
    }
    Ok(None)
}
/// Inspect an existing home without creating bookkeeping or acquiring the writer lock.
fn existing(root: &File) -> Result<Option<File>, Error> {
    match native::directory(root, "journal") {
        Ok(dir) => open_state(&dir),
        Err(Error::Missing) => Ok(None),
        Err(e) => Err(e),
    }
}
/// Refuse an old home at selection, before any caller can install new content.
pub fn check_tracking_format(root: &File) -> Result<(), Error> {
    existing(root).map(drop)
}

/// Read the generation and its installation timestamp for a selected tuple freshness check.
pub fn tracking_stamp(root: &File, library: &str) -> Result<Option<(u64, SystemTime)>, Error> {
    #[derive(Deserialize)]
    struct Header {
        format: u32,
        library: String,
        generation: u64,
    }
    let Some(file) = existing(root)? else {
        return Ok(None);
    };
    let modified = file
        .metadata()
        .and_then(|m| m.modified())
        .map_err(|_| Error::Io)?;
    let header: Header =
        serde_json::from_reader(BufReader::new(file)).map_err(|_| Error::Recovery)?;
    if header.format != 1 || header.library != library {
        return Err(Error::Context);
    }
    Ok(Some((header.generation, modified)))
}

/// Quote the decoded view, matching indexes, string storage and simultaneous record projection.
fn view_cost(bytes: u64) -> Result<u64, Error> {
    bytes.checked_mul(12).ok_or(Error::Budget)
}

/// Quote resident tracking memory for a selected Query before any tuple payload reads.
pub fn tracking_memory(root: &File) -> Result<u64, Error> {
    existing(root)?.map_or(Ok(0), |file| {
        view_cost(file.metadata().map_err(|_| Error::Io)?.len())
    })
}

impl State {
    /// Decode a bounded descriptor, reserving only costs not covered by a retained context.
    fn load(file: Option<&File>, library: &str, limit: u64, prepaid: u64) -> Result<Self, Error> {
        let Some(file) = file else {
            return Ok(Self {
                format: 1,
                library: library.into(),
                generation: 0,
                records: vec![],
                memory: Credit::default(),
            });
        };
        let bytes = file.metadata().map_err(|_| Error::Io)?.len();
        if bytes > limit {
            return Err(Error::Budget);
        }
        let memory_bytes = view_cost(bytes)?.saturating_sub(prepaid);
        let memory = Credit::reserve(memory_bytes)?;
        let mut state: Self = serde_json::from_reader(BufReader::new(file.take(bytes)))
            .map_err(|_| Error::Recovery)?;
        state.memory = memory;
        if state.format != 1 || state.library != library {
            return Err(Error::Context);
        }
        let mut claims = std::collections::HashSet::new();
        if state
            .records
            .windows(2)
            .any(|pair| pair[0].source_id >= pair[1].source_id)
            || state.records.iter().any(|r| {
                r.stat.backend.library_id != library
                    || !valid_id(&r.source_id)
                    || !matches!(
                        r.availability,
                        Availability::Available | WITHDRAWN | DELETED
                    )
                    || (!r.links.is_empty() && r.stat.file_id.is_none())
                    || r.verification != Verification::stored(&r.digest)
                    || (r.availability == Availability::Available
                        && r.names().any(|path| {
                            !claims.insert((r.stat.backend.mount_id.as_deref(), path.as_str()))
                        }))
                    || r.stat.file_id.as_ref().is_some_and(|f| {
                        f.backend != r.stat.backend
                            || f.volume_id.is_some()
                            || (f.birth_ns.is_none() && f.generation.is_none())
                    })
                    || r.names()
                        .zip(r.links.iter())
                        .any(|(a, b)| a.as_str() >= b.as_str())
            })
        {
            return Err(Error::Recovery);
        }
        Ok(state)
    }

    /// Write the next state under the lane lock. Never expose a short initial file.
    fn commit(&mut self, dir: &File, check: impl Fn() -> Result<(), Error>) -> Result<(), Error> {
        self.generation = self.generation.checked_add(1).ok_or(Error::Budget)?;
        check()?;
        let file = native::create_file(dir, SCRATCH)?;
        let mut output = BufWriter::new(file);
        serde_json::to_writer(&mut output, self).map_err(|_| Error::Io)?;
        output
            .flush()
            .and_then(|_| output.get_ref().sync_all())
            .map_err(|_| Error::Io)?;
        check()?;
        rustix::fs::renameat(dir, SCRATCH, dir, STATE).map_err(|_| Error::Io)?;
        dir.sync_all().map_err(|_| Error::Indeterminate)
    }
}

/// Admit a canonical existing UUID or a registered Source name, never a path component supplied by a page.
fn valid_id(value: &str) -> bool {
    let id = value.strip_prefix("ks_").unwrap_or(value);
    uuid::Uuid::parse_str(id).is_ok_and(|u| {
        u.hyphenated().to_string() == id && (id == value || u.get_version_num() == 7)
    })
}

/// Initialize once before opening a writer stream. Only the lane owner can reclaim scratch.
pub(super) fn initialize(dir: &File, library: &str) -> Result<(), Error> {
    let current = open_state(dir)?;
    if native::regular(dir, SCRATCH)?.is_some() {
        rustix::fs::unlinkat(dir, SCRATCH, rustix::fs::AtFlags::empty()).map_err(|_| Error::Io)?;
    }
    if current.is_none() {
        State::load(None, library, 0, 0)?.commit(dir, || Ok(()))?;
    }
    Ok(())
}

/// Explicit reconciliation controls, independent of scheduling or event continuity.
pub struct ReconcileOptions {
    /// Request verification of every admitted body, even when the stat is unchanged.
    pub verify_bytes: bool,
    /// Report the caller's scheduling intent, never persist it.
    pub schedule: Schedule,
}
/// Current scheduling intent, not a background scheduler.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Schedule {
    /// Local startup or periodic catch-up.
    StartupPeriodic,
    /// Mounted storage with nightly or manual catch-up.
    NightlyManual,
    /// Explicitly requested work only.
    Manual,
}
/// Bounded work and the library state at its completion.
pub struct Reconciled {
    /// Number of listed source names.
    pub observed: u64,
    /// Bodies verified in this run.
    pub verified: u64,
    /// Bodies not checked in this run.
    pub pending: u64,
    /// Failed body checks.
    pub failed: u64,
    /// Checks unsupported by the backend.
    pub unsupported: u64,
    /// Entries pruned by the corpus filter.
    pub excluded: u64,
    /// Only a complete listing can commit a new state.
    pub complete: bool,
    /// Selected state version, unchanged on a partial or identical listing.
    pub generation: u64,
    /// Scheduling intent supplied by the caller.
    pub schedule: Schedule,
    refusals: HashMap<String, BackendError>,
    _memory: Credit,
}
impl Reconciled {
    /// Return this run's refusal for an ID in its selected generation. A later reader must
    /// make its own decision. No retry through an extractor is allowed in the same run.
    pub fn body_refusal(&self, source_id: &str) -> Option<BackendError> {
        self.refusals.get(source_id).copied()
    }
}

/// Preserve watch refusal classifications without treating missing coverage as success.
fn watch_error(e: knowledge_local::WatchError) -> Error {
    use knowledge_local::WatchError;
    match e {
        WatchError::Admission(e) => Error::Admission(e),
        WatchError::WaitingMemory => Error::Waiting(knowledge_core::admission::Waiting::Memory),
        WatchError::Budget => Error::Budget,
        WatchError::Backend(e) => Error::Backend(e),
        WatchError::Unsupported => Error::Unsupported,
        WatchError::QuiescenceUnknown => Error::Indeterminate,
        _ => Error::Backend(BackendError::Unavailable(Unavailable::Changed)),
    }
}

/// Effective library rules for exactly one admitted walk. A named action adds one
/// direct observation, never a directory or another corpus permission.
struct Selection<'a, R: LocalReadPolicy> {
    mount: &'a LocalMount<R>,
    filter: CorpusFilter,
    direct: Option<&'a RelativePath>,
    scope: String,
    marker: [u64; 7],
    _memory: Credit,
}
impl<R: LocalReadPolicy> Selection<'_, R> {
    /// Use the same rules for prior names, final checks and projection. Local still enforces
    /// the account and child-library boundaries on every directly selected name.
    fn name(&self, path: &RelativePath) -> Result<TrackingName, Error> {
        if self.direct != Some(path) && self.filter.excludes(path.as_str()) {
            return Ok(TrackingName::Unobserved);
        }
        self.mount.tracking_name(path).map_err(Error::Backend)
    }

    /// The source stamp includes the size of the exact selected marker.
    fn marker_bytes(&self) -> u64 {
        self.marker[1]
    }
}

/// Metadata-only access for the removal's already admitted home and exact exclusion revision.
struct RemovalScope<'a, P: WritePolicy> {
    store: &'a Store<P>,
    write: WriteContext,
    read: CurrentAdmission,
}
impl<P: WritePolicy> LocalReadPolicy for RemovalScope<'_, P> {
    /// Refuse before the next observation if the writer's actual native owner changed.
    fn decide(&self) -> ReadDecision {
        if self.store.live(&self.write).is_ok() {
            ReadDecision::Admit(self.read.clone())
        } else {
            ReadDecision::Deny
        }
    }
}

impl<P: WritePolicy> Store<P> {
    /// Recheck the physical selection and the full live read scope around every view.
    fn scope_of<R: LocalReadPolicy>(
        &self,
        mount: &LocalMount<R>,
        p: &Preflight<'_>,
    ) -> Result<String, Error> {
        native::bound(&self.path, &self.root)?;
        if mount.context().library_id != self.library
            || (mount.context().mount_id.is_none()
                && mount.root_identity().map_err(Error::Backend)? != held_id(&self.root)?)
        {
            return Err(Error::Context);
        }
        mount
            .read_scope(p.budget, p.holding)
            .map_err(Error::Backend)
    }

    /// Open only the marker in this selected home. An absent marker is not an empty rule list.
    fn tracking_marker(&self) -> Result<(File, [u64; 7]), Error> {
        let file = native::regular(&self.root, knowledge_core::manifest::MANIFEST_FILE_NAME)?
            .ok_or(Error::Context)?;
        let meta = file.metadata().map_err(|_| Error::Io)?;
        Ok((file, knowledge_local::source_stamp(&meta)))
    }

    /// Bind the library's actual index rules once for all tracking callers, including implicit
    /// walks. Reuse a matching paid matcher, but never accept a caller's omission as full coverage.
    fn selection<'a, R: LocalReadPolicy>(
        &self,
        mount: &'a LocalMount<R>,
        p: &Preflight<'_>,
        bounds: &Bounds,
        direct: Option<&'a RelativePath>,
    ) -> Result<Selection<'a, R>, Error> {
        /// Only the marker fields that affect the library identity and corpus matcher.
        #[derive(Deserialize)]
        struct Rules {
            library_id: String,
            text_root: Option<knowledge_core::manifest::TextRoot>,
            #[serde(default)]
            index_exclude: Vec<String>,
        }
        let scope = self.scope_of(mount, p)?;
        let (file, marker) = self.tracking_marker()?;
        if marker[1] > bounds.control() {
            return Err(Error::Budget);
        }
        let rules: Rules = serde_json::from_reader(BufReader::new(file.take(marker[1])))
            .map_err(|_| Error::Context)?;
        if rules.library_id != self.library {
            return Err(Error::Context);
        }
        let root = rules
            .text_root
            .unwrap_or(knowledge_core::manifest::TextRoot::Wiki);
        let fingerprint = CorpusFilter::fingerprint_for(&rules.index_exclude, root);
        let (filter, memory) = if mount.corpus_fingerprint() == fingerprint.as_deref() {
            (mount.corpus_filter().clone(), Credit::default())
        } else {
            if mount.corpus_fingerprint().is_some() {
                return Err(Error::Context);
            }
            let credit = Credit::reserve(CorpusFilter::MEMORY_BYTES)?;
            let filter =
                CorpusFilter::compile(&rules.index_exclude, root).map_err(|_| Error::Context)?;
            (filter, credit)
        };
        Ok(Selection {
            mount,
            filter,
            direct,
            scope,
            marker,
            _memory: memory,
        })
    }

    /// Reject a changed root, admission or library rule before selecting or installing a view.
    fn check_selection<R: LocalReadPolicy>(
        &self,
        selected: &Selection<'_, R>,
        p: &Preflight<'_>,
    ) -> Result<(), Error> {
        if self.tracking_marker()?.1 != selected.marker
            || self.scope_of(selected.mount, p)? != selected.scope
        {
            return Err(Error::Context);
        }
        Ok(())
    }

    /// Read one selected state under actual read admission, without creating a lane or granting access to bytes.
    pub fn snapshot<R: LocalReadPolicy>(
        &self,
        mount: &LocalMount<R>,
        p: &Preflight<'_>,
    ) -> Result<TrackingSnapshot, Error> {
        self.snapshot_funded(mount, p, None)
    }

    /// Use the unused part of a context holding after its other metadata costs.
    /// The caller retains that holding until the last view consumer is gone.
    pub fn snapshot_funded<R: LocalReadPolicy>(
        &self,
        mount: &LocalMount<R>,
        p: &Preflight<'_>,
        context: Option<(&Holding, u64)>,
    ) -> Result<TrackingSnapshot, Error> {
        let bounds = Bounds::new(p)?;
        let prepaid = match context {
            Some((credit, used)) => credit
                .remaining()?
                .memory_bytes
                .checked_sub(used)
                .ok_or(Error::Budget)?,
            None => 0,
        };
        let scope = self.scope_of(mount, p)?;
        let file = existing(&self.root)?;
        let state = State::load(file.as_ref(), &self.library, bounds.bytes, prepaid)?;
        let mut records = Vec::new();
        let backend = mount.context();
        for item in state.records {
            bounds.check()?;
            if item.stat.backend == backend
                && let Some(record) = item.visible(mount)?
            {
                records.push(record);
            }
        }
        if self.scope_of(mount, p)? != scope {
            return Err(Error::Context);
        }
        Ok(TrackingSnapshot {
            generation: state.generation,
            records,
            file,
            _memory: state.memory,
        })
    }

    /// Check the descriptor retained by an admitted consumer before reading its next page.
    pub fn check_view(&self, view: &TrackingSnapshot) -> Result<(), Error> {
        native::bound(&self.path, &self.root)?;
        if !view.is_current(&self.root)? {
            return Err(Error::Backend(BackendError::Unavailable(
                Unavailable::Changed,
            )));
        }
        Ok(())
    }

    /// Return false on a newer state. A changed root or read admission is an error, not a newer view.
    pub fn tracking_is_current<R: LocalReadPolicy>(
        &self,
        mount: &LocalMount<R>,
        generation: u64,
        p: &Preflight<'_>,
    ) -> Result<bool, Error> {
        Ok(self.snapshot(mount, p)?.generation == generation)
    }

    /// Reconcile one selected backend under the shared lane. Partial listings never alter the state.
    pub fn reconcile_local<R: LocalReadPolicy>(
        &self,
        mount: &LocalMount<R>,
        options: ReconcileOptions,
        p: &Preflight<'_>,
    ) -> Result<Reconciled, Error> {
        self.reconcile_selected(mount, options, p, None)
            .map(|(report, _)| report)
    }

    /// Reconcile the filtered library and one independently authorized import. Return only the
    /// import's live row, never an expanded corpus. Supply the action's direct read mount, not a
    /// corpus reader. A partial walk cannot issue a receipt. The caller still verifies the bytes.
    pub fn reconcile_original<R: LocalReadPolicy>(
        &self,
        mount: &LocalMount<R>,
        path: &RelativePath,
        options: ReconcileOptions,
        p: &Preflight<'_>,
    ) -> Result<(Reconciled, TrackingSnapshot), Error> {
        let (report, receipt) = self.reconcile_selected(mount, options, p, Some(path))?;
        Ok((report, receipt.ok_or(Error::Conflict)?))
    }

    /// Bind one selection and commit only a complete, revalidated walk under the existing lane.
    fn reconcile_selected<R: LocalReadPolicy>(
        &self,
        mount: &LocalMount<R>,
        options: ReconcileOptions,
        p: &Preflight<'_>,
        direct: Option<&RelativePath>,
    ) -> Result<(Reconciled, Option<TrackingSnapshot>), Error> {
        let b = Bounds::new(p)?;
        let context = self.gate()?;
        let receipt_credit = if let Some(path) = direct {
            self.scoped(path.as_str(), &context)?;
            if mount.context().mount_id.is_some() || !original_path(path.as_str()) {
                return Err(Error::Context);
            }
            Credit::reserve(2048 + 8 * path.as_str().len() as u64)?
        } else {
            Credit::default()
        };
        let selection = self.selection(mount, p, &b, direct)?;
        let lane = self.lane()?;
        let file = open_state(&lane.journal)?.ok_or(Error::Recovery)?;
        let mut state = State::load(
            Some(&file),
            &self.library,
            b.bytes - selection.marker_bytes(),
            0,
        )?;
        let (mut report, next) = Self::resolve(&state, &file, &b, &selection, p, options)?;
        let check = || {
            b.check()?;
            self.live(&context)?;
            self.check_selection(&selection, p)
        };
        check()?;
        if let Some(next) = next {
            state.records = next;
            state.commit(&lane.journal, check)?;
            report.generation = state.generation;
        }
        let receipt = if let Some(path) = direct
            && report.complete
        {
            let mut row = state
                .records
                .into_iter()
                .find(|r| r.owns(path.as_str()))
                .ok_or(Error::Conflict)?;
            row.stat.path = path.clone();
            row.links.clear();
            let record = row.visible(mount)?.ok_or(Error::Context)?;
            check()?;
            Some(TrackingSnapshot {
                records: vec![record],
                generation: state.generation,
                file: Some(open_state(&lane.journal)?.ok_or(Error::Recovery)?),
                _memory: receipt_credit,
            })
        } else {
            None
        };
        Ok((report, receipt))
    }

    /// Resolve a whole admitted walk in memory. A removal can withdraw its actual occupant before
    /// the single commit. An incomplete walk or identical set of records supplies no replacement.
    fn resolve<R: LocalReadPolicy>(
        state: &State,
        file: &File,
        b: &Bounds,
        selection: &Selection<'_, R>,
        p: &Preflight<'_>,
        options: ReconcileOptions,
    ) -> Result<(Reconciled, Option<Vec<Record>>), Error> {
        let remaining = (b.bytes - selection.marker_bytes())
            .checked_sub(file.metadata().map_err(|_| Error::Io)?.len())
            .ok_or(Error::Budget)?;
        let mut report = Reconciled {
            observed: 0,
            verified: 0,
            pending: 0,
            failed: 0,
            unsupported: 0,
            excluded: 0,
            complete: false,
            generation: state.generation,
            schedule: options.schedule,
            refusals: HashMap::new(),
            _memory: Credit::default(),
        };
        let mut files = Vec::new();
        let mut groups: BTreeMap<(u64, u64), Vec<StatSnapshot>> = BTreeMap::new();
        let mut space = b.memory / 2;
        let budget = Budget {
            max_bytes: remaining,
            max_memory_bytes: b.memory / 4,
            ..p.budget
        };
        let mut observe = |stat: StatSnapshot, key| {
            space = space
                .checked_sub(2048 + 8 * stat.path.as_str().len() as u64)
                .ok_or(BackendError::BudgetExhausted)?;
            // A live inode alone cannot keep two names together across later partial walks.
            if stat.file_id.is_some() {
                groups.entry(key).or_default().push(stat);
            } else {
                files.push(vec![stat]);
            }
            report.observed += 1;
            Ok(())
        };
        let (listing, coverage) = selection
            .mount
            .visit_corpus(&selection.filter, budget, p.holding, |entry, key| {
                if entry.kind == EntryKind::File && entry.path.as_str() != "omni-knowledge.json" {
                    observe(entry.stat.snapshot.ok_or(BackendError::Io)?, key)?;
                }
                Ok(())
            })
            .map_err(Error::Backend)?;
        report.excluded = coverage.excluded;
        b.check()?;
        let Enumeration::Complete { mut progress, .. } = listing else {
            return Ok((report, None));
        };
        // Probe only the named target skipped by the matcher. Never descend into its excluded
        // directory during enumeration or count this direct observation as full coverage.
        if let Some(path) = selection.direct
            && selection.filter.excludes(path.as_str())
        {
            progress.bytes_read = progress
                .bytes_read
                .checked_add(path.as_str().len() as u64)
                .ok_or(Error::Budget)?;
            if progress.examined >= budget.max_files || progress.bytes_read > budget.max_bytes {
                return Err(Error::Budget);
            }
            let TrackingName::File(stat, key) = selection.name(path)? else {
                return Err(Error::Context);
            };
            observe(*stat, key).map_err(Error::Backend)?;
        }
        report.complete = true;
        // The state, directory entries and body reads share the same input ceiling and deadline.
        let body = Bounds {
            bytes: remaining
                .checked_sub(progress.bytes_read)
                .ok_or(Error::Budget)?,
            ..*b
        };
        files.extend(groups.into_values());
        for names in &mut files {
            names.sort_unstable_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
        }
        let mut next = reconcile(
            &state.records,
            &files,
            selection,
            options.verify_bytes.then_some(p),
            &mut report,
            &body,
            coverage.full,
        )?;
        next.sort_unstable_by(|a, b| a.source_id.cmp(&b.source_id));
        // The listing loan covers construction. A returned report can outlive that loan.
        // Each bucket holds a canonical ID (at most 39 bytes), its string and a typed error.
        report._memory = Credit::reserve(report.refusals.capacity() as u64 * 128)?;
        body.check()?;
        Ok((report, (state.records != next).then_some(next)))
    }

    /// Acknowledge hints only after a complete catch-up with no concurrent event.
    pub fn reconcile_watched<R: LocalReadPolicy>(
        &self,
        watch: &mut knowledge_local::HintWatch<'_, R>,
        options: ReconcileOptions,
        p: &Preflight<'_>,
    ) -> Result<Reconciled, Error> {
        let before = watch.poll().map_err(watch_error)?;
        let result = self.reconcile_local(watch.mount(), options, p)?;
        let after = watch.poll().map_err(watch_error)?;
        if result.complete && before.epoch == after.epoch && after.coverage_complete {
            watch
                .acknowledge_reconciliation(after.epoch)
                .map_err(watch_error)?;
        }
        Ok(result)
    }

    /// Serialize an authorized external create or deliberate removal with reconciliation.
    /// Validate the original name again after withdrawing it and before the caller's effect.
    pub fn with_tracking_effect<T, E: From<Error>>(
        &self,
        path: &str,
        removal: bool,
        effect: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let c = self.gate()?;
        if c.raw_original_writes {
            // The native action owner has already selected an ordinary original. It need not be
            // in a publication directory, but can never be the marker or Storage's own evidence.
            self.scoped(path, &c)?;
            if path == "omni-knowledge.json"
                || path.starts_with("journal/")
                || path.split('/').any(|part| matches!(part, ".git" | ".omni"))
            {
                return Err(Error::Context.into());
            }
        } else {
            self.selected(path, &c)?;
        }
        let lane = self.lane()?;
        self.tracked_effect(&lane, path, removal, || self.live(&c), effect)
    }

    /// Resolve intervening saves, moves and splits before a deliberate removal. No nested lane
    /// or intermediate commit is permitted. Return the scratch credit through the effect.
    fn resolve_removal(
        &self,
        state: &mut State,
        file: &File,
        path: &str,
        held: &File,
    ) -> Result<Option<(Credit, [u64; 7])>, Error> {
        let write = self.gate()?;
        self.scoped(path, &write)?;
        let outside_scope = write
            .outside_scope
            .iter()
            .map(String::as_str)
            .chain(knowledge_local::BOOKKEEPING)
            .map(|p| RelativePath::new(p).map_err(|_| Error::Context))
            .collect::<Result<Vec<_>, _>>()?;
        let read = CurrentAdmission {
            library_id: self.library.clone(),
            mount_id: None,
            revision: write.revision,
            locality: LocalityPremise::OrdinaryLocal,
            outside_scope,
        };
        let mount = LocalMount::from_selected_directory(
            &self.path,
            self.root.try_clone().map_err(|_| Error::Io)?,
            &self.library,
            None,
            RemovalScope {
                store: self,
                write,
                read,
            },
        )
        .map_err(|_| Error::Context)?;
        let bound = |records: &[Record]| -> Result<bool, Error> {
            let Some(record) = records.iter().find(|r| r.owns(path)) else {
                return Ok(false);
            };
            let mut stat = record.stat.clone();
            stat.path = RelativePath::new(path).map_err(|_| Error::Invalid)?;
            match mount.check_held_snapshot(held, &stat, ORIGINAL_BUDGET) {
                Ok(()) => Ok(true),
                Err(BackendError::Unavailable(Unavailable::Changed)) => Ok(false),
                Err(error) => Err(Error::Backend(error)),
            }
        };
        // A still-current claim needs only withdrawal, not a new reconciliation of the whole
        // library between two removals in one publication.
        if bound(&state.records)? {
            return Ok(None);
        }
        let scratch = Credit::reserve(ORIGINAL_BUDGET.max_memory_bytes)?;
        let preflight = Preflight {
            holding: scratch.0.as_ref().ok_or(Error::Budget)?,
            budget: ORIGINAL_BUDGET,
        };
        let b = Bounds::new(&preflight)?;
        let target = RelativePath::new(path).map_err(|_| Error::Invalid)?;
        let selection = self.selection(&mount, &preflight, &b, Some(&target))?;
        let (report, next) = Self::resolve(
            state,
            file,
            &b,
            &selection,
            &preflight,
            ReconcileOptions {
                verify_bytes: false,
                schedule: Schedule::Manual,
            },
        )?;
        self.check_selection(&selection, &preflight)?;
        if !report.complete || !bound(next.as_deref().unwrap_or(&state.records))? {
            return Err(Error::Conflict);
        }
        if let Some(next) = next {
            state.records = next;
        }
        Ok(Some((scratch, selection.marker)))
    }

    /// Withdraw one live claim before an effect, while retaining all other names and the old descriptor.
    pub(super) fn tracked_effect<T, E: From<Error>>(
        &self,
        lane: &Lane,
        path: &str,
        removal: bool,
        check: impl Fn() -> Result<(), Error>,
        effect: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let current = || {
            let (parent, name) = native::parent(&self.root, path, false)?;
            native::regular(&parent, &name)
        };
        let held = current()?;
        if held.is_some() != removal {
            return Err(Error::Conflict.into());
        }
        let file = open_state(&lane.journal)?.ok_or(Error::Recovery)?;
        let mut state = State::load(Some(&file), &self.library, u64::MAX, 0)?;
        let walk = if let Some(original) = &held
            && original_path(path)
            && state
                .records
                .iter()
                .any(|r| r.stat.backend.mount_id.is_none() && r.availability != DELETED)
        {
            check()?;
            self.resolve_removal(&mut state, &file, path, original)?
        } else {
            None
        };
        let check = || {
            check()?;
            if let Some((_, marker)) = &walk
                && self.tracking_marker()?.1 != *marker
            {
                return Err(Error::Context);
            }
            Ok(())
        };
        let matched = state.records.iter().position(|r| r.owns(path));
        let old = if let Some(i) = matched {
            let old = state.records[i].clone();
            state.records[i].withdraw(path);
            state.commit(&lane.journal, check)?;
            Some((i, old))
        } else {
            None
        };
        let unchanged = || -> Result<bool, Error> {
            Ok(current()?.as_ref().map(held_id).transpose()?
                == held.as_ref().map(held_id).transpose()?)
        };
        check()?;
        if !unchanged()? {
            return Err(Error::Conflict.into());
        }
        let result = effect();
        if result.is_err()
            && removal
            && let Some((i, record)) = old
            && unchanged()?
        {
            state.records[i] = record;
            state.commit(&lane.journal, check)?;
        }
        result
    }
}

/// A direct observation selects a source, never an annotation, marker or internal name.
fn original_path(path: &str) -> bool {
    path != knowledge_core::manifest::MANIFEST_FILE_NAME
        && !knowledge_local::BOOKKEEPING
            .iter()
            .any(|dir| Path::new(path).starts_with(dir))
}

/// Assign names to IDs in evidence order, never by digest. Retain every displaced ID.
fn reconcile<R: LocalReadPolicy>(
    old: &[Record],
    files: &[Vec<StatSnapshot>],
    selection: &Selection<'_, R>,
    verify: Option<&Preflight<'_>>,
    report: &mut Reconciled,
    b: &Bounds,
    full: bool,
) -> Result<Vec<Record>, Error> {
    let mount = selection.mount;
    let backend = mount.context();
    let names: HashMap<_, _> = files
        .iter()
        .enumerate()
        .flat_map(|(i, group)| group.iter().map(move |s| (s.path.as_str(), (i, s))))
        .collect();
    let mut ids = vec![None; files.len()];
    let mut claimed = vec![false; old.len()];
    let relevant = |r: &Record| r.stat.backend == backend && r.availability != DELETED;
    // R1: reserve qualified identities across the entire listing before considering paths.
    let mut evidence = HashMap::new();
    for (i, g) in files.iter().enumerate() {
        if let Some(f) = &g[0].file_id
            && evidence
                .insert((&f.file_id, f.birth_ns, &f.generation), i)
                .is_some()
        {
            return Err(Error::Conflict);
        }
    }
    for (j, r) in old.iter().enumerate().filter(|(_, r)| relevant(r)) {
        if let Some(f) = &r.stat.file_id
            && let Some(&i) = evidence.get(&(&f.file_id, f.birth_ns, &f.generation))
        {
            if ids[i].replace(j).is_some() {
                return Err(Error::Recovery);
            }
            claimed[j] = true;
        }
    }
    // Resolve each old name before spending its ID. Only an observed vacancy ends a claim.
    let mut hidden = vec![Vec::new(); old.len()];
    let mut absent = Vec::new();
    for (j, r) in old.iter().enumerate().filter(|(_, r)| relevant(r)) {
        let mut candidates = Vec::new();
        for path in r.names() {
            b.check()?;
            if let Some(&(i, _)) = names.get(path.as_str()) {
                candidates.push(i);
                continue;
            }
            let sample = selection.name(path)?;
            match sample {
                TrackingName::Unobserved => hidden[j].push(path.clone()),
                TrackingName::File(..) => return Err(Error::Conflict),
                _ => absent.push((path, sample)),
            }
        }
        if claimed[j] || r.availability != Availability::Available {
            continue;
        }
        // R2 requires a single file at the entry's names and no unobserved claim.
        candidates.sort_unstable();
        candidates.dedup();
        if hidden[j].is_empty()
            && let [i] = candidates.as_slice()
            && ids[*i].is_none()
        {
            ids[*i] = Some(j);
            claimed[j] = true;
        }
    }
    let mut next = Vec::with_capacity(old.len().max(files.len()));
    let mut bytes = b.bytes;
    for (i, group) in files.iter().enumerate() {
        b.check()?;
        let prior = ids[i].map(|j| &old[j]);
        let stat = &group[0];
        let source_id = prior
            .map(|r| r.source_id.clone())
            .unwrap_or_else(|| format!("ks_{}", uuid::Uuid::now_v7()));
        // A hidden primary changes the name used to read bytes, not the file's stat.
        let mut digest = prior
            .filter(|r| {
                let mut previous = r.stat.clone();
                previous.path.clone_from(&stat.path);
                previous == *stat
            })
            .and_then(|r| r.digest.clone());
        if let Some(p) = verify.filter(|_| stat.size_bytes <= bytes) {
            bytes -= stat.size_bytes;
            match mount.verify(&stat.path, p.budget, p.holding) {
                Ok(v) if v.snapshot == *stat => {
                    digest = Some(v.digest);
                    report.verified += 1;
                }
                Ok(_) => return Err(Error::Conflict),
                Err(e) => {
                    report.refusals.insert(source_id.clone(), e);
                    report.failed += 1;
                    report.unsupported +=
                        u64::from(e == BackendError::Unavailable(Unavailable::Unsupported));
                }
            }
        } else {
            report.pending += 1;
        }
        let verification = Verification::stored(&digest);
        let mut paths = group.iter().map(|s| s.path.clone()).collect::<Vec<_>>();
        if let Some(j) = ids[i]
            && old[j].availability == Availability::Available
        {
            paths.append(&mut hidden[j]);
        }
        paths.sort_unstable_by(|a, b| a.as_str().cmp(b.as_str()));
        let mut stat = stat.clone();
        stat.path = paths.remove(0);
        next.push(Record {
            source_id,
            stat,
            links: paths,
            digest,
            verification,
            availability: Availability::Available,
        });
    }
    // R5: retain only unobserved live names. A last known location is not a live claim.
    for (j, r) in old.iter().enumerate().filter(|(j, _)| !claimed[*j]) {
        let mut kept = r.clone();
        if relevant(r) {
            if hidden[j].is_empty() {
                kept.availability = if full { DELETED } else { WITHDRAWN };
            } else if kept.availability == Availability::Available {
                kept.stat.path = hidden[j].remove(0);
                kept.links = std::mem::take(&mut hidden[j]);
            }
        }
        next.push(kept);
    }
    // Check the listed winners as well as every lost name after body work. A newly hidden
    // ancestor, a changed obstruction or a substituted file invalidates this whole decision.
    for stat in files.iter().flatten() {
        b.check()?;
        if !matches!(selection.name(&stat.path)?,
            TrackingName::File(current, _) if *current == *stat)
        {
            return Err(Error::Conflict);
        }
    }
    for (path, sample) in absent {
        b.check()?;
        if selection.name(path)? != sample {
            return Err(Error::Conflict);
        }
    }
    Ok(next)
}
