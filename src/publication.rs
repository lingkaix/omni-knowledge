//! Local owner selection for proposal commands and revision-bound readers.

mod curator;
pub use curator::{CuratorSave, CuratorSaveError, CuratorSaveOutcome};

use crate::{KnowledgeBase, admitted};
use anyhow::{Context, Result, bail, ensure};
use knowledge_core::{
    admission::{Account, Decision, Origin},
    backend::Budget,
    data::ContentDigest,
    jobs::{Claim, Key, Outcome, Priority, Reservation, Submission},
    manifest::{ManifestDocument, ManifestLimits, ManifestState, TextRoot},
};
use knowledge_history::{
    Change, Comparison, Confirmation, Destination, ExistingRepository, GitPlacement, History, Mode,
    Oid, OwnerContext, Request, RetainedSubmission, State,
};
use knowledge_storage::{
    AcceptedSnapshot, Error, Phase, Scope, Store, WriteContext, WritePolicy, okf,
};
use rustix::fs::{Mode as FsMode, OFlags, open, openat};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

const MARKER: &str = "omni-knowledge.json";
/// Maximum native marker size shared by publication and pinned historical manifest inspection.
pub(crate) const MARKER_LIMIT: usize = 64 * 1024;
const CANDIDATE_LIMIT: usize = 512 * 1024;
const STORAGE_SCRATCH: u64 = 16 * 1024 * 1024;

/// Current local authority for the held home. Portable exposure cannot activate a listener or grant access.
pub struct LocalHistoryPolicy {
    root: File,
    marker: ContentDigest,
    context: WriteContext,
    convention: okf::Convention,
}

impl WritePolicy for LocalHistoryPolicy {
    /// Require the same native manifest bytes and scope selected before this operation.
    fn current(&self) -> Result<WriteContext, Error> {
        if marker_digest(&read_marker(&self.root).map_err(|_| Error::Context)?) != self.marker {
            return Err(Error::Context);
        }
        let mut context = self.context.clone();
        context.writable &= self.root.metadata().map_err(|_| Error::Context)?.uid()
            == rustix::process::geteuid().as_raw();
        Ok(context)
    }
}

/// Actual configured owner-local History/Storage handles for one native library.
/// Read consumers admit their own current session and use the existing Core claim.
pub struct LocalHistory {
    history: History,
    store: Store<LocalHistoryPolicy>,
    /// Selected manifest library UUID bound to both owners at open.
    library_id: String,
    /// Exact text root from the manifest bound to both owners at open.
    text_root: String,
    /// Exact OKF convention selected by the admitted manifest at open.
    convention: okf::Convention,
}

/// Proven relationship between the library folder and the History repository when their states differ.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PairRelation {
    /// The History repository records or contains a different manifest `library_id`.
    ForeignHistory(Option<String>),
    /// Git ancestry in History proves the library folder's state is an ancestor of History's accepted state.
    LibraryOlder,
    /// Git ancestry in History proves History's accepted state is an ancestor of the library folder's state.
    HistoryOlder,
    /// Neither state is proven to be an ancestor of the other in History.
    Different,
}

/// Truthful pair-mismatch report naming the library ID, both states, which side is older or foreign, and what to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PairMismatch {
    /// Selected library folder's manifest UUID.
    pub library_id: String,
    /// Last completed publication recorded in the library folder (`None` when never published).
    pub home_state: Option<Oid>,
    /// Current accepted revision in the History repository (`None` when empty).
    pub history_state: Option<Oid>,
    /// Proven relationship between the two states.
    pub relation: PairRelation,
}

impl std::fmt::Display for PairMismatch {
    /// Format the library ID, both published states, which side is older/foreign/different, and the operator action.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let home = self
            .home_state
            .as_ref()
            .map_or("none (no completed publication)", Oid::as_str);
        let hist = self.history_state.as_ref().map_or("none", Oid::as_str);
        let lib = &self.library_id;
        let state = format!(
            "(library folder last completed publication: {home}; History accepted state: {hist})"
        );
        match &self.relation {
            PairRelation::ForeignHistory(other) => {
                let bound = other
                    .as_deref()
                    .map_or(String::new(), |id| format!(" bound to library {id}"));
                write!(
                    f,
                    "library {lib} does not match foreign History repository{bound} {state}; point OMNI_HISTORY_ROOT to the matching History repository for library {lib}"
                )
            }
            PairRelation::LibraryOlder => write!(
                f,
                "library {lib} folder is at an older published state than History {state}; restore the matching library folder backup at {hist} or restore both folders from the same backup"
            ),
            PairRelation::HistoryOlder => write!(
                f,
                "History repository for library {lib} is at an older published state than the library folder {state}; restore the matching History repository backup at {home} or restore both folders from the same backup"
            ),
            PairRelation::Different => write!(
                f,
                "library {lib} folder and History repository are at different published states {state}; select the matching folder pair or restore both folders from the same backup"
            ),
        }
    }
}

/// Typed classification for local History selection and pair-verification failures.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalHistoryOpenError {
    /// The History directory or parent has non-private permissions or belongs to another OS user.
    NotPrivate,
    /// The History directory exists without `omni-state/binding.json`.
    Unbound,
    /// The library folder and History repository states or library IDs do not match.
    Pair(PairMismatch),
}

impl std::fmt::Display for LocalHistoryOpenError {
    /// Format a redacted public diagnostic naming the cause and next step.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPrivate => f.write_str(
                "local History directory must be private (mode 0700) and owned by the current user; fix permissions with chmod 700 or set OMNI_HISTORY_ROOT to a private directory",
            ),
            Self::Unbound => f.write_str(
                "local History repository is not bound; mount the bound History directory or run omni history-bind",
            ),
            Self::Pair(mismatch) => mismatch.fmt(f),
        }
    }
}

