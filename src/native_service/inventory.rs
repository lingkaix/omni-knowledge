//! Selected native file views and admitted record pages. IDs alone never grant access.
#[path = "inventory_job.rs"]
mod job;
#[cfg(test)]
#[path = "inventory_tests.rs"]
mod tests;
use super::source::refused_error;
use super::*;
pub use job::{
    EncodedResponse, NativeBm25Run, NativeCorpusCoverage, NativeCorpusDraft, NativeCorpusError,
    NativeCorpusProgress, NativeCorpusRetirement, NativeMetadataRun, NativePartitionResult,
    NativeQueryAnnotations, NativeQueryController, NativeQueryEmbedding, NativeQueryInputs,
    NativeQueryLibrary, NativeQueryLibraryInput, NativeQueryLoans, NativeQueryPageLoan,
    NativeQueryPageRefusal, NativeQueryPartition, NativeQueryPartitionPage, NativeQuerySource,
    NativeQueryStage, NativeQueryStageRefusal, NativeQueryStageResources, NativeQueryStep,
    NativeRefreshJob, NativeRefreshScopeError, NativeScanOccurrence, NativeScanRun,
    NativeSemanticRun, NativeTupleQuery, NativeTupleRead, NativeWholeSemanticRun,
};
pub(super) use job::{RefreshCause, parse_frontmatter_fields};
use knowledge_core::{
    admission::Holding,
    backend::{Availability, Budget},
};
use knowledge_local::{
    CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, ReadDecision,
};
use knowledge_storage::{
    Preflight, ReconcileOptions, Reconciled, Schedule, Store, TrackedSource, TrackingSnapshot,
    WriteContext, WritePolicy,
};
use omni_service::authority::SelectionLease;
use std::sync::Arc;
/// A partial native scan leaves the previous corpus selected.
#[derive(Debug)]
pub(crate) struct IncompleteInventory;
impl std::fmt::Display for IncompleteInventory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("native inventory scan is partial; previous generation remains selected")
    }
}
impl std::error::Error for IncompleteInventory {}

