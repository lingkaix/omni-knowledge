//! Validated read facts from published OKF 0.2 and OKF 0.3 pages and their pinned scope schema.

use super::*;
use percent_encoding::percent_decode_str;
use time::OffsetDateTime;

/// Parsed OKF 0.3 `generated: { by, at }` provenance metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generated {
    /// Opaque actor identifier that last made a meaningful change to the page.
    pub by: String,
    /// Instant of the last meaningful change.
    pub at: OffsetDateTime,
}

/// Advisory trust tier computed from current OKF 0.3 `verified` events per section 5.3.
/// Trust tiers are descriptive signals only and never grant retrieval or write authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrustTier {
    /// No current verification event (`verified[].at >= generated.at`).
    Unverified,
    /// At least one current verification event from non-`human:` actors only.
    MachineConfirmed,
    /// At least one current verification event from a `human:` actor.
    HumanReviewed,
}

/// Read facts from one conforming, non-navigation page. Current admission belongs to the caller.
pub struct PublishedPage {
    /// Validated concept type.
    pub kind: String,
    /// Authored display title.
    pub title: String,
    /// Exact or projected governed lifecycle value (`draft`, `active`, `archived`, `superseded`, ...).
    pub openkit_status: String,
    /// Derived or authored standard OKF lifecycle display value (`draft`, `stable`, `deprecated`).
    pub status: String,
    /// Exact review provenance value.
    pub review_state: String,
    /// Exact disclosure sensitivity value.
    pub sensitivity: String,
    /// Exact authored freshness value.
    pub freshness: String,
    /// Optional event key whose firing withdraws the page.
    pub valid_until_event: Option<String>,
    /// Authored text description, when supplied.
    pub description: String,
    /// Authored tag values.
    pub tags: Vec<String>,
    /// Authored evidence references, whose local access must be rechecked by the reader.
    pub source_refs: Vec<String>,
    /// Targets of a draft or active unresolved Observation, used before ranking any pages.
    pub conflict_subjects: Vec<String>,
    /// Whether the validated type is Rule.
    pub is_rule: bool,
    /// Authored task subject identifiers.
    pub applies_to: Vec<String>,
    /// Authored predecessor page IDs.
    pub supersedes: Vec<String>,
    /// Authored OKF 0.3 successor path or URI when `status: deprecated`.
    pub superseded_by: Option<String>,
    /// Parsed OKF 0.3 `generated` attribution when present and valid.
    pub generated: Option<Generated>,
    /// Advisory trust tier computed from current `verified` events (`verified.at >= generated.at`).
    pub trust_tier: TrustTier,
    /// Bundle-relative Markdown page links normalized by the OKF validator.
    pub local_links: BTreeSet<String>,
    /// True when the author explicitly records the absence of an enforcing check.
    pub unbacked: bool,
    /// Optional review due date, which does not affect eligibility.
    pub review_by: Option<OffsetDateTime>,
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
    /// Whether this page's sensitivity permits disclosure in a native notebook query.
    pub fn visible_sensitivity(&self) -> bool {
        self.visible_sensitivity
    }

    /// Exact optional calendar withdrawal instant.
    pub fn stale_after_time(&self) -> Option<OffsetDateTime> {
        self.stale_after
    }

    /// Whether the optional calendar deadline has passed at `now`; absent evidence stays absent.
    pub fn stale_after_expired(&self, now: OffsetDateTime) -> Option<bool> {
        self.stale_after.map(|expiry| now >= expiry)
    }

    /// Whether the selected scope schema records this page's event as fired.
    pub fn fired_event(&self) -> bool {
        self.fired
    }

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
            && !self.revoked
            && (include_inactive
                || (self.active
                    && !self.stale
                    && !self.fired
                    && self.stale_after.is_none_or(|expiry| now < expiry)))
    }
}

