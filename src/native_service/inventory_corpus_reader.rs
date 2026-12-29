//! Actual readonly whole-tuple opening: aggregate pin precedes every header/component open.
use super::*;
use omni_service::authority::SelectionLease;
use sha2::{Digest, Sha256};

const READER_MEMORY: u64 = 8 * 1024 * 1024;
#[cfg(test)]
thread_local! {
    static TEST_UNPINNED_HEADERS:std::cell::Cell<usize>=const{std::cell::Cell::new(0)};
    static TEST_SOURCE_PART_READS:std::cell::Cell<u64>=const{std::cell::Cell::new(0)};
    static TEST_INPUT_OPENS:std::cell::Cell<u64>=const{std::cell::Cell::new(0)};
    static TEST_INPUT_BYTES:std::cell::Cell<u64>=const{std::cell::Cell::new(0)};
    static TEST_INPUT_OBJECTS:std::cell::Cell<u64>=const{std::cell::Cell::new(0)};
}
struct Inputs {
    permit: Arc<Permit>,
    funding: Option<Work>,
}
/// An actual Query/root/aggregate-pin owner, not a path/hash/manifest reconstruction grant.
/// Controllers keep this owner through all component consumers and bounded delivery.
pub struct NativeTupleRead {
    pub(super) physical: Arc<Physical>,
    /// Effective direct-text policy checked against this exact tuple's sealed fingerprint.
    pub(super) text_limit: crate::IndexTextLimit,
    /// Additional diagnostic restrictions from the same marker guarded by this permit.
    pub(super) notice_restrictions: Arc<NoticeRestrictions>,
    pub(super) permit: Arc<Permit>,
    pub(super) deadline: Instant,
}
pub(super) struct Physical {
    parent: File,
    namespace: File,
    namespace_name: String,
    namespace_identity: (u64, u64),
    pub stage: File,
    _readers: File,
    _header: File,
    pub members: File,
    pub(super) library: wire::Id,
    lease: SelectionLease,
    pub pointer: selection::Pointer,
    pub data: tuple::Header,
    header_version: [u64; 8],
    members_version: [u64; 8],
    readers_version: [u64; 8],
    // Retain validated member records when they fit the reader's prepaid metadata envelope.
    member_lookup: Option<Vec<tuple::Member>>,
    pub(super) input_reads: query::ReadAllowance,
    input_limit: u64,
    input_objects_limit: u64,
    // Actual descriptors/pins and all metadata above die before their one paid resource lifetime.
    _funding: Work,
}
fn open(directory: &File, name: &str, directory_only: bool) -> Result<File> {
    #[cfg(test)]
    if name == "tuple.json" && !directory_only {
        let probe = open(directory, "READERS", false)?;
        if fs2::FileExt::try_lock_exclusive(&probe).is_ok() {
            TEST_UNPINNED_HEADERS.with(|count| count.set(count.get() + 1));
        }
    }
    let mut flags = rustix::fs::OFlags::RDONLY
        | rustix::fs::OFlags::CLOEXEC
        | rustix::fs::OFlags::NOFOLLOW
        | rustix::fs::OFlags::NONBLOCK;
    if directory_only {
        flags |= rustix::fs::OFlags::DIRECTORY;
    }
    Ok(File::from(rustix::fs::openat(
        directory,
        name,
        flags,
        rustix::fs::Mode::empty(),
    )?))
}
/// Distinguishes an unpublished native index from a broken selected generation.
#[derive(Debug)]
struct MissingSelection;

impl std::fmt::Display for MissingSelection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("no selected native index")
    }
}

/// Opens a selector entry and identifies absence at that boundary only.
fn open_selection_entry(directory: &File, name: &str, directory_only: bool) -> Result<File> {
    open(directory, name, directory_only).map_err(|error| {
        if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) {
            error.context(MissingSelection)
        } else {
            error
        }
    })
}