/// Actual native inventory owner, immutable context epoch and complete persisted scan.
/// This is neither a serialized observation nor permission to select another library/receiver.
pub struct NativeInventory {
    owner: Arc<InventoryOwner>,
}
/// Drop only after the owner's actual metadata/FD fields. Holding itself deliberately does not
/// auto-release: this small guard finishes known-settled synchronous inventory ownership only.
struct InventoryCredit(Option<Holding>);
impl std::ops::Deref for InventoryCredit {
    type Target = Holding;
    fn deref(&self) -> &Holding {
        self.0.as_ref().expect("owned inventory credit")
    }
}
impl InventoryCredit {
    fn into_holding(mut self) -> Holding {
        self.0.take().expect("owned inventory credit")
    }
}
impl Drop for InventoryCredit {
    fn drop(&mut self) {
        if let Some(holding) = &mut self.0 {
            let _ = holding.finish();
        }
    }
}
/// Quote the policy and path copies retained alongside the separately quoted state.
fn inventory_context_memory(
    root: &Path,
    library: &wire::Id,
    text_root: &str,
    actual: &LocalPolicy,
) -> Option<u64> {
    actual
        .excluded_paths
        .iter()
        .try_fold(0u64, |n, p| {
            n.checked_add(128)?
                .checked_add((p.as_str().len() as u64).checked_mul(16)?)
        })
        .and_then(|n| {
            n.checked_add(
                (root.as_os_str().len() as u64
                    + text_root.len() as u64
                    + library.as_str().len() as u64)
                    .checked_mul(16)?,
            )
        })
        .and_then(|n| n.checked_add(1024 * 1024))
}
/// Keep the selection, read lease and actual credit alive through the last dependent source.
struct InventoryOwner {
    store: Store<InventoryPolicy>,
    view: TrackingSnapshot,
    mount: LocalMount<InventoryPolicy>,
    policy: InventoryPolicy,
    scan: String,
    root: (u64, u64),
    check_budget: Budget,
    input_bytes: u64,
    input_objects: u64,
    excluded: u64,
    // Current opaque owner epoch and actual context credit survive every dependent page/source.
    // Never retain a Permit here: a source's delivery checks may retain this inventory.
    _funding: InventoryCredit,
}
impl InventoryOwner {
    pub(super) fn path_excluded(&self, path: &str) -> bool {
        self.mount.corpus_excludes(path)
            || self.policy.0.read.outside_scope.iter().any(|p| {
                path == p.as_str()
                    || path
                        .strip_prefix(p.as_str())
                        .is_some_and(|tail| tail.starts_with('/'))
            })
    }
}
#[derive(Clone)]
struct InventoryPolicy(Arc<PolicyOwner>);
/// Bind both Storage and Local admission to the same native selection epoch.
struct PolicyOwner {
    lease: SelectionLease,
    context_bytes: u64,
    write: WriteContext,
    read: CurrentAdmission,
}
impl WritePolicy for InventoryPolicy {
    fn current(&self) -> std::result::Result<WriteContext, knowledge_storage::Error> {
        self.0
            .lease
            .check()
            .map_err(|_| knowledge_storage::Error::Context)?;
        Ok(self.0.write.clone())
    }
}
impl LocalReadPolicy for InventoryPolicy {
    fn decide(&self) -> ReadDecision {
        if self.0.lease.check().is_err() {
            ReadDecision::Deny
        } else {
            ReadDecision::Admit(self.0.read.clone())
        }
    }
}
/// Bounded range of records within one immutable, paid view.
pub struct NativeInventoryPage {
    page: Arc<PageOwner>,
}
/// A prepaid window of record ordinals and the selection status at page admission.
struct PageOwner {
    range: std::ops::Range<usize>,
    issue: Option<knowledge_storage::Error>,
    newer: bool,
    inventory: Arc<InventoryOwner>,
    _funding: InventoryCredit,
}
/// An actual row in the selected state, not a caller-manufactured ID/stat DTO.
/// Its stable asset identity is still DATA; opening requires a separate current native read permit.
pub struct NativeObservedSource {
    page: Arc<PageOwner>,
    row: usize,
}
impl NativeInventoryPage {
    /// Next ordinal within this view. Never a file position.
    pub fn next_offset(&self) -> u64 {
        self.page.range.end as u64
    }
    /// Paging the already charged view does no further payload I/O.
    pub fn read_bytes(&self) -> u64 {
        0
    }
    /// Records visited by this page.
    pub fn read_objects(&self) -> u64 {
        self.page.range.len() as u64
    }
    /// True after the last admitted record of this view.
    pub fn complete(&self) -> bool {
        self.page.range.end == self.page.inventory.view.records.len()
    }
    /// A newer selection exists. This page still contains only the original pinned records.
    pub fn newer_available(&self) -> bool {
        self.page.newer
    }
    /// Selection failures other than ordinary replacement prevent consumption.
    pub fn issue(&self) -> Option<&knowledge_storage::Error> {
        self.page.issue.as_ref()
    }
    /// Consume the page once; unavailable claims never become current producer inputs.
    /// Metadata remains shared/paid rather than copied into a resident corpus table.
    pub fn into_sources(self) -> impl Iterator<Item = NativeObservedSource> {
        Self::source_rows(self.page)
    }
    /// Stream borrowed-page handles while retaining the page object for affine funding recovery.
    /// Returned row handles still own the SAME actual paid metadata, not copies or DTO grants.
    pub fn sources(&self) -> impl Iterator<Item = NativeObservedSource> {
        Self::source_rows(self.page.clone())
    }
    /// Live metadata includes unverified and unreadable bodies but never a withdrawn name.
    pub fn observations(&self) -> impl Iterator<Item = NativeObservedSource> {
        self.sources()
    }
    /// Recover this ONE actual holding without global release/reserve, only after every row/source
    /// dependent is gone. Refusal returns the owning page unchanged. No credit refund/pool exists.
    pub fn into_funding(self) -> std::result::Result<Holding, Self> {
        let owner = Arc::try_unwrap(self.page).map_err(|page| Self { page })?;
        let PageOwner {
            inventory,
            _funding,
            ..
        } = owner;
        drop(inventory);
        Ok(_funding.into_holding())
    }
    /// Borrow only live rows from this page without copying the resident metadata.
    fn source_rows(page: Arc<PageOwner>) -> impl Iterator<Item = NativeObservedSource> {
        page.range.clone().filter_map(move |row| {
            let observation = &page.inventory.view.records[row];
            (page.issue.is_none()
                && observation.availability == Availability::Available
                && !page.inventory.path_excluded(observation.stat.path.as_str()))
            .then(|| NativeObservedSource {
                page: page.clone(),
                row,
            })
        })
    }
}
impl NativeObservedSource {
    /// Stable independently observed M1 asset data identity, not a path/content hash.
    pub fn source_id(&self) -> &str {
        &self.observation().source_id
    }
    /// Actual metadata observation; borrowing it creates no source read/write permission.
    pub fn observation(&self) -> &TrackedSource {
        &self.page.inventory.view.records[self.row]
    }
    pub(super) fn check_file(&self, file: &File) -> Result<()> {
        let inventory = &self.page.inventory;
        inventory.policy.0.lease.check().map_err(refused_error)?;
        inventory.mount.check_held_snapshot(
            file,
            &self.observation().stat,
            inventory.check_budget,
        )?;
        Ok(())
    }
    pub(super) fn check_permit(&self, permit: &Permit) -> Result<()> {
        self.page
            .inventory
            .policy
            .0
            .lease
            .check_permit(permit)
            .map_err(refused_error)?;
        Ok(())
    }
}
impl NativeInventory {
    /// The incoming holding covers the complete page plus wrapper before native inspection.
    pub fn page(
        &self,
        offset: u64,
        budget: Budget,
        funding: Holding,
    ) -> Result<NativeInventoryPage> {
        self.page_owning(offset, budget, funding)
            .map_err(|(cause, funding)| {
                drop(InventoryCredit(Some(funding)));
                cause
            })
    }
    /// Return the incoming loan on refusal so the aggregate caller can recover it.
    pub(super) fn page_owning(
        &self,
        offset: u64,
        budget: Budget,
        funding: Holding,
    ) -> std::result::Result<NativeInventoryPage, (anyhow::Error, Holding)> {
        let range = (|| -> Result<_> {
            anyhow::ensure!(
                funding.remaining()?.memory_bytes
                    >= budget
                        .max_memory_bytes
                        .checked_add(128 * 1024)
                        .context("inventory page envelope overflow")?,
                "native inventory page is not fully prepaid"
            );
            self.owner.policy.0.lease.check().map_err(refused_error)?;
            let start = usize::try_from(offset)?;
            let count = self.owner.view.records.len();
            anyhow::ensure!(
                start <= count && budget.max_files > 0 && budget.max_millis > 0,
                knowledge_storage::Error::Budget
            );
            Ok(start
                ..start
                    .saturating_add(usize::try_from(budget.max_files)?)
                    .min(count))
        })();
        let range = match range {
            Ok(value) => value,
            Err(error) => return Err((error, funding)),
        };
        let (newer, issue) = match self.owner.store.check_view(&self.owner.view) {
            Ok(()) => (false, None),
            Err(knowledge_storage::Error::Backend(
                knowledge_core::backend::BackendError::Unavailable(
                    knowledge_core::backend::Unavailable::Changed,
                ),
            )) => (true, None),
            Err(error) => (false, Some(error)),
        };
        Ok(NativeInventoryPage {
            page: Arc::new(PageOwner {
                range,
                issue,
                newer,
                inventory: self.owner.clone(),
                _funding: InventoryCredit(Some(funding)),
            }),
        })
    }
    /// The generation and effective corpus rules as one label for tuple binding, never authorization.
    pub fn scan(&self) -> &str {
        &self.owner.scan
    }
}
impl NativeLibraryService {
    /// Bind a file generation to the effective corpus selection. Editing an index rule
    /// changes its public view, not the identities of the excluded files.
    fn inventory_label(&self, generation: u64) -> String {
        use sha2::{Digest, Sha256};
        let filter = self.corpus_filter.fingerprint().unwrap_or_default();
        let limit = self.index_text_limit.fingerprint();
        hex::encode(Sha256::digest(format!("{generation}:{filter}:{limit}")))
    }

