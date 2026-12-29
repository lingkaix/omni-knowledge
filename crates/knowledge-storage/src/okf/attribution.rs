//! Trusted OKF 0.3 authorship stamping, unchanged-page preservation, and human-verification guards.

use super::{
    Convention, K_REVIEW_STATE, MAX_YAML_BYTES, Mapping, Value, is_page_path, mapping_list,
    okf_timestamp_value, split_document, yaml,
};
use std::{borrow::Cow, collections::BTreeMap};
use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};

/// Trusted actor identity stamped by the owning publication boundary into OKF 0.3 `generated.by`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    /// Authenticated human curator. Only trusted native human save paths may construct this variant.
    Human(String),
    /// Non-human actor (agent, process, tool, or other non-human scheme). Never permits `human:`.
    NonHuman(String),
}

impl Actor {
    /// Formats the canonical OKF 0.3 `generated.by` value for this actor or refuses invalid claims.
    pub fn generated_by(&self) -> Result<String, AttributionError> {
        match self {
            Self::Human(raw) => {
                let trimmed = raw.trim();
                if !valid_actor_chars(trimmed) {
                    return Err(AttributionError {
                        code: "generated.invalid_actor",
                        field: "generated.by",
                    });
                }
                if let Some((scheme, rest)) = trimmed.split_once(':') {
                    if !scheme.eq_ignore_ascii_case("human") || rest.is_empty() {
                        return Err(AttributionError {
                            code: "generated.invalid_actor",
                            field: "generated.by",
                        });
                    }
                    Ok(format!("human:{rest}"))
                } else {
                    Ok(format!("human:{trimmed}"))
                }
            }
            Self::NonHuman(raw) => {
                let trimmed = raw.trim();
                if !valid_actor_chars(trimmed) {
                    return Err(AttributionError {
                        code: "generated.invalid_actor",
                        field: "generated.by",
                    });
                }
                if let Some((scheme, rest)) = trimmed.split_once(':') {
                    if scheme.eq_ignore_ascii_case("human") {
                        return Err(AttributionError {
                            code: "generated.human_actor_forbidden",
                            field: "generated.by",
                        });
                    }
                    if scheme.eq_ignore_ascii_case("process") && rest.eq_ignore_ascii_case("omni") {
                        return Err(AttributionError {
                            code: "generated.reserved_conversion_actor",
                            field: "generated.by",
                        });
                    }
                    if !valid_scheme(scheme) || rest.is_empty() {
                        return Err(AttributionError {
                            code: "generated.invalid_actor",
                            field: "generated.by",
                        });
                    }
                    Ok(trimmed.to_owned())
                } else {
                    Ok(format!("agent:{trimmed}"))
                }
            }
        }
    }
}

/// Trusted publication-entry review provenance owned by the publication boundary for OKF 0.3 pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewState {
    /// Authored directly by an authenticated human curator.
    UserAuthored,
    /// Published under an explicit delegation policy without interactive confirmation.
    Delegated,
    /// Non-human proposal approved by human curator confirmation.
    Accepted,
}

impl ReviewState {
    /// Returns the exact OKF 0.3 `x-openkit-review-state` wire spelling.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserAuthored => "user-authored",
            Self::Delegated => "delegated",
            Self::Accepted => "accepted",
        }
    }
}

/// Typed attribution refusal without echoing submitted frontmatter, actors, or body bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AttributionError {
    /// Stable diagnostic code explaining the refusal.
    pub code: &'static str,
    /// Known frontmatter or actor field associated with the refusal.
    pub field: &'static str,
}

impl std::fmt::Display for AttributionError {
    /// Formats only the fixed diagnostic code and field name.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.code, self.field)
    }
}

impl std::error::Error for AttributionError {}

/// A scalar substitution made by the trusted owner during this human save.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AutomaticMark {
    /// Qualified name of the owned scalar.
    pub field: &'static str,
    /// Decoded value from the approved submission.
    pub submitted: String,
    /// Decoded value in the final text.
    pub saved: String,
}

