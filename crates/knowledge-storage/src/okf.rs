//! Read-only conformance checks for Omni's OpenKit OKF 0.2 and OKF 0.3 bundles.

mod attribution;
mod governed;
mod references;
pub use attribution::{
    Actor, AttributedPage, AttributionError, AutomaticMark, ReviewState, UNSAFE_ATTRIBUTION,
    assert_no_agent_human_verified_change, extract_generated_at, prepare_page_attribution,
};
pub use governed::{
    Generated, PageReference, PublishedPage, TrustTier, inspect_published_page,
    inspect_published_page_with_convention, local_page_reference, local_page_reference_in_root,
    local_rg_page_current, local_rg_page_current_with_convention, observation_conflict_subjects,
    observation_conflict_subjects_with_convention, page_id_path, page_reference,
    page_reference_in_root,
};
pub use references::{registered_source_reference, resolve_bundle_page_path};
mod schema;
mod yaml;

use serde::Serialize;
use serde_yaml::{Mapping, Value};
use std::{collections::BTreeSet, sync::LazyLock};
use uuid::Uuid;

use self::schema::ScopeSchema;

/// Maximum encoded frontmatter or scope schema size.
pub const MAX_YAML_BYTES: usize = 64 * 1024;
/// Scope schema path relative to the library root.
pub const SCHEMA_PATH: &str = "schema/scope-schema.yaml";

/// Retained OKF 0.2 OpenKit profile identifier.
const PROFILE_V1: &str = "openkit-knowledge-profile-v1";
/// Shared OKF 0.3 OpenKit profile identifier.
const PROFILE_V2: &str = "openkit-knowledge-profile-v2";
/// Retained OKF 0.2 scope schema identifier.
const SCHEMA_VERSION_V1: &str = "openkit-scope-knowledge-schema-v1";
/// Shared OKF 0.3 scope schema identifier.
const SCHEMA_VERSION_V2: &str = "openkit-scope-knowledge-schema-v2";

/// Required scoped-notebook feature identifiers shared across profile v1 and v2.
const FEATURES: [&str; 2] = [
    "openkit.knowledge-owner-scope.v1",
    "openkit.knowledge-git-notebook.v1",
];

/// OpenKit profile v2 extension keys matching OpenKit's `OKF_PROFILE_KEYS`.
const K_SCHEMA_VERSION: &str = "x-openkit-schema-version";
const K_SCOPE: &str = "x-openkit-scope";
const K_REQUIRED_FEATURES: &str = "x-openkit-required-features";
const K_SENSITIVITY: &str = "x-openkit-sensitivity";
const K_REVIEW_STATE: &str = "x-openkit-review-state";
const K_FRESHNESS: &str = "x-openkit-freshness";
const K_APPLIES_TO: &str = "x-openkit-applies-to";
const K_BASIS: &str = "x-openkit-basis";
const K_LAST_CHECKED_AT: &str = "x-openkit-last-checked-at";
const K_CONFIDENCE: &str = "x-openkit-confidence";
const K_CONFLICT_STATUS: &str = "x-openkit-conflict-status";
const K_SUBJECT_REFS: &str = "x-openkit-subject-refs";

const STATUS_V1: &[&str] = &[
    "draft",
    "active",
    "archived",
    "superseded",
    "invalid",
    "deleted",
];
const STATUS_V2: &[&str] = &["draft", "stable", "deprecated"];
const REVIEW_V1: &[&str] = &[
    "unreviewed",
    "user-authored",
    "delegated",
    "accepted",
    "rejected",
    "deferred",
    "needs-review",
];
const REVIEW_V2: &[&str] = &["user-authored", "delegated", "accepted"];
const SENSITIVITY: &[&str] = &["public", "normal", "internal", "confidential", "restricted"];
const FRESHNESS_V1: &[&str] = &[
    "evergreen",
    "time-bound",
    "stale",
    "expired",
    "unknown",
    "current",
];
const FRESHNESS_V2: &[&str] = &["evergreen", "stale", "unknown"];
const TYPES: &[&str] = &[
    "Entity",
    "Rule",
    "Decision",
    "Observation",
    "SourceSummary",
    "Claim",
    "Effect",
    "Objective",
    "Topic",
    "KnowledgePage",
    "Lesson",
    "Proposal",
    "Index",
    "Log",
];