    /// Bind Refresh and read-only Query to the same prepaid root and exclusion checks.
    fn inventory_bindings(
        &self,
        owner: &Owner,
        permit: &Permit,
        text_root: &str,
        context_funding: &InventoryCredit,
        original: Option<&str>,
    ) -> Result<(
        Store<InventoryPolicy>,
        LocalMount<InventoryPolicy>,
        InventoryPolicy,
    )> {
        anyhow::ensure!(
            matches!(text_root, "pages" | "wiki"),
            "invalid native text layout"
        );
        let writing = match permit.admitted_command().map_err(refused_error)? {
            wire::Command::Refresh { library_id, .. } if library_id == &self.library => true,
            wire::Command::Query { query }
                if original.is_none() && query.library_ids.contains(&self.library) =>
            {
                false
            }
            _ => bail!("actual matching inventory intent required"),
        };
        if let Some(path) = original {
            permit
                .check_path(&self.library, &wire::RelativePath::new(path)?)
                .map_err(refused_error)?;
        }
        let lease = owner
            .pin_selection(&self.selection)
            .map_err(refused_error)?;
        lease.check_permit(permit).map_err(refused_error)?;
        let host = self
            .host
            .lock()
            .map_err(|_| anyhow::anyhow!("native library unavailable"))?;
        anyhow::ensure!(
            host.kb.config.library_id.is_some(),
            "native M1 inventory requires explicit durable library identity upgrade"
        );
        let root_path = &host.kb.root;
        let (store_root, mount_root, policy) = permit
            .with_selected_context(&self.library, |root, actual, revision| {
                let needed = inventory_context_memory(root_path, &self.library, text_root, actual)
                    .ok_or(wire::ErrorCode::BudgetExhausted)?;
                if context_funding.remaining().map_err(refused)?.memory_bytes < needed
                    || (if writing {
                        actual.mode != wire::ExposureMode::ReadWrite
                    } else {
                        actual.mode == wire::ExposureMode::Off
                    })
                {
                    return Err(wire::ErrorCode::BudgetExhausted);
                }
                let write = WriteContext {
                    library_id: self.library.as_str().into(),
                    revision,
                    text_root: text_root.into(),
                    writable: writing,
                    raw_original_writes: false,
                    outside_scope: actual
                        .excluded_paths
                        .iter()
                        .map(|p| p.as_str().to_owned())
                        .collect(),
                };
                let mut outside_scope = actual
                    .excluded_paths
                    .iter()
                    .map(|p| knowledge_core::data::RelativePath::new(p.as_str()).map_err(refused))
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                // Canonical native bookkeeping is never original content or a source identity.
                for path in knowledge_local::BOOKKEEPING {
                    outside_scope
                        .push(knowledge_core::data::RelativePath::new(path).map_err(refused)?);
                }
                let read = CurrentAdmission {
                    library_id: self.library.as_str().into(),
                    mount_id: None,
                    revision,
                    locality: LocalityPremise::OrdinaryLocal,
                    outside_scope,
                };
                Ok((
                    root.try_clone().map_err(refused)?,
                    root.try_clone().map_err(refused)?,
                    InventoryPolicy(Arc::new(PolicyOwner {
                        lease: lease.clone(),
                        context_bytes: needed,
                        write,
                        read,
                    })),
                ))
            })
            .map_err(refused_error)?;
        let store = Store::from_selected_directory(
            root_path,
            store_root,
            self.library.as_str(),
            "native",
            policy.clone(),
        )?;
        let mount = LocalMount::from_selected_directory(
            root_path,
            mount_root,
            self.library.as_str(),
            None,
            policy.clone(),
        )?;
        drop(host);
        // Only the authorized import needs a direct read view. Storage independently binds
        // the library's rules to all walks, including the one for that import.
        let mount = if original.is_some() {
            mount
        } else {
            mount.with_corpus_filter(self.corpus_filter.clone())
        };
        Ok((store, mount, policy))
    }
    /// Bind an existing complete M1 snapshot under actual Query read intent, without filesystem
    /// reconciliation, journal creation/upgrade, or a manufactured writable policy. Scan labels grant nothing.
    /// View storage and context are paid before exposing the selected rows.
    /// The caller retains the borrowed actual Query owner through subsequent paging and delivery.
    pub fn inventory_for_query(
        &self,
        owner: &Owner,
        permit: &Permit,
        text_root: &str,
        scan: &str,
        context_funding: Holding,
        preflight: &Preflight<'_>,
    ) -> Result<NativeInventory> {
        self.select_query_inventory(
            owner,
            permit,
            text_root,
            Some(scan),
            context_funding,
            preflight,
        )
    }