fn same(a: &File, b: &File) -> Result<bool> {
    let a = a.metadata()?;
    let b = b.metadata()?;
    Ok((a.dev(), a.ino()) == (b.dev(), b.ino()))
}
/// Check a name against the pinned identity without following a replacement symlink.
fn same_named(directory: &File, name: &str, identity: (u64, u64)) -> Result<bool> {
    let named = rustix::fs::statat(directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)?;
    Ok((named.st_dev as _, named.st_ino as _) == identity)
}
/// Read the version of a still-named sealed member without following symlinks.
fn named_stamp(directory: &File, name: &str) -> Result<[u64; 8]> {
    let named = rustix::fs::statat(directory, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW)?;
    Ok([
        named.st_dev as _,
        named.st_ino as _,
        named.st_size as _,
        named.st_mtime as _,
        named.st_mtime_nsec as _,
        named.st_ctime as _,
        named.st_ctime_nsec as _,
        named.st_nlink as _,
    ])
}
fn read_small(
    file: &File,
    mut check: impl FnMut() -> Result<()>,
    admit: &impl Fn(u64) -> Result<()>,
) -> Result<Vec<u8>> {
    check()?;
    let before = stamp(file)?;
    anyhow::ensure!(
        before[2] <= FRAME as u64,
        "tuple metadata frame exceeds existing format"
    );
    admit(before[2])?;
    let mut bytes = vec![0; usize::try_from(before[2])?];
    file.read_exact_at(&mut bytes, 0)?;
    #[cfg(test)]
    TEST_INPUT_BYTES.set(TEST_INPUT_BYTES.get() + bytes.len() as u64);
    check()?;
    anyhow::ensure!(stamp(file)? == before, "tuple metadata changed while read");
    Ok(bytes)
}
impl Physical {
    pub(super) fn metadata_memory(&self) -> Result<u64> {
        Ok(self._funding.remaining()?.memory_bytes)
    }
    pub(super) fn member_exists_admitted(
        &self,
        name: &str,
        check: impl FnMut() -> Result<()>,
        admit: &impl Fn(u64) -> Result<()>,
    ) -> Result<bool> {
        Ok(self
            .lookup_member(name, check, admit, |member| Ok(!member.directory))?
            .unwrap_or(false))
    }
    #[cfg(test)]
    pub(super) fn open_verified(
        &self,
        name: &str,
        check: impl FnMut() -> Result<()>,
    ) -> Result<File> {
        self.open_verified_admitted(name, check, &|n| {
            self.input_reads.admit(n, self.input_limit)
        })
    }
    pub(super) fn open_verified_admitted(
        &self,
        name: &str,
        check: impl FnMut() -> Result<()>,
        admit: &impl Fn(u64) -> Result<()>,
    ) -> Result<File> {
        self.lookup_member(name, check, admit, |member| {
            anyhow::ensure!(!member.directory, "tuple component is not a regular file");
            let file = tuple::open_member(&self.stage, name)?;
            anyhow::ensure!(
                file.metadata()?.is_file() && stamp(&file)? == member.version,
                "tuple component identity/version changed"
            );
            Ok(file)
        })?
        .context("required component is absent from complete tuple")
    }
    /// Find one record in the held manifest, using the caller's exact scope and tuple check.
    /// A retained record supplies sealed metadata only. Opening a component still checks its live version.
    fn lookup_member<T>(
        &self,
        name: &str,
        mut check: impl FnMut() -> Result<()>,
        admit: &impl Fn(u64) -> Result<()>,
        use_member: impl FnOnce(&tuple::Member) -> Result<T>,
    ) -> Result<Option<T>> {
        check()?;
        let result = if let Some(lookup) = &self.member_lookup {
            lookup
                .binary_search_by(|member| member.name.as_str().cmp(name))
                .ok()
                .map(|index| use_member(&lookup[index]))
                .transpose()?
        } else {
            let mut offset = 0;
            let mut result = None;
            while offset < self.members_version[2] {
                let (member, next) =
                    read_frame_admitted::<tuple::Member>(&self.members, offset, admit)?;
                offset = next;
                if member.name == name {
                    result = Some(use_member(&member)?);
                    break;
                }
                check()?;
            }
            result
        };
        check()?;
        Ok(result)
    }
    pub fn check(&self) -> Result<()> {
        self.lease.check().map_err(refused_error)?;
        self.check_components()
    }
    /// Verify the held generation after its owner has checked the exact selection.
    fn check_components(&self) -> Result<()> {
        // The account directory is fixed for this process and its exact FD is held here.
        Account::current()?;
        anyhow::ensure!(
            same_named(&self.parent, &self.namespace_name, self.namespace_identity)?,
            "tuple namespace identity changed"
        );
        anyhow::ensure!(
            same_named(
                &self.namespace,
                &self.pointer.stage,
                self.pointer.stage_root
            )?,
            "pinned tuple generation identity changed"
        );
        // The held descriptors pin the original inodes. An exact named stamp
        // checks both retained identity and current metadata in one observation.
        for (name, version) in [
            ("tuple.json", self.header_version),
            ("members.rows", self.members_version),
            ("READERS", self.readers_version),
        ] {
            anyhow::ensure!(
                named_stamp(&self.stage, name)? == version,
                "pinned tuple metadata version changed"
            );
        }
        Ok(())
    }
    /// Verify each sealed member before use and reuse the decoded records if they fit.
    /// Large manifests keep the existing streamed lookup, with the same input accounting.
    fn verify_all(
        &self,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<Option<Vec<tuple::Member>>> {
        // Leave the rest of the prepaid envelope for query checks and transient frame decoding.
        // Only the live vector slots and member names belong to the lookup.
        let slots = self
            .data
            .members
            .checked_mul(size_of::<tuple::Member>() as u64);
        let mut remaining = slots.and_then(|slots| (READER_MEMORY / 4).checked_sub(slots));
        let mut lookup = remaining.map(|_| Vec::with_capacity(self.data.members as usize));
        let mut offset = 0;
        let mut count = 0;
        while offset < self.members_version[2] {
            check()?;
            self.input_reads.admit_object(self.input_objects_limit)?;
            let (mut member, next) =
                read_frame_admitted::<tuple::Member>(&self.members, offset, &|n| {
                    self.input_reads.admit(n, self.input_limit)
                })?;
            #[cfg(test)]
            {
                TEST_INPUT_BYTES.set(TEST_INPUT_BYTES.get() + next - offset);
                TEST_INPUT_OBJECTS.set(TEST_INPUT_OBJECTS.get() + 1);
            }
            let file = tuple::open_member(&self.stage, &member.name)?;
            let metadata = file.metadata()?;
            anyhow::ensure!(
                metadata.is_dir() == member.directory && stamp(&file)? == member.version,
                "incomplete or changed whole tuple component"
            );
            offset = next;
            count += 1;
            anyhow::ensure!(count <= self.data.members, "excess tuple members");
            remaining =
                remaining.and_then(|bytes| bytes.checked_sub(member.name.capacity() as u64));
            if remaining.is_none() {
                lookup = None;
            } else if let Some(lookup) = &mut lookup {
                member.sha256 = None;
                lookup.push(member);
            }
        }
        anyhow::ensure!(
            count == self.data.members,
            "whole tuple member coverage differs"
        );
        self.check()?;
        check()?;
        if let Some(lookup) = &mut lookup {
            lookup.sort_unstable_by(|left, right| left.name.cmp(&right.name));
            anyhow::ensure!(
                lookup.windows(2).all(|pair| pair[0].name != pair[1].name),
                "duplicate tuple member"
            );
        }
        Ok(lookup)
    }
}
pub(super) struct TuplePart {
    pub(super) data: SourcePart,
    physical: Arc<Physical>,
    source_rows: Arc<File>,
    rows_version: [u64; 8],
    framed_bytes: u64,
}
impl TuplePart {
    pub(super) fn framed_bytes(&self) -> u64 {
        self.framed_bytes
    }
    pub(super) fn check_reader(&self, reader: &NativeTupleRead) -> Result<()> {
        anyhow::ensure!(
            Arc::ptr_eq(&self.physical, &reader.physical),
            "foreign actual tuple-part owner"
        );
        reader.check()?;
        anyhow::ensure!(
            stamp(&self.source_rows)? == self.rows_version,
            "source table changed after actual decode"
        );
        Ok(())
    }
    fn check(&self, file: &File) -> Result<()> {
        // The exact selection was bound before registering this dependency on the permit.
        self.physical.check_components()?;
        anyhow::ensure!(
            stamp(&self.source_rows)? == self.rows_version
                && knowledge_local::source_stamp(&file.metadata()?) == self.data.original_version,
            "cached source/component dependency changed"
        );
        Ok(())
    }
    pub(super) fn source(
        self,
        library_id: &wire::Id,
        permit: &Permit,
        observed: NativeObservedSource,
    ) -> Result<NativeSource> {
        self.physical
            .lease
            .check_permit(permit)
            .map_err(refused_error)?;
        anyhow::ensure!(
            *library_id == self.physical.library
                && self.data.document.key.namespace == library_id.as_str()
                && self.data.document.key.id == observed.source_id()
                && self.data.document.locator.as_deref()
                    == Some(observed.observation().stat.path.as_str()),
            "opaque tuple part does not select this actual M1 source"
        );
        let digest = knowledge_core::data::ContentDigest::new(self.data.document.digest.clone())?;
        let version = self.data.original_version;
        NativeSource::open_cached_query(
            library_id,
            permit,
            observed,
            version,
            digest,
            Arc::new(move |file| self.check(file)),
        )
    }
}
impl NativeTupleRead {
    #[cfg(test)]
    pub(in crate::native_service) fn test_input_probes() -> (u64, u64, u64) {
        (
            TEST_INPUT_OPENS.get(),
            TEST_INPUT_BYTES.get(),
            TEST_INPUT_OBJECTS.get(),
        )
    }
    #[cfg(test)]
    pub(super) fn test_part_read_count() -> u64 {
        TEST_SOURCE_PART_READS.get()
    }
    /// Bind one opaque cached part to a SEPARATE actual current M1 row and Query read scope.
    /// Checks actual original FD/stamp without whole-NAS body hashing; stale requires Refresh.
    /// Returned source retains this aggregate metadata/pin owner through its last read/delivery.
    pub fn current_source_at(
        &self,
        service: &NativeLibraryService,
        permit: &Permit,
        observed: NativeObservedSource,
        offset: u64,
    ) -> Result<Option<(NativeSource, u64)>> {
        match self.part(offset)? {
            Some((part, next)) => Ok(Some((
                part.source(&service.library, permit, observed)?,
                next,
            ))),
            None => Ok(None),
        }
    }
    pub(super) fn part(&self, offset: u64) -> Result<Option<(TuplePart, u64)>> {
        self.part_admitted(offset, &|n| {
            self.physical
                .input_reads
                .admit(n, self.physical.input_limit)
        })
    }
    pub(super) fn part_admitted(
        &self,
        offset: u64,
        admit: &impl Fn(u64) -> Result<()>,
    ) -> Result<Option<(TuplePart, u64)>> {
        self.check()?;
        let file = Arc::new(self.physical.open_verified_admitted(
            "sources.rows",
            || self.check(),
            admit,
        )?);
        let version = stamp(&file)?;
        if offset == version[2] {
            return Ok(None);
        }
        anyhow::ensure!(
            offset < version[2],
            "source cursor is outside selected tuple"
        );
        let (data, next) = read_frame_admitted::<SourcePart>(&file, offset, admit)?;
        #[cfg(test)]
        TEST_SOURCE_PART_READS.set(TEST_SOURCE_PART_READS.get() + 1);
        self.check()?;
        anyhow::ensure!(
            stamp(&file)? == version,
            "source table changed while reading part"
        );
        Ok(Some((
            TuplePart {
                data,
                physical: self.physical.clone(),
                source_rows: file,
                rows_version: version,
                framed_bytes: next - offset,
            },
            next,
        )))
    }
    /// Read `count` source frames from one sources.rows open.
    /// `admit` charges frame bytes. The caller admits one object per frame before this read.
    pub(super) fn read_parts(
        &self,
        offset: u64,
        count: usize,
        admit: &impl Fn(u64) -> Result<()>,
    ) -> Result<(Vec<TuplePart>, u64)> {
        self.check()?;
        let file = Arc::new(self.physical.open_verified_admitted(
            "sources.rows",
            || self.check(),
            admit,
        )?);
        let version = stamp(&file)?;
        let mut at = offset;
        let mut parts = Vec::with_capacity(count);
        for _ in 0..count {
            anyhow::ensure!(at < version[2], "source cursor is outside selected tuple");
            let (data, next) = read_frame_admitted::<SourcePart>(&file, at, admit)?;
            #[cfg(test)]
            TEST_SOURCE_PART_READS.set(TEST_SOURCE_PART_READS.get() + 1);
            parts.push(TuplePart {
                data,
                physical: self.physical.clone(),
                source_rows: file.clone(),
                rows_version: version,
                framed_bytes: next - at,
            });
            at = next;
        }
        self.check()?;
        anyhow::ensure!(
            stamp(&file)? == version,
            "source table changed while reading part"
        );
        Ok((parts, at))
    }
    /// Complete bounded metadata/root/header/manifest/pin envelope, not kernel/vector query costs.
    pub fn requirement() -> Reservation {
        Reservation {
            memory_bytes: READER_MEMORY,
            temporary_bytes: 0,
        }
    }
    /// Recheck actual Query, selected root, policy, deadline and all pinned metadata identities.
    pub fn check(&self) -> Result<()> {
        anyhow::ensure!(Instant::now() < self.deadline, QueryBudgetExhausted::Millis);
        self.permit.check().map_err(refused_error)?;
        // The retained permit matched the exact immutable selection at construction.
        self.physical.check_components()
    }
    /// Immutable whole-tuple identity data. It grants no source, model or component permission.
    pub fn generation(&self) -> Result<&str> {
        self.check()?;
        Ok(&self.physical.pointer.stage)
    }
    /// Reports an absent selection. Failures opening a selected generation remain errors.
    pub(crate) fn selection_missing(error: &anyhow::Error) -> bool {
        error.is::<MissingSelection>()
    }

