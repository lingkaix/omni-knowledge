//! Rank admitted published pages through the native lexical kernel.
use super::source::refused_error;
use super::*;
use crate::publication::{AcceptedHistoryError, LocalCommitPage, LocalHistory, LocalHistoryPolicy};
use knowledge_core::{
    admission::Account,
    backend::{Budget, EntryKind, Enumeration, EnumerationStop, MountBackend},
    data::{ContentDigest, RelativePath as BackendPath},
    jobs::{Claim, Key, Outcome, Priority, Reservation, Submission},
    manifest::{ManifestDocument, ManifestLimits, ManifestState, TextRoot},
};
use knowledge_history::Oid;
use knowledge_local::{
    CurrentAdmission, LocalMount, LocalReadPolicy, LocalityPremise, ReadDecision,
};
use knowledge_retrieval::{
    Content, Control, Document, KernelAdapter, Mode, Query, ScopeView, SourceKey, Work,
};
use knowledge_storage::{AcceptedSnapshot, Scope, okf};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
    sync::Arc,
    time::Instant,
};
use uuid::Uuid;

#[path = "governed_rules.rs"]
pub(crate) mod rules;

const MIB: u64 = 1024 * 1024;
const MAX_OBJECTS: u64 = 1000;
const MAX_INPUT: u64 = 8 * MIB;
const MAX_FRAME: u64 = 4 * MIB;
const STORAGE_SCRATCH: u64 = 16 * MIB;

/// Verified stat witness for an admitted raw source, rechecked at delivery without holding FDs.
struct RawWitness {
    path: wire::RelativePath,
    stat: (u64, u64, u64, i64, i64, i64, i64),
}

/// Report whether the request executes lexical payload search through the kernel frame.
fn uses_lexical_frame(request: &wire::SearchRequest) -> bool {
    !request.keywords.is_empty()
        && request.methods.iter().any(|method| {
            matches!(
                method,
                wire::SearchMethod::Bm25 | wire::SearchMethod::Literal | wire::SearchMethod::Regex
            )
        })
}

/// Deterministic test callback run between the raw-listing budget check and `open_claim`.
#[cfg(test)]
type RawOpenHook = Box<dyn FnMut(&wire::RelativePath)>;

#[cfg(test)]
thread_local! {
    /// Deterministic test hook run right between raw-listing budget check and `open_claim`.
    static TEST_BEFORE_RAW_OPEN: std::cell::RefCell<Option<RawOpenHook>> =
        const { std::cell::RefCell::new(None) };
}

/// Invoke the deterministic test hook before opening a listed raw file, if installed.
#[cfg(test)]
fn run_before_raw_open_hook(path: &wire::RelativePath) {
    TEST_BEFORE_RAW_OPEN.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(path);
        }
    });
}

/// Actual current access, results and execution credit held through their last delivery.
pub(crate) struct PublishedDelivery {
    pub(crate) result: wire::SearchResult,
    revision: Oid,
    library: wire::Id,
    raw: Vec<RawWitness>,
    permit: Permit,
    history: LocalHistory,
    reference_paths: BTreeSet<String>,
    job: PublishedJob,
}

impl PublishedDelivery {
    /// Recheck delivery authority, claim lifetime and the explicitly included mutable originals.
    pub(crate) fn checked(&self) -> Result<&wire::SearchResult> {
        self.job.check()?;
        self.permit.check().map_err(refused_error)?;
        for original in &self.raw {
            self.permit
                .check_path(&self.library, &original.path)
                .map_err(refused_error)?;
            self.permit
                .with_root(&self.library, |root| {
                    let file = LibraryHost::open_root(root, original.path.as_str())?;
                    let meta = file.metadata().map_err(|_| wire::ErrorCode::Changed)?;
                    if !meta.is_file() || LibraryHost::stat(&meta) != original.stat {
                        return Err(wire::ErrorCode::Changed);
                    }
                    Ok(())
                })
                .map_err(refused_error)?;
        }
        let scope = self.job.scope();
        self.history
            .check_published_path(okf::SCHEMA_PATH, &scope)?;
        for path in &self.reference_paths {
            self.history.check_published_path(path, &scope)?;
        }
        for hit in self.result.groups.iter().flat_map(|group| &group.files) {
            if hit.governance.is_none() {
                self.history
                    .check_published_path(hit.source.path.as_str(), &scope)?;
            }
            if let Some(page_id) = &hit.page_id {
                let suffix = format!("{}.md", page_id.as_str());
                let root = hit
                    .source
                    .path
                    .as_str()
                    .strip_suffix(&suffix)
                    .ok_or_else(|| refused_error(wire::ErrorCode::Internal))?;
                for successor in hit.superseded_by.iter().flatten() {
                    let path = wire::RelativePath::new(format!("{root}{successor}.md"))
                        .map_err(|_| refused_error(wire::ErrorCode::InvalidRequest))?;
                    self.permit
                        .check_path(&hit.source.library_id, &path)
                        .map_err(refused_error)?;
                    self.history.check_published_path(path.as_str(), &scope)?;
                }
            }
        }
        Ok(&self.result)
    }

    /// Recheck access on every attempt. Until a write succeeds, also require the ranked head.
    /// A later publication can coexist with delivery of the already stated revision.
    pub(crate) fn check_write(&self, started: bool) -> Result<()> {
        self.checked()?;
        if !started
            && !self
                .history
                .check_accepted_head(&self.job.scope(), &self.revision)
                .inspect_err(collect_history_error)?
        {
            return Err(refused_error(wire::ErrorCode::Changed))
                .context("The published notebook changed meanwhile. Ask again.");
        }
        Ok(())
    }

    /// Record complete delivery only after the caller's final output succeeds.
    pub(crate) fn delivered(&mut self) {
        self.job.completed = true;
    }
}

/// A local query execution charged to the existing account, with its own selected library key.
struct PublishedJob {
    library: String,
    descriptor: ContentDigest,
    id: String,
    claim: Arc<Claim>,
    completed: bool,
}

impl PublishedJob {
    /// Quote kernel work before submitting the bounded published query.
    fn start(request: &wire::SearchRequest, library: &wire::Id) -> Result<Self> {
        KernelAdapter::initialize_runtime()?;
        let budget = Budget {
            max_files: request.budget.max_files.get().min(MAX_OBJECTS),
            max_bytes: request.budget.max_bytes.get().min(MAX_INPUT),
            max_millis: request.budget.max_millis.get(),
            max_memory_bytes: request.budget.max_memory_bytes.get().min(512 * MIB),
        };
        let kernel = KernelAdapter::publish_requirement(MAX_FRAME)?;
        if budget.max_memory_bytes < kernel.memory_bytes + STORAGE_SCRATCH + 16 * MIB {
            return Err(refused_error(wire::ErrorCode::BudgetExhausted));
        }
        Self::submit(
            library,
            &serde_json::to_vec(request)?,
            budget,
            kernel.temporary_bytes,
        )
    }

    /// Submit one selected operation with the History envelope and any extra kernel scratch.
    fn submit(
        library: &wire::Id,
        request: &[u8],
        budget: Budget,
        temporary_bytes: u64,
    ) -> Result<Self> {
        let descriptor = ContentDigest::new(hex::encode(Sha256::digest(request)))?;
        let id = Uuid::new_v4().to_string();
        let library = library.as_str().to_owned();
        let key = Self::job_key(&library, &descriptor, &id);
        let account = Account::current()?;
        let usage = account.queue().usage()?;
        if usage.pending != 0 || usage.unsettled != 0 {
            return Err(refused_error(wire::ErrorCode::Busy));
        }
        let proof = knowledge_history::History::required_resources(&budget)?;
        let submitted = account.submit(Submission {
            key,
            operation_id: &id,
            job_id: &id,
            budget,
            reservation: Reservation {
                memory_bytes: budget.max_memory_bytes,
                temporary_bytes: proof.temporary_bytes + temporary_bytes,
            },
            priority: Priority::Normal,
            max_attempts: 1,
        })?;
        let Some(claim) = account.queue().claim(Instant::now())? else {
            account.queue().cancel(submitted.job, key)?;
            account.queue().retire(submitted.job, key)?;
            return Err(refused_error(wire::ErrorCode::Busy));
        };
        if claim.job() != submitted.job {
            let retained = crate::mcp_native::retain_unexpected_claim(claim);
            if let Err(error) = account
                .queue()
                .cancel(submitted.job, key)
                .and_then(|_| account.queue().retire(submitted.job, key))
            {
                return Err(retained.context(error));
            }
            return Err(retained);
        }
        Ok(Self {
            library,
            descriptor,
            id,
            claim: Arc::new(claim),
            completed: false,
        })
    }

    /// Bind each data examination to this exact submitted job and selected library.
    fn job_key<'a>(library: &'a str, descriptor: &'a ContentDigest, id: &'a str) -> Key<'a> {
        Key {
            context: "published-query",
            library,
            mount: None,
            source: id,
            version: descriptor,
            recipe: descriptor,
            processor: descriptor,
        }
    }

    /// Borrow the same live key used for submission.
    fn key(&self) -> Key<'_> {
        Self::job_key(&self.library, &self.descriptor, &self.id)
    }

    /// Borrow a prepaid Storage scratch window without admitting a second job.
    fn scope(&self) -> Scope<'_> {
        Scope {
            claim: &self.claim,
            key: self.key(),
            scratch_bytes: STORAGE_SCRATCH,
        }
    }

    /// Check the exact deadline and cooperative cancellation before processing or delivery.
    fn check(&self) -> Result<()> {
        if Instant::now() >= self.claim.deadline() {
            return Err(refused_error(wire::ErrorCode::BudgetExhausted));
        }
        if let Some(stop) = self.claim.stop_requested(self.key())? {
            return Err(crate::admitted::Stopped(stop).into());
        }
        Ok(())
    }
}

impl Drop for PublishedJob {
    /// Settle this synchronous job after its native source and response owners are gone.
    fn drop(&mut self) {
        if let Ok(account) = Account::current() {
            let queue = account.queue();
            let key = self.key();
            let outcome = if self.completed {
                Outcome::Completed
            } else {
                Outcome::Partial
            };
            if queue.settle(&self.claim, key, outcome).is_ok() {
                let _ = queue.retire(self.claim.job(), key);
            }
        }
    }
}

/// Extra facts owned by the same admitted notebook projection as this candidate's bytes.
struct PageEvidence {
    id: wire::RelativePath,
    source_refs: Vec<String>,
    superseded_by: Vec<String>,
    stale_review: Option<bool>,
}

/// One candidate's exact text and public source metadata, after access and eligibility checks.
struct Candidate {
    path: wire::RelativePath,
    title: String,
    description: String,
    tags: Vec<String>,
    body: Option<String>,
    /// First byte available for scan excerpts, or `None` for an unresolved header.
    scan_body_start: Option<usize>,
    digest: wire::Digest,
    size: u64,
    ungoverned: bool,
    notebook: Option<PageEvidence>,
}