    /// Select the current inventory. Require an exact label only for an explicit selection.
    /// A published tuple may be older; Query compares its label and rebinds by ID and path.
    fn select_query_inventory(
        &self,
        owner: &Owner,
        permit: &Permit,
        text_root: &str,
        expected: Option<&str>,
        context_funding: Holding,
        preflight: &Preflight<'_>,
    ) -> Result<NativeInventory> {
        let context_funding = InventoryCredit(Some(context_funding));
        anyhow::ensure!(
            context_funding.remaining()?.memory_bytes >= 1024 * 1024,
            "native query inventory context is not prepaid"
        );
        let wire::Command::Query { query } = permit.admitted_command().map_err(refused_error)?
        else {
            bail!("actual Query required")
        };
        let requested = preflight.budget;
        anyhow::ensure!(
            requested.max_files <= query.budget.max_files.get()
                && requested.max_bytes <= query.budget.max_bytes.get()
                && requested.max_millis <= query.budget.max_millis.get()
                && requested.max_memory_bytes <= query.budget.max_memory_bytes.get(),
            "query inventory read exceeds actual Query budget"
        );
        let (store, mount, policy) =
            self.inventory_bindings(owner, permit, text_root, &context_funding, None)?;
        let root = mount.root_identity()?;
        let deadline = Instant::now()
            .checked_add(Duration::from_millis(requested.max_millis))
            .context("inventory deadline")?;
        let view = store.snapshot_funded(
            &mount,
            preflight,
            Some((&context_funding, policy.0.context_bytes)),
        );
        anyhow::ensure!(Instant::now() < deadline, job::QueryBudgetExhausted::Millis);
        let mut view = view?;
        // Match the producer's live prefix. Historical losses are not Query input files.
        view.records
            .retain(|r| r.availability == Availability::Available);
        let scan = self.inventory_label(view.generation);
        anyhow::ensure!(
            expected.is_none_or(|selected| selected == scan),
            knowledge_core::backend::BackendError::Unavailable(
                knowledge_core::backend::Unavailable::Changed
            )
        );
        permit.check().map_err(refused_error)?;
        Ok(NativeInventory {
            owner: Arc::new(InventoryOwner {
                store,
                mount,
                policy,
                scan,
                root,
                input_bytes: view.read_bytes()?,
                input_objects: 1,
                view,
                excluded: 0,
                check_budget: Budget {
                    max_files: 1,
                    max_bytes: 128 * 1024,
                    max_millis: requested.max_millis,
                    max_memory_bytes: 128 * 1024,
                },
                _funding: context_funding,
            }),
        })
    }
    /// Quote current policy and tracking extent without reading any payload or reserving credit.
    /// Call outside LibraryHost's mutex.
    pub fn query_inventory_requirement(
        &self,
        permit: &Permit,
        text_root: &str,
    ) -> Result<Reservation> {
        let wire::Command::Query { query } = permit.admitted_command().map_err(refused_error)?
        else {
            bail!("actual Query required")
        };
        anyhow::ensure!(
            query.library_ids.contains(&self.library) && matches!(text_root, "wiki" | "pages"),
            "actual Query inventory selection differs"
        );
        let host = self
            .host
            .lock()
            .map_err(|_| anyhow::anyhow!("native library unavailable"))?;
        let memory_bytes = permit
            .with_selected_context(&self.library, |root, actual, _| {
                let view = knowledge_storage::tracking_memory(root).map_err(refused)?;
                inventory_context_memory(&host.kb.root, &self.library, text_root, actual)
                    .and_then(|base| base.checked_add(view))
                    .ok_or(wire::ErrorCode::BudgetExhausted)
            })
            .map_err(refused_error)?;
        Ok(Reservation {
            memory_bytes,
            temporary_bytes: 0,
        })
    }
    /// Consume the actual Refresh intention through M1 before full-corpus processing.
    /// Native Owner selects the text layout; no source/read grant implies raw-original writes.
    /// Context and scan scratch are BOTH already prepaid in the ONE account before inspection.
    /// Old inventory/source handles are revoked by selection/policy/model epoch changes.
    pub fn reconcile_inventory(
        &self,
        owner: &Owner,
        permit: Permit,
        text_root: &str,
        context_funding: Holding,
        preflight: &Preflight<'_>,
    ) -> Result<(NativeInventory, Reconciled)> {
        self.reconcile_selection(owner, permit, text_root, context_funding, preflight, None)
    }