/// Evaluate front-matter validity and lifecycle for local ripgrep over a retained OKF 0.2 library.
/// Plain Markdown remains searchable. OpenKit concepts must conform to their local profile.
pub fn local_rg_page_current(
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    now: OffsetDateTime,
    target_exists: impl FnMut(&str) -> bool,
) -> bool {
    local_rg_page_current_with_convention(
        Convention::V0_2,
        library_id,
        path,
        content,
        schema,
        now,
        target_exists,
    )
}

/// Evaluate front-matter validity and lifecycle for local ripgrep under an explicit convention.
pub fn local_rg_page_current_with_convention(
    convention: Convention,
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    now: OffsetDateTime,
    target_exists: impl FnMut(&str) -> bool,
) -> bool {
    if !content.starts_with("---\n") {
        return !content.starts_with("---\r\n");
    }
    let (report, fields, _) = inspect(
        convention,
        library_id,
        path,
        content,
        schema,
        Check::Existing,
        target_exists,
    );
    let Some(fields) = fields else {
        return report.conformance == Conformance::Reserved;
    };
    let get = |key: &str| string(fields.get(key));
    let non_current = |value| {
        matches!(
            value,
            Some(
                "archived"
                    | "deleted"
                    | "deprecated"
                    | "expired"
                    | "invalid"
                    | "stale"
                    | "superseded"
                    | "withdrawn"
            )
        )
    };
    match convention {
        Convention::V0_2 => {
            let governed = fields.contains_key("openkit_status")
                || get("schema_version") == Some(SCHEMA_VERSION_V1);
            if governed && report.conformance == Conformance::Invalid {
                return false;
            }
            !["openkit_status", "status", "freshness"]
                .iter()
                .any(|key| non_current(get(key)))
                && report.fired_event != Some(true)
                && get("stale_after")
                    .and_then(timestamp_value)
                    .is_none_or(|expiry| now < expiry)
        }
        Convention::V0_3 => {
            if report.conformance == Conformance::Invalid {
                return false;
            }
            let status_non_current = get("status").is_some_and(|s| s != "stable" && s != "draft");
            let stale_after_expired = fields.get("stale_after").is_some_and(|value| {
                !is_absent(Some(value))
                    && value
                        .as_str()
                        .and_then(okf_timestamp_value)
                        .is_none_or(|expiry| now >= expiry)
            });
            !status_non_current
                && !non_current(get(K_FRESHNESS))
                && report.fired_event != Some(true)
                && !stale_after_expired
        }
    }
}

/// Validate and project existing OKF 0.2 published bytes without imposing opt-in authoring rules.
/// An invalid or reserved page supplies no candidate or conflict directive.
pub fn inspect_published_page(
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    target_exists: impl FnMut(&str) -> bool,
) -> Option<PublishedPage> {
    inspect_published_page_with_convention(
        Convention::V0_2,
        library_id,
        path,
        content,
        schema,
        target_exists,
    )
}