impl Candidate {
    /// Create the kernel input from exact bytes and current admitted metadata.
    fn document(&self) -> Document {
        let text = self.body.clone();
        let content = match text {
            Some(text) => Content::InlineText { text: Some(text) },
            None => Content::Unreadable,
        };
        Document {
            key: SourceKey {
                namespace: "published".into(),
                id: self.path.as_str().into(),
            },
            revision: self.digest.as_str().into(),
            digest: self.digest.as_str().into(),
            size: self.size,
            name: self.path.as_str().into(),
            title: self.title.clone(),
            media_type: "text/plain".into(),
            content,
            text_ranges: None,
            language: None,
            metadata: BTreeMap::new(),
            locator: Some(self.path.as_str().into()),
        }
    }

    /// Project the verified body or metadata under a stable library-relative identity.
    fn source(&self, library: &wire::Id) -> Result<wire::Source> {
        let path = self.path.clone();
        let source_id = wire::Id::new(format!(
            "source-{:x}",
            Sha256::digest(path.as_str().as_bytes())
        ))?;
        Ok(wire::Source {
            library_id: library.clone(),
            source_id,
            mount_id: None,
            path: path.clone(),
            logical_path: path.clone(),
            title: self.title.clone(),
            description: self.description.clone(),
            tags: self.tags.clone(),
            annotation_path: (!self.ungoverned).then_some(path),
            digest: Some(self.digest.clone()),
            digest_state: wire::DigestState::Verified,
            version: None,
            size_bytes: Some(wire::U64::new(self.size)),
            media_type: None,
            created_at: None,
            modified_at: None,
            availability: wire::Availability::Available,
            residency: wire::Residency::Resident,
            activity: wire::Activity::Stable,
            conflict_source_id: None,
        })
    }
}

/// Count examined bodies before retention. Budget failures never fall back to a wider live corpus.
#[derive(Default)]
struct InputSpend {
    objects: u64,
    bytes: u64,
}

impl InputSpend {
    /// Compute the remaining aggregate body and enumeration allowance before an immutable read.
    fn remaining(&self, scope: &Scope<'_>) -> u64 {
        scope.claim.budget().max_bytes.saturating_sub(self.bytes)
    }

    /// Charge an observed upper bound against the selected operation's original ceiling.
    fn add(&mut self, scope: &Scope<'_>, objects: u64, bytes: u64) -> Result<()> {
        check_scope(scope)?;
        self.objects = self.objects.saturating_add(objects);
        self.bytes = self.bytes.saturating_add(bytes);
        let budget = scope.claim.budget();
        if self.objects > budget.max_files || self.bytes > budget.max_bytes {
            return Err(refused_error(wire::ErrorCode::BudgetExhausted));
        }
        Ok(())
    }

    /// Record actual observed progress after a budget-stopped partial listing without clamping.
    fn record_exhausted(&mut self, scope: &Scope<'_>, objects: u64, bytes: u64) -> Result<()> {
        check_scope(scope)?;
        self.objects = self.objects.saturating_add(objects);
        self.bytes = self.bytes.saturating_add(bytes);
        Ok(())
    }
}

/// Check the prepaid claim's deadline and cooperative cancellation before reading immutable input.
fn check_scope(scope: &Scope<'_>) -> Result<()> {
    if Instant::now() >= scope.claim.deadline() {
        return Err(refused_error(wire::ErrorCode::BudgetExhausted));
    }
    if let Some(stop) = scope.claim.stop_requested(scope.key)? {
        return Err(crate::admitted::Stopped(stop).into());
    }
    Ok(())
}

/// Read the selected revision and rank its admitted projection using the same lexical kernel.
pub(crate) fn execute(
    kb: &KnowledgeBase,
    permit: Permit,
    request: &wire::SearchRequest,
    library: &wire::Id,
) -> Result<PublishedDelivery> {
    let job = PublishedJob::start(request, library)?;
    let history = LocalHistory::open(kb, &job.claim)
        .inspect_err(collect_history_error)
        .map_err(|_| refused_error(wire::ErrorCode::Offline))?
        .ok_or_else(|| refused_error(wire::ErrorCode::Offline))?;
    let projection = project(kb, &permit, request, library, &job, &history)
        .inspect_err(collect_history_error)?;
    let group = rank(
        kb,
        &permit,
        request,
        library,
        Some(wire::Id::new(projection.revision.as_str())?),
        projection.candidates,
        projection.source_partial,
        &job,
    )?;
    let result = wire::SearchResult {
        applied: request.clone(),
        groups: vec![group],
    };
    Ok(PublishedDelivery {
        result,
        revision: projection.revision,
        library: library.clone(),
        raw: projection.raw,
        permit,
        history,
        reference_paths: projection.reference_paths,
        job,
    })
}

/// Keep an admitted History child through controlled collection before releasing its claim.
fn collect_history_error(error: &anyhow::Error) {
    let history = error
        .downcast_ref::<knowledge_history::Error>()
        .or_else(|| match error.downcast_ref::<knowledge_storage::Error>() {
            Some(knowledge_storage::Error::History(error)) => Some(error),
            _ => None,
        });
    if let Some(knowledge_history::Error::Unsettled(child)) = history {
        while child.collect().is_err() {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
    }
}

/// Selected revision and candidates, plus dependencies held until the result is delivered.
struct Projection {
    revision: Oid,
    candidates: Vec<Candidate>,
    raw: Vec<RawWitness>,
    reference_paths: BTreeSet<String>,
    source_partial: Option<&'static str>,
}

/// One admitted page at the accepted revision and its parsed, validated facts.
struct PageRow {
    facts: okf::PublishedPage,
    content: String,
    digest: wire::Digest,
    current_eligible: bool,
}

/// Accepted pages and their disposable subject and reverse link indexes.
/// Page and edge keys are library-relative paths under the selected manifest text root.
#[derive(Default)]
struct PublishedProjection {
    pages: Vec<(String, PageRow)>,
    applies_to: BTreeMap<String, BTreeSet<usize>>,
    superseded_by: BTreeMap<String, BTreeSet<usize>>,
    linked_from: BTreeMap<String, BTreeSet<usize>>,
    paths: BTreeSet<String>,
    unresolved_conflicts: usize,
    reference_paths: BTreeSet<String>,
}

#[derive(Default)]
struct RefreshSelection<'a> {
    search: Option<&'a wire::SearchRequest>,
    current_visible: Option<&'a BTreeSet<String>>,
    include_inactive: bool,
}

/// Refresh the governed corpus after current access, validation and conflict holds are known.
/// Search, rule push and maintenance use this same accepted-snapshot projection.
#[allow(clippy::too_many_arguments)]
fn refresh_pages(
    snapshot: &AcceptedSnapshot<'_, LocalHistoryPolicy>,
    convention: okf::Convention,
    permit: &Permit,
    library: &wire::Id,
    scope: &Scope<'_>,
    spend: &mut InputSpend,
    now: time::OffsetDateTime,
    selection: RefreshSelection<'_>,
) -> Result<PublishedProjection> {
    permit.check_library(library).map_err(refused_error)?;
    permit
        .check_path(library, &wire::RelativePath::new(okf::SCHEMA_PATH)?)
        .map_err(refused_error)?;
    let schema = snapshot.scope_schema_bounded(spend.remaining(scope))?;
    spend.add(
        scope,
        0,
        schema.as_ref().map_or(0, |schema| schema.len() as u64),
    )?;
    let id = Uuid::parse_str(snapshot.library_id())?;
    let workspace = okf::workspace_id(id);
    let text_root = snapshot.text_root();
    let prefix = format!("{text_root}/");
    let mut view = PublishedProjection::default();
    for path in snapshot.page_paths()? {
        if readable(permit, library, &wire::RelativePath::new(path.as_str())?)? {
            view.paths.insert(path);
        }
    }
    let mut holds = snapshot.hidden_conflict_targets_with_convention(
        convention,
        &view.paths,
        spend.remaining(scope),
        |objects, bytes| {
            spend
                .add(scope, objects, bytes)
                .map_err(|_| knowledge_storage::Error::Budget)
        },
    )?;
    let mut conforming = BTreeMap::new();
    let mut subjects = Vec::new();
    let mut rows = Vec::new();
    for path in &view.paths {
        spend.add(scope, 1, 0)?;
        let content = snapshot
            .page_bounded(path, spend.remaining(scope))?
            .context("accepted page is missing")?;
        spend.add(scope, 0, content.len() as u64)?;
        let Some(relative) = path.strip_prefix(&prefix) else {
            continue;
        };
        let Some(mut facts) = okf::inspect_published_page_with_convention(
            convention,
            id,
            relative,
            &content,
            schema.as_deref(),
            |target| view.paths.contains(&format!("{prefix}{target}")),
        ) else {
            subjects.extend(okf::observation_conflict_subjects_with_convention(
                convention, relative, &content,
            ));
            continue;
        };
        subjects.append(&mut facts.conflict_subjects);
        if !facts.visible_sensitivity() {
            continue;
        }
        let digest = wire::Digest::new(hex::encode(Sha256::digest(content.as_bytes())))?;
        conforming.insert(path.clone(), digest.clone());
        let tags = selection
            .search
            .is_none_or(|request| tags_match(request, &facts.tags));
        let current_eligible = facts.eligible(now, false) && tags;
        let include_inactive = selection.include_inactive
            || selection
                .search
                .is_some_and(|request| request.include_inactive);
        let eligible = facts.eligible(now, include_inactive) && tags;
        let conflict = selection.search.is_none() && facts.unresolved_conflict(now);
        if eligible || conflict {
            rows.push((
                path.clone(),
                PageRow {
                    facts,
                    content,
                    digest,
                    current_eligible,
                },
                eligible,
            ));
        }
    }
    for subject in subjects {
        if let Some(target) = okf::page_reference_in_root(&subject, &workspace, text_root)
            && conforming
                .get(&target.path)
                .is_some_and(|digest| target.matches_digest(digest.as_str()))
        {
            holds.insert(target.path);
        }
    }
    let mut reference_pages = conforming.clone();
    if let Some(visible) = selection.current_visible {
        reference_pages.retain(|path, _| visible.contains(path));
    }
    let mut resolver = ReferenceResolver {
        permit,
        library,
        workspace: &workspace,
        text_root,
        pages: &reference_pages,
        registered: BTreeMap::new(),
        snapshot,
        sources: None,
        reference_paths: BTreeSet::new(),
        scope,
        spend,
    };
    for (path, row, eligible) in rows {
        if eligible && holds.contains(&path) {
            continue;
        }
        if eligible
            && selection
                .current_visible
                .is_some_and(|visible| !visible.contains(&path))
        {
            continue;
        }
        if resolver.references_readable(&row.facts.source_refs)? {
            if eligible {
                view.pages.push((path, row));
            } else {
                view.unresolved_conflicts += 1;
            }
        }
    }
    view.reference_paths = resolver.reference_paths;
    let page_index: BTreeMap<String, usize> = view
        .pages
        .iter()
        .enumerate()
        .map(|(index, (path, _))| (path.clone(), index))
        .collect();
    for (index, (path, row)) in view.pages.iter_mut().enumerate() {
        let facts = &mut row.facts;
        if (facts.is_rule || facts.kind == "Lesson") && facts.eligible(now, false) {
            for subject in std::mem::take(&mut facts.applies_to) {
                view.applies_to.entry(subject).or_default().insert(index);
            }
        }
        for target in &facts.supersedes {
            view.superseded_by
                .entry(okf::page_id_path(text_root, target))
                .or_default()
                .insert(index);
        }
        if let Some(successor) = &facts.superseded_by {
            let resolved = if successor.starts_with("openkit:") {
                okf::page_reference_in_root(successor, &workspace, text_root)
                    .filter(|target| {
                        conforming
                            .get(&target.path)
                            .is_some_and(|digest| target.matches_digest(digest.as_str()))
                    })
                    .map(|target| target.path)
            } else {
                path.strip_prefix(&prefix)
                    .and_then(|relative| okf::resolve_bundle_page_path(relative, successor))
                    .map(|target| format!("{prefix}{target}"))
            };
            if let Some(target_path) = resolved
                && let Some(&successor_index) = page_index.get(&target_path)
            {
                view.superseded_by
                    .entry(path.clone())
                    .or_default()
                    .insert(successor_index);
            }
        }
        let markdown = std::mem::take(&mut facts.local_links)
            .into_iter()
            .map(|target| format!("{prefix}{target}"));
        let citations = facts
            .source_refs
            .iter()
            .filter_map(|target| okf::local_page_reference_in_root(target, &workspace, text_root));
        for target in markdown.chain(citations) {
            view.linked_from.entry(target).or_default().insert(index);
        }
    }
    snapshot.check()?;
    Ok(view)
}