    /// Bind the corpus, or only the named original for import annotation. The import receipt
    /// is private to that action and is never an input to corpus publication or search.
    pub(crate) fn reconcile_selection(
        &self,
        owner: &Owner,
        permit: Permit,
        text_root: &str,
        context_funding: Holding,
        preflight: &Preflight<'_>,
        original: Option<&str>,
    ) -> Result<(NativeInventory, Reconciled)> {
        let context_funding = InventoryCredit(Some(context_funding));
        anyhow::ensure!(
            context_funding.remaining()?.memory_bytes >= 1024 * 1024,
            "native inventory context is not prepaid"
        );
        let wire::Command::Refresh {
            library_id,
            verification,
            budget,
            ..
        } = permit.admitted_command().map_err(refused_error)?
        else {
            bail!("M1 inventory requires the actual Refresh command");
        };
        anyhow::ensure!(
            library_id == &self.library,
            "inventory library differs from command"
        );
        let requested = preflight.budget;
        anyhow::ensure!(
            requested.max_files <= budget.max_files.get()
                && requested.max_bytes <= budget.max_bytes.get()
                && requested.max_millis <= budget.max_millis.get()
                && requested.max_memory_bytes <= budget.max_memory_bytes.get(),
            "inventory scan exceeds the actual Refresh budget"
        );
        anyhow::ensure!(
            matches!(text_root, "pages" | "wiki"),
            "invalid native text layout"
        );
        let verify_bytes = *verification == wire::Verification::FullHash;
        let (store, mount, policy) =
            self.inventory_bindings(owner, &permit, text_root, &context_funding, original)?;
        let root = mount.root_identity()?;
        let options = ReconcileOptions {
            verify_bytes,
            schedule: Schedule::Manual,
        };
        let (reconciled, mut view) = if let Some(path) = original {
            let target = knowledge_core::data::RelativePath::new(path)?;
            store.reconcile_original(&mount, &target, options, preflight)?
        } else {
            let report = store.reconcile_local(&mount, options, preflight)?;
            anyhow::ensure!(report.complete, IncompleteInventory);
            let view = store.snapshot_funded(
                &mount,
                preflight,
                Some((&context_funding, policy.0.context_bytes)),
            )?;
            (report, view)
        };
        permit.check().map_err(refused_error)?;
        // Persist deletion coverage after the live prefix without shifting any Query ordinal.
        view.records
            .retain(|r| r.availability == Availability::Available || r.deleted());
        view.records.sort_by_key(TrackedSource::deleted);
        anyhow::ensure!(
            view.generation == reconciled.generation,
            knowledge_core::backend::BackendError::Unavailable(
                knowledge_core::backend::Unavailable::Changed
            )
        );
        // Only this refresh inherits its own body refusals. Other callers may read the same
        // state without inheriting this run's access rights, budget or failures.
        for row in &mut view.records {
            if let Some(error) = reconciled.body_refusal(&row.source_id) {
                row.version = None;
                row.verification = knowledge_storage::Verification::Failed(error);
            }
        }
        let scan = self.inventory_label(view.generation);
        let check_budget = Budget {
            max_files: 1,
            max_bytes: 128 * 1024,
            max_millis: requested.max_millis,
            max_memory_bytes: 128 * 1024,
        };
        Ok((
            NativeInventory {
                owner: Arc::new(InventoryOwner {
                    store,
                    mount,
                    policy,
                    scan,
                    view,
                    root,
                    input_bytes: 0,
                    input_objects: 0,
                    excluded: reconciled.excluded,
                    check_budget,
                    _funding: context_funding,
                }),
            },
            reconciled,
        ))
    }
    /// Open this actual M1 row through a SEPARATE current read/Process/Refresh permit.
    /// Actual retained descriptor identity must match M1 native metadata even for identical bytes.
    pub fn source_for_observed(
        &self,
        permit: &Permit,
        observed: NativeObservedSource,
        verification: Budget,
    ) -> Result<NativeSource> {
        observed.check_permit(permit)?;
        anyhow::ensure!(
            observed.observation().stat.backend.library_id == self.library.as_str(),
            "observed source belongs to another library"
        );
        let allowed = match permit.admitted_command().map_err(refused_error)? {
            wire::Command::Process {
                library_id,
                source_ids,
                ..
            } => {
                library_id == &self.library
                    && source_ids
                        .iter()
                        .any(|id| id.as_str() == observed.source_id())
            }
            wire::Command::Refresh { library_id, .. } => library_id == &self.library,
            _ => false,
        };
        anyhow::ensure!(
            allowed,
            "actual command does not select this M1 processing source"
        );
        let path = wire::RelativePath::new(observed.observation().stat.path.as_str())?;
        NativeSource::open(&self.library, &path, permit, verification)?.bind_observed(observed)
    }
}
