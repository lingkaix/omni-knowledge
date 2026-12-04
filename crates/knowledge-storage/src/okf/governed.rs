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
    /// Targets of an active unresolved Observation, used before ranking any pages.
    pub conflict_subjects: Vec<String>,
    /// Whether the validated type is Rule.
    pub is_rule: bool,
    /// Authored task subject identifiers.
    pub applies_to: Vec<String>,
    /// Authored predecessor page IDs.
    pub supersedes: Vec<String>,
    /// Bundle-relative Markdown page links normalized by the OKF validator.
    pub local_links: BTreeSet<String>,
    /// True when the author explicitly records the absence of an enforcing check.
    pub unbacked: bool,
    /// Optional review due date, which does not affect eligibility.
    pub review_by: Option<OffsetDateTime>,
    visible_sensitivity: bool,
    reviewed: bool,
    conflict: bool,
    active: bool,
    stale: bool,
    stale_after: Option<OffsetDateTime>,
    fired: bool,
}

impl PublishedPage {
    /// Evaluate governed visibility at one query instant, with an optional lifecycle inspection.
    /// Scope access, required reference access and holds from other pages are checked separately.
    pub fn eligible(&self, now: OffsetDateTime, include_inactive: bool) -> bool {
        !self.conflict && self.within_lifecycle(now, include_inactive)
    }

    /// Report an unresolved conflict that otherwise passes current active lifecycle checks.
    pub fn unresolved_conflict(&self, now: OffsetDateTime) -> bool {
        self.conflict && self.within_lifecycle(now, false)
    }

    /// Check lifecycle and disclosure restrictions independent of a page's own conflict status.
    fn within_lifecycle(&self, now: OffsetDateTime, include_inactive: bool) -> bool {
        self.visible_sensitivity
            && self.reviewed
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
    let (report, fields, mut local_links) = inspect(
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
    local_links.retain(|target| target.ends_with(".md"));
    Some(PublishedPage {
        title: get("title")?.to_owned(),
        description: get("description").unwrap_or_default().to_owned(),
        tags: list("tags"),
        source_refs: list("source_refs"),
        conflict_subjects,
        is_rule: get("type") == Some("Rule"),
        applies_to: list("applies_to"),
        supersedes: list("supersedes"),
        local_links,
        unbacked: strings(fields.get("enforced_by")).is_some_and(|values| values == ["none"]),
        review_by: get("review_by").and_then(timestamp_value),
        visible_sensitivity: matches!(get("sensitivity"), Some("public" | "normal" | "internal")),
        reviewed: matches!(get("review_state"), Some("accepted" | "user-authored")),
        conflict,
        active,
        stale: matches!(get("freshness"), Some("stale" | "expired")),
        stale_after: get("stale_after").and_then(timestamp_value),
        fired: report.fired_event == Some(true),
    })
}

/// Map a validated OKF page ID to its Markdown path under the manifest's text root.
pub fn page_id_path(text_root: &str, id: &str) -> String {
    format!("{text_root}/{id}.md")
}

/// Project a valid same-Workspace page reference under the default pages root.
pub fn local_page_reference(reference: &str, workspace: &str) -> Option<String> {
    local_page_reference_in_root(reference, workspace, "pages")
}

/// Resolve a same-Workspace page reference under the selected manifest text root.
pub fn local_page_reference_in_root(
    reference: &str,
    workspace: &str,
    text_root: &str,
) -> Option<String> {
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
    Some(page_id_path(text_root, &decoded))
}