/// Final candidate bytes and the actual automatic corrections to a direct human edit.
#[derive(Debug, PartialEq, Eq)]
pub struct AttributedPage {
    /// Full document for the candidate digest and diff.
    pub text: String,
    /// At most one change per owned field. A correction can leave the base unchanged.
    pub automatic_marks: Vec<AutomaticMark>,
}

impl AttributedPage {
    /// Keep final text with no automatic human edit, including an exact restore.
    pub fn unmarked(text: String) -> Self {
        Self {
            text,
            automatic_marks: Vec::new(),
        }
    }
}

/// Fixed refusal when the submitted layout cannot safely carry an automatic correction.
pub const UNSAFE_ATTRIBUTION: AttributionError = AttributionError {
    code: "attribution_unsafe",
    field: "frontmatter",
};

/// Locate only the three owned values in an already validated, bounded header.
/// A decoded but unborrowed value can stay unchanged. It cannot authorize a splice.
#[derive(serde::Deserialize)]
struct Submitted<'a> {
    #[serde(borrow)]
    generated: Authorship<'a>,
    #[serde(borrow, rename = "x-openkit-review-state")]
    state: Cow<'a, str>,
}

/// Keep nested generated values separate from verified events and extension fields.
#[derive(serde::Deserialize)]
struct Authorship<'a> {
    #[serde(borrow)]
    by: Cow<'a, str>,
    #[serde(borrow)]
    at: Cow<'a, str>,
}

/// Replace only proven payload ranges. Reparse against the intended mapping to detect
/// aliases that would also change an extension or a verification event.
fn human_edit(
    header: &str,
    body: &str,
    expected: &Mapping,
) -> Result<AttributedPage, AttributionError> {
    let input: Submitted<'_> = serde_yaml::from_str(header).map_err(|_| UNSAFE_ATTRIBUTION)?;
    let generated = expected
        .get("generated")
        .and_then(Value::as_mapping)
        .ok_or(UNSAFE_ATTRIBUTION)?;
    let mut edits = Vec::new();
    for (field, value, target) in [
        ("generated.by", input.generated.by, generated.get("by")),
        ("generated.at", input.generated.at, generated.get("at")),
        (K_REVIEW_STATE, input.state, expected.get(K_REVIEW_STATE)),
    ] {
        let saved = target.and_then(Value::as_str).ok_or(UNSAFE_ATTRIBUTION)?;
        if value == saved {
            continue;
        }
        let Cow::Borrowed(submitted) = value else {
            return Err(UNSAFE_ATTRIBUTION);
        };
        let start = submitted
            .as_ptr()
            .addr()
            .checked_sub(header.as_ptr().addr())
            .ok_or(UNSAFE_ATTRIBUTION)?;
        let end = start
            .checked_add(submitted.len())
            .ok_or(UNSAFE_ATTRIBUTION)?;
        if submitted.is_empty() || header.get(start..end) != Some(submitted) {
            return Err(UNSAFE_ATTRIBUTION);
        }
        edits.push((
            start..end,
            AutomaticMark {
                field,
                submitted: submitted.to_owned(),
                saved: saved.to_owned(),
            },
        ));
    }
    edits.sort_by_key(|(range, _)| range.start);
    let mut text = header.to_owned();
    let mut boundary = header.len();
    for (range, mark) in edits.iter().rev() {
        if range.end > boundary {
            return Err(UNSAFE_ATTRIBUTION);
        }
        text.replace_range(range.clone(), &mark.saved);
        boundary = range.start;
    }
    if text.len() > MAX_YAML_BYTES {
        return Err(AttributionError {
            code: "okf.yaml_too_large",
            field: "frontmatter",
        });
    }
    if &yaml::mapping(&text, Convention::V0_3).map_err(|_| UNSAFE_ATTRIBUTION)? != expected {
        return Err(UNSAFE_ATTRIBUTION);
    }
    Ok(AttributedPage {
        text: format!("---\n{text}\n---\n{body}"),
        automatic_marks: edits.into_iter().map(|(_, mark)| mark).collect(),
    })
}