/// Convert admitted published rows to search candidates and append opt-in original metadata.
fn project(
    kb: &KnowledgeBase,
    permit: &Permit,
    request: &wire::SearchRequest,
    library: &wire::Id,
    job: &PublishedJob,
    history: &LocalHistory,
) -> Result<Projection> {
    let mut spend = InputSpend::default();
    let scope = job.scope();
    let snapshot = history
        .accepted_snapshot(&scope)?
        .ok_or_else(|| refused_error(wire::ErrorCode::Offline))?;
    let revision = snapshot.revision().clone();
    let now = time::OffsetDateTime::now_utc();
    let view = refresh_pages(
        &snapshot,
        history.convention(),
        permit,
        library,
        &scope,
        &mut spend,
        now,
        RefreshSelection {
            search: Some(request),
            current_visible: None,
            include_inactive: false,
        },
    )?;
    let text_root = snapshot.text_root();
    let prefix = format!("{text_root}/");
    let logical_ids: Vec<Option<wire::RelativePath>> = view
        .pages
        .iter()
        .map(|(path, _)| {
            path.strip_prefix(&prefix)
                .and_then(|id| id.strip_suffix(".md"))
                .and_then(|id| wire::RelativePath::new(id).ok())
        })
        .collect();
    let mut eligible = Vec::new();
    for (index, (path, row)) in view.pages.into_iter().enumerate() {
        let source_refs = row.facts.source_refs.clone();
        let stale_review = row.facts.review_by.map(|review| now >= review);
        let superseded_by = view
            .superseded_by
            .get(&path)
            .into_iter()
            .flatten()
            .filter_map(|source| logical_ids.get(*source))
            .flatten()
            .map(|id| id.as_str().to_owned())
            .collect();
        let notebook = logical_ids
            .get(index)
            .cloned()
            .flatten()
            .map(|id| PageEvidence {
                id,
                source_refs,
                superseded_by,
                stale_review,
            });
        eligible.push(Ok(Candidate {
            path: wire::RelativePath::new(path)?,
            title: row.facts.title,
            description: row.facts.description,
            tags: row.facts.tags,
            digest: row.digest,
            size: row.content.len() as u64,
            scan_body_start: bm25_excerpt::body_offset(&row.content),
            body: Some(row.content),
            ungoverned: false,
            notebook,
        }));
    }
    let mut eligible = eligible.into_iter().collect::<Result<Vec<_>>>()?;
    let mut raw = Vec::new();
    let mut source_partial = None;
    if request.include_sources {
        let mut projected_frame_bytes = if uses_lexical_frame(request) {
            let page_view = ScopeView {
                scope: "published".into(),
                documents: eligible
                    .iter()
                    .filter(|item| item.body.is_some())
                    .map(Candidate::document)
                    .collect(),
                unavailable_objects: 0,
            };
            Some(serde_json::to_vec(&page_view)?.len() as u64)
        } else {
            None
        };
        for bucket in ["raw", "sources"] {
            if source_partial.is_some() {
                break;
            }
            add_bucket(
                kb,
                permit,
                request,
                library,
                job,
                &mut spend,
                bucket,
                &mut eligible,
                &mut raw,
                &mut projected_frame_bytes,
                &mut source_partial,
            )?;
        }
    }
    eligible.sort_unstable_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
    Ok(Projection {
        revision,
        candidates: eligible,
        raw,
        reference_paths: view.reference_paths,
        source_partial,
    })
}

/// Return the accepted body of an existing editable page using the shared current eligibility gate.
pub(crate) fn editable_body(
    snapshot: &AcceptedSnapshot<'_, LocalHistoryPolicy>,
    convention: okf::Convention,
    permit: &Permit,
    library: &wire::Id,
    scope: &Scope<'_>,
    path: &wire::RelativePath,
) -> Result<Option<String>> {
    let mut spend = InputSpend::default();
    let view = refresh_pages(
        snapshot,
        convention,
        permit,
        library,
        scope,
        &mut spend,
        time::OffsetDateTime::now_utc(),
        RefreshSelection::default(),
    )?;
    Ok(view
        .pages
        .into_iter()
        .find(|(candidate, _)| candidate == path.as_str())
        .map(|(_, row)| row.content))
}

/// Map an owning read failure to the shell's three-way absence/permission/failure contract.
/// Git diagnostics and identity-bearing text remain inside the original error chain.
pub(crate) fn accepted_history_error(error: anyhow::Error) -> AcceptedHistoryError {
    // The single collection point on the history read path: every Git-spawning failure in
    // `accepted_history` and `read_accepted_history` funnels through this owner, so any
    // `Unsettled` child is collected exactly once before the published job can drop.
    collect_history_error(&error);
    if error.chain().any(|cause| {
        matches!(
            cause.downcast_ref::<knowledge_history::Error>(),
            Some(knowledge_history::Error::Denied)
        ) || cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
    }) {
        return AcceptedHistoryError::Denied;
    }
    match NativeTupleQuery::failure_code(&error) {
        wire::ErrorCode::NotFound => AcceptedHistoryError::Absent,
        wire::ErrorCode::NotExposed | wire::ErrorCode::Excluded | wire::ErrorCode::Denied => {
            AcceptedHistoryError::Denied
        }
        _ => AcceptedHistoryError::Failed,
    }
}

/// Map a native authority refusal without turning an internal fault into permission evidence.
fn accepted_history_permission(code: wire::ErrorCode) -> AcceptedHistoryError {
    match code {
        wire::ErrorCode::NotExposed | wire::ErrorCode::Excluded | wire::ErrorCode::Denied => {
            AcceptedHistoryError::Denied
        }
        wire::ErrorCode::NotFound => AcceptedHistoryError::Absent,
        _ => AcceptedHistoryError::Failed,
    }
}

/// Read redacted accepted commits affecting one published path under the current native permit.
/// The History owner remains the only commit reader; this function supplies its existing
/// selected-library admission, bounded claim, and current path permission.
/// Visibility never exceeds a normal read of the same reader: the requested path must be a
/// currently visible governed page, and every retained commit path is dropped unless the same
/// reader could see it now. A page missing from the accepted tree is absent; a page present
/// but withheld by sensitivity, lifecycle, holds, references, or exclusion is denied.
pub(crate) fn accepted_history(
    kb: &KnowledgeBase,
    permit: &Permit,
    library: &wire::Id,
    path: &str,
) -> std::result::Result<LocalCommitPage, AcceptedHistoryError> {
    let relative = wire::RelativePath::new(path).map_err(|_| AcceptedHistoryError::Invalid)?;
    permit
        .check_library(library)
        .and_then(|()| permit.check_path(library, &relative))
        .map_err(accepted_history_permission)?;
    let mut job = PublishedJob::submit(
        library,
        format!("accepted-history\0{path}").as_bytes(),
        Budget {
            max_files: MAX_OBJECTS,
            max_bytes: MAX_INPUT,
            max_millis: 120_000,
            max_memory_bytes: 256 * MIB,
        },
        0,
    )
    .map_err(accepted_history_error)?;
    let scope = job.scope();
    // `LocalHistory::governs` selected this library, so a missing or unreadable configured
    // repository is a failed governance read; absence is impossible evidence here.
    let history = match LocalHistory::open(kb, &job.claim) {
        Ok(Some(history)) => history,
        Ok(None) => return Err(AcceptedHistoryError::Failed),
        Err(error) => return Err(accepted_history_error(error)),
    };
    history
        .check_published_path(path, &scope)
        .map_err(accepted_history_error)?;
    let snapshot = history
        .accepted_snapshot(&scope)
        .map_err(accepted_history_error)?
        .ok_or(AcceptedHistoryError::Absent)?;
    let revision = snapshot.revision().clone();
    let now = time::OffsetDateTime::now_utc();
    let mut spend = InputSpend::default();
    let view = refresh_pages(
        &snapshot,
        history.convention(),
        permit,
        library,
        &scope,
        &mut spend,
        now,
        RefreshSelection::default(),
    )
    .map_err(accepted_history_error)?;
    let visible_pages: BTreeSet<&str> = view.pages.iter().map(|(page, _)| page.as_str()).collect();
    if !visible_pages.contains(path) {
        let in_tree = snapshot
            .page_paths()
            .map_err(|error| accepted_history_error(error.into()))?
            .iter()
            .any(|page| page == path);
        return Err(if in_tree {
            AcceptedHistoryError::Denied
        } else {
            AcceptedHistoryError::Absent
        });
    }
    let prefix = format!("{}/", snapshot.text_root());
    // One visibility owner, the exact `ui_bridge::read` exposure of the same reader: a
    // candidate stays listed only when a read of it would return content. Governed pages
    // must be in the current visible view; everything else under the text root (including
    // the reserved navigation pages index.md/log.md) fails the page lookup in a read, and
    // source pointers answer NotAPage, so both classes are never exposed. The manifest and
    // hidden control paths are invalid read targets. Remaining ungoverned files (AGENTS.md,
    // schema.yaml) are exposed exactly when the current permit admits them.
    let reader_sees = |candidate: &str| {
        if visible_pages.contains(candidate) {
            return true;
        }
        if candidate.starts_with(prefix.as_str()) || candidate.starts_with("sources/") {
            return false;
        }
        if candidate
            .split('/')
            .any(|part| matches!(part, "omni-knowledge.json" | ".omni" | ".git"))
        {
            return false;
        }
        wire::RelativePath::new(candidate)
            .map(|relative| permit.check_path(library, &relative).is_ok())
            .unwrap_or(false)
    };
    let mut page = history
        .accepted_commits(None, MAX_OBJECTS as usize, &scope)
        .map_err(accepted_history_error)?;
    page.entries
        .retain(|entry| entry.affected_paths.iter().any(|affected| affected == path));
    for entry in &mut page.entries {
        entry
            .affected_paths
            .retain(|affected| reader_sees(affected));
    }
    job.check().map_err(accepted_history_error)?;
    permit.check().map_err(accepted_history_permission)?;
    snapshot
        .check()
        .map_err(|error| accepted_history_error(error.into()))?;
    history
        .check_published_path(path, &scope)
        .map_err(accepted_history_error)?;
    if !history
        .check_accepted_head(&scope, &revision)
        .map_err(accepted_history_error)?
    {
        return Err(AcceptedHistoryError::Failed);
    }
    for entry in &page.entries {
        for affected in &entry.affected_paths {
            if !reader_sees(affected) {
                return Err(AcceptedHistoryError::Failed);
            }
            history
                .check_published_path(affected, &scope)
                .map_err(accepted_history_error)?;
        }
    }
    job.completed = true;
    Ok(page)
}

