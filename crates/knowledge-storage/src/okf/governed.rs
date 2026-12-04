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
    /// Targets of a draft or active unresolved Observation, used before ranking any pages.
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

    /// Whether this page's sensitivity permits disclosure in a native notebook query.
    pub fn visible_sensitivity(&self) -> bool {
        self.visible_sensitivity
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
    Some(PublishedPage {
        title: get("title")?.to_owned(),
        description: get("description").unwrap_or_default().to_owned(),
        tags: list("tags"),
        source_refs: list("source_refs"),
        supersedes: list("supersedes"),
        review_by: get("review_by").and_then(timestamp_value),
        valid_until_event: get("valid_until_event").map(str::to_owned),
        conflict_subjects: unresolved_subjects(&fields),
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

/// Read unresolved Observation targets from a well-formed concept, including draft directives.
/// Scope conformance governs retrieval of evidence. A parsed directive may still hold a subject.
pub fn observation_conflict_subjects(path: &str, content: &str) -> Vec<String> {
    if !is_page_path(path) || matches!(path.rsplit('/').next(), Some("index.md" | "log.md")) {
        return Vec::new();
    }
    split_document(content)
        .ok()
        .and_then(|(header, _)| yaml::mapping(header?).ok())
        .map_or_else(Vec::new, |fields| unresolved_subjects(&fields))
}

/// Select draft or active unresolved Observations and retain their authored subject URIs.
fn unresolved_subjects(fields: &Mapping) -> Vec<String> {
    if string(fields.get("type")) == Some("Observation")
        && string(fields.get("conflict_status")) == Some("unresolved")
        && matches!(
            string(fields.get("openkit_status")),
            Some("draft" | "active")
        )
    {
        return strings(fields.get("subject_refs"))
            .unwrap_or_default()
            .into_iter()
            .map(str::to_owned)
            .collect();
    }
    Vec::new()
}

/// Local page identity and optional exact byte constraint in an OpenKit reference.
pub struct PageReference<'a> {
    /// Canonical library-relative page path.
    pub path: String,
    /// Lowercase SHA-256 hex when the author pinned the target bytes.
    pub pin: Option<&'a str>,
}

impl PageReference<'_> {
    /// Compare the optional pin with the target's observed lowercase SHA-256.
    pub fn matches_digest(&self, digest: &str) -> bool {
        self.pin.is_none_or(|pin| pin == digest)
    }
}

/// Parse a canonical same-Workspace page reference and retain its optional exact-byte pin.
/// The portable Workspace ID identifies the selected local notebook in standalone Omni.
pub fn page_reference<'a>(reference: &'a str, workspace: &str) -> Option<PageReference<'a>> {
    if !references::openkit_reference(reference, true) {
        return None;
    }
    let (path, pin) = references::split_pin(reference)?;
    let path = path.strip_prefix("openkit:page/workspace/")?;
    let (scope, path) = path.split_once('/')?;
    if scope != workspace {
        return None;
    }
    let (_, path) = path.split_once('/')?;
    let decoded = percent_decode_str(path).decode_utf8().ok()?;
    Some(PageReference {
        path: format!("pages/{decoded}.md"),
        pin,
    })
}

/// Project a valid same-Workspace page reference to its canonical library-relative path.
/// Callers resolving the reference's evidence must instead retain the pin through `page_reference`.
pub fn local_page_reference(reference: &str, workspace: &str) -> Option<String> {
    page_reference(reference, workspace).map(|target| target.path)
}

/// Local registration facts read from a visible Source pointer.
/// The identity comes from the admitted pointer filename, and access comes from the runtime.
pub struct LocalSourcePointer {
    /// Library-relative location of the original in the default raw namespace.
    pub path: String,
    /// Recorded source digest when the pointer carries verified SHA-256.
    pub digest: Option<String>,
}

/// Parse a local pointer's bounded Markdown frontmatter for reference resolution.
/// Unavailable and non-default mount pointers do not resolve to local raw originals.
pub fn local_source_pointer(content: &str) -> Option<LocalSourcePointer> {
    let (header, _) = split_document(content).ok()?;
    let fields = yaml::mapping(header?).ok()?;
    if fields.get("mount_id").is_some_and(|value| !value.is_null())
        || fields
            .get("availability")
            .is_some_and(|value| value.as_str() != Some("available"))
    {
        return None;
    }
    let path = string(fields.get("path"))?.strip_prefix("raw/")?;
    if !references::page_id(path) {
        return None;
    }
    let digest = string(fields.get("digest"))
        .filter(|_| {
            fields
                .get("digest_state")
                .is_none_or(|state| state.as_str() == Some("verified"))
        })
        .map(|digest| digest.strip_prefix("sha256:").unwrap_or(digest))
        .filter(|digest| references::digest_hex(digest))
        .map(str::to_owned);
    Some(LocalSourcePointer {
        path: format!("raw/{path}"),
        digest,
    })
}