/// Validate and project existing published bytes under an explicit OKF bundle convention.
pub fn inspect_published_page_with_convention(
    convention: Convention,
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    target_exists: impl FnMut(&str) -> bool,
) -> Option<PublishedPage> {
    let (report, fields, mut local_links) = inspect(
        convention,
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
    local_links.retain(|target| target.ends_with(".md"));
    let generated = parse_generated(&fields);
    let trust_tier = compute_trust_tier(&fields, generated.as_ref());
    match convention {
        Convention::V0_2 => {
            let openkit_status = get("openkit_status")?.to_owned();
            let active = openkit_status == "active";
            let conflict = get("conflict_status") == Some("unresolved")
                && matches!(get("type"), Some("Claim" | "Observation"));
            Some(PublishedPage {
                kind: get("type")?.to_owned(),
                title: get("title")?.to_owned(),
                openkit_status: openkit_status.clone(),
                status: get("status").unwrap_or("stable").to_owned(),
                review_state: get("review_state")?.to_owned(),
                sensitivity: get("sensitivity")?.to_owned(),
                freshness: get("freshness")?.to_owned(),
                valid_until_event: get("valid_until_event").map(str::to_owned),
                description: get("description").unwrap_or_default().to_owned(),
                tags: list("tags"),
                source_refs: list("source_refs"),
                conflict_subjects: unresolved_subjects(Convention::V0_2, &fields),
                is_rule: get("type") == Some("Rule"),
                applies_to: list("applies_to"),
                supersedes: list("supersedes"),
                superseded_by: None,
                generated,
                trust_tier,
                local_links,
                unbacked: strings(fields.get("enforced_by"))
                    .is_some_and(|values| values == ["none"]),
                review_by: get("review_by").and_then(timestamp_value),
                visible_sensitivity: matches!(
                    get("sensitivity"),
                    Some("public" | "normal" | "internal")
                ),
                reviewed: matches!(get("review_state"), Some("accepted" | "user-authored")),
                conflict,
                revoked: matches!(get("openkit_status"), Some("deleted" | "invalid")),
                active,
                stale: matches!(get("freshness"), Some("stale" | "expired")),
                stale_after: get("stale_after").and_then(timestamp_value),
                fired: report.fired_event == Some(true),
            })
        }
        Convention::V0_3 => {
            let status = get("status")?.to_owned();
            let superseded_by = get("superseded_by").map(str::to_owned);
            let openkit_status = match status.as_str() {
                "draft" => "draft",
                "stable" => "active",
                "deprecated" if superseded_by.is_some() => "superseded",
                "deprecated" => "archived",
                _ => return None,
            }
            .to_owned();
            let active = openkit_status == "active";
            let conflict = get(K_CONFLICT_STATUS) == Some("unresolved")
                && matches!(get("type"), Some("Claim" | "Observation"));
            let tags = match fields.get("tags") {
                Some(Value::String(_)) => string(fields.get("tags"))
                    .map(|tag| vec![tag.to_owned()])
                    .unwrap_or_default(),
                _ => list("tags"),
            };
            let source_refs = fields
                .get("sources")
                .and_then(mapping_list)
                .map(|entries| {
                    entries
                        .into_iter()
                        .filter_map(|entry| string(entry.get("resource")).map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            Some(PublishedPage {
                kind: get("type")?.to_owned(),
                title: get("title")?.to_owned(),
                openkit_status,
                status,
                review_state: get(K_REVIEW_STATE)?.to_owned(),
                sensitivity: get(K_SENSITIVITY)?.to_owned(),
                freshness: get(K_FRESHNESS)?.to_owned(),
                valid_until_event: get("valid_until_event").map(str::to_owned),
                description: get("description").unwrap_or_default().to_owned(),
                tags,
                source_refs,
                conflict_subjects: unresolved_subjects(Convention::V0_3, &fields),
                is_rule: get("type") == Some("Rule"),
                applies_to: list(K_APPLIES_TO),
                supersedes: list("supersedes"),
                superseded_by,
                generated,
                trust_tier,
                local_links,
                unbacked: strings(fields.get("enforced_by"))
                    .is_some_and(|values| values == ["none"]),
                review_by: get("review_by").and_then(timestamp_value),
                visible_sensitivity: matches!(
                    get(K_SENSITIVITY),
                    Some("public" | "normal" | "internal")
                ),
                reviewed: matches!(get(K_REVIEW_STATE), Some("accepted" | "user-authored")),
                conflict,
                revoked: false,
                active,
                stale: get(K_FRESHNESS) == Some("stale"),
                stale_after: get("stale_after").and_then(okf_timestamp_value),
                fired: report.fired_event == Some(true),
            })
        }
    }
}

/// Extract valid OKF 0.3 `generated: { by, at }` provenance metadata when present.
fn parse_generated(fields: &Mapping) -> Option<Generated> {
    let mapping = fields.get("generated")?.as_mapping()?;
    let by = string(mapping.get("by"))?.to_owned();
    let at = mapping.get("at")?.as_str().and_then(okf_timestamp_value)?;
    Some(Generated { by, at })
}

/// Compute the OKF 0.3 section 5.3 advisory trust tier from current `verified` events.
/// An event is current when `event.at >= generated.at` (or when `generated` is absent).
/// Older verification events remain in frontmatter as history without raising the trust tier.
fn compute_trust_tier(fields: &Mapping, generated: Option<&Generated>) -> TrustTier {
    let Some(verified) = fields.get("verified") else {
        return TrustTier::Unverified;
    };
    let Some(entries) = mapping_list(verified) else {
        return TrustTier::Unverified;
    };
    let mut tier = TrustTier::Unverified;
    for entry in entries {
        let Some(by) = string(entry.get("by")) else {
            continue;
        };
        let Some(at) = entry
            .get("at")
            .and_then(Value::as_str)
            .and_then(okf_timestamp_value)
        else {
            continue;
        };
        if generated.is_some_and(|g| at < g.at) {
            continue;
        }
        if by.trim().to_ascii_lowercase().starts_with("human:") {
            return TrustTier::HumanReviewed;
        }
        tier = TrustTier::MachineConfirmed;
    }
    tier
}

/// Map a validated OKF page ID to its Markdown path under the manifest's text root.
pub fn page_id_path(text_root: &str, id: &str) -> String {
    format!("{text_root}/{id}.md")
}

/// Read unresolved OKF 0.2 Observation targets from a well-formed concept, including drafts.
/// Scope conformance governs retrieval of evidence. A parsed directive may still hold a subject.
pub fn observation_conflict_subjects(path: &str, content: &str) -> Vec<String> {
    observation_conflict_subjects_with_convention(Convention::V0_2, path, content)
}

/// Read unresolved Observation targets under an explicit OKF bundle convention, including drafts.
/// Scope conformance governs retrieval of evidence. A parsed directive may still hold a subject.
pub fn observation_conflict_subjects_with_convention(
    convention: Convention,
    path: &str,
    content: &str,
) -> Vec<String> {
    if !is_page_path(path) || matches!(path.rsplit('/').next(), Some("index.md" | "log.md")) {
        return Vec::new();
    }
    split_document(content)
        .ok()
        .and_then(|(header, _)| yaml::mapping(header?, convention).ok())
        .map_or_else(Vec::new, |fields| unresolved_subjects(convention, &fields))
}

/// Select draft or active unresolved Observations under `convention` and retain subject URIs.
fn unresolved_subjects(convention: Convention, fields: &Mapping) -> Vec<String> {
    if string(fields.get("type")) != Some("Observation") {
        return Vec::new();
    }
    match convention {
        Convention::V0_2 => {
            if string(fields.get("conflict_status")) == Some("unresolved")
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
        }
        Convention::V0_3 => {
            if string(fields.get(K_CONFLICT_STATUS)) == Some("unresolved")
                && matches!(string(fields.get("status")), Some("draft" | "stable"))
            {
                return strings(fields.get(K_SUBJECT_REFS))
                    .unwrap_or_default()
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
            }
        }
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
    page_reference_in_root(reference, workspace, "pages")
}

/// Resolve a same-Workspace page reference and its pin under the selected manifest text root.
pub fn page_reference_in_root<'a>(
    reference: &'a str,
    workspace: &str,
    text_root: &str,
) -> Option<PageReference<'a>> {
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
        path: page_id_path(text_root, &decoded),
        pin,
    })
}

/// Project a valid same-Workspace page reference to its canonical library-relative path.
/// Callers resolving the reference's evidence must instead retain the pin through `page_reference`.
pub fn local_page_reference(reference: &str, workspace: &str) -> Option<String> {
    page_reference(reference, workspace).map(|target| target.path)
}

/// Project a valid same-Workspace page reference under the selected manifest text root.
/// Callers resolving evidence must retain the pin through `page_reference_in_root`.
pub fn local_page_reference_in_root(
    reference: &str,
    workspace: &str,
    text_root: &str,
) -> Option<String> {
    page_reference_in_root(reference, workspace, text_root).map(|target| target.path)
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
    let fields = yaml::mapping(header?, Convention::V0_2).ok()?;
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