    /// Reads the publication clock from the pinned header.
    pub(crate) fn indexed_at(&self) -> Result<u64> {
        self.check()?;
        Ok(self
            .physical
            ._header
            .metadata()?
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)?
            .as_millis()
            .try_into()?)
    }

    /// Visits metadata once per source while holding the current Query and tuple pins.
    pub fn visit_indexed_files(
        &self,
        mut visit: impl FnMut(serde_json::Value) -> Result<()>,
    ) -> Result<()> {
        let mut offset = 0;
        let mut pending: Option<SourcePart> = None;
        while let Some((part, next)) = self.part(offset)? {
            let part = part.data;
            if part.representation_start != 0 {
                let source = pending
                    .as_mut()
                    .context("missing first indexed source fragment")?;
                anyhow::ensure!(
                    source.document.key == part.document.key,
                    "out-of-order indexed fragment"
                );
                source.tape_length = source
                    .tape_length
                    .checked_add(part.tape_length)
                    .context("indexed source size overflow")?;
            } else {
                if let Some(source) = pending.replace(part) {
                    self.visit_indexed_file(source, &mut visit)?;
                }
            }
            offset = next;
        }
        if let Some(source) = pending {
            self.visit_indexed_file(source, &mut visit)?;
        }
        self.check()
    }

