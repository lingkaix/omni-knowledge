//! Revision-bound page and scope-schema reads for a currently selected local library.

use super::*;
use knowledge_history::Oid;
use std::collections::{BTreeMap, BTreeSet};

/// One immutable accepted revision under the current native root and claim.
/// Keep the claim live through delivery of any returned values.
pub struct AcceptedSnapshot<'a, P: WritePolicy> {
    store: &'a Store<P>,
    history: &'a History,
    scope: &'a Scope<'a>,
    context: WriteContext,
    revision: Oid,
}

impl<P: WritePolicy> AcceptedSnapshot<'_, P> {
    /// Select the current file state for a governed citation under the caller's native read policy.
    /// The revision supplies only the bound home. It does not authorize a current source read.
    pub fn source_view<R: knowledge_local::LocalReadPolicy>(
        &self,
        policy: R,
        limit: u64,
    ) -> Result<(TrackingSnapshot, knowledge_local::LocalMount<R>), Error> {
        let work = self.store.work(self.scope)?;
        let mount = knowledge_local::LocalMount::from_selected_directory(
            &self.store.path,
            self.store.root.try_clone().map_err(|_| Error::Io)?,
            &self.store.library,
            None,
            policy,
        )
        .map_err(|_| Error::Context)?;
        let mut budget = self.scope.claim.budget();
        budget.max_bytes = budget.max_bytes.min(limit);
        budget.max_memory_bytes = work.memory;
        let view = self.store.snapshot(
            &mount,
            &Preflight {
                holding: &work.holding,
                budget,
            },
        )?;
        work.check()?;
        Ok((view, mount))
    }
}

impl<P: WritePolicy> Store<P> {
    /// Select the current accepted revision and verify its synchronized Storage publication proof.
    /// The native host admits read access before calling. An adopted baseline has no publication receipt.
    pub fn accepted_snapshot<'a>(
        &'a self,
        history: &'a History,
        scope: &'a Scope<'a>,
    ) -> Result<Option<AcceptedSnapshot<'a, P>>, Error> {
        self.select_snapshot(history, scope, None)
    }

    /// Reopen a specific accepted publication under the current native library and claim.
    /// A supplied OID does not authorize reading proposal, adopted baseline or foreign objects.
    pub fn accepted_snapshot_at<'a>(
        &'a self,
        history: &'a History,
        scope: &'a Scope<'a>,
        revision: &Oid,
    ) -> Result<Option<AcceptedSnapshot<'a, P>>, Error> {
        self.select_snapshot(history, scope, Some(revision))
    }

    /// Require the same synchronized publication proof for both current and historical selection.
    fn select_snapshot<'a>(
        &'a self,
        history: &'a History,
        scope: &'a Scope<'a>,
        revision: Option<&Oid>,
    ) -> Result<Option<AcceptedSnapshot<'a, P>>, Error> {
        let work = self.work(scope)?;
        let context = self.context()?;
        history.check_home(&self.path)?;
        let revision = match revision {
            Some(revision) => Some(revision.clone()),
            None => history.head(scope.claim)?,
        };
        let Some(revision) = revision else {
            return Ok(None);
        };
        let commit = history.version(&revision, scope.claim)?;
        let Some(operation) = commit.attribution.operation_id else {
            return Ok(None);
        };
        let lane = self.lock_existing_lane(FileExt::try_lock_shared)?;
        let dir = native::directory(&lane.recovery, &hash(operation.as_bytes()))?;
        let intent: Intent = work.control(&dir, "intent.json")?;
        self.intent(&intent, &operation)?;
        self.begin(&lane, &dir, &intent, &work)?;
        let prepared: Prepared = work.control(&dir, "prepared.json")?;
        let state = if let Some(confirmation) = &intent.confirmation {
            history
                .inspect_confirmation(&operation, confirmation, scope.claim)?
                .ok_or(Error::Recovery)?
        } else {
            history.inspect(&operation, scope.claim)?
        };
        if intent.proposal
            || prepared.candidate.as_ref() != Some(&revision)
            || !matches!(state, GitState::Published(actual) if actual == prepared)
            || !self.saved_proof(&lane, &dir, &intent, &prepared, &work)?
        {
            return Err(Error::Indeterminate);
        }
        if self.context()? != context {
            return Err(Error::Context);
        }
        work.check()?;
        Ok(Some(AcceptedSnapshot {
            store: self,
            history,
            scope,
            context,
            revision,
        }))
    }
}