/// Apply the trusted actor, review state and clock to a meaningful OKF 0.3 page edit.
/// Preserve the submitted layout for human saves and the original marks for equal meaning.
/// Refuse unprovable human substitutions and non-human changes to human verification.
/// OKF 0.2, index and log pages pass through without substitutions.
pub fn prepare_page_attribution(
    convention: Convention,
    path: &str,
    content: &str,
    actor: &Actor,
    review_state: ReviewState,
    previous_content: Option<&str>,
    now: OffsetDateTime,
) -> Result<AttributedPage, AttributionError> {
    if convention == Convention::V0_2 {
        return Ok(AttributedPage::unmarked(content.to_owned()));
    }
    if !is_page_path(path) {
        return Err(AttributionError {
            code: "okf.invalid_path",
            field: "path",
        });
    }
    let filename = path.rsplit('/').next().unwrap_or_default();
    if matches!(filename, "index.md" | "log.md") {
        return Ok(AttributedPage::unmarked(content.to_owned()));
    }
    let generated_by = actor.generated_by()?;
    let (frontmatter, body) = split_document(content).map_err(|code| AttributionError {
        code,
        field: "frontmatter",
    })?;
    let Some(frontmatter) = frontmatter else {
        return Err(AttributionError {
            code: "okf.missing_frontmatter",
            field: "frontmatter",
        });
    };
    let mut next_fields =
        yaml::mapping(frontmatter, Convention::V0_3).map_err(|code| AttributionError {
            code,
            field: "frontmatter",
        })?;
    let previous_parsed = previous_content.and_then(|previous| {
        let (prev_frontmatter, prev_body) = split_document(previous).ok()?;
        let prev_fields = yaml::mapping(prev_frontmatter?, Convention::V0_3).ok()?;
        Some((previous, prev_fields, prev_body))
    });
    if let Some(previous) = previous_content
        && content == previous
    {
        return Ok(AttributedPage::unmarked(previous.to_owned()));
    }
    if let Some((previous, prev_fields, prev_body)) = &previous_parsed
        && without_core_owned_attribution(prev_fields)
            == without_core_owned_attribution(&next_fields)
        && *prev_body == body
    {
        return match actor {
            Actor::Human(_) => human_edit(frontmatter, body, prev_fields),
            Actor::NonHuman(_) => Ok(AttributedPage::unmarked((*previous).to_owned())),
        };
    }
    assert_no_agent_human_verified_change_fields(
        previous_parsed.as_ref().map(|(_, fields, _)| fields),
        &next_fields,
        actor,
    )?;
    let generated_at = format_utc_millis(now)?;
    let stamped_at = okf_timestamp_value(&generated_at).ok_or(AttributionError {
        code: "profile.invalid_timestamp",
        field: "generated.at",
    })?;
    assert_no_ambiguous_carried_human_trust(&next_fields, actor, stamped_at)?;
    let mut generated = next_fields
        .get("generated")
        .and_then(Value::as_mapping)
        .cloned()
        .unwrap_or_default();
    generated.insert(Value::String("by".to_owned()), Value::String(generated_by));
    generated.insert(Value::String("at".to_owned()), Value::String(generated_at));
    next_fields.insert(
        Value::String("generated".to_owned()),
        Value::Mapping(generated),
    );
    next_fields.insert(
        Value::String(K_REVIEW_STATE.to_owned()),
        Value::String(review_state.as_str().to_owned()),
    );
    if matches!(actor, Actor::Human(_)) {
        return human_edit(frontmatter, body, &next_fields);
    }
    // Retained non-human proposals must reproduce their original bytes at the retained time.
    let mut serialized =
        serde_yaml::to_string(&Value::Mapping(next_fields)).map_err(|_| AttributionError {
            code: "okf.invalid_yaml",
            field: "frontmatter",
        })?;
    if let Some(stripped) = serialized.strip_prefix("---\n") {
        serialized = stripped.to_owned();
    }
    if !serialized.ends_with('\n') {
        serialized.push('\n');
    }
    if serialized.len() > MAX_YAML_BYTES {
        return Err(AttributionError {
            code: "okf.yaml_too_large",
            field: "frontmatter",
        });
    }
    yaml::mapping(&serialized, Convention::V0_3).map_err(|code| AttributionError {
        code,
        field: "frontmatter",
    })?;
    Ok(AttributedPage::unmarked(format!(
        "---\n{serialized}---\n{body}"
    )))
}