/// Supported OKF bundle and OpenKit profile convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Convention {
    /// Retained OKF 0.2 bundle using `openkit-knowledge-profile-v1` and scope schema v1.
    V0_2,
    /// Shared OKF 0.3 bundle using `openkit-knowledge-profile-v2` and scope schema v2.
    V0_3,
}

/// A portable Workspace identifier derived from the native library UUID.
/// It identifies the library in page metadata and carries no permission.
pub fn workspace_id(library_id: Uuid) -> String {
    const NAMESPACE: Uuid = Uuid::from_u128(0x41710f31_94f8_5e51_9589_1744ce75680d);
    let name = format!("omni:library:{library_id}");
    format!("ws_{}", Uuid::new_v5(&NAMESPACE, name.as_bytes()))
}

/// Selects whether the project schema's new-authoring rules also apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Check {
    /// Validate an existing page using the portable profile and scope schema.
    Existing,
    /// Also apply per-type requirements declared in the local project schema.
    Authoring,
}

/// A bounded, machine-readable diagnostic without authored values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    /// Stable code identifying the failed check.
    pub code: &'static str,
    /// Known field involved in the check, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<&'static str>,
}

/// Outcome of inspecting a page's exact bytes.
#[derive(Debug, Serialize)]
pub struct Report {
    /// Expected portable Workspace identifier.
    pub workspace_id: String,
    /// Page or reserved-document conformance.
    pub conformance: Conformance,
    /// Validation failures.
    pub errors: Vec<Diagnostic>,
    /// Observations that leave the document valid.
    pub warnings: Vec<Diagnostic>,
    /// True when the page's event key is recorded as fired in the local schema.
    /// Omitted when there is no such evidence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fired_event: Option<bool>,
}

/// Distinguishes governed concepts from reserved navigation and failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Conformance {
    /// The concept meets the OpenKit profile and selected schema.
    ScopeSchemaValid,
    /// A valid OKF directory index or update log.
    Reserved,
    /// One or more checks failed.
    Invalid,
}

impl Report {
    /// Makes one typed input failure without exposing the contents of the input.
    pub fn rejected(library_id: Uuid, error: Diagnostic) -> Self {
        let mut report = Self::new(library_id);
        report.errors.push(error);
        report
    }

    /// Starts a report without any claims about conformance.
    fn new(library_id: Uuid) -> Self {
        Self {
            workspace_id: workspace_id(library_id),
            conformance: Conformance::Invalid,
            errors: Vec::new(),
            warnings: Vec::new(),
            fired_event: None,
        }
    }

    /// Records a validation failure once.
    fn error(&mut self, code: &'static str, field: &'static str) {
        add_diagnostic(&mut self.errors, code, Some(field));
    }
}

/// Adds each diagnostic once, regardless of the number of repeated bad values.
fn add_diagnostic(
    diagnostics: &mut Vec<Diagnostic>,
    code: &'static str,
    field: Option<&'static str>,
) {
    let item = Diagnostic { code, field };
    if !diagnostics.contains(&item) {
        diagnostics.push(item);
    }
}

/// Checks one exact Markdown candidate in a retained OKF 0.2 bundle rooted at `pages/` or `wiki/`.
/// The path is bundle-relative and the callback checks owned target presence by canonical
/// bundle-relative path. It must not follow symlinks or access another library.
pub fn validate(
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    check: Check,
    target_exists: impl FnMut(&str) -> bool,
) -> Report {
    validate_with_convention(
        Convention::V0_2,
        library_id,
        path,
        content,
        schema,
        check,
        target_exists,
    )
}

