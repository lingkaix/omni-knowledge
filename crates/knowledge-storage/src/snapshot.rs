//! Revision-bound page and scope-schema reads for a currently selected local library.

use super::*;
use knowledge_history::Oid;

/// One immutable accepted revision under the current native root and claim.
/// Keep the claim live through delivery of any returned values.
pub struct AcceptedSnapshot<'a, P: WritePolicy> {
    store: &'a Store<P>,
    history: &'a History,
    scope: &'a Scope<'a>,
    context: WriteContext,
    revision: Oid,
}

impl<P: WritePolicy> Store<P> {
    /// Select the current accepted revision and verify its synchronized Storage publication proof.
    /// The native host admits read access before calling. An adopted baseline has no publication receipt.
    pub fn accepted_snapshot<'a>(
        &'a self,
        history: &'a History,
        scope: &'a Scope<'a>,
    ) -> Result<Option<AcceptedSnapshot<'a, P>>, Error> {
        let work = self.work(scope)?;
        let context = self.context()?;
        history.check_home(&self.path)?;
        let Some(revision) = history.head(scope.claim)? else {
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
        if !self.is_page(path) {
            return Err(Error::Invalid);
        }
        self.read(path)
    }

    /// Read the U1 scope schema at the same revision, with explicit absence.
    pub fn scope_schema(&self) -> Result<Option<String>, Error> {
        self.read(okf::SCHEMA_PATH)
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
    fn read(&self, path: &str) -> Result<Option<String>, Error> {
        self.check()?;
        self.selected(path)?;
        let text = self
            .history
            .read_optional_text(&self.revision, path, self.scope.claim)?;
        self.selected(path)?;
        self.check()?;
        Ok(text)
    }
}