/// The standalone notebook CLI operations, available only through native library selection.
#[derive(serde::Serialize)]
pub enum NotebookCommand<'a> {
    /// List currently eligible pages at the selected accepted revision.
    List {
        /// Include inspectable pages outside the active lifecycle under the same disclosure checks.
        include_inactive: bool,
    },
    /// Return exact published bytes by logical page ID and optional accepted revision.
    Read {
        /// Logical page ID relative to the notebook bundle.
        page_id: &'a str,
        /// Full lowercase OID in this library's accepted History.
        revision: Option<&'a str>,
        /// Include inspectable pages outside the active lifecycle under the same disclosure checks.
        include_inactive: bool,
    },
}

/// Fully encoded notebook output plus the exact dependencies that must remain admitted.
struct NotebookOutput {
    bytes: Vec<u8>,
    paths: Vec<String>,
    reference_paths: BTreeSet<String>,
    /// First future instant at which a displayed fact needs a fresh projection.
    expires: Option<time::OffsetDateTime>,
}

/// Opaque permission and dependencies of one delivered notebook projection.
/// Keep the native reference pins, without keeping a running job or the page text.
pub struct NotebookAccess {
    permit: Permit,
    library: wire::Id,
    history: Arc<LocalHistory>,
    revision: Oid,
    paths: Vec<String>,
    reference_paths: BTreeSet<String>,
    expires: Option<time::OffsetDateTime>,
}

impl NotebookAccess {
    /// Check the original permission, accepted revision, evidence and endpoint visibility.
    /// A failure withholds the entire projection until a new read succeeds.
    pub fn check(&self) -> Result<()> {
        let mut job = PublishedJob::submit(
            &self.library,
            b"notebook-access",
            Budget {
                max_files: 2 * MAX_OBJECTS,
                max_bytes: MAX_INPUT,
                max_millis: 2_000,
                max_memory_bytes: 64 * MIB,
            },
            0,
        )?;
        self.check_in(&job.scope())?;
        job.completed = true;
        Ok(())
    }

    /// Apply the same checks during streaming, at native post and while displayed.
    fn check_in(&self, scope: &Scope<'_>) -> Result<()> {
        self.history.check_published_path(okf::SCHEMA_PATH, scope)?;
        for path in &self.paths {
            self.history.check_published_path(path, scope)?;
            self.permit
                .check_path(
                    &self.library,
                    &wire::RelativePath::new(path.as_str())
                        .map_err(|_| refused_error(wire::ErrorCode::InvalidRequest))?,
                )
                .map_err(refused_error)?;
        }
        for path in &self.reference_paths {
            self.history.check_published_path(path, scope)?;
        }
        if !self.history.check_accepted_head(scope, &self.revision)? {
            return Err(refused_error(wire::ErrorCode::Changed));
        }
        self.permit.check().map_err(refused_error)?;
        if self
            .expires
            .is_some_and(|end| time::OffsetDateTime::now_utc() >= end)
        {
            return Err(refused_error(wire::ErrorCode::Changed));
        }
        Ok(())
    }
}

/// Receive encoded bytes and check the owner before each attempt and flush.
/// The check takes true only after a positive write to the actual destination.
pub(crate) type Deliver<'a> = dyn FnMut(&[u8], &dyn Fn(bool) -> Result<()>) -> Result<()> + 'a;

impl NotebookOutput {
    /// Check the live job and snapshot through delivery. Return the same dependencies
    /// for later access checks only if the destination accepted the entire response.
    fn deliver(
        self,
        job: &PublishedJob,
        history: &Arc<LocalHistory>,
        current: &AcceptedSnapshot<'_, LocalHistoryPolicy>,
        permit: &Permit,
        library: &wire::Id,
        deliver: &mut Deliver<'_>,
    ) -> Result<NotebookAccess> {
        let scope = job.scope();
        let access = NotebookAccess {
            permit: permit.clone(),
            library: library.clone(),
            history: history.clone(),
            revision: current.revision().clone(),
            paths: self.paths,
            reference_paths: self.reference_paths,
            expires: self.expires,
        };
        deliver(&self.bytes, &|_| {
            // A withdrawn permit must take precedence over a changed snapshot.
            job.check()?;
            permit.check().map_err(refused_error)?;
            current.check()?;
            access.check_in(&scope)
        })?;
        Ok(access)
    }
}

/// Encode the current eligible notebook listing in path order.
fn notebook_listing(
    view: PublishedProjection,
    snapshot: &AcceptedSnapshot<'_, LocalHistoryPolicy>,
    library: &wire::Id,
    json: bool,
) -> Result<NotebookOutput> {
    let text_root = snapshot.text_root();
    let prefix = format!("{text_root}/");
    let mut entries = Vec::new();
    let mut paths = Vec::new();
    for (path, row) in view.pages {
        let id = path
            .strip_prefix(&prefix)
            .and_then(|id| id.strip_suffix(".md"))
            .ok_or_else(|| refused_error(wire::ErrorCode::Internal))?
            .to_owned();
        paths.push(path);
        entries.push(wire::NotebookPageEntry {
            page_id: wire::RelativePath::new(id.as_str())
                .map_err(|_| refused_error(wire::ErrorCode::InvalidRequest))?,
            title: row.facts.title,
        });
    }
    let listing = wire::NotebookPages {
        library_id: library.clone(),
        notebook_revision: wire::Id::new(snapshot.revision().as_str())?,
        pages: entries,
    };
    let bytes = if json {
        let mut bytes = serde_json::to_vec(&listing)?;
        bytes.push(b'\n');
        bytes
    } else {
        let mut bytes = Vec::new();
        for page in &listing.pages {
            writeln!(&mut bytes, "{}\t{}", page.page_id.as_str(), page.title)?;
        }
        bytes
    };
    Ok(NotebookOutput {
        bytes,
        paths,
        expires: None,
        reference_paths: view.reference_paths,
    })
}

/// Format an exact governed timestamp for the native read DTO.
fn page_time(value: time::OffsetDateTime) -> Result<String> {
    value
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|_| refused_error(wire::ErrorCode::Internal))
}

/// Project facts for an admitted target and retain its linking paths for delivery checks.
/// Reject a source without a valid logical ID rather than reporting an incomplete list.
fn page_facts(
    view: &PublishedProjection,
    path: &str,
    text_root: &str,
    row: &PageRow,
    now: time::OffsetDateTime,
    paths: &mut Vec<String>,
) -> Result<wire::NotebookPageFacts> {
    let logical_id = |full_path: &str| {
        full_path
            .strip_prefix(&format!("{text_root}/"))
            .and_then(|id| id.strip_suffix(".md"))
            .map(str::to_owned)
    };
    let ids = view
        .pages
        .iter()
        .map(|(candidate, _)| logical_id(candidate))
        .collect::<Vec<_>>();
    let superseded_by = view
        .superseded_by
        .get(path)
        .into_iter()
        .flatten()
        .filter_map(|source| ids.get(*source))
        .flatten()
        .cloned()
        .collect();
    for &index in view.superseded_by.get(path).into_iter().flatten() {
        paths.push(view.pages[index].0.clone());
    }
    let mut linked_from = Vec::new();
    for &index in view.linked_from.get(path).into_iter().flatten() {
        let (source_path, source) = &view.pages[index];
        let id = ids[index]
            .as_deref()
            .ok_or_else(|| refused_error(wire::ErrorCode::Internal))?;
        linked_from.push(wire::NotebookBacklink {
            page_id: wire::RelativePath::new(id)?,
            title: source.facts.title.clone(),
            eligible: source.current_eligible,
        });
        paths.push(source_path.clone());
    }
    Ok(wire::NotebookPageFacts {
        kind: row.facts.kind.clone(),
        title: row.facts.title.clone(),
        openkit_status: row.facts.openkit_status.clone(),
        status: row.facts.status.clone(),
        review_state: row.facts.review_state.clone(),
        sensitivity: row.facts.sensitivity.clone(),
        freshness: row.facts.freshness.clone(),
        validity: "valid".to_owned(),
        stale_after: row.facts.stale_after_time().map(page_time).transpose()?,
        stale_after_expired: row.facts.stale_after_expired(now),
        valid_until_event: row.facts.valid_until_event.clone(),
        event_fired: row
            .facts
            .valid_until_event
            .as_ref()
            .map(|_| row.facts.fired_event()),
        review_by: row.facts.review_by.map(page_time).transpose()?,
        stale_review: row.facts.review_by.map(|review| now >= review),
        supersedes: row.facts.supersedes.clone(),
        superseded_by,
        linked_from,
        eligible: row.current_eligible,
    })
}

/// Resolve the OKF bundle convention recorded in a pinned historical accepted revision.
/// Refuses revisions whose manifest or `convention_version` is missing, malformed, mismatched,
/// or unknown instead of guessing a fallback convention.
fn pinned_revision_convention(
    snapshot: &AcceptedSnapshot<'_, LocalHistoryPolicy>,
    scope: &Scope<'_>,
    spend: &mut InputSpend,
) -> Result<okf::Convention> {
    spend.add(scope, 1, 0)?;
    let limit = spend
        .remaining(scope)
        .min(crate::publication::MARKER_LIMIT as u64);
    let manifest = snapshot
        .manifest_bounded(limit)
        .map_err(|error| match error {
            knowledge_storage::Error::Budget => refused_error(wire::ErrorCode::BudgetExhausted),
            error => anyhow::Error::from(error),
        })?
        .ok_or_else(|| {
            refused_error(wire::ErrorCode::Unsupported)
                .context("pinned revision is missing omni-knowledge.json convention_version")
        })?;
    spend.add(scope, 0, manifest.len() as u64)?;
    let document = ManifestDocument::decode(
        manifest.as_bytes(),
        ManifestLimits {
            max_bytes: crate::publication::MARKER_LIMIT,
        },
    )
    .map_err(|_| {
        refused_error(wire::ErrorCode::Unsupported)
            .context("pinned revision has invalid omni-knowledge.json manifest")
    })?;
    let Some(metadata) = document.metadata() else {
        return Err(refused_error(wire::ErrorCode::Unsupported)
            .context("pinned revision manifest has missing or unsupported convention_version"));
    };
    let expected_root = match metadata.text_root {
        TextRoot::Pages => "pages",
        TextRoot::Wiki => "wiki",
    };
    if document.state() != ManifestState::EditableV2
        || metadata.library_id != snapshot.library_id()
        || expected_root != snapshot.text_root()
    {
        return Err(refused_error(wire::ErrorCode::Unsupported)
            .context("pinned revision manifest has unsupported state, library_id, or text_root"));
    }
    crate::storage::manifest_convention(&document).ok_or_else(|| {
        refused_error(wire::ErrorCode::Unsupported).context(
            "pinned revision has missing or unknown convention_version in omni-knowledge.json",
        )
    })
}

