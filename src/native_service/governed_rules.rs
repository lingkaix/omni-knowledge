//! Governed rule delivery and maintenance aggregates over one accepted corpus refresh.

use super::*;
use serde::Serialize;
use time::OffsetDateTime;

/// Local read operations over the published governed corpus.
pub enum GovernedOperation<'a> {
    /// Return matching Rule pages within the specified serialized rule-array budget.
    Rules {
        /// Exact subject identifiers, joined by union.
        subjects: &'a [String],
        /// Maximum encoded bytes for the returned rules array.
        budget_bytes: usize,
    },
    /// Return scoped guidance and pointers at the current accepted revision.
    View(&'a RuleScope),
    /// Return the four groups of maintenance counters.
    Health,
    /// Rebuild the disposable published projection during an explicit index refresh.
    Refresh,
}

/// Exact applicability inputs shared by direct stdio and the scoped CLI.
#[derive(clap::Args, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleScope {
    /// Target relative to the cited repository. Repeat for moves or multiple targets.
    #[arg(long = "path", required = true, value_parser = |s: &str| wire::RelativePath::new(s))]
    paths: Vec<wire::RelativePath>,
    /// Exact role name, without the role: prefix.
    #[arg(long)]
    role: String,
    /// Exact work type, without the type: prefix.
    #[arg(long = "type")]
    #[serde(rename = "type")]
    work_type: String,
    /// Exclude exemplars during independent derivation.
    #[arg(long, value_enum)]
    phase: Phase,
    /// Maximum raw UTF-8 bytes of whole page bodies to include.
    #[arg(long, default_value_t = default_budget())]
    #[serde(default = "default_budget")]
    budget_bytes: usize,
}

/// Default inline body allowance in both scoped callers.
fn default_budget() -> usize {
    4096
}

/// A phase is mandatory so an unknown request cannot reveal examples by default.
#[derive(Clone, clap::ValueEnum, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    /// Derive without exemplars.
    Derive,
    /// Apply guidance with exemplars.
    Apply,
}

/// One whole published rule and its stable library-relative page ID.
#[derive(Serialize)]
struct Rule<'a> {
    id: &'a str,
    content: &'a str,
}

/// Rule assembly result with all excluded matching IDs on budget overflow.
#[derive(Serialize)]
struct Rules<'a> {
    rules: Vec<Rule<'a>>,
    complete: bool,
    omitted_rule_ids: Vec<&'a str>,
}

/// Counts grouped by rule backing, review, proposals, and corpus integrity.
#[derive(Default, Serialize)]
struct Health {
    unbacked_active_rules: usize,
    overdue_reviews: usize,
    pending_proposals: usize,
    max_pending_proposal_age_seconds: Option<u64>,
    unresolved_conflicts: usize,
    broken_links: usize,
}

/// Refresh the accepted projection and perform one operation under its actual live claim.
pub(crate) fn execute(
    kb: &KnowledgeBase,
    permit: Permit,
    request: &wire::SearchRequest,
    library: &wire::Id,
    operation: GovernedOperation<'_>,
    deliver: &mut Deliver<'_>,
) -> Result<()> {
    let mut job = PublishedJob::start(request, library)?;
    run(kb, &permit, library, operation, &job, deliver).inspect_err(collect_history_error)?;
    job.completed = true;
    Ok(())
}

