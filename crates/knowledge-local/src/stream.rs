//! Bounded streaming metadata enumeration; output history does not accumulate in working memory.
use super::*;

/// A successful listing can still omit names outside the selected scope.
#[derive(Default)]
pub struct CorpusCoverage {
    /// Number of entries pruned by corpus rules, never by access policy.
    pub excluded: u64,
    /// True only if no user scope or unreadable folder could hide a moved source.
    pub full: bool,
}

/// A no-follow sample for one recorded name. Compare obstruction identities only within this walk.
#[derive(PartialEq, Eq)]
pub enum TrackingName {
    /// A policy, child marker or unreadable folder prevents any conclusion about this name.
    Unobserved,
    /// A name or its ancestor is absent.
    Missing,
    /// A directory, covering regular file or special node occupies the name or an ancestor.
    Obstructed(u64, u64),
    /// An actual regular file and its walk-local grouping key, never authority to read it.
    File(Box<StatSnapshot>, (u64, u64)),
}

/// Open the observed directory without following substitutions or crossing a library marker.
/// Return no directory for a child library. Report all other failed probes to the caller.
fn descend(
    dir: &File,
    name: &str,
    observed: &native::Observed,
) -> Result<Option<File>, BackendError> {
    let child = native::open_directory(dir, name).map_err(map_native)?;
    let actual = native::identity_of(&child).map_err(map_native)?;
    if actual != (observed.device, observed.inode, native::NodeKind::Directory) {
        return Err(BackendError::Unavailable(Unavailable::Changed));
    }
    match native::observe(&child, c"omni-knowledge.json") {
        Ok(_) => Ok(None),
        Err(native::NativeError::Os(rustix::io::Errno::NOENT)) => Ok(Some(child)),
        Err(error) => Err(map_native(error)),
    }
}

impl<P: LocalReadPolicy> LocalMount<P> {
    /// Recheck a recorded name without following a link, inspecting child contents or reading bytes.
    /// Unreliable metadata and changes to the selected root or policy refuse the observation.
    pub fn tracking_name(&self, path: &RelativePath) -> Result<TrackingName, BackendError> {
        let admission = match gate(&self.policy, &self.library_id, &self.mount_id, self.kind)? {
            Gate::Proceed(a) => a,
            Gate::Cancel => return Err(BackendError::Unavailable(Unavailable::Unknown)),
            Gate::Refuse(e) => return Err(e),
        };
        if outside(path.as_str(), &admission.outside) || self.corpus_excludes(path.as_str()) {
            return Ok(TrackingName::Unobserved);
        }
        let mut dir = self.root()?;
        let mut parts = path.as_str().split('/').peekable();
        while let Some(part) = parts.next() {
            let name = CString::new(part).map_err(|_| BackendError::InvalidRequest)?;
            let observed = match native::tracking_entry(&dir, &name).map_err(map_native) {
                Ok(sample) => sample,
                Err(BackendError::Unavailable(Unavailable::Deleted)) => {
                    return Ok(TrackingName::Missing);
                }
                Err(e) => return Err(e),
            };
            if parts.peek().is_none() && observed.kind == native::NodeKind::File {
                return Ok(TrackingName::File(
                    Box::new(snapshot_from(self, path, &observed)),
                    (observed.device, observed.inode),
                ));
            }
            if parts.peek().is_none() || observed.kind != native::NodeKind::Directory {
                return Ok(TrackingName::Obstructed(observed.device, observed.inode));
            }
            dir = match descend(&dir, part, &observed) {
                Ok(Some(child)) => child,
                Ok(None) | Err(BackendError::Unavailable(Unavailable::Denied)) => {
                    return Ok(TrackingName::Unobserved);
                }
                Err(e) => return Err(e),
            };
        }
        Err(BackendError::InvalidRequest)
    }

