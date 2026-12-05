//! Read-only conformance checks for Omni's OpenKit OKF 0.2 bundle.

mod governed;
mod references;
pub use governed::{
    LocalSourcePointer, PageReference, PublishedPage, inspect_published_page, local_page_reference,
    local_page_reference_in_root, local_source_pointer, observation_conflict_subjects,
    page_id_path, page_reference, page_reference_in_root,
};
pub use references::registered_source_reference;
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

const PROFILE: &str = "openkit-knowledge-profile-v1";
const VERSION: &str = "openkit-scope-knowledge-schema-v1";
const FEATURES: [&str; 2] = [
    "openkit.knowledge-owner-scope.v1",
    "openkit.knowledge-git-notebook.v1",
];
const STATUS: &[&str] = &[
    "draft",
    "active",
    "archived",
    "superseded",
    "invalid",
    "deleted",
];
const REVIEW: &[&str] = &[
    "unreviewed",
    "user-authored",
    "delegated",
    "accepted",
    "rejected",
    "deferred",
    "needs-review",
];
const SENSITIVITY: &[&str] = &["public", "normal", "internal", "confidential", "restricted"];
const FRESHNESS: &[&str] = &[
    "evergreen",
    "time-bound",
    "stale",
    "expired",
    "unknown",
    "current",
];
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

/// Checks one exact Markdown candidate in the bundle rooted at library `pages/`.
/// The path is bundle-relative and the callback checks owned target presence by canonical
/// bundle-relative path. It must not follow symlinks or access another library.
/// Schema bytes, if supplied, come from the selected library's scope schema.
pub fn validate(
    library_id: Uuid,
    path: &str,
    content: &str,
    schema: Option<&str>,
    check: Check,
    target_exists: impl FnMut(&str) -> bool,
) -> Report {
    inspect(library_id, path, content, schema, check, target_exists).0
}

/// Interpret a document once for both authoring reports and the governed read projection.
fn inspect(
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
        .map(yaml::mapping)
        .transpose()
        .inspect_err(|code| report.error(code, "frontmatter"))
    else {
        return (report, None, BTreeSet::new());
    };
    if matches!(filename, "index.md" | "log.md") {
        validate_reserved(path, filename, fields.as_ref(), body, &mut report);
        let links = references::links(path, body, None, &mut target_exists, &mut report);
        if report.errors.is_empty() {
            report.conformance = Conformance::Reserved;
        }
        return (report, None, links);
    }
    let Some(fields) = fields else {
        report.error("okf.missing_frontmatter", "frontmatter");
        return (report, None, BTreeSet::new());
    };
    validate_profile(&fields, &mut report);
    if let Some(schema) = ScopeSchema::load(schema, &mut report) {
        schema.validate(&fields, check, &mut report);
    }
    let links = references::links(
        path,
        body,
        fields.get("sources"),
        &mut target_exists,
        &mut report,
    );
    if report.errors.is_empty() {
        report.conformance = Conformance::ScopeSchemaValid;
    }
    (report, Some(fields), links)
}

/// Check the exact bytes of a proposed scope schema with the same rules used for authored pages.
pub fn validate_scope_schema(library_id: Uuid, schema: &str) -> Report {
    let mut report = Report::new(library_id);
    if ScopeSchema::load(Some(schema), &mut report).is_some() && report.errors.is_empty() {
        report.conformance = Conformance::ScopeSchemaValid;
    }
    report
}

/// Reports whether a valid explicit scope schema admits the three BWM concept types.
pub fn schema_allows_bwm(schema: &str) -> bool {
    let mut report = Report::new(Uuid::nil());
    ScopeSchema::load(Some(schema), &mut report).is_some_and(|schema| schema.allows_bwm())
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

/// Returns borrowed frontmatter and body without rewriting delimiters, comments, values, or line endings.
fn split_document(text: &str) -> Result<(Option<&str>, &str), &'static str> {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return Ok((None, text));
    };
    let mut start = 0;
    for line in rest.split_inclusive('\n') {
        let end = start + line.len();
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Ok((Some(&rest[..start]), &rest[end..]));
        }
        if end > MAX_YAML_BYTES {
            return Err("okf.yaml_too_large");
        }
        start = end;
    }
    Err("okf.unclosed_frontmatter")
}

/// Applies the OpenKit required-field checks and lifecycle projection to a concept.
fn validate_profile(fields: &Mapping, report: &mut Report) {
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
        ("review_state", REVIEW, "profile.invalid_review_state"),
        ("sensitivity", SENSITIVITY, "profile.invalid_sensitivity"),
        ("freshness", FRESHNESS, "profile.invalid_freshness"),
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
        validate_features(features, "required_features", report);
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

/// Checks the feature list without allowing a declaration to grant new authority.
fn validate_features(value: &Value, field: &'static str, report: &mut Report) {
    let Some(values) = strings(Some(value)) else {
        report.error("profile.invalid_required_features", field);
        return;
    };
    if values.iter().any(|value| !FEATURES.contains(value)) {
        report.error("profile.unsupported_required_feature", field);
    }
    if field == "required_features" && FEATURES.iter().any(|value| !values.contains(value)) {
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

/// Checks the supported ISO 8601 syntax and requires an explicit offset.
fn timestamp(value: &str) -> bool {
    timestamp_value(value).is_some()
}

/// Read the validated instant, treating a timestamp without seconds as the start of its minute.
fn timestamp_value(value: &str) -> Option<time::OffsetDateTime> {
    static ISO: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"^([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2})(:[0-9]{2}(?:\.[0-9]+)?)?(Z|[+-][0-9]{2}:[0-9]{2})\z")
            .expect("fixed timestamp pattern")
    });
    let parts = ISO.captures(value)?;
    if parts.get(2).is_some() {
        time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()
    } else {
        let expanded = format!("{}:00{}", &parts[1], &parts[3]);
        time::OffsetDateTime::parse(&expanded, &time::format_description::well_known::Rfc3339).ok()
    }
}

/// Checks OpenKit's reserved filename grammar and the notebook's root version requirement.
fn validate_reserved(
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

    if filename == "index.md" {
        // OpenKit strips through the first /pages/ when deriving the concept ID.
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
            let valid_date = date.len() == 10
                && time::Date::parse(date, &time::format_description::well_known::Iso8601::DATE)
                    .is_ok_and(|parsed| parsed.to_string() == date);
            if !valid_date || current_date.is_some_and(|previous| !entry || previous < date) {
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