/// Checks one exact Markdown candidate under an explicitly selected OKF bundle convention.
/// The path is bundle-relative and the callback checks owned target presence by canonical
/// bundle-relative path. It must not follow symlinks or access another library.
pub fn validate_with_convention(
    convention: Convention,
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    check: Check,
    target_exists: impl FnMut(&str) -> bool,
) -> Report {
    inspect(
        convention,
        library_id,
        path,
        content,
        schema,
        check,
        target_exists,
    )
    .0
}

/// Interpret a document once for both authoring reports and the governed read projection.
fn inspect(
    convention: Convention,
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    check: Check,
    mut target_exists: impl FnMut(&str) -> bool,
) -> (Report, Option<Mapping>, BTreeSet<String>) {
    let mut report = Report::new(library_id);
    if !is_page_path(path) {
        report.error("okf.invalid_path", "path");
        return (report, None, BTreeSet::new());
    }
    let Ok((frontmatter, body)) = split_document(content).inspect_err(|code| {
        report.error(code, "frontmatter");
    }) else {
        return (report, None, BTreeSet::new());
    };
    let filename = path.rsplit('/').next().unwrap_or_default();
    let Ok(fields) = frontmatter
        .map(|source| yaml::mapping(source, convention))
        .transpose()
        .inspect_err(|code| report.error(code, "frontmatter"))
    else {
        return (report, None, BTreeSet::new());
    };
    if matches!(filename, "index.md" | "log.md") {
        validate_reserved(
            convention,
            path,
            filename,
            fields.as_ref(),
            body,
            &mut report,
        );
        let links = references::links(
            convention,
            path,
            body,
            None,
            None,
            &mut target_exists,
            &mut report,
        );
        if report.errors.is_empty() {
            report.conformance = Conformance::Reserved;
        }
        return (report, None, links);
    }
    let Some(fields) = fields else {
        report.error("okf.missing_frontmatter", "frontmatter");
        return (report, None, BTreeSet::new());
    };
    match convention {
        Convention::V0_2 => validate_profile_v1(&fields, &mut report),
        Convention::V0_3 => validate_profile_v2(&fields, &mut report),
    }
    if let Some(schema) = ScopeSchema::load(convention, schema, &mut report) {
        schema.validate(&fields, check, &mut report);
    }
    let superseded_by = (convention == Convention::V0_3)
        .then(|| string(fields.get("superseded_by")))
        .flatten();
    let links = references::links(
        convention,
        path,
        body,
        fields.get("sources"),
        superseded_by,
        &mut target_exists,
        &mut report,
    );
    if report.errors.is_empty() {
        report.conformance = Conformance::ScopeSchemaValid;
    }
    (report, Some(fields), links)
}

/// Check the exact bytes of a retained OKF 0.2 scope schema with the same rules used for pages.
pub fn validate_scope_schema(library_id: Uuid, schema: &str) -> Report {
    validate_scope_schema_with_convention(Convention::V0_2, library_id, schema)
}

/// Check the exact bytes of a proposed scope schema under an explicit OKF bundle convention.
pub fn validate_scope_schema_with_convention(
    convention: Convention,
    library_id: Uuid,
    schema: &str,
) -> Report {
    let mut report = Report::new(library_id);
    if ScopeSchema::load(convention, Some(schema), &mut report).is_some()
        && report.errors.is_empty()
    {
        report.conformance = Conformance::ScopeSchemaValid;
    }
    report
}

/// Reports whether a valid explicit OKF 0.2 scope schema admits the three BWM concept types.
pub fn schema_allows_bwm(schema: &str) -> bool {
    schema_allows_bwm_with_convention(Convention::V0_2, schema)
}