    /// Projects the retained CLI metadata fields without reopening an original or its body.
    fn visit_indexed_file(
        &self,
        source: SourcePart,
        visit: &mut impl FnMut(serde_json::Value) -> Result<()>,
    ) -> Result<()> {
        let document = source.document;
        let path = wire::RelativePath::new(document.locator.context("indexed source path")?)?;
        match self.permit.check_path(&self.physical.library, &path) {
            Ok(()) => {}
            // An excluded row is omitted. A revoked permit still stops the scan.
            Err(wire::ErrorCode::NotExposed) => return self.check(),
            Err(code) => return Err(refused_error(code)),
        }
        let metadata = document.metadata;
        let tags = metadata
            .get("frontmatter_tags")
            .map(|tags| serde_json::from_str::<Vec<String>>(tags))
            .transpose()?
            .unwrap_or_default();
        let descriptions = metadata
            .get("frontmatter_descriptions")
            .map(|descriptions| serde_json::from_str::<Vec<String>>(descriptions))
            .transpose()?
            .unwrap_or_default();
        let modified = u64::try_from(source.original_version[2] as i64)
            .unwrap_or(0)
            .saturating_mul(1000)
            .saturating_add(source.original_version[3] / 1_000_000);
        visit(serde_json::json!({
            "path": path.as_str(),
            "title": metadata.get("frontmatter_title").unwrap_or(&document.title),
            "media_type": mime_guess::from_path(path.as_str()).first_or_octet_stream().to_string(),
            "size": document.size,
            "modified": modified,
            "sha256": document.digest,
            "tags": tags,
            "description": descriptions.join(" "),
            "status": source.status,
            "warnings": source.warnings,
            "extracted_bytes": source.tape_length,
        }))
    }