/// Hold the published snapshot and permit throughout read-only refresh and output.
fn run(
    kb: &KnowledgeBase,
    permit: &Permit,
    library: &wire::Id,
    operation: GovernedOperation<'_>,
    job: &PublishedJob,
    deliver: &mut Deliver<'_>,
) -> Result<()> {
    let scope = job.scope();
    let refresh = matches!(operation, GovernedOperation::Refresh);
    let history = LocalHistory::open(kb, &job.claim).map_err(|error| {
        if refresh {
            error
        } else {
            collect_history_error(&error);
            refused_error(wire::ErrorCode::Offline)
        }
    })?;
    let history = history.map(Arc::new);
    let snapshot = match &history {
        Some(history) => history.accepted_snapshot(&scope)?,
        None => None,
    };
    let (Some(history), Some(snapshot)) = (&history, snapshot) else {
        if refresh {
            return Ok(());
        }
        return Err(refused_error(wire::ErrorCode::Offline));
    };
    let now = OffsetDateTime::now_utc();
    let view = refresh_pages(
        &snapshot,
        history.convention(),
        permit,
        library,
        &scope,
        &mut InputSpend::default(),
        now,
        RefreshSelection::default(),
    )?;
    let mut bytes = match operation {
        GovernedOperation::Refresh => return Ok(()),
        GovernedOperation::Rules {
            subjects,
            budget_bytes,
        } => serde_json::to_vec(&pack(&view, subjects, budget_bytes)?)?,
        GovernedOperation::View(input) => scoped(&view, library, &snapshot, input)?,
        GovernedOperation::Health => {
            let mut report = health(&view, history, permit, library, &scope, now)?;
            let mut after = None;
            let mut examined = 0;
            loop {
                let proposals =
                    history.pending_proposals(snapshot.revision(), after.as_deref(), 32, &scope)?;
                examined += proposals.entries.len();
                if examined > MAX_OBJECTS as usize {
                    return Err(refused_error(wire::ErrorCode::BudgetExhausted));
                }
                for proposal in proposals.entries {
                    let mut visible = true;
                    for path in proposal.commit.affected_paths {
                        if !readable(permit, library, &wire::RelativePath::new(path.as_str())?)?
                            || !current_path(history, &path, &scope)?
                        {
                            visible = false;
                            break;
                        }
                    }
                    if visible {
                        report.pending_proposals += 1;
                        let age = now
                            .unix_timestamp()
                            .saturating_sub(proposal.commit.committer.seconds);
                        report.max_pending_proposal_age_seconds = report
                            .max_pending_proposal_age_seconds
                            .max(Some(age.max(0) as u64));
                    }
                }
                after = proposals.next;
                if after.is_none() {
                    break;
                }
            }
            serde_json::to_vec(&report)?
        }
    };
    bytes.push(b'\n');
    NotebookOutput {
        bytes,
        paths: view.pages.into_iter().map(|(path, _)| path).collect(),
        reference_paths: view.reference_paths,
        expires: None,
    }
    .deliver(job, history, &snapshot, permit, library, deliver)
    .map(drop)
}

/// Union the subject index in published path order, filtering rows before recording matches.
fn select<'a>(
    view: &'a PublishedProjection,
    subjects: impl Iterator<Item = &'a str>,
    include: impl Fn(&PageRow) -> bool,
) -> BTreeMap<usize, BTreeSet<&'a str>> {
    let mut matches = BTreeMap::<_, BTreeSet<_>>::new();
    for subject in subjects {
        if let Some(indices) = view.applies_to.get(subject) {
            for &index in indices {
                if include(&view.pages[index].1) {
                    matches.entry(index).or_default().insert(subject);
                }
            }
        }
    }
    matches
}

/// A revision-bound pointer survives even when its whole published body does not fit.
#[derive(Serialize)]
struct Guidance<'a> {
    page_id: &'a str,
    kind: &'static str,
    matched: BTreeSet<&'a str>,
    content_digest: &'a wire::Digest,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<&'a str>,
}

/// Identify an authored example without introducing a new stored page type.
fn exemplar(row: &PageRow) -> bool {
    row.facts.kind == "Lesson" && row.facts.tags.iter().any(|tag| tag == "exemplar")
}