/// Reports whether a valid explicit scope schema under `convention` admits the three BWM types.
pub fn schema_allows_bwm_with_convention(convention: Convention, schema: &str) -> bool {
    let mut report = Report::new(Uuid::nil());
    ScopeSchema::load(convention, Some(schema), &mut report)
        .is_some_and(|schema| schema.allows_bwm())
}

/// Checks the canonical Markdown path shape without accessing the library.
pub fn is_page_path(path: &str) -> bool {
    path.ends_with(".md")
        && !path.contains(['\\', '\0'])
        && path
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".." | ".git" | ".omni"))
}

/// Return the exact authored header of an OKF page, including its delimiters and line endings.
/// Missing or malformed front matter supplies no header.
pub fn authored_header(text: &str) -> Option<&str> {
    let (frontmatter, body) = split_document(text).ok()?;
    frontmatter?;
    text.get(..text.len() - body.len())
}

/// Splits at the exact LF delimiters used by OpenKit and bounds the frontmatter search.
fn split_document(text: &str) -> Result<(Option<&str>, &str), &'static str> {
    const CLOSING: &str = "\n---\n";
    let Some(rest) = text.strip_prefix("---\n") else {
        return Ok((None, text));
    };
    let limit = rest.floor_char_boundary(MAX_YAML_BYTES + CLOSING.len());
    match rest[..limit].find(CLOSING) {
        Some(end) => Ok((Some(&rest[..end]), &rest[end + CLOSING.len()..])),
        None if rest.len() > MAX_YAML_BYTES => Err("okf.yaml_too_large"),
        None => Err("okf.unclosed_frontmatter"),
    }
}

/// Applies the retained OpenKit profile v1 required-field checks and lifecycle projection.
fn validate_profile_v1(fields: &Mapping, report: &mut Report) {
    for field in [
        "type",
        "title",
        "schema_version",
        "openkit_status",
        "review_state",
        "sensitivity",
        "freshness",
        "created_at",
        "updated_at",
        "scope",
        "required_features",
        "source_refs",
    ] {
        if !fields.contains_key(field) {
            report.error("profile.missing_required_field", field);
        } else if !matches!(field, "scope" | "required_features" | "source_refs")
            && string(fields.get(field)).is_none()
        {
            report.error("profile.invalid_string_field", field);
        }
    }
    for (field, known, code) in [
        ("review_state", REVIEW_V1, "profile.invalid_review_state"),
        ("sensitivity", SENSITIVITY, "profile.invalid_sensitivity"),
        ("freshness", FRESHNESS_V1, "profile.invalid_freshness"),
    ] {
        if let Some(value) = string(fields.get(field))
            && !known.contains(&value)
        {
            report.error(code, field);
        }
    }
    if let Some(status) = string(fields.get("openkit_status")) {
        let standard = match status {
            "active" => Some("stable"),
            "draft" => Some("draft"),
            "archived" | "superseded" | "invalid" | "deleted" => Some("deprecated"),
            _ => None,
        };
        match standard {
            None => report.error("profile.invalid_openkit_status", "openkit_status"),
            Some(expected)
                if fields.get("status").map_or(Some("stable"), Value::as_str) != Some(expected) =>
            {
                report.error("profile.status_projection_mismatch", "status");
            }
            _ => {}
        }
    }
    for field in ["created_at", "updated_at", "stale_after"] {
        if let Some(value) = fields.get(field)
            && !value.as_str().is_some_and(timestamp)
        {
            report.error("profile.invalid_timestamp", field);
        }
    }
    if let Some(value) = fields.get("scope") {
        let scope = value.as_mapping();
        let workspace = scope.and_then(|mapping| string(mapping.get("workspaceId")));
        if !scope.is_some_and(|mapping| {
            mapping.len() == 2 && string(mapping.get("kind")) == Some("workspace")
        }) || !workspace.is_some_and(|id| references::entity(id, "ws", &[5, 7]))
        {
            report.error("profile.invalid_scope", "scope");
        } else if workspace != Some(report.workspace_id.as_str()) {
            report.error("profile.scope_mismatch", "scope");
        }
    }
    if let Some(features) = fields.get("required_features") {
        validate_features(features, "required_features", true, report);
    }
    if let Some(value) = fields.get("source_refs") {
        match strings(Some(value)) {
            None => report.error("profile.invalid_source_refs", "source_refs"),
            Some(values)
                if !values
                    .iter()
                    .all(|value| references::source_reference(value)) =>
            {
                report.error("reference.invalid_source_ref", "source_refs");
            }
            _ => {}
        }
    }
    for field in ["requiredFeatures", "owner_scope", "openkit_revision"] {
        if fields.contains_key(field) {
            report.error("profile.obsolete_authority_field", field);
        }
    }
    if has_secret_key(fields) {
        report.error("profile.secret_like_field", "frontmatter");
    }
}