/// Encode one exact page from a revision-bound projection.
fn notebook_read(
    view: PublishedProjection,
    snapshot: &AcceptedSnapshot<'_, LocalHistoryPolicy>,
    library: &wire::Id,
    page_id: &str,
    now: time::OffsetDateTime,
    json: bool,
) -> Result<NotebookOutput> {
    let id = wire::RelativePath::new(page_id)
        .map_err(|_| refused_error(wire::ErrorCode::InvalidRequest))?;
    let path = format!("{}/{}.md", snapshot.text_root(), id.as_str());
    let Some((path, row)) = view
        .pages
        .iter()
        .find(|(candidate, _)| candidate == &path)
        .map(|(path, row)| (path.clone(), row))
    else {
        return Err(refused_error(wire::ErrorCode::NotExposed));
    };
    let mut paths = Vec::new();
    let bytes = if json {
        let facts = page_facts(&view, &path, snapshot.text_root(), row, now, &mut paths)?;
        let mut bytes = serde_json::to_vec(&wire::NotebookPageRead {
            library_id: library.clone(),
            notebook_revision: wire::Id::new(snapshot.revision().as_str())?,
            page_id: id,
            content_digest: row.digest.clone(),
            content: row.content.clone(),
            facts,
        })?;
        bytes.push(b'\n');
        bytes
    } else {
        row.content.clone().into_bytes()
    };
    paths.push(path);
    // A stale backlink can change its displayed eligibility without a new commit.
    let expires = view
        .pages
        .iter()
        .filter(|(name, _)| paths.contains(name))
        .filter_map(|(_, page)| page.facts.stale_after_time())
        .chain(row.facts.review_by)
        .filter(|end| *end > now)
        .min();
    Ok(NotebookOutput {
        expires,
        bytes,
        paths,
        reference_paths: view.reference_paths,
    })
}

/// Deliver the admitted notebook view while the selected owner, permit and job are still held.
pub(crate) fn write_notebook(
    kb: &KnowledgeBase,
    permit: &Permit,
    library: &wire::Id,
    command: NotebookCommand<'_>,
    json: bool,
    deliver: &mut Deliver<'_>,
) -> Result<NotebookAccess> {
    let mut job = PublishedJob::submit(
        library,
        &serde_json::to_vec(&command)?,
        Budget {
            max_files: 2 * MAX_OBJECTS,
            max_bytes: 2 * MAX_INPUT,
            max_millis: 180_000,
            max_memory_bytes: 256 * MIB,
        },
        0,
    )?;
    let result = (|| {
        let scope = job.scope();
        let history = Arc::new(
            LocalHistory::open(kb, &job.claim)
                .inspect_err(collect_history_error)
                .map_err(|_| refused_error(wire::ErrorCode::Offline))?
                .ok_or_else(|| refused_error(wire::ErrorCode::NotFound))?,
        );
        let current = history
            .accepted_snapshot(&scope)?
            .ok_or_else(|| refused_error(wire::ErrorCode::NotFound))?;
        let now = time::OffsetDateTime::now_utc();
        let mut spend = InputSpend::default();
        let inspect_inactive = match &command {
            NotebookCommand::List { include_inactive }
            | NotebookCommand::Read {
                include_inactive, ..
            } => *include_inactive,
        };
        let current_view = refresh_pages(
            &current,
            history.convention(),
            permit,
            library,
            &scope,
            &mut spend,
            now,
            RefreshSelection {
                include_inactive: inspect_inactive,
                ..RefreshSelection::default()
            },
        )?;
        let response = match command {
            NotebookCommand::List { .. } => {
                notebook_listing(current_view, &current, library, json)?
            }
            NotebookCommand::Read {
                page_id,
                revision,
                include_inactive,
            } => {
                let revision = revision
                    .map(Oid::parse)
                    .transpose()
                    .map_err(|_| refused_error(wire::ErrorCode::InvalidRequest))?;
                if revision
                    .as_ref()
                    .is_none_or(|revision| revision == current.revision())
                {
                    notebook_read(current_view, &current, library, page_id, now, json)?
                } else {
                    let requested_id = wire::RelativePath::new(page_id)
                        .map_err(|_| refused_error(wire::ErrorCode::InvalidRequest))?;
                    let requested_path =
                        format!("{}/{}.md", current.text_root(), requested_id.as_str());
                    let visible: BTreeSet<String> = current_view
                        .pages
                        .iter()
                        .map(|(path, _)| path.clone())
                        .collect();
                    if !visible.contains(&requested_path) {
                        return Err(refused_error(wire::ErrorCode::NotExposed));
                    }
                    let pinned_revision = revision
                        .as_ref()
                        .ok_or_else(|| refused_error(wire::ErrorCode::InvalidRequest))?;
                    let pinned = history
                        .accepted_snapshot_at(&scope, pinned_revision)?
                        .ok_or_else(|| refused_error(wire::ErrorCode::NotFound))?;
                    let pinned_convention =
                        pinned_revision_convention(&pinned, &scope, &mut spend)?;
                    let pinned_view = refresh_pages(
                        &pinned,
                        pinned_convention,
                        permit,
                        library,
                        &scope,
                        &mut spend,
                        now,
                        RefreshSelection {
                            search: None,
                            current_visible: Some(&visible),
                            include_inactive,
                        },
                    )?;
                    let mut response =
                        notebook_read(pinned_view, &pinned, library, page_id, now, json)?;
                    // Today's admission can depend on different evidence from the pinned links.
                    if json {
                        response
                            .reference_paths
                            .extend(current_view.reference_paths);
                    }
                    response
                }
            }
        };
        response.deliver(&job, &history, &current, permit, library, deliver)
    })();
    if let Err(error) = &result {
        collect_history_error(error);
    }
    if result.is_ok() {
        job.completed = true;
    }
    result
}

/// Apply the owner's native current path admission without exposing denied paths.
fn readable(permit: &Permit, library: &wire::Id, path: &wire::RelativePath) -> Result<bool> {
    match permit.check_path(library, path) {
        Ok(()) => Ok(true),
        Err(wire::ErrorCode::NotExposed) => Ok(false),
        Err(error) => Err(refused_error(error)),
    }
}

/// Resolve citations against conforming admitted pages and the native registered originals.
struct ReferenceResolver<'a> {
    permit: &'a Permit,
    library: &'a wire::Id,
    workspace: &'a str,
    text_root: &'a str,
    pages: &'a BTreeMap<String, wire::Digest>,
    /// Cache both refusals (None) and admitted registrations, whose digest may still be unknown.
    registered: BTreeMap<String, Option<Option<ContentDigest>>>,
    snapshot: &'a AcceptedSnapshot<'a, LocalHistoryPolicy>,
    sources: Option<(
        knowledge_storage::TrackingSnapshot,
        LocalMount<BucketPolicy<'a>>,
    )>,
    reference_paths: BTreeSet<String>,
    scope: &'a Scope<'a>,
    spend: &'a mut InputSpend,
}

impl ReferenceResolver<'_> {
    /// Resolve every authored evidence reference or withhold its citing page.
    /// Only page dependencies belonging to an admitted citing page survive through delivery.
    fn references_readable(&mut self, references: &[String]) -> Result<bool> {
        let mut dependencies = Vec::new();
        for reference in references {
            if let Some(target) =
                okf::page_reference_in_root(reference, self.workspace, self.text_root)
            {
                if !self
                    .pages
                    .get(&target.path)
                    .is_some_and(|digest| target.matches_digest(digest.as_str()))
                {
                    return Ok(false);
                }
                dependencies.push(target.path);
            } else if let Some((id, pin)) = okf::registered_source_reference(reference) {
                if !self.registered.contains_key(id) {
                    let verified = self.read_registration(id)?;
                    self.registered.insert(id.into(), verified);
                }
                if !self.registered[id].as_ref().is_some_and(|digest| {
                    pin.is_none_or(|pin| digest.as_ref().map(ContentDigest::as_str) == Some(pin))
                }) {
                    return Ok(false);
                }
            } else if reference.starts_with("openkit:") || reference.starts_with("source:") {
                return Ok(false);
            }
        }
        self.reference_paths.extend(dependencies);
        Ok(true)
    }

    /// Read bounded pointer metadata and admit the actual raw original without reading its body.
    /// Pin both current descriptors for the lifetime of the disclosure permit.
    fn read_registration(&mut self, id: &str) -> Result<Option<Option<ContentDigest>>> {
        let path = wire::RelativePath::new(format!("sources/{id}.md"))?;
        let Some(pointer) = self.open_file(&path)? else {
            return Ok(None);
        };
        let stat = pointer.metadata()?;
        if !stat.is_file() || stat.len() > okf::MAX_YAML_BYTES as u64 {
            return Ok(None);
        }
        self.spend.add(self.scope, 1, stat.len())?;
        let mut bytes = Vec::new();
        (&pointer).take(stat.len() + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 != stat.len() {
            return Err(refused_error(wire::ErrorCode::Changed));
        }
        if !std::str::from_utf8(&bytes)
            .is_ok_and(|text| inventory::parse_frontmatter_fields(text).3)
        {
            return Ok(None);
        }
        if self.sources.is_none() {
            let prefix = wire::RelativePath::new("raw")?;
            if !readable(self.permit, self.library, &prefix)? {
                return Ok(None);
            }
            let outside = self
                .permit
                .with_selected_context(self.library, |_, policy, _| {
                    policy
                        .excluded_paths
                        .iter()
                        .map(|p| BackendPath::new(p.as_str()).map_err(refused))
                        .collect::<std::result::Result<Vec<_>, _>>()
                })
                .map_err(refused_error)?;
            let policy = BucketPolicy {
                permit: self.permit,
                library: self.library,
                prefix,
                outside,
            };
            let selected = self
                .snapshot
                .source_view(policy, self.spend.remaining(self.scope))?;
            self.spend.add(self.scope, 1, selected.0.read_bytes()?)?;
            self.sources = Some(selected);
        }
        let (view, mount) = self.sources.as_ref().expect("selected source view");
        let Some(record) = view.records.iter().find(|r| {
            r.source_id == id && r.availability == knowledge_core::backend::Availability::Available
        }) else {
            return Ok(None);
        };
        // A hard link under another admitted prefix can sort before the original's raw name.
        let Some(name) = record.paths.iter().find(|path| path.starts_with("raw/")) else {
            return Ok(None);
        };
        let raw = wire::RelativePath::new(name.as_str())?;
        let Some(original) = self.open_file(&raw)? else {
            return Ok(None);
        };
        let mut expected = record.stat.clone();
        expected.path = BackendPath::new(name.as_str())?;
        if mount
            .check_held_snapshot(&original, &expected, self.scope.claim.budget())
            .is_err()
        {
            return Ok(None);
        }
        let original_stat = original.metadata()?;
        if !original_stat.is_file() {
            return Ok(None);
        }
        self.spend.add(self.scope, 1, 0)?;
        LibraryHost::track_version(self.library, path.as_str(), &pointer, &stat, self.permit)
            .map_err(refused_error)?;
        LibraryHost::track_version(
            self.library,
            raw.as_str(),
            &original,
            &original_stat,
            self.permit,
        )
        .map_err(refused_error)?;
        Ok(Some(record.version.as_ref().map(|v| v.digest.clone())))
    }

    /// Check native path access and open through the selected descriptor with child-root confinement.
    fn open_file(&self, path: &wire::RelativePath) -> Result<Option<File>> {
        if !readable(self.permit, self.library, path)? {
            return Ok(None);
        }
        match self
            .permit
            .with_root(self.library, |root| {
                Ok(LibraryHost::open_root(root, path.as_str()))
            })
            .map_err(refused_error)?
        {
            Ok(file) => Ok(Some(file)),
            Err(
                wire::ErrorCode::NotExposed | wire::ErrorCode::NotFound | wire::ErrorCode::Denied,
            ) => Ok(None),
            Err(error) => Err(refused_error(error)),
        }
    }
}