impl<P: WritePolicy> AcceptedSnapshot<'_, P> {
    /// Return the library identity of the held native selection.
    pub fn library_id(&self) -> &str {
        &self.context.library_id
    }

    /// Return the selected manifest's text root for resolving paths in this snapshot.
    pub fn text_root(&self) -> &str {
        &self.context.text_root
    }

    /// Return the pinned accepted revision, even if the accepted head advances later.
    pub fn revision(&self) -> &Oid {
        &self.revision
    }

    /// Recheck the selected policy and running claim before delivering a result.
    pub fn check(&self) -> Result<(), Error> {
        if self.store.context()? != self.context {
            return Err(Error::Context);
        }
        if let Some(stop) = self
            .scope
            .claim
            .stop_requested(self.scope.key)
            .map_err(Error::Claim)?
        {
            return Err(Error::Stopped(stop));
        }
        if Instant::now() >= self.scope.claim.deadline() {
            return Err(Error::Budget);
        }
        Ok(())
    }

    /// Enumerate currently admitted canonical Markdown paths at the pinned revision.
    pub fn page_paths(&self) -> Result<Vec<String>, Error> {
        self.check()?;
        let paths = self
            .history
            .read_page_paths(&self.revision, self.scope.claim)?;
        let mut visible = Vec::new();
        for path in paths {
            self.check()?;
            if !self.is_page(&path) {
                continue;
            }
            match self.selected(&path) {
                Ok(()) => visible.push(path),
                Err(Error::Context | Error::Unsupported) => {}
                Err(error) => return Err(error),
            }
        }
        self.check()?;
        Ok(visible)
    }

    /// Read one admitted library-relative Markdown page at the pinned revision.
    pub fn page(&self, path: &str) -> Result<Option<String>, Error> {
        self.page_bounded(path, u64::MAX)
    }

    /// Read a published page only when the immutable blob fits the remaining body allowance.
    pub fn page_bounded(&self, path: &str, max_bytes: u64) -> Result<Option<String>, Error> {
        if !self.is_page(path) {
            return Err(Error::Invalid);
        }
        self.read(path, max_bytes)
    }

    /// Read the U1 scope schema at the same revision, with explicit absence.
    pub fn scope_schema(&self) -> Result<Option<String>, Error> {
        self.scope_schema_bounded(u64::MAX)
    }

    /// Read the published scope schema under the remaining body allowance.
    pub fn scope_schema_bounded(&self, max_bytes: u64) -> Result<Option<String>, Error> {
        self.read(okf::SCHEMA_PATH, max_bytes)
    }

    /// Read the library manifest recorded at this pinned revision under the remaining byte allowance.
    pub fn manifest_bounded(&self, max_bytes: u64) -> Result<Option<String>, Error> {
        self.read("omni-knowledge.json", max_bytes)
    }

    /// Return only admitted subjects held by published OKF 0.2 directives outside the caller's page view.
    /// The Storage owner reads policy evidence from the accepted tree, without delivering directive paths or bodies.
    /// The caller supplies its byte and object allowance. Current child roots remain independent.
    pub fn hidden_conflict_targets(
        &self,
        visible: &BTreeSet<String>,
        remaining: u64,
        charge: impl FnMut(u64, u64) -> Result<(), Error>,
    ) -> Result<BTreeSet<String>, Error> {
        self.hidden_conflict_targets_with_convention(
            okf::Convention::V0_2,
            visible,
            remaining,
            charge,
        )
    }

    /// Return only admitted subjects held by published directives under an explicit OKF convention
    /// outside the caller's page view.
    /// The Storage owner reads policy evidence from the accepted tree, without delivering directive paths or bodies.
    /// The caller supplies its byte and object allowance. Current child roots remain independent.
    pub fn hidden_conflict_targets_with_convention(
        &self,
        convention: okf::Convention,
        visible: &BTreeSet<String>,
        mut remaining: u64,
        mut charge: impl FnMut(u64, u64) -> Result<(), Error>,
    ) -> Result<BTreeSet<String>, Error> {
        self.check()?;
        let library = uuid::Uuid::parse_str(self.library_id()).map_err(|_| Error::Context)?;
        let workspace = okf::workspace_id(library);
        let text_root = self.text_root();
        let prefix = format!("{text_root}/");
        let paths: BTreeSet<_> = self
            .history
            .read_page_paths(&self.revision, self.scope.claim)?
            .into_iter()
            .filter(|path| self.is_page(path))
            .collect();
        let mut holds = BTreeSet::new();
        if paths.iter().all(|path| visible.contains(path)) {
            return Ok(holds);
        }
        let mut digests = BTreeMap::new();
        for path in paths.iter().filter(|path| !visible.contains(*path)) {
            self.check()?;
            match native::parent(&self.store.root, path, false) {
                Ok(_) | Err(Error::Missing) => {}
                Err(Error::Context | Error::Unsupported) => continue,
                Err(error) => return Err(error),
            }
            charge(1, 0)?;
            let Some(body) = self.read_blob(path, remaining)? else {
                return Err(Error::Recovery);
            };
            charge(0, body.len() as u64)?;
            remaining -= body.len() as u64;
            let Some(relative) = path.strip_prefix(&prefix) else {
                continue;
            };
            for subject in
                okf::observation_conflict_subjects_with_convention(convention, relative, &body)
            {
                let Some(target) = okf::page_reference_in_root(&subject, &workspace, text_root)
                else {
                    continue;
                };
                if !visible.contains(&target.path) || !paths.contains(&target.path) {
                    continue;
                }
                match self.selected(&target.path) {
                    Ok(()) => {}
                    Err(Error::Context | Error::Unsupported) => continue,
                    Err(error) => return Err(error),
                }
                if target.pin.is_some() {
                    let observed = match digests.entry(target.path.clone()) {
                        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            charge(1, 0)?;
                            let body =
                                self.read(&target.path, remaining)?.ok_or(Error::Recovery)?;
                            charge(0, body.len() as u64)?;
                            remaining -= body.len() as u64;
                            entry.insert(hash(body.as_bytes()))
                        }
                    };
                    if !target.matches_digest(observed) {
                        continue;
                    }
                }
                holds.insert(target.path);
            }
        }
        self.check()?;
        Ok(holds)
    }

    /// Check the canonical path shape relative to the selected authored root.
    fn is_page(&self, path: &str) -> bool {
        path.strip_prefix(&self.context.text_root)
            .and_then(|path| path.strip_prefix('/'))
            .is_some_and(okf::is_page_path)
    }

    /// Recheck current lexical exclusions and actual child roots without reading live file bodies.
    /// A removed live directory does not remove its published entries from an accepted revision.
    fn selected(&self, path: &str) -> Result<(), Error> {
        self.store.check_path_context(path, &self.context)
    }

    /// Fetch an immutable selected body and recheck current policy before delivery.
    fn read(&self, path: &str, max_bytes: u64) -> Result<Option<String>, Error> {
        self.check()?;
        self.selected(path)?;
        let text = self.read_blob(path, max_bytes)?;
        self.selected(path)?;
        self.check()?;
        Ok(text)
    }

    /// Read the exact pinned blob under a body-byte ceiling. The caller checks the path authority.
    fn read_blob(&self, path: &str, max_bytes: u64) -> Result<Option<String>, Error> {
        self.history
            .read_optional_text_bounded(&self.revision, path, max_bytes, self.scope.claim)
            .map_err(|error| match error {
                knowledge_history::Error::Capacity => Error::Budget,
                error => Error::History(error),
            })
    }
}