/// Applies the shared OKF 0.3 OpenKit profile v2 required-field, provenance, and trust checks.
fn validate_profile_v2(fields: &Mapping, report: &mut Report) {
    const REQUIRED: &[&str] = &[
        "type",
        "title",
        "status",
        "sources",
        "generated",
        K_SCHEMA_VERSION,
        K_SCOPE,
        K_REQUIRED_FEATURES,
        K_REVIEW_STATE,
        K_SENSITIVITY,
        K_FRESHNESS,
    ];
    const STRING_FIELDS: &[&str] = &[
        "type",
        "title",
        "status",
        K_SCHEMA_VERSION,
        K_REVIEW_STATE,
        K_SENSITIVITY,
        K_FRESHNESS,
    ];
    for &field in REQUIRED {
        if !fields.contains_key(field) {
            report.error("profile.missing_required_field", field);
        }
    }
    for &field in STRING_FIELDS {
        if fields.contains_key(field) && string(fields.get(field)).is_none() {
            report.error("profile.invalid_string_field", field);
        }
    }
    if let Some(status) = fields.get("status").and_then(Value::as_str)
        && !STATUS_V2.contains(&status)
    {
        report.error("profile.invalid_status", "status");
    }
    if let Some(superseded) = fields.get("superseded_by")
        && !is_absent(Some(superseded))
        && (string(Some(superseded)).is_none()
            || fields.get("status").and_then(Value::as_str) != Some("deprecated"))
    {
        report.error("profile.invalid_superseded_by", "superseded_by");
    }
    if let Some(resource) = fields.get("resource")
        && !is_absent(Some(resource))
        && string(Some(resource)).is_none()
    {
        report.error("profile.invalid_string_field", "resource");
    }
    for (field, known, code) in [
        (K_REVIEW_STATE, REVIEW_V2, "profile.invalid_review_state"),
        (K_SENSITIVITY, SENSITIVITY, "profile.invalid_sensitivity"),
        (K_FRESHNESS, FRESHNESS_V2, "profile.invalid_freshness"),
    ] {
        if let Some(value) = string(fields.get(field))
            && !known.contains(&value)
        {
            report.error(code, field);
        }
    }
    if let Some(generated) = fields.get("generated") {
        match generated.as_mapping() {
            None => report.error("profile.invalid_generated", "generated"),
            Some(mapping) => {
                if string(mapping.get("by")).is_none() {
                    report.error("profile.invalid_generated", "generated");
                } else if !mapping
                    .get("at")
                    .and_then(Value::as_str)
                    .is_some_and(okf_timestamp)
                {
                    report.error("profile.invalid_timestamp", "generated.at");
                }
            }
        }
    }
    if let Some(stale_after) = fields.get("stale_after")
        && !is_absent(Some(stale_after))
        && !stale_after.as_str().is_some_and(okf_timestamp)
    {
        report.error("profile.invalid_timestamp", "stale_after");
    }
    if let Some(window) = fields.get("usage_window")
        && !window.is_null()
    {
        match window.as_mapping() {
            None => report.error("profile.invalid_usage_window", "usage_window"),
            Some(mapping) => {
                for (key, field) in [("from", "usage_window.from"), ("to", "usage_window.to")] {
                    if let Some(value) = mapping.get(key)
                        && !is_absent(Some(value))
                        && !value.as_str().is_some_and(okf_timestamp)
                    {
                        report.error("profile.invalid_timestamp", field);
                    }
                }
            }
        }
    }
    if let Some(verified) = fields.get("verified")
        && !verified.is_null()
    {
        match mapping_list(verified) {
            None => report.error("profile.invalid_verified", "verified"),
            Some(entries) => {
                for entry in entries {
                    if let Some(at) = entry.get("at")
                        && !at.is_null()
                        && !at.as_str().is_some_and(okf_timestamp)
                    {
                        report.error("profile.invalid_timestamp", "verified.at");
                        break;
                    }
                }
            }
        }
    }
    if let Some(sources) = fields.get("sources") {
        match mapping_list(sources) {
            None => report.error("profile.invalid_sources", "sources"),
            Some(entries)
                if entries
                    .iter()
                    .any(|entry| string(entry.get("resource")).is_none()) =>
            {
                report.error("profile.invalid_sources", "sources");
            }
            Some(entries) => {
                for entry in entries {
                    if let Some(resource) = string(entry.get("resource"))
                        && !references::source_reference(resource)
                    {
                        report.error("reference.invalid_source_ref", "sources");
                    }
                    if let Some(last_modified) = entry.get("last_modified")
                        && !is_absent(Some(last_modified))
                        && !last_modified.as_str().is_some_and(okf_timestamp)
                    {
                        report.error("profile.invalid_timestamp", "sources.last_modified");
                    }
                }
            }
        }
    }
    if let Some(value) = fields.get(K_SCOPE) {
        validate_owner_scope_v2(value, report);
    }
    if let Some(features) = fields.get(K_REQUIRED_FEATURES) {
        validate_features(features, K_REQUIRED_FEATURES, true, report);
    }
    if has_secret_key(fields) {
        report.error("profile.secret_like_field", "frontmatter");
    }
}