impl std::error::Error for LocalHistoryOpenError {}

/// Accepted commit metadata safe for a local reader shell. Human author and committer
/// names and emails stay inside the History owner and are never part of this projection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCommit {
    /// Immutable commit identity.
    pub commit_id: String,
    /// Committer clock as Unix seconds. The display layer chooses its presentation.
    pub committed_at_seconds: i64,
    /// Selected paths affected against the first parent.
    pub affected_paths: Vec<String>,
}

/// One bounded newest-first page of accepted commits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalCommitPage {
    /// Redacted commit rows.
    pub entries: Vec<LocalCommit>,
    /// Opaque continuation commit spelling, when another page exists.
    pub next: Option<String>,
}

/// Typed outcome classes for an accepted-history read. Details that could expose
/// paths, identities, or Git diagnostics stay in the owning error chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcceptedHistoryError {
    /// The caller or path shape is invalid.
    Invalid,
    /// No accepted history covers the selected page.
    Absent,
    /// Current native permission refuses the read.
    Denied,
    /// The owning read failed without proving absence or denial.
    Failed,
}

impl std::fmt::Display for AcceptedHistoryError {
    /// Emit only the fixed typed class.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "accepted history {self:?}")
    }
}

impl std::error::Error for AcceptedHistoryError {}

impl LocalHistory {
    /// Detect governed search through the publication journal or a History repository for this library.
    /// A scope schema alone leaves the library in ordinary search.
    pub fn governs(kb: &KnowledgeBase) -> Result<bool> {
        let library = kb
            .config
            .library_id
            .as_deref()
            .context("selected library identity")?;
        match kb.root.join("journal/history.jsonl").symlink_metadata() {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                match repository(kb, library) {
                    Ok(repo) => Ok(repo.is_some()),
                    // Treat an existing non-private History directory as governed so queries surface a typed Denied refusal.
                    Err(err)
                        if err.downcast_ref::<LocalHistoryOpenError>()
                            == Some(&LocalHistoryOpenError::NotPrivate) =>
                    {
                        Ok(true)
                    }
                    Err(err) => Err(err),
                }
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Reuse the selected manifest's current exclusions as a restriction on local query access.
    pub fn exclusions(kb: &KnowledgeBase) -> Result<Vec<omni_service::RelativePath>> {
        select_policy(kb)?
            .context
            .outside_scope
            .into_iter()
            .map(|path| omni_service::RelativePath::new(path).map_err(Into::into))
            .collect()
    }

    /// Recheck the native authored namespace without reading mutable page bytes.
    pub(crate) fn check_published_path(&self, path: &str, scope: &Scope<'_>) -> Result<()> {
        Ok(self.store.check_path(path, scope)?)
    }

    /// Return the OKF convention bound to this library's admitted manifest.
    pub(crate) fn convention(&self) -> okf::Convention {
        self.convention
    }

    /// Open the configured local history for a selected version-2 library.
    /// Returns None when there is no configured history for the selected library.
    pub fn open(kb: &KnowledgeBase, claim: &Claim) -> Result<Option<Self>> {
        let policy = select_policy(kb)?;
        let Some(repo) = repository(kb, &policy.context.library_id)? else {
            return Ok(None);
        };
        Self::from_selected(kb, policy, &repo, None, claim).map(Some)
    }

    /// Pin and verify the currently accepted publication for use by Query or a page reader.
    /// Use the returned handle and its immutable bodies within this claim's lifetime.
    pub fn accepted_snapshot<'a>(
        &'a self,
        scope: &'a Scope<'a>,
    ) -> Result<Option<AcceptedSnapshot<'a, LocalHistoryPolicy>>> {
        self.verify_pair(scope)?;
        Ok(self.store.accepted_snapshot(&self.history, scope)?)
    }