/// Retain the exact required tags under the request's case rule.
fn tags_match(request: &wire::SearchRequest, tags: &[String]) -> bool {
    request.required_tags.iter().all(|tag| {
        tags.iter().any(|value| {
            if request.case_sensitive {
                value == tag
            } else {
                value.to_lowercase() == tag.to_lowercase()
            }
        })
    })
}

/// Local raw or source-pointer namespace below an already admitted home.
struct BucketPolicy<'a> {
    permit: &'a Permit,
    library: &'a wire::Id,
    prefix: wire::RelativePath,
    outside: Vec<BackendPath>,
}
impl LocalReadPolicy for BucketPolicy<'_> {
    /// Derive current bucket read admission from the same native selection.
    fn decide(&self) -> ReadDecision {
        if self.permit.check_path(self.library, &self.prefix).is_err() {
            return ReadDecision::Deny;
        }
        ReadDecision::Admit(CurrentAdmission {
            library_id: self.library.as_str().into(),
            mount_id: None,
            revision: 0,
            locality: LocalityPremise::OrdinaryLocal,
            outside_scope: self.outside.clone(),
        })
    }
}

/// Add readable requested originals and pointers through the native listing and verified source owners.
/// Capacity exhaustion marks the optional source scan partial without discarding admitted pages or work.
/// Access loss, drift, revocation, cancellation, and non-budget failures still stop delivery.
#[allow(clippy::too_many_arguments)]
fn add_bucket(
    kb: &KnowledgeBase,
    permit: &Permit,
    request: &wire::SearchRequest,
    library: &wire::Id,
    job: &PublishedJob,
    spend: &mut InputSpend,
    bucket: &str,
    candidates: &mut Vec<Candidate>,
    sources: &mut Vec<RawWitness>,
    projected_frame_bytes: &mut Option<u64>,
    partial_reason: &mut Option<&'static str>,
) -> Result<()> {
    let prefix = wire::RelativePath::new(bucket)?;
    if !readable(permit, library, &prefix)? {
        return Ok(());
    }
    let root = match permit.with_root(library, |root| LibraryHost::open_root(root, bucket)) {
        Ok(root) => root,
        Err(wire::ErrorCode::NotFound | wire::ErrorCode::NotExposed) => return Ok(()),
        Err(error) => return Err(refused_error(error)),
    };
    if !root.metadata()?.is_dir()
        || rustix::fs::statat(&root, CONFIG_FILE, rustix::fs::AtFlags::SYMLINK_NOFOLLOW).is_ok()
    {
        return Ok(());
    }
    let outside = crate::publication::LocalHistory::exclusions(kb)?
        .iter()
        .filter_map(|path| {
            path.as_str()
                .strip_prefix(bucket)?
                .strip_prefix('/')
                .and_then(|relative| BackendPath::new(relative).ok())
        })
        .collect();
    let mount = LocalMount::from_selected_directory(
        &kb.root.join(bucket),
        root,
        library.as_str(),
        None,
        BucketPolicy {
            permit,
            library,
            prefix,
            outside,
        },
    )?;
    let budget = job.claim.budget();
    let spend_scope = job.scope();
    let remaining_objects = budget.max_files.saturating_sub(spend.objects);
    let remaining_bytes = budget.max_bytes.saturating_sub(spend.bytes);
    let listing = mount.list(
        None,
        Budget {
            max_files: remaining_objects,
            max_bytes: remaining_bytes,
            max_millis: (job
                .claim
                .deadline()
                .saturating_duration_since(Instant::now())
                .as_millis() as u64)
                .max(1),
            max_memory_bytes: 4 * MIB,
        },
    )?;
    let mut entries = match listing {
        Enumeration::Complete { entries, progress } => {
            spend.add(&spend_scope, progress.examined, progress.bytes_read)?;
            entries
        }
        Enumeration::Partial {
            entries,
            progress,
            stopped: EnumerationStop::BudgetExhausted,
            ..
        } => {
            spend.record_exhausted(&spend_scope, progress.examined, progress.bytes_read)?;
            job.check()?;
            partial_reason.get_or_insert("budget_exhausted");
            entries
        }
        Enumeration::Partial { stopped, .. } => {
            let code = match stopped {
                EnumerationStop::Cancelled => wire::ErrorCode::Cancelled,
                EnumerationStop::Offline => wire::ErrorCode::Offline,
                EnumerationStop::Denied => wire::ErrorCode::NotExposed,
                EnumerationStop::Changed => wire::ErrorCode::Changed,
                EnumerationStop::Unsupported | EnumerationStop::Unknown => {
                    wire::ErrorCode::Unsupported
                }
                EnumerationStop::BudgetExhausted => unreachable!("handled above"),
            };
            return Err(refused_error(code).context("explicit source listing was incomplete"));
        }
    };
    entries.sort_unstable_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
    for entry in entries {
        if entry.kind != EntryKind::File {
            continue;
        }
        let path = wire::RelativePath::new(format!("{bucket}/{}", entry.path.as_str()))?;
        if !readable(permit, library, &path)? {
            continue;
        }
        let remaining_input = budget.max_bytes.saturating_sub(spend.bytes);
        let listed_size = entry.stat.snapshot.as_ref().map(|stat| stat.size_bytes);
        if listed_size.is_some_and(|size| size.saturating_mul(2) > remaining_input) {
            partial_reason.get_or_insert("budget_exhausted");
            break;
        }
        #[cfg(test)]
        run_before_raw_open_hook(&path);
        let per_source_memory = 512 * 1024 + path.as_str().len() as u64 * 32;
        let read_limit = remaining_input / 2;
        let scope = match permit.fork_processing_scope(
            &job.claim,
            job.key(),
            Reservation {
                // The permit owns its base scope as well as the source's version witness.
                memory_bytes: per_source_memory,
                temporary_bytes: 0,
            },
        ) {
            Ok(scope) => scope,
            Err(wire::ErrorCode::BudgetExhausted) => {
                partial_reason.get_or_insert("budget_exhausted");
                break;
            }
            Err(error) => return Err(refused_error(error).context("explicit source scope")),
        };
        let source = match NativeSource::open_claim(
            library,
            &path,
            &scope,
            Budget {
                max_files: 1,
                max_bytes: read_limit,
                max_millis: (job
                    .claim
                    .deadline()
                    .saturating_duration_since(Instant::now())
                    .as_millis() as u64)
                    .max(1),
                max_memory_bytes: 256 * 1024,
            },
            &job.claim,
            job.key(),
        ) {
            Ok(source) => source,
            Err(error) => {
                let _ = scope.rejoin_processing_scope(&job.claim, job.key());
                return Err(error.context("explicit source verification"));
            }
        };
        drop(scope);
        let file = source.file()?;
        let meta = file.metadata()?;
        let size = meta.len();
        let stat = LibraryHost::stat(&meta);
        if listed_size.is_some_and(|listed| listed != size) {
            source
                .into_query_scope()
                .rejoin_processing_scope(&job.claim, job.key())
                .map_err(|_| anyhow::anyhow!("raw source loan rejoin"))?;
            return Err(refused_error(wire::ErrorCode::Changed)
                .context("explicit source size changed after listing"));
        }
        spend.add(&spend_scope, 0, size.saturating_mul(2))?;
        let mut bytes = Vec::new();
        file.take(size + 1).read_to_end(&mut bytes)?;
        source.check()?;
        let digest = wire::Digest::new(source.version().as_str())?;
        anyhow::ensure!(
            bytes.len() as u64 == size && hex::encode(Sha256::digest(&bytes)) == digest.as_str(),
            "source changed during governed query"
        );
        // Release the per-source FDs and scope loan once verified; delivery rechecks path + stat.
        source
            .into_query_scope()
            .rejoin_processing_scope(&job.claim, job.key())
            .map_err(|_| anyhow::anyhow!("raw source loan rejoin"))?;
        let text = String::from_utf8(bytes).ok();
        let (title, descriptions, tags, has_frontmatter) = text
            .as_deref()
            .map(super::inventory::parse_frontmatter_fields)
            .unwrap_or_default();
        if !tags_match(request, &tags) {
            continue;
        }
        let candidate = Candidate {
            title: title
                .unwrap_or_else(|| path.as_str().rsplit('/').next().unwrap_or_default().into()),
            path: path.clone(),
            description: descriptions.join("\n"),
            tags,
            scan_body_start: if has_frontmatter {
                text.as_deref().and_then(bm25_excerpt::body_offset)
            } else {
                Some(0)
            },
            body: text,
            digest,
            size,
            ungoverned: true,
            notebook: None,
        };
        if let Some(frame_bytes) = projected_frame_bytes.as_mut()
            && candidate.body.is_some()
        {
            let doc_bytes = serde_json::to_vec(&candidate.document())?.len() as u64 + 1;
            if frame_bytes.saturating_add(doc_bytes) > MAX_FRAME {
                partial_reason.get_or_insert("budget_exhausted");
                break;
            }
            *frame_bytes = frame_bytes.saturating_add(doc_bytes);
        }
        candidates.push(candidate);
        sources.push(RawWitness { path, stat });
    }
    Ok(())
}

/// Per-path ranking evidence accumulated across requested keyword/method lists.
#[derive(Default)]
struct Match {
    score: Option<f64>,
    evidence: Vec<wire::Evidence>,
}