    /// Observe the actual current selected native root identity; this data grants no read permission.
    pub fn root_identity(&self) -> Result<(u64, u64), BackendError> {
        let root = self.root()?;
        match gate(&self.policy, &self.library_id, &self.mount_id, self.kind)? {
            Gate::Proceed(_) => {}
            Gate::Cancel => return Err(BackendError::Unavailable(Unavailable::Unknown)),
            Gate::Refuse(e) => return Err(e),
        }
        let (dev, ino, kind) = native::identity_of(&root).map_err(map_native)?;
        if kind != native::NodeKind::Directory {
            return Err(BackendError::Unavailable(Unavailable::Changed));
        }
        Ok((dev, ino))
    }
    /// Stream actual admitted metadata through a synchronous consumer within the SAME prepaid account.
    /// Only an empty-output Complete result proves relevant coverage; Partial/error never establishes absence.
    /// Each owned entry is consumed before the next; consumer-retained copies need their own admitted costs.
    /// Unlike the retained listing compatibility API, any child marker is a dynamically detected boundary.
    pub fn visit(
        &self,
        budget: Budget,
        holding: &knowledge_core::admission::Holding,
        mut consume: impl FnMut(ListedEntry) -> Result<(), BackendError>,
    ) -> Result<Enumeration, BackendError> {
        self.visit_entries(
            &self.corpus,
            budget,
            holding,
            |entry, _| consume(entry),
            None,
        )
    }

    /// Counts only pruned corpus exclusions encountered by this walk, including one per
    /// pruned directory. Access-policy omissions contribute no counts.
    /// Use the live device and inode from this same sample to group links only within this walk.
    /// Never persist the pair or use it to compare two listings.
    pub fn visit_corpus(
        &self,
        filter: &CorpusFilter,
        budget: Budget,
        holding: &knowledge_core::admission::Holding,
        consume: impl FnMut(ListedEntry, (u64, u64)) -> Result<(), BackendError>,
    ) -> Result<(Enumeration, CorpusCoverage), BackendError> {
        let mut coverage = CorpusCoverage::default();
        let result = self.visit_entries(filter, budget, holding, consume, Some(&mut coverage))?;
        Ok((result, coverage))
    }

