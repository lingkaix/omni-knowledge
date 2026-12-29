use crate::{
    bootstrap::{Bounds, Preflight},
    *,
};
use knowledge_core::{
    admission::{Decision, Origin},
    backend::*,
};
use knowledge_local::{LocalMount, LocalReadPolicy};
/// Independent body-work result; metadata discovery is never collapsed into extraction/verification success.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verification {
    /// Eager metadata is available; body work was deliberately deferred.
    Pending,
    /// Complete admitted bytes were actually checked at this observation boundary.
    Verified,
    /// Explicit work budget stopped before verification, without treating it as absence.
    Budget,
    /// Actual typed backend failure, including unsupported/denied/offline/changed.
    Failed(BackendError),
}
/// Preserve watch refusal classifications without converting continuity loss into empty success.
fn watch_error(e: knowledge_local::WatchError) -> Error {
    use knowledge_local::WatchError;
    match e {
        WatchError::Admission(e) => Error::Admission(e),
        WatchError::WaitingMemory => Error::Waiting(knowledge_core::admission::Waiting::Memory),
        WatchError::Budget => Error::Budget,
        WatchError::Backend(e) => Error::Backend(e),
        WatchError::Unsupported => Error::Unsupported,
        WatchError::QuiescenceUnknown => Error::Indeterminate,
        WatchError::Native | WatchError::Exhausted | WatchError::LeaseExpired => {
            Error::Backend(BackendError::Unavailable(Unavailable::Changed))
        }
    }
}
/// Explicit current reconciliation controls; no timer/daemon or manifest-derived read grant.
pub struct ReconcileOptions {
    /// Hash admitted sources now; false performs metadata only and schedules later body work.
    pub verify_bytes: bool,
    /// Native caller's actual schedule classification, shown separately from scan completion.
    pub schedule: Schedule,
}
/// Native scheduling intent/status; NAS is never silently advertised as reliable local events.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Schedule {
    /// Ordinary local startup/periodic catch-up.
    StartupPeriodic,
    /// OS-mounted NAS nightly/manual reconciliation, not invented event continuity.
    NightlyManual,
    /// Explicit owner-requested reconciliation only.
    Manual,
}
/// Current bounded work result; previous complete generations/pins remain independently retained.
pub struct Reconciled {
    /// Actual metadata objects observed by the native stream.
    pub observed: u64,
    /// Sources whose complete bytes were actually verified now.
    pub verified: u64,
    /// Sources withheld from current byte claims because verification failed/was not requested.
    pub pending: u64,
    /// Actual failed body checks, independently visible from metadata matches.
    pub failed: u64,
    /// Actual unsupported body checks, not empty successful extraction.
    pub unsupported: u64,
    /// Corpus-filtered entry roots pruned before lookup or descent.
    pub excluded: u64,
    /// Only complete relevant successful enumeration can establish absence.
    pub complete: bool,
    /// Explicit native schedule, not an executing hidden scheduler.
    pub schedule: Schedule,
}
impl<P: WritePolicy> Store<P> {
    /// Reconcile the exact watched mount, then persist its pre-scan native ID only after durability.
    /// Gaps, concurrent hints, partial scans and current root/scope drift never advance a cursor.
    /// Restart deliberately uses a fresh stream plus full bounded catch-up, not assumed replay continuity.
    /// The host still owns debounce scheduling and the lifetime of its prepaid input/result holding.
    ///
    /// Compiled consumer shape only; actual native durability requires the native integration test.
    /// ```no_run
    /// use knowledge_local::{HintWatch, LocalReadPolicy};
    /// use knowledge_storage::{Error, Preflight, ReconcileOptions, Reconciled, Schedule, Store, WritePolicy};
    /// fn catch_up<P: WritePolicy, R: LocalReadPolicy>(
    ///     store: &Store<P>, watch: &mut HintWatch<'_, R>, preflight: &Preflight<'_>,
    /// ) -> Result<Reconciled, Error> {
    ///     store.reconcile_watched(watch, ReconcileOptions {
    ///         verify_bytes: true, schedule: Schedule::StartupPeriodic,
    ///     }, preflight)
    /// }
    /// ```
    pub fn reconcile_watched<R: LocalReadPolicy>(
        &self,
        watch: &mut knowledge_local::HintWatch<'_, R>,
        options: ReconcileOptions,
        preflight: &Preflight<'_>,
    ) -> Result<Reconciled, Error> {
        let b = Bounds::new(preflight)?;
        let before = watch.poll().map_err(watch_error)?;
        let mount = watch.mount();
        let result = self.reconcile_local(mount, options, preflight)?;
        let after = watch.poll().map_err(watch_error)?;
        if result.complete && before.epoch == after.epoch && after.coverage_complete {
            watch
                .acknowledge_reconciliation(after.epoch)
                .map_err(watch_error)?;
        }
        Ok(result)
    }
}
