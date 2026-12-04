//! Validated read facts from published OKF pages and their pinned scope schema.

use super::*;
use percent_encoding::percent_decode_str;
use time::OffsetDateTime;

/// Read facts from one conforming, non-navigation page. Current admission belongs to the caller.
pub struct PublishedPage {
    /// Authored display title.
    pub title: String,
    /// Authored text description, when supplied.
    pub description: String,
    /// Authored tag values.
    pub tags: Vec<String>,
    /// Authored evidence references, whose local access must be rechecked by the reader.
    pub source_refs: Vec<String>,
    /// Logical page IDs of authored predecessors.
    pub supersedes: Vec<String>,
    /// Periodic audit date, which does not withdraw this page from retrieval.
    pub review_by: Option<OffsetDateTime>,
    /// Event that withdraws this version when the selected current schema marks it fired.
    pub valid_until_event: Option<String>,
    /// Targets of an active unresolved Observation, used before ranking any pages.
    pub conflict_subjects: Vec<String>,
    visible_sensitivity: bool,
    reviewed: bool,
    conflict: bool,
    revoked: bool,
    active: bool,
    stale: bool,
    stale_after: Option<OffsetDateTime>,
    fired: bool,
}

impl PublishedPage {
    /// Check the sensitivity, review and revocation gates that apply even to inactive pages.
    pub fn reference_visible(&self) -> bool {
        self.visible_sensitivity && self.reviewed && !self.conflict && !self.revoked
    }

    /// Evaluate governed visibility at one query instant, with an optional lifecycle inspection.
    /// Scope access, required reference access and holds from other pages are checked separately.
    pub fn eligible(&self, now: OffsetDateTime, include_inactive: bool) -> bool {
        self.reference_visible()
            && (include_inactive
                || (self.active
                    && !self.stale
                    && !self.fired
                    && self.stale_after.is_none_or(|expiry| now < expiry)))
    }
}

/// Validate and project existing published bytes without imposing opt-in authoring requirements.
/// An invalid or reserved page supplies no candidate or conflict directive.
pub fn inspect_published_page(
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    target_exists: impl FnMut(&str) -> bool,
) -> Option<PublishedPage> {
    let (report, fields) = inspect(
        library_id,
        path,
        content,
        schema,
        Check::Existing,
        target_exists,
    );
    if report.conformance != Conformance::ScopeSchemaValid {
        return None;
    }
    let fields = fields?;
    let get = |key| string(fields.get(key));
    let list = |key| {
        strings(fields.get(key))
            .unwrap_or_default()
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    let active = get("openkit_status") == Some("active");
    let conflict = get("conflict_status") == Some("unresolved")
        && matches!(get("type"), Some("Claim" | "Observation"));
    let conflict_subjects = if active && conflict && get("type") == Some("Observation") {
        list("subject_refs")
    } else {
        Vec::new()
    };
    Some(PublishedPage {
        title: get("title")?.to_owned(),
        description: get("description").unwrap_or_default().to_owned(),
        tags: list("tags"),
        source_refs: list("source_refs"),
        supersedes: list("supersedes"),
        review_by: get("review_by").and_then(timestamp_value),
        valid_until_event: get("valid_until_event").map(str::to_owned),
        conflict_subjects,
        visible_sensitivity: matches!(get("sensitivity"), Some("public" | "normal" | "internal")),
        reviewed: matches!(get("review_state"), Some("accepted" | "user-authored")),
        conflict,
        revoked: matches!(get("openkit_status"), Some("deleted" | "invalid")),
        active,
        stale: matches!(get("freshness"), Some("stale" | "expired")),
        stale_after: get("stale_after").and_then(timestamp_value),
        fired: report.fired_event == Some(true),
    })
}

/// Project a valid same-Workspace page reference to its canonical library-relative path.
/// The portable Workspace ID identifies the selected local library in standalone Omni.
pub fn local_page_reference(reference: &str, workspace: &str) -> Option<String> {
    if !references::openkit_reference(reference, true) {
        return None;
    }
    let path = reference.split('@').next()?;
    let path = path.strip_prefix("openkit:page/workspace/")?;
    let (scope, path) = path.split_once('/')?;
    if scope != workspace {
        return None;
    }
    let (_, path) = path.split_once('/')?;
    let decoded = percent_decode_str(path).decode_utf8().ok()?;
    Some(format!("pages/{decoded}.md"))
}