/// Validates complete OpenKit owner scope syntax and compares it against the selected Workspace.
fn validate_owner_scope_v2(value: &Value, report: &mut Report) {
    let Some(mapping) = value.as_mapping() else {
        report.error("profile.invalid_scope", K_SCOPE);
        return;
    };
    match string(mapping.get("kind")) {
        Some("workspace")
            if mapping.len() == 2
                && string(mapping.get("workspaceId"))
                    .is_some_and(|id| references::entity(id, "ws", &[5, 7])) =>
        {
            if string(mapping.get("workspaceId")) != Some(report.workspace_id.as_str()) {
                report.error("profile.scope_mismatch", K_SCOPE);
            }
        }
        Some("user")
            if mapping.len() == 2
                && string(mapping.get("userId"))
                    .is_some_and(|id| references::entity(id, "usr", &[7])) =>
        {
            report.error("profile.scope_mismatch", K_SCOPE);
        }
        Some("server") if mapping.len() == 1 => {
            report.error("profile.scope_mismatch", K_SCOPE);
        }
        _ => report.error("profile.invalid_scope", K_SCOPE),
    }
}

/// Checks the feature list without allowing a declaration to grant new authority.
fn validate_features(
    value: &Value,
    field: &'static str,
    require_scoped: bool,
    report: &mut Report,
) {
    let Some(values) = strings(Some(value)) else {
        report.error("profile.invalid_required_features", field);
        return;
    };
    if values.iter().any(|value| !FEATURES.contains(value)) {
        report.error("profile.unsupported_required_feature", field);
    }
    if require_scoped && FEATURES.iter().any(|value| !values.contains(value)) {
        report.error("profile.missing_required_feature", field);
    }
}