/// Encode the complete authorized inventory and the fitting prefix of raw bodies.
/// Reject an empty scope or a page without a recoverable logical ID.
fn scoped(
    view: &PublishedProjection,
    library: &wire::Id,
    snapshot: &AcceptedSnapshot<'_, LocalHistoryPolicy>,
    input: &RuleScope,
) -> Result<Vec<u8>> {
    if input.paths.is_empty() || input.role.trim().is_empty() || input.work_type.trim().is_empty() {
        return Err(refused_error(wire::ErrorCode::InvalidRequest));
    }
    let role = format!("role:{}", input.role);
    let work_type = format!("type:{}", input.work_type);
    let paths: BTreeSet<_> = input.paths.iter().map(wire::RelativePath::as_str).collect();
    let subjects = view
        .applies_to
        .keys()
        .map(String::as_str)
        .filter(|&subject| {
            subject == "global"
                || subject == role
                || subject == work_type
                || subject.strip_prefix("path:").is_some_and(|path| {
                    let prefix = format!("{path}/");
                    paths.contains(path)
                        || paths
                            .range(prefix.as_str()..)
                            .next()
                            .is_some_and(|target| target.starts_with(&prefix))
                })
        });
    let matches = select(view, subjects, |row| {
        matches!(input.phase, Phase::Apply) || !exemplar(row)
    });
    let root = format!("{}/", snapshot.text_root());
    let mut remaining = Some(input.budget_bytes);
    let mut items = Vec::new();
    for (index, matched) in matches {
        let (path, row) = &view.pages[index];
        let page_id = path
            .strip_prefix(&root)
            .and_then(|id| id.strip_suffix(".md"))
            .ok_or_else(|| refused_error(wire::ErrorCode::Internal))?;
        let kind = if row.facts.is_rule {
            "rule"
        } else if exemplar(row) {
            "exemplar"
        } else {
            "lesson"
        };
        remaining = remaining.and_then(|bytes| bytes.checked_sub(row.content.len()));
        items.push(Guidance {
            page_id,
            kind,
            matched,
            content_digest: &row.digest,
            content: remaining.map(|_| row.content.as_str()),
        });
    }
    serde_json::to_vec(&serde_json::json!({
        "library_id": library, "notebook_revision": snapshot.revision().as_str(),
        "items": items, "complete": remaining.is_some()
    }))
    .map_err(Into::into)
}

/// Select the canonical page-ID prefix that fits in the compact UTF-8 JSON array.
/// Report every remaining matching ID even when the reporting envelope exceeds the array budget.
fn pack<'a>(
    view: &'a PublishedProjection,
    subjects: &[String],
    budget_bytes: usize,
) -> Result<Rules<'a>> {
    let ids = select(view, subjects.iter().map(String::as_str), |row| {
        row.facts.is_rule
    });
    let mut result = Rules {
        rules: Vec::new(),
        complete: true,
        omitted_rule_ids: Vec::new(),
    };
    let mut remaining = budget_bytes.saturating_sub(2);
    for index in ids.into_keys() {
        let (id, row) = &view.pages[index];
        if result.complete {
            let rule = Rule {
                id,
                content: &row.content,
            };
            let bytes = serde_json::to_vec(&rule)?.len() + usize::from(!result.rules.is_empty());
            if bytes <= remaining {
                remaining -= bytes;
                result.rules.push(rule);
                continue;
            }
        }
        result.complete = false;
        result.omitted_rule_ids.push(id);
    }
    Ok(result)
}

/// Count eligible Rules and reviews and unique unresolved local edges from eligible pages.
fn health(
    view: &PublishedProjection,
    history: &LocalHistory,
    permit: &Permit,
    library: &wire::Id,
    scope: &Scope<'_>,
    now: OffsetDateTime,
) -> Result<Health> {
    let mut result = Health {
        unresolved_conflicts: view.unresolved_conflicts,
        ..Health::default()
    };
    for (_, row) in &view.pages {
        result.unbacked_active_rules += usize::from(row.facts.is_rule && row.facts.unbacked);
        result.overdue_reviews += usize::from(row.facts.review_by.is_some_and(|due| now >= due));
    }
    for target in view
        .linked_from
        .keys()
        .chain(view.superseded_by.keys())
        .collect::<BTreeSet<_>>()
    {
        if view.paths.contains(target) {
            continue;
        }
        if let Ok(path) = wire::RelativePath::new(target.as_str())
            && (!readable(permit, library, &path)? || !current_path(history, target, scope)?)
        {
            continue;
        }
        let linked = view.linked_from.get(target).into_iter().flatten();
        let superseded = view.superseded_by.get(target).into_iter().flatten();
        result.broken_links += linked.chain(superseded).collect::<BTreeSet<_>>().len();
    }
    Ok(result)
}

/// Check a proposed or linked path's actual ancestry without exposing denials as missing targets.
fn current_path(history: &LocalHistory, path: &str, scope: &Scope<'_>) -> Result<bool> {
    match history.check_published_path(path, scope) {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.downcast_ref::<knowledge_storage::Error>(),
                Some(knowledge_storage::Error::Context | knowledge_storage::Error::Unsupported)
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}