    /// Reopen an exact earlier publication under the same selected owner and live claim.
    pub(crate) fn accepted_snapshot_at<'a>(
        &'a self,
        scope: &'a Scope<'a>,
        revision: &Oid,
    ) -> Result<Option<AcceptedSnapshot<'a, LocalHistoryPolicy>>> {
        Ok(self
            .store
            .accepted_snapshot_at(&self.history, scope, revision)?)
    }

    /// Detect an accepted-head advance after checking the current eligibility view.
    pub(crate) fn check_accepted_head(&self, scope: &Scope<'_>, revision: &Oid) -> Result<bool> {
        Ok(self.history.head(scope.claim)?.as_ref() == Some(revision))
    }

    /// Finish any power-cut head operation first, then verify the library folder's last completed publication matches History's accepted state.
    pub(crate) fn verify_pair(&self, scope: &Scope<'_>) -> Result<()> {
        if self.history.has_agent() {
            let curator = self.history.reopen_curator(scope.claim)?;
            self.store.finish_interrupted_head(&curator, scope)?;
        } else {
            self.store.finish_interrupted_head(&self.history, scope)?;
        }
        let home_pub = self.store.last_completed_publication(scope)?;
        let history_head = self.history.head(scope.claim)?;
        let foreign = self
            .history
            .bound_library_id()
            .filter(|id| *id != self.library_id)
            .map(str::to_owned)
            .or_else(|| {
                history_head
                    .as_ref()
                    .and_then(|oid| manifest_library_at(&self.history, oid, scope.claim))
                    .filter(|id| id != &self.library_id)
            });
        // Prevent using a History repository whose binding or accepted commit manifest belongs to another library.
        if let Some(other) = foreign {
            return Err(LocalHistoryOpenError::Pair(PairMismatch {
                library_id: self.library_id.clone(),
                home_state: home_pub.and_then(|(_, oid)| oid),
                history_state: history_head,
                relation: PairRelation::ForeignHistory(Some(other)),
            })
            .into());
        }
        let (home_state, expected_head, check_op) = match home_pub {
            Some((op, oid)) => (oid.clone(), oid, Some(op)),
            None => (
                None,
                self.history.adopted_baseline().flatten().cloned(),
                None,
            ),
        };
        if expected_head == history_head {
            if let (Some(op), Some(oid)) = (check_op.as_deref(), history_head.as_ref())
                && self
                    .history
                    .version(oid, scope.claim)?
                    .attribution
                    .operation_id
                    .as_deref()
                    != Some(op)
            {
                return Err(LocalHistoryOpenError::Pair(PairMismatch {
                    library_id: self.library_id.clone(),
                    home_state,
                    history_state: history_head,
                    relation: PairRelation::Different,
                })
                .into());
            }
            return Ok(());
        }
        // Report "older" only when History Git ancestry proves one state is an ancestor of the other.
        let relation = match (expected_head.as_ref(), history_head.as_ref()) {
            (Some(a), Some(b)) if self.history.is_ancestor(a, b, scope.claim)? => {
                PairRelation::LibraryOlder
            }
            (Some(a), Some(b)) if self.history.is_ancestor(b, a, scope.claim)? => {
                PairRelation::HistoryOlder
            }
            _ => PairRelation::Different,
        };
        Err(LocalHistoryOpenError::Pair(PairMismatch {
            library_id: self.library_id.clone(),
            home_state,
            history_state: history_head,
            relation,
        })
        .into())
    }

    /// Compose the same configured Git owner with the held native Storage root.
    fn from_selected(
        kb: &KnowledgeBase,
        policy: LocalHistoryPolicy,
        repo: &Path,
        agent: Option<(&str, &str, &str)>,
        claim: &Claim,
    ) -> Result<Self> {
        if !repo.join("omni-state/binding.json").try_exists()? {
            return Err(LocalHistoryOpenError::Unbound.into());
        }
        let text_root = policy.context.text_root.clone();
        let convention = policy.convention;
        let history = History::open_configured(repo, &kb.root, &text_root, agent, claim)?;
        let library = policy.context.library_id.clone();
        if let Some(bound_lib) = history.bound_library_id().filter(|id| *id != library) {
            return Err(LocalHistoryOpenError::Pair(PairMismatch {
                library_id: library,
                home_state: None,
                history_state: history.head(claim).ok().flatten(),
                relation: PairRelation::ForeignHistory(Some(bound_lib.to_owned())),
            })
            .into());
        }
        let root = policy.root.try_clone()?;
        let store = Store::from_selected_directory(&kb.root, root, &library, "history", policy)?;
        Ok(Self {
            history,
            store,
            library_id: library,
            text_root,
            convention,
        })
    }

    /// Read one bounded accepted-history page through the already configured History owner.
    /// The projection deliberately omits author and committer name/email strings. A start cursor
    /// is an exact accepted-history OID spelling supplied by an earlier page.
    pub fn accepted_commits(
        &self,
        start: Option<&str>,
        limit: usize,
        scope: &Scope<'_>,
    ) -> Result<LocalCommitPage> {
        let start = start.map(Oid::parse).transpose()?;
        let page = self.history.commits(start.as_ref(), limit, scope.claim)?;
        Ok(LocalCommitPage {
            entries: page
                .entries
                .into_iter()
                .map(|entry| LocalCommit {
                    commit_id: entry.version.as_str().to_owned(),
                    committed_at_seconds: entry.committer.seconds,
                    affected_paths: entry.affected_paths,
                })
                .collect(),
            next: page.next.map(|oid| oid.as_str().to_owned()),
        })
    }

    /// Read one bounded page of pending proposals relative to the caller's pinned accepted revision.
    /// Only aggregate callers may use this seam, after applying current affected-path access.
    pub(crate) fn pending_proposals(
        &self,
        accepted: &Oid,
        after: Option<&str>,
        limit: usize,
        scope: &Scope<'_>,
    ) -> Result<knowledge_history::ProposalPage> {
        Ok(self
            .history
            .pending_proposals(accepted, after, limit, scope.claim)?)
    }

    /// Draft a single text replacement over the exact current accepted base.
    /// Validation uses the candidate bytes and immutable schema and link targets from that base.
    fn draft(&self, draft: Draft<'_>, scope: &Scope<'_>) -> Result<knowledge_history::Prepared> {
        self.verify_pair(scope)?;
        self.store.check_path(draft.path, scope)?;
        if self.history.head(scope.claim)?.as_ref() != Some(&draft.base) {
            return Err(Error::Conflict.into());
        }
        let file = File::from(open(
            draft.file,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            FsMode::empty(),
        )?);
        ensure!(
            file.metadata()?.is_file(),
            "candidate must be a regular file"
        );
        let mut text = String::new();
        file.take(CANDIDATE_LIMIT as u64 + 1)
            .read_to_string(&mut text)?;
        ensure!(
            text.len() <= CANDIDATE_LIMIT,
            "candidate exceeds the local History limit"
        );
        self.publish_text_draft(
            TextDraft {
                operation: draft.operation,
                proposal: draft.proposal,
                base: &draft.base,
                path: draft.path,
                text,
                agent: Some(draft.agent),
                check: okf::Check::Authoring,
            },
            scope,
        )
    }

    /// Apply trusted OKF 0.3 authorship stamping, unchanged/restored provenance retention, and
    /// non-human `human:` verification guards before preparing the proposal diff.
    /// OKF 0.2 libraries, scope schemas, and reserved navigation/log files pass through untouched.
    #[allow(clippy::too_many_arguments)]
    fn attribute_candidate(
        &self,
        path: &str,
        text: String,
        base: &Oid,
        actor: &okf::Actor,
        review_state: okf::ReviewState,
        timestamp: Option<time::OffsetDateTime>,
        scope: &Scope<'_>,
    ) -> Result<String> {
        if self.convention == okf::Convention::V0_2 || path == okf::SCHEMA_PATH {
            return Ok(text);
        }
        let Some(relative) = path
            .strip_prefix(self.text_root.as_str())
            .and_then(|rest| rest.strip_prefix('/'))
            .filter(|rest| okf::is_page_path(rest))
        else {
            return Ok(text);
        };
        if matches!(relative.rsplit('/').next(), Some("index.md" | "log.md")) {
            return Ok(text);
        }
        actor.generated_by().map_err(|error| {
            anyhow::Error::from(Error::Invalid)
                .context(format!("candidate failed OKF attribution checks: {error}"))
        })?;
        let previous = self.history.read_optional_text_bounded(
            base,
            path,
            CANDIDATE_LIMIT as u64,
            scope.claim,
        )?;
        if previous.as_deref() == Some(text.as_str()) {
            return Ok(text);
        }
        if self.history.contains_accepted_ancestor_bytes(
            base,
            path,
            text.as_bytes(),
            scope.claim,
        )? {
            okf::assert_no_agent_human_verified_change(previous.as_deref(), &text, actor).map_err(
                |error| {
                    anyhow::Error::from(Error::Invalid)
                        .context(format!("candidate failed OKF attribution checks: {error}"))
                },
            )?;
            return Ok(text);
        }
        okf::attribute_page(
            self.convention,
            relative,
            &text,
            actor,
            review_state,
            previous.as_deref(),
            timestamp.unwrap_or_else(time::OffsetDateTime::now_utc),
        )
        .map_err(|error| {
            anyhow::Error::from(Error::Invalid)
                .context(format!("candidate failed OKF attribution checks: {error}"))
        })
    }

    /// Publish an isolated proposal under the caller's exact selected base and draft bytes.
    fn publish_text_draft(
        &self,
        draft: TextDraft<'_>,
        scope: &Scope<'_>,
    ) -> Result<knowledge_history::Prepared> {
        self.verify_pair(scope)?;
        self.store.check_path(draft.path, scope)?;
        if self.history.head(scope.claim)?.as_ref() != Some(draft.base) {
            return Err(Error::Conflict.into());
        }
        let mut request = Request {
            operation_id: draft.operation.to_owned(),
            base: Some(draft.base.clone()),
            destination: Destination::Proposal {
                proposal_id: draft.proposal.to_owned(),
            },
            changes: vec![Change {
                path: draft.path.to_owned(),
                text: Some(draft.text),
            }],
        };
        let mut submitted = None;
        if let Some(agent) = draft.agent
            && self.convention == okf::Convention::V0_3
            && draft.path != okf::SCHEMA_PATH
        {
            let retained = self.history.retained_submission(&request, scope.claim)?;
            let original = request.changes[0].text.take().ok_or(Error::Invalid)?;
            let actor = okf::Actor::NonHuman(agent.to_owned());
            let attribute = |timestamp| {
                self.attribute_candidate(
                    draft.path,
                    original.clone(),
                    draft.base,
                    &actor,
                    okf::ReviewState::Accepted,
                    timestamp,
                    scope,
                )
            };
            let text = match retained {
                Some(RetainedSubmission::Legacy(text)) => {
                    // Earlier receipts bound only the final request. Reproduce it with its own clock.
                    if attribute(okf::extract_generated_at(&text))? != text {
                        return Err(knowledge_history::Error::OperationMismatch.into());
                    }
                    text
                }
                Some(RetainedSubmission::Exact(text)) => {
                    submitted = Some(original);
                    text
                }
                None => {
                    let text = attribute(None)?;
                    submitted = Some(original);
                    text
                }
            };
            request.changes[0].text = Some(text);
        }
        let text = request.changes[0].text.as_deref().ok_or(Error::Invalid)?;
        ensure!(
            text.len() <= CANDIDATE_LIMIT,
            "candidate exceeds the local History limit"
        );
        self.validate_draft(draft.path, text, draft.base, scope, draft.check)?;
        let prepared = match submitted.as_deref() {
            Some(original) => self
                .history
                .prepare_submission(&request, original, scope.claim)?,
            None => self.history.prepare(&request, scope.claim)?,
        };
        self.store.check_path(draft.path, scope)?;
        let state = if submitted.is_some() {
            self.history
                .publish_submission(draft.operation, draft.base, scope.claim)?
        } else {
            self.history.publish(draft.operation, scope.claim)?
        };
        match state {
            State::Published(published) | State::Unchanged(published) if published == prepared => {
                Ok(published)
            }
            State::Conflict(_) => Err(Error::Conflict.into()),
            _ => Err(Error::Indeterminate.into()),
        }
    }

    /// Apply the existing OKF authoring validator to the exact candidate and selected Git base.
    fn validate_draft(
        &self,
        path: &str,
        text: &str,
        base: &Oid,
        scope: &Scope<'_>,
        check: okf::Check,
    ) -> Result<()> {
        let library = Uuid::parse_str(scope.key.library)?;
        let report = if path == okf::SCHEMA_PATH {
            okf::validate_scope_schema_with_convention(self.convention, library, text)
        } else {
            let page = path
                .strip_prefix(self.text_root.as_str())
                .and_then(|path| path.strip_prefix('/'))
                .filter(|path| okf::is_page_path(path))
                .context("proposal path must name an OKF page or scope schema")?;
            let schema = self
                .history
                .read_optional_text(base, okf::SCHEMA_PATH, scope.claim)?;
            if schema.is_some() {
                self.store.check_path(okf::SCHEMA_PATH, scope)?;
            }
            okf::validate_with_convention(
                self.convention,
                library,
                page,
                text,
                schema.as_deref(),
                check,
                |target| {
                    let target = format!("{}/{target}", self.text_root);
                    self.store.check_path(&target, scope).is_ok()
                        && (target == path
                            || self
                                .history
                                .read_optional_text(base, &target, scope.claim)
                                .is_ok_and(|body| body.is_some()))
                },
            )
        };
        if report.conformance == okf::Conformance::Invalid {
            Err::<(), Error>(Error::Invalid).with_context(|| {
                format!(
                    "candidate failed OKF authoring checks: {}",
                    serde_json::to_string(&report.errors).unwrap_or_default()
                )
            })?;
        }
        Ok(())
    }

    /// Resolve the exact approval patch for a fresh publication or the original tuple for a retry.
    fn confirmation_patch(
        &self,
        operation: &str,
        confirmation: &Confirmation,
        scope: &Scope<'_>,
    ) -> Result<Comparison> {
        self.verify_pair(scope)?;
        let comparison =
            match self
                .history
                .inspect_confirmation(operation, confirmation, scope.claim)
            {
                Ok(Some(State::Conflict(_))) => return Err(Error::Conflict.into()),
                Ok(Some(State::Indeterminate(_))) => return Err(Error::Indeterminate.into()),
                Ok(Some(_)) => self.history.compare(
                    Some(&confirmation.base),
                    &confirmation.candidate,
                    scope.claim,
                )?,
                Ok(None) => {
                    let diff = self
                        .history
                        .proposal_diff(&confirmation.proposal_id, scope.claim)?;
                    if diff.is_outdated() {
                        return Err(anyhow::Error::from(Error::Conflict)
                            .context("proposal was made for an older state, draft it again"));
                    }
                    if diff.expected_base.as_ref() != Some(&confirmation.base)
                        || diff.proposal.candidate != confirmation.candidate
                    {
                        return Err(Error::Conflict.into());
                    }
                    diff.comparison
                }
                Err(error) => return Err(error.into()),
            };
        if comparison.diff_digest != confirmation.diff_digest {
            return Err(Error::Conflict.into());
        }
        self.check_paths(&comparison.affected_paths, scope)?;
        Ok(comparison)
    }

    /// Enforce current selected path boundaries before reporting a proposal or displaying its patch.
    fn check_paths(&self, paths: &[String], scope: &Scope<'_>) -> Result<()> {
        for path in paths {
            self.store.check_path(path, scope)?;
        }
        Ok(())
    }

    /// Use Storage's confirmed integration as the sole accepted-page publisher.
    fn apply_confirmed(
        &self,
        operation: &str,
        confirmation: &Confirmation,
        scope: &Scope<'_>,
    ) -> Result<knowledge_storage::Inspection> {
        // Re-verify the pair after terminal approval so a state change between display and confirmation refuses before writing.
        self.verify_pair(scope)?;
        Ok(self
            .store
            .apply_confirmation(&self.history, operation, confirmation, scope)?)
    }
}

