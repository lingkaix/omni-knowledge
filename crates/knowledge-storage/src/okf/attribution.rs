//! Trusted OKF 0.3 authorship stamping, unchanged-page preservation, and human-verification guards.

use super::{
    Convention, K_REVIEW_STATE, MAX_YAML_BYTES, Mapping, Value, is_page_path, mapping_list,
    okf_timestamp_value, split_document, yaml,
};
use std::collections::BTreeMap;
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