/// Detects the OpenKit profile's secret-like keys, including inside unknown metadata.
fn has_secret_key(fields: &Mapping) -> bool {
    static SECRET: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?i)api[_-]?key|access[_-]?token|auth[_-]?token|password|private[_-]?key|secret|token")
            .expect("fixed secret field pattern")
    });
    fields.iter().any(|(key, value)| {
        key.as_str().is_some_and(|key| SECRET.is_match(key)) || contains_secret_key(value)
    })
}

/// Traverses nested metadata within the YAML decoder's bounded depth.
fn contains_secret_key(value: &Value) -> bool {
    match value {
        Value::Mapping(fields) => has_secret_key(fields),
        Value::Sequence(values) => values.iter().any(contains_secret_key),
        Value::Tagged(tagged) => contains_secret_key(&tagged.value),
        _ => false,
    }
}

/// Reports whether an optional OKF 0.3 value is absent, null, or an empty string.
pub(super) fn is_absent(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null)) || value.and_then(Value::as_str) == Some("")
}

/// Reads either a single bare mapping or a sequence of mappings per OKF 0.3 section 11.2.
pub(super) fn mapping_list(value: &Value) -> Option<Vec<&Mapping>> {
    match value {
        Value::Mapping(entry) => Some(vec![entry]),
        Value::Sequence(entries) => entries.iter().map(Value::as_mapping).collect(),
        _ => None,
    }
}

/// Returns a nonblank authored string without changing its spelling.
fn string(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

/// Returns the items when every entry is a nonblank string; an empty list is allowed.
fn strings(value: Option<&Value>) -> Option<Vec<&str>> {
    value?
        .as_sequence()?
        .iter()
        .map(|item| string(Some(item)))
        .collect()
}

/// Checks the supported ISO 8601 date-time syntax and requires an explicit offset.
fn timestamp(value: &str) -> bool {
    timestamp_value(value).is_some()
}

/// Read the validated date-time instant, treating omitted seconds as the start of the minute.
fn timestamp_value(value: &str) -> Option<time::OffsetDateTime> {
    static ISO: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^([0-9]{4}-[0-9]{2}-[0-9]{2})[Tt]([0-9]{2}:[0-9]{2})(:[0-9]{2}(?:\.[0-9]+)?)?([Zz]|[+-][0-9]{2}:[0-9]{2})\z")
            .expect("fixed timestamp pattern")
    });
    let parts = ISO.captures(value)?;
    if !is_iso_date(&parts[1]) {
        return None;
    }
    let offset = if parts[4].eq_ignore_ascii_case("z") {
        "Z"
    } else {
        &parts[4]
    };
    let seconds = parts.get(3).map_or(":00", |m| m.as_str());
    let normalized = format!("{}T{}{}{}", &parts[1], &parts[2], seconds, offset);
    time::OffsetDateTime::parse(&normalized, &time::format_description::well_known::Rfc3339).ok()
}

/// Checks an OKF 0.3 timestamp: RFC 3339 date-time with offset or date-only `YYYY-MM-DD`.
fn okf_timestamp(value: &str) -> bool {
    okf_timestamp_value(value).is_some()
}

/// Parses an OKF 0.3 timestamp, interpreting date-only `YYYY-MM-DD` as `00:00:00Z`.
fn okf_timestamp_value(value: &str) -> Option<time::OffsetDateTime> {
    if is_iso_date(value) {
        let expanded = format!("{value}T00:00:00Z");
        return time::OffsetDateTime::parse(
            &expanded,
            &time::format_description::well_known::Rfc3339,
        )
        .ok();
    }
    timestamp_value(value)
}

/// Validates a plain Gregorian `YYYY-MM-DD` date that round-trips identically.
fn is_iso_date(value: &str) -> bool {
    value.len() == 10
        && time::Date::parse(value, &time::format_description::well_known::Iso8601::DATE)
            .is_ok_and(|parsed| parsed.to_string() == value)
}