/// Already held candidate bytes and exact proposal coordinates for the local History owner.
struct TextDraft<'a> {
    operation: &'a str,
    proposal: &'a str,
    base: &'a Oid,
    path: &'a str,
    text: String,
    /// Trusted proposal actor. Curator edits already carry their final attribution.
    agent: Option<&'a str>,
    check: okf::Check,
}

/// One draft request read from a bounded local candidate file.
pub struct Draft<'a> {
    /// Client-selected stable submission identity.
    pub operation: &'a str,
    /// Proposal branch ID selected for the draft.
    pub proposal: &'a str,
    /// Exact inspected accepted Git base.
    pub base: Oid,
    /// Library-relative selected page or scope schema.
    pub path: &'a str,
    /// Local file containing the complete candidate UTF-8 bytes.
    pub file: &'a Path,
    /// Agent attribution claim, independent of curator authority.
    pub agent: &'a str,
}

/// Local CLI requests. Only interactive native curator approval can enter the publish path.
pub enum Command<'a> {
    /// Bind an existing private, local bare repository once with its explicitly chosen baseline and curator.
    Bind {
        /// Fully qualified local baseline branch name.
        baseline: &'a str,
        /// Locally selected curator's Git name.
        name: &'a str,
        /// Locally selected curator's Git email.
        email: &'a str,
    },
    /// Validate and record an isolated proposal.
    Propose(Draft<'a>),
    /// List a bounded page of pending proposals.
    Proposals {
        /// Exclusive continuation ID.
        after: Option<&'a str>,
        /// Maximum number of proposals in this response.
        limit: usize,
    },
    /// Read one exact complete proposal comparison.
    Diff(&'a str),
    /// Interactively approve and apply an exact proposal tuple.
    Publish {
        /// Stable ID of this integration, distinct from the draft.
        operation: &'a str,
        /// Exact inspected base, candidate, proposal ID and full patch digest.
        confirmation: Confirmation,
    },
}

/// Execute one native foreground CLI request and write its JSON result before releasing the Core claim.
/// This entry point runs in a one-command process. A transport must use its admitted host instead.
pub fn run_cli(kb: &KnowledgeBase, command: Command<'_>, output: &mut impl Write) -> Result<()> {
    let mut terminal = if matches!(command, Command::Bind { .. } | Command::Publish { .. }) {
        ensure!(
            io::stdin().is_terminal(),
            "owner-required: use an interactive curator terminal"
        );
        Some(File::from(open(
            "/dev/tty",
            OFlags::RDWR | OFlags::NONBLOCK | OFlags::CLOEXEC,
            FsMode::empty(),
        )?))
    } else {
        None
    };
    with_history_claim(kb, "omni-history-cli", |policy, repo, scope| {
        if terminal.is_some() {
            ensure!(
                policy.current()?.writable,
                "owner-required: selected library has a different native owner"
            );
        }
        if let Command::Bind {
            baseline,
            name,
            email,
        } = command
        {
            ensure!(
                !repo.join("omni-state").exists(),
                "local History is already bound"
            );
            let preflight_selection = ExistingRepository {
                git_dir: repo,
                baseline,
                placement: GitPlacement::LocalUnsynced,
            };
            // Validate repository configuration, SHA-1 format, baseline manifest, and absence of prior app state before prompting or creating files.
            let (initial_before, marker_bytes) = History::preflight_existing(
                preflight_selection,
                &kb.root,
                &policy.context.text_root,
                scope.claim,
            )?;
            if let Some(other) = marker_bytes
                .as_deref()
                .and_then(decode_manifest_library)
                .filter(|id| id != &policy.context.library_id)
            {
                return Err(LocalHistoryOpenError::Pair(PairMismatch {
                    library_id: policy.context.library_id.clone(),
                    home_state: None,
                    history_state: initial_before,
                    relation: PairRelation::ForeignHistory(Some(other)),
                })
                .into());
            }
            let preflight_store = Store::from_selected_directory(
                &kb.root,
                policy.root.try_clone()?,
                &policy.context.library_id,
                "history",
                LocalHistoryPolicy {
                    root: policy.root.try_clone()?,
                    marker: policy.marker.clone(),
                    context: policy.context.clone(),
                    convention: policy.convention,
                },
            )?;
            // Prevent binding an empty/fresh History repository to a library folder that already published to another History.
            if let Some((_, home_oid)) = preflight_store.last_completed_publication(scope)? {
                return Err(LocalHistoryOpenError::Pair(PairMismatch {
                    library_id: policy.context.library_id.clone(),
                    home_state: home_oid,
                    history_state: initial_before,
                    relation: PairRelation::Different,
                })
                .into());
            }
            let original_repo = fs::symlink_metadata(repo)?;
            approve(
                terminal.as_mut().context("owner terminal required")?,
                scope,
                "bind",
                |tty| {
                    writeln!(
                        tty,
                        "Confirm that {repo:?} is a private local repository outside all synchronized folders and mounts."
                    )?;
                    writeln!(
                        tty,
                        "Bind local History to this library using baseline {baseline:?} and explicit unsigned curator {name:?} <{email:?}>."
                    )
                },
            )?;
            ensure!(
                policy.current()?.writable,
                "local curator selection changed"
            );
            let current = fs::symlink_metadata(&kb.root)?;
            let held = policy.root.metadata()?;
            ensure!(
                current.is_dir() && (current.dev(), current.ino()) == (held.dev(), held.ino()),
                "selected library changed"
            );
            let current_repo = fs::symlink_metadata(repo)?;
            ensure!(
                (current_repo.dev(), current_repo.ino())
                    == (original_repo.dev(), original_repo.ino())
                    && private_directory(repo)?,
                "selected History repository changed"
            );
            // Prevent binding a baseline branch that moved between displaying the prompt and receiving approval.
            let (initial_after, _) = History::preflight_existing(
                preflight_selection,
                &kb.root,
                &policy.context.text_root,
                scope.claim,
            )?;
            if initial_after != initial_before {
                return Err(Error::Conflict.into());
            }
            let history = History::use_existing_for_library(
                preflight_selection,
                &kb.root,
                &policy.context.text_root,
                Some(&policy.context.library_id),
                OwnerContext {
                    name: name.to_owned(),
                    email: email.to_owned(),
                    agent: None,
                    tool: None,
                    session: None,
                    mode: Mode::UnsignedExplicit,
                },
                scope.claim,
            )?;
            return write_json(
                output,
                &serde_json::json!({"base": history.head(scope.claim)?}),
            );
        }
        let agent = match &command {
            Command::Propose(draft) => Some((draft.agent, "omni-propose", draft.operation)),
            _ => None,
        };
        let local = LocalHistory::from_selected(kb, policy, repo, agent, scope.claim)?;
        match command {
            Command::Bind { .. } => unreachable!(),
            Command::Propose(draft) => write_json(output, &local.draft(draft, scope)?),
            Command::Proposals { after, limit } => {
                local.verify_pair(scope)?;
                let page = match local.history.head(scope.claim)? {
                    Some(accepted) => {
                        local
                            .history
                            .pending_proposals(&accepted, after, limit, scope.claim)?
                    }
                    None => local.history.proposals(after, limit, scope.claim)?,
                };
                for proposal in &page.entries {
                    local.check_paths(&proposal.commit.affected_paths, scope)?;
                }
                write_json(output, &page)
            }
            Command::Diff(proposal) => {
                local.verify_pair(scope)?;
                let diff = local.history.proposal_diff(proposal, scope.claim)?;
                local.check_paths(&diff.comparison.affected_paths, scope)?;
                write_json(
                    output,
                    &serde_json::json!({
                        "proposal_id": proposal, "base": diff.expected_base,
                        "original_base": diff.proposal.original_base,
                        "candidate": diff.proposal.candidate,
                        "outdated": diff.proposal.outdated,
                        "diff_digest": diff.comparison.diff_digest,
                        "affected_paths": diff.comparison.affected_paths,
                        "patch": std::str::from_utf8(&diff.comparison.patch)?,
                    }),
                )
            }
            Command::Publish {
                operation,
                confirmation,
            } => {
                let comparison = local.confirmation_patch(operation, &confirmation, scope)?;
                let patch = std::str::from_utf8(&comparison.patch)?;
                approve(
                    terminal.as_mut().context("owner terminal required")?,
                    scope,
                    operation,
                    |tty| {
                        writeln!(
                            tty,
                            "Proposal {} from {} to {}. Full patch SHA-256 {}.",
                            confirmation.proposal_id,
                            confirmation.base.as_str(),
                            confirmation.candidate.as_str(),
                            comparison.diff_digest
                        )?;
                        for ch in patch.chars() {
                            if matches!(ch, '\n' | '\t' | '\\' | '\'' | '"') {
                                write!(tty, "{ch}")?;
                            } else {
                                write!(tty, "{}", ch.escape_debug())?;
                            }
                        }
                        Ok(())
                    },
                )?;
                match local.apply_confirmed(operation, &confirmation, scope) {
                    Ok(result) => match result.phase {
                        Phase::SavedLocal => {
                            return write_json(
                                output,
                                &serde_json::json!({
                                    "operation_id": operation, "phase": result.phase,
                                    "current_matches": result.current_matches,
                                    "commit_id": result.prepared.and_then(|p| p.candidate),
                                }),
                            );
                        }
                        Phase::Conflict => {}
                        _ => return Err(Error::Indeterminate.into()),
                    },
                    Err(error) if error.downcast_ref::<Error>() == Some(&Error::Conflict) => {}
                    Err(error) => return Err(error),
                }
                Err(classify_confirmation_conflict(
                    &local,
                    &confirmation.proposal_id,
                    scope,
                ))
            }
        }
    })
}

/// Explain a confirmation conflict when the proposal is outdated while propagating any
/// non-conflict History error (including `Unsettled` child ownership) for foreground collection.
fn classify_confirmation_conflict(
    local: &LocalHistory,
    proposal_id: &str,
    scope: &Scope<'_>,
) -> anyhow::Error {
    match local.history.proposal_diff(proposal_id, scope.claim) {
        Ok(diff) if diff.is_outdated() => anyhow::Error::from(Error::Conflict)
            .context("proposal was made for an older state, draft it again"),
        Ok(_) | Err(knowledge_history::Error::Conflict) => Error::Conflict.into(),
        Err(error) => error.into(),
    }
}

/// Present the exact operation to the controlling terminal and require a deliberate matching response.
fn approve(
    tty: &mut File,
    scope: &Scope<'_>,
    operation: &str,
    show: impl FnOnce(&mut Vec<u8>) -> io::Result<()>,
) -> Result<()> {
    let mut display = Vec::new();
    show(&mut display)?;
    let response = format!("approve {operation}");
    writeln!(display, "Type {response:?} to confirm.")?;
    let mut pending = display.as_slice();
    while !pending.is_empty() {
        let written = terminal_io(scope, || tty.write(pending))?;
        ensure!(written > 0, "owner terminal closed");
        pending = &pending[written..];
    }
    let mut line = [0; 512];
    let mut length = 0;
    while length < line.len() {
        let read = terminal_io(scope, || tty.read(&mut line[length..]))?;
        ensure!(read > 0, "owner terminal closed");
        length += read;
        if let Some(end) = line[..length].iter().position(|byte| *byte == b'\n') {
            let answer = &line[..end];
            let answer = answer.strip_suffix(b"\r").unwrap_or(answer);
            ensure!(answer == response.as_bytes(), "owner confirmation refused");
            return Ok(());
        }
    }
    bail!("owner confirmation refused")
}

/// Bound foreground terminal I/O to the current command's cancellation and deadline.
fn terminal_io<T>(scope: &Scope<'_>, mut attempt: impl FnMut() -> io::Result<T>) -> Result<T> {
    loop {
        if let Some(stop) = scope.claim.stop_requested(scope.key)? {
            return Err(Error::Stopped(stop).into());
        }
        let remaining = scope
            .claim
            .deadline()
            .saturating_duration_since(Instant::now());
        ensure!(!remaining.is_zero(), "owner confirmation deadline expired");
        match attempt() {
            Ok(value) => return Ok(value),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(remaining.min(Duration::from_millis(20)));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Serialize and deliver while the native result is still covered by the causing claim.
fn write_json(output: &mut impl Write, value: &impl Serialize) -> Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")?;
    output.flush()?;
    Ok(())
}

/// Borrow the one process account for a foreground command and collect before settling its claim.
fn with_history_claim<T>(
    kb: &KnowledgeBase,
    context: &'static str,
    run: impl FnOnce(LocalHistoryPolicy, &Path, &Scope<'_>) -> Result<T>,
) -> Result<T> {
    admitted::start_for_home(&kb.root)?;
    let account = Account::current()?;
    let Decision::Ready(mut startup) = account.reserve(
        Reservation {
            memory_bytes: 512 * 1024,
            temporary_bytes: 0,
        },
        Origin::BeforeVerification,
    )?
    else {
        bail!("waiting for local History selection resources");
    };
    let policy = select_policy(kb)?;
    let version = policy.marker.clone();
    let library = policy.context.library_id.clone();
    let repo = repository(kb, &library)?.context("local History repository is not configured")?;
    ensure!(
        !repo.starts_with(admitted::generated_path()?),
        "local History must be outside the derived cache"
    );
    let recipe = marker_digest(b"omni local History foreground operation");
    let key = Key {
        context,
        library: &library,
        mount: None,
        source: MARKER,
        version: &version,
        recipe: &recipe,
        processor: &recipe,
    };
    let budget = Budget {
        max_files: 4096,
        max_bytes: 8 * 1024 * 1024,
        max_millis: 120_000,
        max_memory_bytes: 96 * 1024 * 1024,
    };
    let job = Uuid::new_v4().to_string();
    let queue = account.queue();
    let usage = queue.usage()?;
    if usage.pending != 0 || usage.unsettled != 0 {
        return Err(CuratorSaveError::Busy.into());
    }
    let submitted = account.submit(Submission {
        key,
        operation_id: &job,
        job_id: &job,
        budget,
        reservation: History::required_resources(&budget)?,
        priority: Priority::Normal,
        max_attempts: 1,
    })?;
    let Some(claim) = queue.claim(Instant::now())? else {
        queue.cancel(submitted.job, key)?;
        queue.retire(submitted.job, key)?;
        return Err(CuratorSaveError::Busy.into());
    };
    if claim.job() != submitted.job {
        let retained = crate::mcp_native::retain_unexpected_claim(claim);
        if let Err(error) = queue
            .cancel(submitted.job, key)
            .and_then(|_| queue.retire(submitted.job, key))
        {
            return Err(retained.context(error));
        }
        return Err(retained);
    }
    let scope = Scope {
        claim: &claim,
        key,
        scratch_bytes: STORAGE_SCRATCH,
    };
    let result = run(policy, &repo, &scope);
    if let Err(error) = &result {
        let history_error = error
            .downcast_ref::<knowledge_history::Error>()
            .or_else(|| {
                if let Some(Error::History(error)) = error.downcast_ref::<Error>() {
                    Some(error)
                } else {
                    None
                }
            });
        if let Some(knowledge_history::Error::Unsettled(child)) = history_error {
            // Each attempt is finite. Keep the real child, claim and locks through controlled exit.
            while child.collect().is_err() {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    queue.settle(
        &claim,
        key,
        if result.is_ok() {
            Outcome::Completed
        } else {
            Outcome::Failed
        },
    )?;
    queue.retire(submitted.job, key)?;
    startup.finish()?;
    result
}

/// Hold and interpret the actual selected library marker, checking the current native owner.
fn select_policy(kb: &KnowledgeBase) -> Result<LocalHistoryPolicy> {
    let root = File::from(open(
        &kb.root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        FsMode::empty(),
    )?);
    let owner = root.metadata()?.uid() == rustix::process::geteuid().as_raw();
    let bytes = read_marker(&root)?;
    let marker = marker_digest(&bytes);
    let document = ManifestDocument::decode(
        &bytes,
        ManifestLimits {
            max_bytes: MARKER_LIMIT,
        },
    )?;
    let metadata = document
        .metadata()
        .filter(|metadata| {
            document.state() == ManifestState::EditableV2
                && kb.config.library_id.as_deref() == Some(&metadata.library_id)
        })
        .context("selected library marker changed")?;
    let convention = crate::storage::manifest_convention(&document)
        .context("unsupported library convention_version")?;
    let text_root = match metadata.text_root {
        TextRoot::Pages => "pages",
        TextRoot::Wiki => "wiki",
    };
    let context = WriteContext {
        library_id: metadata.library_id.clone(),
        revision: 0,
        text_root: text_root.to_owned(),
        writable: owner,
        raw_original_writes: false,
        outside_scope: metadata
            .exposure
            .excluded_paths
            .iter()
            .map(|path| path.as_str().to_owned())
            .collect(),
    };
    Ok(LocalHistoryPolicy {
        root,
        marker,
        context,
        convention,
    })
}

/// Read a finite native marker without following a symlink or accepting an in-place change.
fn read_marker(root: &File) -> Result<Vec<u8>> {
    let file = File::from(openat(
        root,
        MARKER,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        FsMode::empty(),
    )?);
    let before = file.metadata()?;
    ensure!(
        before.is_file() && before.len() <= MARKER_LIMIT as u64,
        "invalid local library marker"
    );
    let mut bytes = Vec::new();
    (&file)
        .take(MARKER_LIMIT as u64 + 1)
        .read_to_end(&mut bytes)?;
    let after = file.metadata()?;
    ensure!(
        bytes.len() as u64 == before.len()
            && before.len() == after.len()
            && (before.ctime(), before.ctime_nsec()) == (after.ctime(), after.ctime_nsec()),
        "local library marker changed"
    );
    Ok(bytes)
}

/// Identify exact bytes after a bounded native read.
fn marker_digest(bytes: &[u8]) -> ContentDigest {
    ContentDigest::new(format!("{:x}", Sha256::digest(bytes))).expect("SHA-256 hex digest")
}

/// Resolve the OS user's explicitly selected private, external history repository for this library.
fn repository(kb: &KnowledgeBase, library: &str) -> Result<Option<PathBuf>> {
    let library = Uuid::parse_str(library)?;
    let configured = std::env::var_os("OMNI_HISTORY_ROOT").map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let data = std::env::var_os("HOME")
        .map(|path| PathBuf::from(path).join("Library/Application Support"));
    #[cfg(not(target_os = "macos"))]
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|path| PathBuf::from(path).join(".local/share")));
    let Some(parent) = configured.or_else(|| data.map(|data| data.join("omni-knowledge/history")))
    else {
        return Ok(None);
    };
    ensure!(
        parent.is_absolute(),
        "local History directory must be absolute"
    );
    if !private_directory(&parent)? {
        return Ok(None);
    }
    let repo = parent.canonicalize()?.join(library.to_string());
    if !private_directory(&repo)? {
        return Ok(None);
    }
    ensure!(
        !repo.starts_with(&kb.root) && !kb.root.starts_with(&repo),
        "local History must be outside the selected library"
    );
    Ok(Some(repo))
}

/// Decode `library_id` from bounded `omni-knowledge.json` bytes when valid.
fn decode_manifest_library(bytes: &[u8]) -> Option<String> {
    ManifestDocument::decode(
        bytes,
        ManifestLimits {
            max_bytes: MARKER_LIMIT,
        },
    )
    .ok()?
    .metadata()
    .map(|meta| meta.library_id.clone())
}

/// Extract the `library_id` from `omni-knowledge.json` committed inside `revision`, when present and valid.
fn manifest_library_at(history: &History, revision: &Oid, claim: &Claim) -> Option<String> {
    let raw = history
        .read_optional_text_bounded(revision, MARKER, MARKER_LIMIT as u64, claim)
        .ok()??;
    decode_manifest_library(raw.as_bytes())
}

/// Require an owned private directory before loading or configuring native History.
fn private_directory(path: &Path) -> Result<bool> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    // Prevent opening a shared or world-readable History directory as a private curator store.
    if !metadata.is_dir()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o077 != 0
    {
        return Err(LocalHistoryOpenError::NotPrivate.into());
    }
    Ok(true)
}