/// Share the native scorer and scanners. The temporary kernel view contains only eligible bodies.
#[allow(clippy::too_many_arguments)]
fn rank(
    kb: &KnowledgeBase,
    permit: &Permit,
    request: &wire::SearchRequest,
    library: &wire::Id,
    revision: Option<wire::Id>,
    candidates: Vec<Candidate>,
    source_partial: Option<&'static str>,
    job: &PublishedJob,
) -> Result<wire::SearchGroup> {
    let mut matches = BTreeMap::<String, Match>::new();
    let mut lists = Vec::new();
    let mut limited = false;
    let mut complete = source_partial.is_none();
    let by_path: BTreeMap<_, _> = candidates
        .iter()
        .map(|item| (item.path.as_str(), item))
        .collect();
    let payload_search =
        uses_lexical_frame(request) && candidates.iter().any(|item| item.body.is_some());
    if payload_search {
        kernel_matches(
            kb,
            permit,
            request,
            &candidates,
            &by_path,
            job,
            &mut lists,
            &mut matches,
            &mut complete,
            &mut limited,
        )?;
    }
    if request.keywords.is_empty() {
        lists.push(metadata_matches(
            &candidates,
            None,
            request.case_sensitive,
            &mut matches,
        )?);
    }
    for method in request
        .methods
        .iter()
        .copied()
        .filter(|method| matches!(method, wire::SearchMethod::Files | wire::SearchMethod::Tags))
    {
        for keyword in &request.keywords {
            lists.push(metadata_matches(
                &candidates,
                Some((method, keyword)),
                request.case_sensitive,
                &mut matches,
            )?);
        }
    }
    let mut order = if lists.len() > 1 {
        knowledge_search::fuse_ranks(&lists)
            .into_iter()
            .map(|(path, score)| {
                matches.get_mut(&path).expect("ranked path").score = Some(score as f64);
                (path, score)
            })
            .collect::<Vec<_>>()
    } else {
        lists
            .pop()
            .unwrap_or_default()
            .into_iter()
            .map(|path| (path, 0.0))
            .collect()
    };
    if order.iter().any(|(_, score)| *score != 0.0) {
        order.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    }
    let limit = request.limit.get() as usize;
    limited |= order.len() > limit;
    let mut files = Vec::new();
    for (index, (path, _)) in order.into_iter().take(limit).enumerate() {
        let row = by_path[path.as_str()];
        let found = matches.remove(&path).expect("ranked evidence");
        let located = found
            .evidence
            .iter()
            .filter(|item| !matches!(item.locator, wire::Locator::Unlocated))
            .count();
        let notebook = row.notebook.as_ref();
        files.push(wire::FileHit {
            source: row.source(library)?,
            governance: row
                .ungoverned
                .then_some(wire::HitGovernance::UngovernedSource),
            page_id: notebook.map(|page| page.id.clone()),
            notebook_revision: notebook.and(revision.clone()),
            content_digest: notebook.map(|_| row.digest.clone()),
            representation_digest: notebook.map(|_| row.digest.clone()),
            source_refs: notebook.map(|page| page.source_refs.clone()),
            superseded_by: notebook.map(|page| page.superseded_by.clone()),
            stale_review: notebook.and_then(|page| page.stale_review),
            rank: wire::PositiveInteger::new(index as u64 + 1)?,
            score: found.score.map(wire::FiniteNumber::new).transpose()?,
            retained_evidence_count: wire::U64::new(found.evidence.len() as u64),
            useful_location_count: wire::U64::new(located as u64),
            evidence: found.evidence,
        });
    }
    let zero = wire::U64::new(0);
    let count = wire::U64::new(candidates.len() as u64);
    Ok(wire::SearchGroup {
        library_id: library.clone(),
        generation_id: revision,
        partitioning_id: None,
        returned_files: wire::UnsignedInteger::new(files.len() as u64)?,
        files,
        limit_reached: limited,
        coverage: wire::Coverage {
            discovered: count,
            verified: count,
            pending_hash: zero,
            pending_extraction: zero,
            pending_embedding: zero,
            stale: zero,
            unavailable: zero,
            unsupported: wire::U64::new(
                candidates.iter().filter(|item| item.body.is_none()).count() as u64,
            ),
            failed: zero,
            excluded: zero,
            enumeration: if complete {
                wire::Enumeration::Complete
            } else {
                wire::Enumeration::Partial
            },
            result_extent: wire::ResultExtent::TopK,
            stopped_reason: source_partial
                .map(str::to_owned)
                .or_else(|| (!complete).then_some("bounded_search".into())),
        },
    })
}

/// Execute BM25 or text scanning on a private kernel generation from the admitted inline bytes.
#[allow(clippy::too_many_arguments)]
fn kernel_matches(
    kb: &KnowledgeBase,
    permit: &Permit,
    request: &wire::SearchRequest,
    candidates: &[Candidate],
    by_path: &BTreeMap<&str, &Candidate>,
    job: &PublishedJob,
    lists: &mut Vec<Vec<String>>,
    matches: &mut BTreeMap<String, Match>,
    complete: &mut bool,
    limited: &mut bool,
) -> Result<()> {
    let mut work = Work::split_claim(
        &job.claim,
        job.key(),
        KernelAdapter::publish_requirement(MAX_FRAME)?,
    )
    .map_err(|_| refused_error(wire::ErrorCode::BudgetExhausted))?;
    let scratch = tempfile::tempdir_in(crate::admitted::generated_path()?)?;
    let result = (|| {
        let kernel = KernelAdapter::open(&kb.root, scratch.path(), "omni-published-query-v1")?;
        let view = ScopeView {
            scope: "published".into(),
            documents: candidates
                .iter()
                .filter(|item| item.body.is_some())
                .map(Candidate::document)
                .collect(),
            unavailable_objects: 0,
        };
        if serde_json::to_vec(&view)?.len() as u64 > MAX_FRAME {
            return Err(refused_error(wire::ErrorCode::BudgetExhausted));
        }
        let policy = permit.clone();
        let claim = job.claim.clone();
        let library = job.library.clone();
        let descriptor = job.descriptor.clone();
        let id = job.id.clone();
        let control = Control::guarded(
            job.claim.deadline(),
            Arc::new(move || {
                policy.check().is_ok()
                    && claim
                        .stop_requested(PublishedJob::job_key(&library, &descriptor, &id))
                        .is_ok_and(|stop| stop.is_none())
            }),
        );
        kernel.publish(view.clone(), None, &mut work, &control)?;
        for method in request.methods.iter().copied() {
            for keyword in &request.keywords {
                job.check()?;
                let Some((mode, query)) = kernel_query(method, keyword, request.case_sensitive)
                else {
                    continue;
                };
                let scanned = kernel.search(
                    Query {
                        mode,
                        query,
                        scopes: vec![view.clone()],
                        limit: MAX_OBJECTS as usize,
                    },
                    &mut work,
                    &control.clone().body_scans(),
                )?;
                *complete &= scanned.coverage.inventory_complete
                    && scanned.coverage.representations_complete;
                *limited |= scanned.coverage.omitted_matches != 0;
                let mut list = Vec::new();
                let mut seen = BTreeSet::new();
                for hit in scanned.hits {
                    let path = hit.key.id;
                    let row = by_path[path.as_str()];
                    let entry = matches.entry(path.clone()).or_default();
                    if seen.insert(path.clone()) {
                        list.push(path);
                        entry.score = hit.score.map(f64::from);
                    }
                    if entry.evidence.len() < 8 {
                        let body = if method == wire::SearchMethod::Bm25 {
                            published_bm25_passage(row, &hit.locator, keyword)?
                        } else {
                            None
                        };
                        let (locator, snippet, kind) = match (body, hit.locator) {
                            (Some((locator, snippet)), _) => {
                                let kind = if snippet.is_empty() {
                                    wire::EvidenceKind::MetadataObservation
                                } else {
                                    wire::EvidenceKind::VerifiedMatch
                                };
                                (locator, snippet, kind)
                            }
                            (None, knowledge_retrieval::Locator::Text { start, end, .. }) => {
                                let (snippet, kind) = if method == wire::SearchMethod::Bm25 {
                                    (
                                        hit.snippet.chars().take(500).collect(),
                                        wire::EvidenceKind::VerifiedMatch,
                                    )
                                } else {
                                    bm25_excerpt::scan_excerpt(
                                        start,
                                        row.scan_body_start,
                                        &hit.snippet,
                                    )
                                };
                                (lines(row, start, end)?, snippet, kind)
                            }
                            (None, _) => (
                                wire::Locator::Unlocated,
                                hit.snippet.chars().take(500).collect(),
                                if method == wire::SearchMethod::Bm25 {
                                    wire::EvidenceKind::VerifiedMatch
                                } else {
                                    wire::EvidenceKind::MetadataObservation
                                },
                            ),
                        };
                        entry.evidence.push(wire::Evidence {
                            method,
                            keyword: Some(keyword.clone()),
                            locator,
                            snippet,
                            kind,
                            source_digest: Some(row.digest.clone()),
                            representation_digest: Some(row.digest.clone()),
                            processor_id: None,
                            model_space: None,
                            score: hit
                                .score
                                .map(|score| wire::FiniteNumber::new(f64::from(score)))
                                .transpose()?,
                        });
                    }
                }
                lists.push(list);
            }
        }
        Ok(())
    })();
    scratch.close()?;
    work.rejoin(&job.claim, job.key())?;
    result
}

/// Use an admitted body line for a Markdown hit, keeping title and header matches unlocated.
fn published_bm25_passage(
    row: &Candidate,
    locator: &knowledge_retrieval::Locator,
    keyword: &str,
) -> Result<Option<(wire::Locator, String)>> {
    use super::bm25_excerpt::{WINDOW, body_offset, complete_lines, passage};
    let Some(text) = row
        .body
        .as_deref()
        .filter(|_| row.path.as_str().ends_with(".md"))
    else {
        return Ok(None);
    };
    let Some(body) = body_offset(text) else {
        return Ok(Some((wire::Locator::Unlocated, String::new())));
    };
    if body == 0 {
        return Ok(None);
    }
    let wanted = knowledge_retrieval::lexical_terms("unicode", keyword)?;
    let select = |origin: usize, end: usize| -> Result<_> {
        let Some(window) = text.get(origin..end) else {
            return Ok(None);
        };
        passage(window, &wanted, "unicode")?
            .map(|span| {
                let coordinate = lines(
                    row,
                    (origin + span.start) as u64,
                    (origin + span.end) as u64,
                )?;
                Ok((coordinate, window[span].to_owned()))
            })
            .transpose()
    };
    if let knowledge_retrieval::Locator::Text { start, end, .. } = locator
        && let Some(excerpt) = select((*start as usize).max(body), *end as usize)?
    {
        return Ok(Some(excerpt));
    }
    let end = text.floor_char_boundary((body + WINDOW as usize).min(text.len()));
    let end = if end < text.len() {
        body + complete_lines(&text[body..end]).len()
    } else {
        end
    };
    Ok(Some(
        select(body, end)?.unwrap_or((wire::Locator::Unlocated, String::new())),
    ))
}

/// Select the native search mode with the same case semantics as the ordinary Query scanner.
fn kernel_query(
    method: wire::SearchMethod,
    keyword: &str,
    case_sensitive: bool,
) -> Option<(Mode, String)> {
    match method {
        wire::SearchMethod::Bm25 => Some((Mode::Lexical, keyword.into())),
        wire::SearchMethod::Literal if case_sensitive => Some((Mode::Exact, keyword.into())),
        wire::SearchMethod::Literal => {
            Some((Mode::Regex, format!("(?i:{})", regex::escape(keyword))))
        }
        wire::SearchMethod::Regex if case_sensitive => Some((Mode::Regex, keyword.into())),
        wire::SearchMethod::Regex => Some((Mode::Regex, format!("(?i:{keyword})"))),
        _ => None,
    }
}

/// Translate an inline kernel text span to exact original Markdown or UTF-8 source lines.
fn lines(row: &Candidate, start: u64, end: u64) -> Result<wire::Locator> {
    let text = row.body.as_deref().unwrap_or_default().as_bytes();
    if start > end || end > text.len() as u64 {
        return Ok(wire::Locator::Unlocated);
    }
    let line = |at| {
        1 + text[..at as usize]
            .iter()
            .filter(|byte| **byte == b'\n')
            .count() as u64
    };
    Ok(wire::Locator::OriginalLines {
        start_line: wire::PositiveInteger::new(line(start))?,
        end_line: wire::PositiveInteger::new(line(end.saturating_sub(1).max(start)))?,
        start_byte: Some(wire::U64::new(start)),
        end_byte: Some(wire::U64::new(end)),
    })
}