/// Refuses any non-human edit or restore that introduces or modifies a `human:` entry in `verified`.
///
/// Removing or leaving an existing `human:` verification entry untouched is allowed.
pub fn assert_no_agent_human_verified_change(
    previous_content: Option<&str>,
    next_content: &str,
    actor: &Actor,
) -> Result<(), AttributionError> {
    if matches!(actor, Actor::Human(_)) {
        return Ok(());
    }
    let (frontmatter, _) = split_document(next_content).map_err(|code| AttributionError {
        code,
        field: "frontmatter",
    })?;
    let Some(frontmatter) = frontmatter else {
        return Err(AttributionError {
            code: "okf.missing_frontmatter",
            field: "frontmatter",
        });
    };
    let next_fields =
        yaml::mapping(frontmatter, Convention::V0_3).map_err(|code| AttributionError {
            code,
            field: "frontmatter",
        })?;
    let prev_fields = previous_content.and_then(|previous| {
        let (prev_frontmatter, _) = split_document(previous).ok()?;
        yaml::mapping(prev_frontmatter?, Convention::V0_3).ok()
    });
    assert_no_agent_human_verified_change_fields(prev_fields.as_ref(), &next_fields, actor)
}

/// Compares the multiset of canonicalized `human:` `verified` entries between base and candidate.
fn assert_no_agent_human_verified_change_fields(
    previous: Option<&Mapping>,
    next: &Mapping,
    actor: &Actor,
) -> Result<(), AttributionError> {
    if matches!(actor, Actor::Human(_)) {
        return Ok(());
    }
    let mut available: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(prev) = previous {
        for signature in human_verified_signatures(prev) {
            *available.entry(signature).or_insert(0) += 1;
        }
    }
    for signature in human_verified_signatures(next) {
        let Some(remaining) = available.get_mut(&signature).filter(|count| **count > 0) else {
            return Err(AttributionError {
                code: "verified.human_actor_forbidden",
                field: "verified",
            });
        };
        *remaining -= 1;
    }
    Ok(())
}

/// Refuses any non-human meaningful edit whose carried `human:` `verified` entry would still
/// count as current (`verified.at >= stamped_at`, or missing/unparsable `at`), leaving ambiguous
/// edits to the curator while preserving older (`verified.at < stamped_at`) verification history.
fn assert_no_ambiguous_carried_human_trust(
    next: &Mapping,
    actor: &Actor,
    stamped_at: OffsetDateTime,
) -> Result<(), AttributionError> {
    if matches!(actor, Actor::Human(_)) {
        return Ok(());
    }
    let Some(raw) = next.get("verified") else {
        return Ok(());
    };
    let Some(entries) = mapping_list(raw) else {
        return Ok(());
    };
    for entry in entries {
        if entry
            .get("by")
            .and_then(Value::as_str)
            .is_some_and(|by| by.trim().to_ascii_lowercase().starts_with("human:"))
        {
            let verified_at = entry
                .get("at")
                .and_then(Value::as_str)
                .and_then(okf_timestamp_value);
            if verified_at.is_none_or(|at| at >= stamped_at) {
                return Err(AttributionError {
                    code: "verified.human_trust_ambiguous",
                    field: "verified",
                });
            }
        }
    }
    Ok(())
}

/// Extracts the parsed OKF 0.3 `generated.at` instant from a document when present and valid.
pub fn extract_generated_at(content: &str) -> Option<OffsetDateTime> {
    let (frontmatter, _) = split_document(content).ok()?;
    let fields = yaml::mapping(frontmatter?, Convention::V0_3).ok()?;
    let generated = fields.get("generated")?.as_mapping()?;
    generated
        .get("at")
        .and_then(Value::as_str)
        .and_then(okf_timestamp_value)
}