/// Checks OpenKit's reserved filename grammar and the bundle-root index rules for 0.2 or 0.3.
fn validate_reserved(
    convention: Convention,
    path: &str,
    filename: &str,
    frontmatter: Option<&Mapping>,
    body: &str,
    report: &mut Report,
) {
    // OpenKit uses ECMAScript whitespace and multiline anchors on the original body.
    const SPACE: &str = r" \t\n\r\x0B\x0C\u{00A0}\u{1680}\u{2000}-\u{200A}\u{2028}\u{2029}\u{202F}\u{205F}\u{3000}\u{FEFF}";
    const LINE_END: &str = r"\r\n\u{2028}\u{2029}";
    static INDEX_HEADING: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(&format!(r"(?:\A|[{LINE_END}])#{{1,6}}[{SPACE}]+[^{SPACE}]"))
            .expect("fixed index heading pattern")
    });
    static LOG_HEADING: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(&format!(r"(?:\A|[{LINE_END}])#[{SPACE}]+[^{SPACE}]"))
            .expect("fixed log heading pattern")
    });
    static LOG_LINE: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(&format!(
            r"\A(?:##[{SPACE}]+([^{LINE_END}]+)|\*[{SPACE}]+[^{SPACE}][^{LINE_END}]*)\z"
        ))
        .expect("fixed log date and entry patterns")
    });
    static OKF_VERSION: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^[0-9]+\.[0-9]+\z").expect("fixed okf_version pattern")
    });

    if filename == "index.md" {
        match convention {
            Convention::V0_2 => {
                // Retained 0.2 rule: OpenKit 0.2 stripped through the first /pages/.
                let concept_path = path.split_once("/pages/").map_or(path, |(_, tail)| tail);
                match frontmatter {
                    Some(fields) if concept_path == "index.md" => {
                        if fields.len() != 1 || string(fields.get("okf_version")) != Some("0.2") {
                            report.error("okf.invalid_index_frontmatter", "okf_version");
                        }
                    }
                    Some(_) => report.error("okf.reserved_frontmatter", "frontmatter"),
                    None if path == "index.md" => {
                        report.error("okf.invalid_index_frontmatter", "okf_version")
                    }
                    None => {}
                }
            }
            Convention::V0_3 => {
                // OKF 0.3 section 8.1: only bundle-root index.md may carry optional frontmatter.
                let root_index = path == "index.md";
                if let Some(fields) = frontmatter {
                    if !root_index {
                        report.error("okf.reserved_frontmatter", "frontmatter");
                    } else {
                        if let Some(version) = fields.get("okf_version")
                            && !version.as_str().is_some_and(|v| OKF_VERSION.is_match(v))
                        {
                            report.error("okf.invalid_index_frontmatter", "okf_version");
                        }
                        for meta_field in ["title", "description", "license"] {
                            if let Some(val) = fields.get(meta_field)
                                && !val.is_null()
                                && val.as_str().is_none()
                            {
                                report.error("okf.invalid_index_frontmatter", meta_field);
                            }
                        }
                    }
                }
            }
        }
        if !INDEX_HEADING.is_match(body) {
            report.error("okf.invalid_index_structure", "body");
        }
        return;
    }
    if frontmatter.is_some() {
        report.error("okf.reserved_frontmatter", "frontmatter");
    }
    let mut current_date = None;
    let mut entry = false;
    for line in body.split('\n') {
        let Some(parts) = LOG_LINE.captures(line) else {
            continue;
        };
        if let Some(date) = parts.get(1) {
            let date = date.as_str();
            if !is_iso_date(date) || current_date.is_some_and(|previous| !entry || previous < date)
            {
                report.error("okf.invalid_log_structure", "body");
                return;
            }
            current_date = Some(date);
            entry = false;
        } else if current_date.is_some() {
            entry = true;
        }
    }
    if !entry || !LOG_HEADING.is_match(body) {
        report.error("okf.invalid_log_structure", "body");
    }
}