/// Match visible filename/description or exact tags using the request's case semantics.
fn metadata_matches(
    candidates: &[Candidate],
    method: Option<(wire::SearchMethod, &String)>,
    case_sensitive: bool,
    matches: &mut BTreeMap<String, Match>,
) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for row in candidates {
        let visible = method.is_none_or(|(method, keyword)| {
            let same = |text: &str| {
                if case_sensitive {
                    text == keyword
                } else {
                    text.to_lowercase() == keyword.to_lowercase()
                }
            };
            let contains = |text: &str| {
                if case_sensitive {
                    text.contains(keyword)
                } else {
                    text.to_lowercase().contains(&keyword.to_lowercase())
                }
            };
            if method == wire::SearchMethod::Tags {
                row.tags.iter().any(|tag| same(tag))
            } else {
                contains(row.path.as_str()) || contains(&row.title) || contains(&row.description)
            }
        });
        if !visible {
            continue;
        }
        let path = row.path.as_str().to_owned();
        let entry = matches.entry(path.clone()).or_default();
        if entry.evidence.len() < 8 {
            entry.evidence.push(wire::Evidence {
                method: method.map_or(wire::SearchMethod::Files, |(method, _)| method),
                keyword: method.map(|(_, keyword)| keyword.clone()),
                locator: wire::Locator::Unlocated,
                snippet: row.description.chars().take(500).collect(),
                kind: wire::EvidenceKind::MetadataObservation,
                source_digest: Some(row.digest.clone()),
                representation_digest: None,
                processor_id: None,
                model_space: None,
                score: None,
            });
        }
        paths.push(path);
    }
    Ok(paths)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::process::Command;

    /// Guard that clears the thread-local raw-open hook when dropped.
    struct HookGuard;
    impl Drop for HookGuard {
        /// Always remove the test hook even if an assertion panics.
        fn drop(&mut self) {
            TEST_BEFORE_RAW_OPEN.with(|slot| *slot.borrow_mut() = None);
        }
    }

    /// Install a one-shot hook executed right after the raw-listing budget check and before open.
    fn install_before_raw_open(hook: impl FnMut(&wire::RelativePath) + 'static) -> HookGuard {
        TEST_BEFORE_RAW_OPEN.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
        HookGuard
    }

    /// Publish one active governed page through the real History and Storage apply path.
    pub(crate) fn seed_published_library(
        root: &std::path::Path,
        history_root: &std::path::Path,
    ) -> KnowledgeBase {
        use knowledge_history::{Change, Destination, History, Mode, OwnerContext, Request};
        use knowledge_storage::{Phase, Store, WriteContext, WritePolicy};
        use std::os::unix::fs::PermissionsExt;

        /// Explicit owner admission for the disposable Storage publisher in this unit test.
        struct TestWritePolicy(String);
        impl WritePolicy for TestWritePolicy {
            /// Supply the selected native write context for the disposable test library.
            fn current(&self) -> std::result::Result<WriteContext, knowledge_storage::Error> {
                Ok(WriteContext {
                    library_id: self.0.clone(),
                    revision: 0,
                    text_root: "pages".into(),
                    writable: true,
                    raw_original_writes: false,
                    outside_scope: vec![],
                })
            }
        }

        let kb = KnowledgeBase::init(root, "Growth Drift Test").unwrap();
        let id = kb.config.library_id.clone().unwrap();
        let workspace = okf::workspace_id(Uuid::parse_str(&id).unwrap());
        let page = format!(
            "---\n\
type: Entity\n\
title: Active page\n\
schema_version: openkit-scope-knowledge-schema-v1\n\
openkit_status: active\n\
scope: {{kind: workspace, workspaceId: {workspace}}}\n\
required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
source_refs: []\n\
review_state: user-authored\n\
sensitivity: normal\n\
freshness: current\n\
created_at: 2026-12-01T00:00:00Z\n\
updated_at: 2026-12-01T00:00:00Z\n\
---\n\n\
driftprobequartz\n"
        );
        let schema = "schema_version: openkit-scope-knowledge-schema-v1\n\
allowed_types: [Entity]\n\
allowed_statuses: [active]\n\
allowed_review_states: [user-authored]\n\
allowed_sensitivities: [normal]\n\
allowed_freshness: [current]\n";
        crate::admitted::start_configured_account(Some(&kb.root)).unwrap();
        let account = Account::current().unwrap();
        let identity = ContentDigest::new(hex::encode(Sha256::digest(
            std::fs::read(kb.root.join(CONFIG_FILE)).unwrap(),
        )))
        .unwrap();
        let operation = Uuid::new_v4().to_string();
        let key = Key {
            context: "o4-drift-seed",
            library: &id,
            mount: None,
            source: CONFIG_FILE,
            version: &identity,
            recipe: &identity,
            processor: &identity,
        };
        let budget = Budget {
            max_files: 64,
            max_bytes: 8 * MIB,
            max_millis: 60_000,
            max_memory_bytes: 96 * MIB,
        };
        let submission = account
            .submit(Submission {
                key,
                operation_id: &operation,
                job_id: &operation,
                budget,
                reservation: History::required_resources(&budget).unwrap(),
                priority: Priority::Normal,
                max_attempts: 1,
            })
            .unwrap();
        let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
        assert_eq!(claim.job(), submission.job);
        let scope = Scope {
            claim: &claim,
            key,
            scratch_bytes: STORAGE_SCRATCH,
        };
        let repo = history_root.join(&id);
        let owner = OwnerContext {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            agent: None,
            tool: None,
            session: None,
            mode: Mode::UnsignedExplicit,
        };
        let history = History::init(&repo, &kb.root, "pages", owner, &claim).unwrap();
        std::fs::set_permissions(&repo, std::fs::Permissions::from_mode(0o700)).unwrap();
        let edits = [
            ("schema/scope-schema.yaml", schema),
            ("pages/active.md", page.as_str()),
        ];
        let store = Store::open(&kb.root, &id, "history", TestWritePolicy(id.clone())).unwrap();
        let request = Request {
            operation_id: operation.clone(),
            base: history.head(&claim).unwrap(),
            destination: Destination::Accepted,
            changes: edits
                .iter()
                .map(|(path, text)| Change {
                    path: (*path).into(),
                    text: Some((*text).into()),
                })
                .collect(),
        };
        let expected: Vec<_> = edits
            .iter()
            .map(|(path, _)| knowledge_storage::Expected {
                path: (*path).into(),
                version: store.observe(path, &scope).unwrap(),
            })
            .collect();
        let saved = store.apply(&history, &request, &expected, &scope).unwrap();
        assert_eq!(saved.phase, Phase::SavedLocal);
        account
            .queue()
            .settle(&claim, key, Outcome::Completed)
            .unwrap();
        account.queue().retire(claim.job(), key).unwrap();
        kb
    }

    /// Run a native governed query with an explicit request input ceiling and return result or error.
    fn run_query(
        kb: &KnowledgeBase,
        max_bytes: u64,
    ) -> std::result::Result<wire::SearchGroup, String> {
        let host = crate::mcp_native::NativeQueryHost::open(vec![kb.clone()], true).unwrap();
        let mut request = crate::mcp_native::legacy_request(
            &host,
            "driftprobequartz",
            "bm25",
            &[],
            5,
            false,
            false,
        )
        .unwrap();
        if let wire::Command::Query { query } = &mut request.command {
            query.include_sources = true;
            query.budget.max_bytes = wire::U64::new(max_bytes);
        }
        host.with_query(&request, |reply| {
            if let Some(cause) = reply.error_cause() {
                return Ok(Err(format!("{cause:#}")));
            }
            let mut buf = Vec::new();
            reply.write_search(&mut buf)?;
            let value: serde_json::Value = serde_json::from_slice(&buf)?;
            let group: wire::SearchGroup = serde_json::from_value(value["groups"][0].clone())?;
            Ok(Ok(group))
        })
        .unwrap()
    }

    /// Stable oversize stops as partial, while growth between listing and open fails as drift.
    #[test]
    fn growth_between_listing_and_open_stops_delivery_as_drift() {
        if std::env::var_os("OMNI_O4_DRIFT_CHILD").is_none() {
            let dir = tempfile::tempdir().unwrap();
            let cache = dir.path().join("cache");
            let history = dir.path().join("history");
            let tmp = dir.path().join("tmp");
            for path in [&cache, &history, &tmp] {
                std::fs::create_dir(path).unwrap();
                std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o700))
                    .unwrap();
            }
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "native_service::governed_query::tests::growth_between_listing_and_open_stops_delivery_as_drift",
                    "--nocapture",
                ])
                .env("OMNI_O4_DRIFT_CHILD", "1")
                .env("OMNI_CACHE_DIR", &cache)
                .env("OMNI_HISTORY_ROOT", &history)
                .env("TMPDIR", &tmp)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success(),
                "child failed: {}\n{stdout}\n{}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(stdout.contains("running 1 test"), "{stdout}");
            return;
        }

        let dir = tempfile::tempdir().unwrap();
        let history_root = std::path::PathBuf::from(std::env::var_os("OMNI_HISTORY_ROOT").unwrap());
        let kb = seed_published_library(&dir.path().join("lib"), &history_root);
        let raw_dir = kb.root.join("raw");
        std::fs::create_dir_all(&raw_dir).unwrap();
        // Remove init seed files under raw/ so the tight byte budget tests exact raw files.
        for entry in std::fs::read_dir(&raw_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                std::fs::remove_file(path).unwrap();
            }
        }
        let target = raw_dir.join("probe.txt");

        // Tight budget leaves ~12 KiB after reading schema + active.md (~1.5 KiB total).
        let tight_budget = 16 * 1024;

        // 1. Unchanged stable oversize (12 KiB * 2 = 24 KiB > remaining) stops cleanly as partial.
        std::fs::write(&target, "x".repeat(12 * 1024)).unwrap();
        let stable = run_query(&kb, tight_budget).expect("stable oversize must return partial");
        assert_eq!(stable.coverage.enumeration, wire::Enumeration::Partial);
        assert_eq!(
            stable.coverage.stopped_reason.as_deref(),
            Some("budget_exhausted")
        );
        assert!(
            stable
                .files
                .iter()
                .any(|hit| hit.source.path.as_str() == "pages/active.md")
        );

        // 2. Listed at 100 bytes (fits remaining), then grows past read_limit before open -> error.
        std::fs::write(&target, "a".repeat(100)).unwrap();
        {
            let target_grow = target.clone();
            let _guard = install_before_raw_open(move |path| {
                if path.as_str() == "raw/probe.txt" {
                    std::fs::write(&target_grow, "b".repeat(12 * 1024)).unwrap();
                }
            });
            let grew_past = run_query(&kb, tight_budget)
                .expect_err("growth past remaining verification budget must fail as drift");
            assert!(
                grew_past.contains("explicit source verification"),
                "{grew_past}"
            );
        }

        // 3. Listed at 100 bytes, then grows within read_limit to 200 bytes before open -> drift.
        std::fs::write(&target, "a".repeat(100)).unwrap();
        {
            let target_grow = target.clone();
            let _guard = install_before_raw_open(move |path| {
                if path.as_str() == "raw/probe.txt" {
                    std::fs::write(&target_grow, "c".repeat(200)).unwrap();
                }
            });
            let grew_within = run_query(&kb, tight_budget)
                .expect_err("growth within remaining budget must fail as drift");
            assert!(
                grew_within.contains("explicit source size changed after listing"),
                "{grew_within}"
            );
        }
    }
}