/// Returns canonical JSON signatures for every `verified` mapping naming a `human:` actor.
fn human_verified_signatures(fields: &Mapping) -> Vec<String> {
    let Some(raw) = fields.get("verified") else {
        return Vec::new();
    };
    let Some(entries) = mapping_list(raw) else {
        return Vec::new();
    };
    let mut signatures = Vec::new();
    for entry in entries {
        if entry
            .get("by")
            .and_then(Value::as_str)
            .is_some_and(|by| by.trim().to_ascii_lowercase().starts_with("human:"))
        {
            signatures.push(canonical_yaml_value(&Value::Mapping(entry.clone())));
        }
    }
    signatures
}

/// Strips Core-owned `x-openkit-review-state`, `generated.by`, and `generated.at` for comparison.
fn without_core_owned_attribution(fields: &Mapping) -> Mapping {
    let mut copy = fields.clone();
    copy.remove(Value::String(K_REVIEW_STATE.to_owned()));
    let generated_key = Value::String("generated".to_owned());
    match copy.get(&generated_key).cloned() {
        Some(Value::Mapping(mut generated)) => {
            generated.remove(Value::String("by".to_owned()));
            generated.remove(Value::String("at".to_owned()));
            if generated.is_empty() {
                copy.remove(&generated_key);
            } else {
                copy.insert(generated_key, Value::Mapping(generated));
            }
        }
        Some(_) => {
            copy.remove(&generated_key);
        }
        None => {}
    }
    copy
}

/// Produces a deterministic key-sorted JSON encoding of a YAML value for multiset comparison.
fn canonical_yaml_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => serde_json::to_string(text).unwrap_or_default(),
        Value::Sequence(items) => {
            let mut out = String::from("[");
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&canonical_yaml_value(item));
            }
            out.push(']');
            out
        }
        Value::Mapping(mapping) => {
            let mut sorted: BTreeMap<String, String> = BTreeMap::new();
            for (key, val) in mapping {
                let key_text = key
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| canonical_yaml_value(key));
                sorted.insert(key_text, canonical_yaml_value(val));
            }
            let mut out = String::from("{");
            for (index, (key, val)) in sorted.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(&key).unwrap_or_default());
                out.push(':');
                out.push_str(&val);
            }
            out.push('}');
            out
        }
        Value::Tagged(tagged) => canonical_yaml_value(&tagged.value),
    }
}

/// Checks that an actor string is nonempty and free of control characters and ASCII whitespace.
fn valid_actor_chars(value: &str) -> bool {
    !value.is_empty()
        && value
            .chars()
            .all(|ch| !ch.is_control() && !ch.is_whitespace())
}

/// Checks that an actor scheme prefix contains only ASCII letters, digits, hyphens, or underscores.
fn valid_scheme(scheme: &str) -> bool {
    !scheme.is_empty()
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Formats an instant as UTC RFC 3339 with millisecond precision matching JavaScript `toISOString`.
fn format_utc_millis(now: OffsetDateTime) -> Result<String, AttributionError> {
    let utc = now.to_offset(UtcOffset::UTC);
    let truncated_nanos = (utc.nanosecond() / 1_000_000) * 1_000_000;
    let rounded = utc
        .replace_nanosecond(truncated_nanos)
        .map_err(|_| AttributionError {
            code: "profile.invalid_timestamp",
            field: "generated.at",
        })?;
    let mut formatted = rounded.format(&Rfc3339).map_err(|_| AttributionError {
        code: "profile.invalid_timestamp",
        field: "generated.at",
    })?;
    if !formatted.contains('.') {
        if let Some(stem) = formatted.strip_suffix('Z') {
            formatted = format!("{stem}.000Z");
        }
    } else if let Some((head, tail)) = formatted.split_once('.')
        && let Some(frac) = tail.strip_suffix('Z')
    {
        formatted = format!("{head}.{:0<3}Z", &frac[..frac.len().min(3)]);
    }
    Ok(formatted)
}