    /// Returns the sealed publication's counts and bounded warning summary.
    pub fn index_status(&self, library: &crate::KnowledgeBase) -> Result<serde_json::Value> {
        let indexed_at = self.indexed_at()?;
        let data = &self.physical.data;
        Ok(serde_json::json!({
            "root": library.root,
            "name": library.config.name,
            "indexed_at": indexed_at,
            "files": data.coverage.observations - data.coverage.tombstones,
            "vectors": data.vector_rows,
            "embedding": data.model,
            "warnings": data.index_warnings,
        }))
    }

    #[cfg(test)]
    pub(in crate::native_service) fn test_unpinned_header_opens(&self) -> usize {
        TEST_UNPINNED_HEADERS.with(std::cell::Cell::get)
    }
    #[cfg(test)]
    pub(in crate::native_service) fn test_part_path(&self, offset: u64) -> Result<String> {
        self.part(offset)?
            .context("actual cached source part")?
            .0
            .data
            .document
            .locator
            .context("actual source display metadata")
    }
    #[cfg(test)]
    pub(in crate::native_service) fn test_source_partition(
        &self,
        path: &str,
    ) -> Result<(u64, u64)> {
        let mut at = 0;
        let (source_at, data) = loop {
            let Some((part, next)) = self.part(at)? else {
                bail!("actual fixture source receipt absent")
            };
            if part.data.document.locator.as_deref() == Some(path) {
                break (at, part.data);
            }
            at = next;
        };
        let file = self
            .physical
            .open_verified("lexical.rows", || self.check())?;
        let mut at = 0;
        while at < file.metadata()?.len() {
            let (shard, next) = read_frame::<Shard>(&file, at)?;
            if shard.parts.contains(&data) {
                return Ok((source_at, at));
            }
            at = next;
        }
        bail!("actual fixture source partition absent")
    }
    #[cfg(test)]
    pub(in crate::native_service) fn test_partition_sources(
        &self,
        offset: u64,
    ) -> Result<Vec<(u64, u64, String, String)>> {
        let catalog = self
            .physical
            .open_verified("lexical.rows", || self.check())?;
        let (shard, _) = read_frame::<Shard>(&catalog, offset)?;
        let mut rows = Vec::new();
        let mut at = 0;
        while let Some((part, next)) = self.part(at)? {
            if shard.parts.contains(&part.data) {
                rows.push((
                    at,
                    next,
                    part.data.document.key.id,
                    part.data
                        .document
                        .locator
                        .context("actual original display path")?,
                ))
            }
            at = next;
        }
        anyhow::ensure!(
            rows.len() == shard.parts.len(),
            "actual sealed partition/source receipts differ"
        );
        Ok(rows)
    }
    #[cfg(test)]
    pub(in crate::native_service) fn test_header(&self) -> Result<serde_json::Value> {
        self.check()?;
        Ok(serde_json::to_value(&self.physical.data)?)
    }
    #[cfg(test)]
    pub(in crate::native_service) fn test_aggregate_exclusive(&self) -> Result<bool> {
        self.check()?;
        let file = open(&self.physical.stage, "READERS", false)?;
        Ok(fs2::FileExt::try_lock_exclusive(&file).is_ok())
    }
}
impl NativeLibraryService {
    /// Open ONLY an existing selected tuple under the actual Query/Owner and Core volume scope.
    /// No reconciliation, mkdir, journal upgrade, independent component CURRENT or payload query.
    /// The returned actual aggregate owner must survive all later consumers/delivery.
    pub fn open_corpus_tuple(
        &self,
        owner: &Owner,
        permit: Permit,
        funding: Work,
    ) -> Result<NativeTupleRead> {
        self.open_corpus_tuple_limited(owner, permit, funding, None)
    }
    pub(in crate::native_service) fn open_corpus_tuple_limited(
        &self,
        owner: &Owner,
        permit: Permit,
        funding: Work,
        limits: Option<(Budget, Instant)>,
    ) -> Result<NativeTupleRead> {
        anyhow::ensure!(
            funding.remaining()?.memory_bytes >= READER_MEMORY,
            "complete tuple reader metadata envelope is not prepaid"
        );
        let mut inputs = Inputs {
            permit: Arc::new(permit),
            funding: Some(funding),
        };
        let wire::Command::Query { query } =
            inputs.permit.admitted_command().map_err(refused_error)?
        else {
            bail!("actual Query required for tuple read")
        };
        anyhow::ensure!(
            query.library_ids.contains(&self.library)
                && query.budget.max_memory_bytes.get() >= READER_MEMORY,
            "tuple Query selection/budget differs"
        );
        let request_deadline = inputs.permit.query_deadline().map_err(refused_error)?;
        let (max_bytes, max_objects, deadline) = if let Some((budget, deadline)) = limits {
            anyhow::ensure!(
                budget.max_bytes <= query.budget.max_bytes.get()
                    && budget.max_files <= query.budget.max_files.get()
                    && budget.max_millis <= query.budget.max_millis.get()
                    && deadline <= request_deadline,
                "tuple input exceeds original actual Query budget/deadline"
            );
            anyhow::ensure!(Instant::now() < deadline, QueryBudgetExhausted::Millis);
            (budget.max_bytes, budget.max_files, deadline)
        } else {
            (
                query.budget.max_bytes.get(),
                query.budget.max_files.get(),
                request_deadline,
            )
        };
        let input_reads = query::ReadAllowance::new(0);
        // Two actual JSON metadata objects are required. Admit their complete known span
        // BEFORE any input descriptor opens/reads; this is DATA, not resource funding.
        input_reads.admit_object(max_objects)?;
        input_reads.admit_object(max_objects)?;
        let admit = |n| input_reads.admit(n, max_bytes);
        let lease = owner
            .pin_selection(&self.selection)
            .map_err(refused_error)?;
        lease.check_permit(&inputs.permit).map_err(refused_error)?;
        let source = inputs
            .permit
            .with_selected_context(&self.library, |root, _, _| {
                root.try_clone().map_err(refused)
            })
            .map_err(refused_error)?;
        let root = source.metadata()?;
        let original_root = (root.dev(), root.ino());
        let parent = Account::current()?.generated_directory()?;
        let namespace_name = selection::namespace_name(self.library.as_str(), original_root);
        #[cfg(test)]
        TEST_INPUT_OPENS.set(TEST_INPUT_OPENS.get() + 1);
        let namespace = open_selection_entry(&parent, &namespace_name, true)?;
        let namespace_meta = namespace.metadata()?;
        let namespace_identity = (namespace_meta.dev(), namespace_meta.ino());
        let writer = open(&namespace, "WRITER", false)?;
        let check = || -> Result<()> {
            anyhow::ensure!(Instant::now() < deadline, QueryBudgetExhausted::Millis);
            inputs.permit.check().map_err(refused_error)?;
            lease.check().map_err(refused_error)?;
            Ok(())
        };
        loop {
            check()?;
            match fs2::FileExt::try_lock_shared(&writer) {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => return Err(e.into()),
            }
        }
        let pointer_file = open_selection_entry(&namespace, "CURRENT", false)?;
        let pointer_version = stamp(&pointer_file)?;
        let bytes = read_small(&pointer_file, &check, &admit)?;
        let pointer: selection::Pointer = serde_json::from_slice(&bytes)?;
        #[cfg(test)]
        TEST_INPUT_OBJECTS.set(TEST_INPUT_OBJECTS.get() + 1);
        drop(bytes);
        anyhow::ensure!(
            pointer.format == 1
                && pointer.library == self.library.as_str()
                && pointer.original_root == original_root,
            "foreign whole tuple selector"
        );
        anyhow::ensure!(
            pointer.stage.starts_with("native-corpus-")
                && pointer.stage.len() <= 255
                && !pointer.stage.contains('/')
                && !pointer.stage.contains('\\')
                && Path::new(&pointer.stage).components().count() == 1,
            "invalid whole tuple generation name"
        );
        let stage = open(&namespace, &pointer.stage, true)?;
        let m = stage.metadata()?;
        anyhow::ensure!(
            (m.dev(), m.ino()) == pointer.stage_root,
            "selected generation identity differs"
        );
        // ACTUAL aggregate ownership is acquired before opening header or any component.
        let readers = open(&stage, "READERS", false)?;
        loop {
            check()?;
            match fs2::FileExt::try_lock_shared(&readers) {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => return Err(e.into()),
            }
        }
        let readers_version = stamp(&readers)?;
        let header = open(&stage, "tuple.json", false)?;
        anyhow::ensure!(
            stamp(&header)? == pointer.header_version,
            "selected tuple header identity/version differs"
        );
        let bytes = read_small(&header, &check, &admit)?;
        anyhow::ensure!(
            hex::encode(Sha256::digest(&bytes)) == pointer.header_sha256,
            "whole tuple header checksum differs"
        );
        let data: tuple::Header = serde_json::from_slice(&bytes)?;
        #[cfg(test)]
        TEST_INPUT_OBJECTS.set(TEST_INPUT_OBJECTS.get() + 1);
        drop(bytes);
        anyhow::ensure!(
            data.format == 1
                && data.library == self.library.as_str()
                && data.original_root == original_root
                && data.stage_root == pointer.stage_root
                && data.machinery == admitted::build_identity()
                && data.index_filter.as_deref() == self.corpus_filter.fingerprint()
                && data.index_text_limit == self.index_text_limit.fingerprint(),
            "whole tuple consuming/root identity differs; rebuild required"
        );
        anyhow::ensure!(
            data.coverage.observations
                == data
                    .sources
                    .checked_add(data.coverage.unavailable)
                    .and_then(|n| n.checked_add(data.coverage.tombstones))
                    .context("tuple coverage overflow")?,
            "whole tuple source coverage is incomplete"
        );
        let members = open(&stage, "members.rows", false)?;
        let members_version = stamp(&members)?;
        anyhow::ensure!(
            members_version[2] == data.members_length,
            "whole tuple member length differs"
        );
        admit(data.members_length)?;
        anyhow::ensure!(
            tuple::hash(&members, &check)? == data.members_sha256,
            "whole tuple member manifest checksum differs"
        );
        #[cfg(test)]
        TEST_INPUT_BYTES.set(TEST_INPUT_BYTES.get() + data.members_length);
        check()?;
        anyhow::ensure!(
            stamp(&pointer_file)? == pointer_version
                && same(&open(&namespace, "CURRENT", false)?, &pointer_file)?,
            "whole tuple changed while aggregate pin was acquired"
        );
        let physical = Arc::new(Physical {
            parent,
            namespace,
            namespace_name,
            namespace_identity,
            stage,
            _readers: readers,
            header_version: stamp(&header)?,
            _header: header,
            members,
            members_version,
            library: self.library.clone(),
            lease,
            pointer,
            data,
            readers_version,
            member_lookup: None,
            input_reads,
            input_limit: max_bytes,
            input_objects_limit: max_objects,
            _funding: inputs.funding.take().expect("actual paid reader lifetime"),
        });
        let mut reader = NativeTupleRead {
            physical,
            text_limit: self.index_text_limit.clone(),
            notice_restrictions: self.notice_restrictions.clone(),
            permit: inputs.permit,
            deadline,
        };
        let lookup = reader.physical.verify_all(|| reader.check())?;
        Arc::get_mut(&mut reader.physical)
            .expect("reader is the only owner before publication")
            .member_lookup = lookup;
        reader.check()?;
        drop(pointer_file);
        drop(writer); // Actual aggregate pin now protects unopened components.
        Ok(reader)
    }
}