    /// Streams the selected corpus and records each pruned entry before lookup or descent.
    fn visit_entries(
        &self,
        filter: &CorpusFilter,
        budget: Budget,
        holding: &knowledge_core::admission::Holding,
        mut consume: impl FnMut(ListedEntry, (u64, u64)) -> Result<(), BackendError>,
        tracking: Option<&mut CorpusCoverage>,
    ) -> Result<Enumeration, BackendError> {
        let tolerant = tracking.is_some();
        let mut unused = CorpusCoverage::default();
        let coverage = tracking.unwrap_or(&mut unused);
        admitted_budget(holding, budget)?;
        let root = self.root()?;
        let started = Instant::now();
        let a = match gate(&self.policy, &self.library_id, &self.mount_id, self.kind)? {
            Gate::Proceed(a) => a,
            Gate::Cancel => {
                return Ok(partial(
                    vec![],
                    EnumerationStop::Cancelled,
                    progress(0, 0, started),
                ));
            }
            Gate::Refuse(e) => return Err(e),
        };
        coverage.full = filter.fingerprint().is_none()
            && a.outside.iter().all(|p| BOOKKEEPING.contains(&p.as_str()));
        if !budget_allows_start(budget) || budget.max_memory_bytes < FRAME_RESERVE {
            return Ok(partial(
                vec![],
                EnumerationStop::BudgetExhausted,
                progress(0, 0, started),
            ));
        }
        let mut stack = vec![Frame {
            iter: native::read_dir(&root).map_err(map_native)?,
            prefix: String::new(),
            dir: duplicate_dir(&root)?,
        }];
        let mut examined = 0u64;
        let mut bytes_read = 0u64;
        let stop = |reason, examined, bytes_read| {
            partial(Vec::new(), reason, progress(examined, bytes_read, started))
        };
        loop {
            if expired(started, budget.max_millis) {
                return Ok(stop(EnumerationStop::BudgetExhausted, examined, bytes_read));
            }
            if live(self, &a)? != Live::Current {
                return Ok(stop(EnumerationStop::Cancelled, examined, bytes_read));
            }
            match next_name(&mut stack) {
                FrameStep::Done => {
                    return deliver_list(
                        self,
                        Enumeration::Complete {
                            entries: vec![],
                            progress: progress(examined, bytes_read, started),
                        },
                        &a,
                    );
                }
                FrameStep::Error(native::NativeError::Os(e))
                    if tolerant
                        && stack.len() > 1
                        && map_errno(e) == BackendError::Unavailable(Unavailable::Denied) =>
                {
                    coverage.full = false;
                    stack.pop();
                }
                FrameStep::Error(e) => {
                    return stop_or_err(vec![], examined, bytes_read, started, e);
                }
                FrameStep::Name { name } => {
                    if examined >= budget.max_files {
                        return Ok(stop(EnumerationStop::BudgetExhausted, examined, bytes_read));
                    }
                    examined += 1;
                    bytes_read = bytes_read
                        .checked_add(name.to_bytes().len() as u64)
                        .ok_or(BackendError::BudgetExhausted)?;
                    if bytes_read > budget.max_bytes {
                        return Ok(stop(EnumerationStop::BudgetExhausted, examined, bytes_read));
                    }
                    let text = match name.to_str() {
                        Ok(t) => t,
                        Err(_) => {
                            return Ok(stop(EnumerationStop::Unsupported, examined, bytes_read));
                        }
                    };
                    let frame = stack.last().ok_or(BackendError::Io)?;
                    let memory = stack
                        .iter()
                        .try_fold(0u64, |n, f| {
                            n.checked_add(FRAME_RESERVE)?
                                .checked_add(f.prefix.len() as u64)
                        })
                        .ok_or(BackendError::BudgetExhausted)?;
                    let len =
                        child_path_len(&frame.prefix, text).ok_or(BackendError::BudgetExhausted)?;
                    if len
                        .checked_mul(4)
                        .and_then(|n| n.checked_add(ENTRY_RESERVE + FRAME_RESERVE))
                        .and_then(|n| n.checked_add(memory))
                        .is_none_or(|n| n > budget.max_memory_bytes)
                    {
                        return Ok(stop(EnumerationStop::BudgetExhausted, examined, bytes_read));
                    }
                    let path = RelativePath::new(child_path(&frame.prefix, text))
                        .map_err(|_| BackendError::Unavailable(Unavailable::Unsupported))?;
                    if outside(path.as_str(), &a.outside) {
                        continue;
                    }
                    let matches_rule = filter.excludes(path.as_str());
                    if matches_rule && !filter.protects_descendants(path.as_str()) {
                        coverage.excluded += 1;
                        continue;
                    }
                    let sample = if tolerant {
                        native::tracking_entry
                    } else {
                        native::observe
                    };
                    let observed = match sample(&frame.dir, &name) {
                        Ok(o) => o,
                        Err(e) => return stop_or_err(vec![], examined, bytes_read, started, e),
                    };
                    if matches_rule && observed.kind != native::NodeKind::Directory {
                        coverage.excluded += 1;
                        continue;
                    }
                    let kind = match observed.kind {
                        native::NodeKind::File => EntryKind::File,
                        native::NodeKind::Directory => EntryKind::Directory,
                        native::NodeKind::Unsupported if tolerant => continue,
                        native::NodeKind::Unsupported => {
                            return Ok(stop(EnumerationStop::Unsupported, examined, bytes_read));
                        }
                    };
                    let charge = list_entry_charge(
                        path.as_str(),
                        &observed,
                        &self.library_id,
                        &self.mount_id,
                    )
                    .ok_or(BackendError::BudgetExhausted)?;
                    if memory
                        .checked_add(charge)
                        .and_then(|n| n.checked_add(len + FRAME_RESERVE))
                        .is_none_or(|n| n > budget.max_memory_bytes)
                    {
                        return Ok(stop(EnumerationStop::BudgetExhausted, examined, bytes_read));
                    }
                    let child = if kind == EntryKind::Directory {
                        let child = match descend(&frame.dir, text, &observed) {
                            Ok(Some(child)) => child,
                            Ok(None) => continue,
                            Err(BackendError::Unavailable(Unavailable::Denied)) if tolerant => {
                                coverage.full = false;
                                continue;
                            }
                            Err(e) => return Err(e),
                        };
                        let iter = match native::read_dir(&child).map_err(map_native) {
                            Ok(iter) => iter,
                            Err(BackendError::Unavailable(Unavailable::Denied)) if tolerant => {
                                coverage.full = false;
                                continue;
                            }
                            Err(e) => return Err(e),
                        };
                        Some(Frame {
                            iter,
                            prefix: path.as_str().to_owned(),
                            dir: child,
                        })
                    } else {
                        None
                    };
                    let stat = observation_from(self, &path, &observed);
                    if live(self, &a)? != Live::Current {
                        return Ok(stop(EnumerationStop::Cancelled, examined, bytes_read));
                    }
                    consume(
                        ListedEntry { path, kind, stat },
                        (observed.device, observed.inode),
                    )?;
                    if let Some(child) = child {
                        stack.push(child)
                    }
                }
            }
        }
    }
}
