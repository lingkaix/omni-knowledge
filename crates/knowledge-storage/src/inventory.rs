//! Cross-writer inventory reconciliation without a global writer clock or digest identity.
use super::*;

/// Bounded independent projections rebuilt from all visible streams under the native writer lane.
pub(super) struct Inventory {
    /// Writer-qualified append/offset namespaces; no cross-writer position comparison is valid.
    pub(super) projections: Vec<Projection>,
    /// Only this invocation's selected writer may receive new observations.
    current: usize,
    /// Actual visible evidence directory, not a projection-supplied pathname.
    journal_dir: File,
    /// Reusable complete scan ID when the current writer's stream already ends at a matching
    /// complete checkpoint with no trailing observations for `(root.1, backend)`.
    pub(super) reusable_complete_scan: Option<String>,
}
impl Inventory {
    /// Rebuild visible writer evidence with a complete metadata and replay work bound.
    /// Conflicting or malformed streams remain untouched and fail reconciliation honestly.
    pub(super) fn rebuild(
        root: (u64, u64),
        backend: &BackendIdentity,
        writer: &str,
        read_scope: &str,
        dir: &File,
        b: &Bounds,
    ) -> Result<Self, Error> {
        journal_replay_bytes(dir)?;
        let fd = rustix::fs::openat(
            dir,
            ".",
            rustix::fs::OFlags::RDONLY
                | rustix::fs::OFlags::DIRECTORY
                | rustix::fs::OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|_| Error::Io)?;
        let mut projections = Vec::new();
        let mut bytes = 0u64;
        let mut metadata = 0u64;
        let mut current = None;
        let mut reusable_complete_scan = None;
        for entry in rustix::fs::Dir::read_from(fd).map_err(|_| Error::Io)? {
            b.check()?;
            let entry = entry.map_err(|_| Error::Io)?;
            let name = entry.file_name().to_str().map_err(|_| Error::Recovery)?;
            let Some(peer) = name.strip_suffix(".jsonl") else {
                continue;
            };
            if !component(peer) {
                return Err(Error::Recovery);
            }
            // Size namespace serialization/copies and geometric Vec capacity before allocating them.
            // Record decode storage is sequential and must not impose a fixed writer-count ceiling.
            let mut size = JsonSize {
                bytes: 0,
                limit: b.control() / 16,
            };
            serde_json::to_writer(&mut size, &(root, backend, peer)).map_err(|_| Error::Budget)?;
            metadata = size
                .bytes
                .checked_mul(16)
                .and_then(|n| n.checked_add(4096 + 2 * std::mem::size_of::<Projection>() as u64))
                .and_then(|n| metadata.checked_add(n))
                .ok_or(Error::Budget)?;
            if metadata > b.memory / 8 {
                return Err(Error::Budget);
            }
            let mut stream = journal::Journal::read(dir, peer, b.control())?;
            let generation = stream
                .projection_generation()?
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
            let projection = Projection::open(root, backend, peer, &generation)?;
            let mut cursor = 0;
            loop {
                b.check()?;
                let Some((next, item)) = stream.next_tracking(cursor, b.control())? else {
                    break;
                };
                bytes = bytes.checked_add(next - cursor).ok_or(Error::Budget)?;
                if bytes > MAX_JOURNAL_REPLAY_BYTES {
                    return Err(Error::JournalTooLarge {
                        bytes,
                        limit: MAX_JOURNAL_REPLAY_BYTES,
                    });
                }
                if bytes > b.bytes {
                    return Err(Error::Budget);
                }
                match item {
                    Some(journal::ReplayItem::Source(observation, proof))
                        if observation.root.1 == root.1 && observation.stat.backend == *backend =>
                    {
                        if peer == writer {
                            reusable_complete_scan = None;
                        }
                        projection.save(
                            &Cached {
                                observation: *observation,
                                proof,
                            },
                            b,
                        )?;
                    }
                    Some(journal::ReplayItem::Checkpoint(checkpoint))
                        if peer == writer
                            && checkpoint.root.1 == root.1
                            && checkpoint.backend == *backend =>
                    {
                        if checkpoint.complete && checkpoint.read_scope == read_scope {
                            reusable_complete_scan = Some(checkpoint.scan);
                        } else {
                            reusable_complete_scan = None;
                        }
                    }
                    _ => {}
                }
                cursor = next;
            }
            if peer == writer {
                current = Some(projections.len());
            }
            projections.push(projection);
        }
        Ok(Self {
            projections,
            current: current.ok_or(Error::Recovery)?,
            journal_dir: dir.try_clone().map_err(|_| Error::Io)?,
            reusable_complete_scan,
        })
    }
    /// Combine path evidence using actual qualified identity, never a cross-writer timestamp.
    pub(super) fn path(&self, stat: &StatSnapshot, b: &Bounds) -> Result<Option<Cached>, Error> {
        self.lookup(stat, b, false)
    }
    /// Combine reuse-protected native identity evidence; equal content is irrelevant.
    pub(super) fn identity(
        &self,
        stat: &StatSnapshot,
        b: &Bounds,
    ) -> Result<Option<Cached>, Error> {
        self.lookup(stat, b, true)
    }
    /// Refuse conflicting mappings and prevent stale writer evidence from resurrecting a tombstone.
    fn lookup(
        &self,
        stat: &StatSnapshot,
        b: &Bounds,
        identity: bool,
    ) -> Result<Option<Cached>, Error> {
        let mut found: Option<Cached> = None;
        for projection in &self.projections {
            b.check()?;
            let candidate = if identity {
                projection.identity(stat, b, &self.journal_dir)?
            } else {
                projection.path(stat.path.as_str(), b, &self.journal_dir)?
            };
            let Some(candidate) = candidate else {
                continue;
            };
            if let Some(prior) = &mut found {
                let prior_matches = identity_key(&prior.observation.stat)? == identity_key(stat)?;
                let candidate_matches =
                    identity_key(&candidate.observation.stat)? == identity_key(stat)?;
                if !identity && prior_matches != candidate_matches {
                    if candidate_matches {
                        *prior = candidate;
                    }
                    continue;
                }
                if prior.observation.source_id != candidate.observation.source_id {
                    // Different historical native objects at one path do not merge their asset IDs.
                    if !identity && !candidate_matches {
                        continue;
                    }
                    return Err(Error::Recovery);
                }
                let ambiguous = prior.observation.identity_ambiguous
                    || candidate.observation.identity_ambiguous;
                if candidate.observation.change == ChangeKind::Deleted
                    || (prior.observation.change != ChangeKind::Deleted
                        && candidate.observation.stat.path == stat.path)
                {
                    *prior = candidate;
                }
                prior.observation.identity_ambiguous = ambiguous;
            } else {
                found = Some(candidate);
            }
        }
        Ok(found)
    }
    /// Check whether any writer stream already records this source ID at a different path
    /// (for example after a `Renamed` observation in this or an earlier scan).
    pub(super) fn moved_from_path(&self, old: &Observation, b: &Bounds) -> Result<bool, Error> {
        for projection in &self.projections {
            b.check()?;
            if let Some(candidate) = projection.identity(&old.stat, b, &self.journal_dir)?
                && candidate.observation.source_id == old.source_id
                && candidate.observation.stat.path != old.stat.path
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    /// Write only the current writer's disposable frames after its visible append is synchronized.
    pub(super) fn save(&self, value: &Cached, b: &Bounds) -> Result<(), Error> {
        self.projections[self.current].save(value, b)
    }
}
