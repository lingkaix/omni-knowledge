//! Governed rule delivery and maintenance aggregates over one accepted corpus refresh.

use super::*;
use serde::Serialize;
use std::io::Write;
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
    /// Return the four groups of maintenance counters.
    Health,
    /// Rebuild the disposable published projection during an explicit index refresh.
    Refresh,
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
    output: &mut impl Write,
) -> Result<()> {
    let mut job = PublishedJob::start(request, library)?;
    run(kb, &permit, library, operation, &job, output).inspect_err(collect_history_error)?;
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
    output: &mut impl Write,
) -> Result<()> {
    let scope = job.scope();
    let refresh = matches!(operation, GovernedOperation::Refresh);
    let Some(history) = LocalHistory::open(kb, &job.claim).map_err(|error| {
        if refresh {
            error
        } else {
            super::governed_query::classify_history_open_error(error)
        }
    })?
    else {
        if refresh {
            return Ok(());
        }
        return Err(refused_error(wire::ErrorCode::Offline));
    };
    let history = &history;
    let Some(snapshot) = history.accepted_snapshot(&scope).map_err(|error| {
        if refresh {
            error
        } else {
            super::governed_query::classify_history_snapshot_error(error)
        }
    })?
    else {
        if refresh {
            return Ok(());
        }
        return Err(super::source::refused_error_with_message(
            wire::ErrorCode::NotFound,
            "no published History revision is available yet; publish a proposal first",
        ));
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
    let payload = match operation {
        GovernedOperation::Refresh => return Ok(()),
        GovernedOperation::Rules {
            subjects,
            budget_bytes,
        } => serde_json::to_vec(&pack(&view, subjects, budget_bytes)?)?,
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
    history.check_published_path(okf::SCHEMA_PATH, &scope)?;
    for path in &view.reference_paths {
        history.check_published_path(path, &scope)?;
    }
    for (path, _) in &view.pages {
        history.check_published_path(path, &scope)?;
    }
    for chunk in payload
        .chunks(16 * 1024)
        .chain(std::iter::once(b"\n".as_slice()))
    {
        permit.check().map_err(refused_error)?;
        snapshot.check()?;
        output.write_all(chunk)?;
    }
    snapshot.check()?;
    permit.check().map_err(refused_error)?;
    output.flush()?;
    Ok(())
}

/// Select the canonical page-ID prefix that fits in the compact UTF-8 JSON array.
/// Report every remaining matching ID even when the reporting envelope exceeds the array budget.
fn pack<'a>(
    view: &'a PublishedProjection,
    subjects: &[String],
    budget_bytes: usize,
) -> Result<Rules<'a>> {
    let ids: BTreeSet<_> = subjects
        .iter()
        .filter_map(|subject| view.applies_to.get(subject))
        .flatten()
        .collect();
    let mut result = Rules {
        rules: Vec::new(),
        complete: true,
        omitted_rule_ids: Vec::new(),
    };
    let mut remaining = budget_bytes.saturating_sub(2);
    for &index in ids {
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
