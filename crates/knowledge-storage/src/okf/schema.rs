//! The selected OpenKit scope schema and Omni-local authoring extensions.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

const ADDITIVE: &[&str] = &[
    "decision_level",
    "enforced_by",
    "review_by",
    "valid_until_event",
];
const EXTENSIONS: &[&str] = &[
    "allowed_types",
    "allowed_statuses",
    "allowed_review_states",
    "allowed_sensitivities",
    "allowed_freshness",
];
const REQUIREMENTS: &[&str] = &[
    "active_retrieval",
    "required_fields",
    "sensitivity",
    "source_reference_shape",
    "review_rules",
];
const ALLOW_LISTS: &[(&str, &[&str], &str, &str)] = &[
    (
        "allowed_types",
        TYPES,
        "type",
        "scope_schema.type_not_allowed",
    ),
    (
        "allowed_statuses",
        STATUS,
        "openkit_status",
        "scope_schema.status_not_allowed",
    ),
    (
        "allowed_review_states",
        REVIEW,
        "review_state",
        "scope_schema.review_state_not_allowed",
    ),
    (
        "allowed_sensitivities",
        SENSITIVITY,
        "sensitivity",
        "scope_schema.sensitivity_not_allowed",
    ),
    (
        "allowed_freshness",
        FRESHNESS,
        "freshness",
        "scope_schema.freshness_not_allowed",
    ),
];

/// A parsed and checked schema, with only the policies this validator implements.
pub(super) struct ScopeSchema {
    allowed: BTreeMap<&'static str, BTreeSet<String>>,
    authoring: BTreeMap<String, Vec<&'static str>>,
    fired_events: BTreeSet<String>,
}

impl ScopeSchema {
    /// Loads the optional project policy or uses the pinned OpenKit default.
    /// An unreadable or invalid supplied policy cannot silently fall back to defaults.
    pub(super) fn load(schema: Option<&str>, report: &mut Report) -> Option<Self> {
        let mut result = Self {
            allowed: BTreeMap::new(),
            authoring: BTreeMap::new(),
            fired_events: BTreeSet::new(),
        };
        let Some(schema) = schema else {
            for &(_, choices, field, _) in ALLOW_LISTS {
                let choices = choices
                    .iter()
                    .copied()
                    .filter(|value| *value != "restricted");
                result
                    .allowed
                    .insert(field, choices.map(str::to_owned).collect());
            }
            return Some(result);
        };
        let Ok(fields) =
            yaml::mapping(schema).inspect_err(|code| report.error(code, "scope_schema"))
        else {
            return None;
        };
        let error_count = report.errors.len();
        match string(fields.get("schema_version")) {
            None => report.error("scope_schema.missing_schema_version", "schema_version"),
            Some(VERSION) => {}
            Some(_) => report.error("scope_schema.version_mismatch", "schema_version"),
        }
        if fields.contains_key("status") && string(fields.get("status")) != Some("active") {
            report.error("scope_schema.unsupported_governance_value", "status");
        }
        if fields.contains_key("maintainer") && string(fields.get("maintainer")).is_none() {
            report.error("scope_schema.invalid_metadata", "maintainer");
        }
        for field in ["created_at", "updated_at"] {
            if fields.contains_key(field) && !string(fields.get(field)).is_some_and(timestamp) {
                report.error("scope_schema.invalid_metadata", field);
            }
        }
        for (field, supported, complete) in [
            ("extension_points", EXTENSIONS, false),
            ("validation_rules", &[PROFILE][..], true),
            ("review_requirements", REQUIREMENTS, true),
        ] {
            if fields.contains_key(field)
                && !strings(fields.get(field)).is_some_and(|values| {
                    values.iter().all(|value| supported.contains(value))
                        && (!complete || supported.iter().all(|value| values.contains(value)))
                })
            {
                report.error("scope_schema.unsupported_governance_value", field);
            }
        }
        if let Some(features) = fields.get("requiredFeatures") {
            validate_features(features, "requiredFeatures", report);
        }
        for &(key, known, field, _) in ALLOW_LISTS {
            let Some(values) = strings(fields.get(key)) else {
                report.error("scope_schema.invalid_list_field", key);
                continue;
            };
            if values.is_empty() {
                report.error("scope_schema.empty_allowed_values", key);
            }
            if field == "type"
                && values
                    .iter()
                    .any(|value| matches!(*value, "Procedure" | "Playbook"))
            {
                report.error("scope_schema.procedure_owned_by_skill", key);
            }
            // As in OpenKit, a scope may opt in to additional domain types by name.
            if field != "type" && values.iter().any(|value| !known.contains(value)) {
                report.error("scope_schema.unsupported_governance_value", key);
            }
            result
                .allowed
                .insert(field, values.into_iter().map(str::to_owned).collect());
        }
        if let Some(events) = fields.get("fired_events") {
            match strings(Some(events)) {
                Some(values) => {
                    result.fired_events = values.into_iter().map(str::to_owned).collect()
                }
                None => report.error("scope_schema.invalid_list_field", "fired_events"),
            }
        }
        if let Some(authoring) = fields.get("required_authoring_fields") {
            if let Some(mapping) = authoring.as_mapping() {
                for (kind, fields) in mapping {
                    let Some(kind) = kind.as_str().filter(|name| {
                        result
                            .allowed
                            .get("type")
                            .is_some_and(|choices| choices.contains(*name))
                    }) else {
                        report.error(
                            "scope_schema.invalid_authoring_fields",
                            "required_authoring_fields",
                        );
                        continue;
                    };
                    let Some(names) = strings(Some(fields)).and_then(|values| {
                        values
                            .into_iter()
                            .map(|name| ADDITIVE.iter().copied().find(|field| *field == name))
                            .collect()
                    }) else {
                        report.error(
                            "scope_schema.invalid_authoring_fields",
                            "required_authoring_fields",
                        );
                        continue;
                    };
                    result.authoring.insert(kind.to_owned(), names);
                }
            } else {
                report.error(
                    "scope_schema.invalid_authoring_fields",
                    "required_authoring_fields",
                );
            }
        }
        (error_count == report.errors.len()).then_some(result)
    }

    /// Checks that all three BWM domain types are permitted by the parsed schema.
    pub(super) fn allows_bwm(&self) -> bool {
        ["Claim", "Effect", "Objective"]
            .iter()
            .all(|kind| self.allowed["type"].contains(*kind))
    }

    /// Applies domain checks, scope narrowing, and any explicitly enabled authoring rules.
    pub(super) fn validate(&self, fields: &Mapping, check: Check, report: &mut Report) {
        let kind = string(fields.get("type"));
        if matches!(kind, Some("Procedure" | "Playbook")) {
            report.error("scope_schema.procedure_owned_by_skill", "type");
        }
        if matches!(kind, Some("Rule" | "Effect" | "Objective"))
            && !strings(fields.get("applies_to")).is_some_and(|values| !values.is_empty())
        {
            report.error("scope_schema.invalid_applies_to", "applies_to");
        }
        if kind == Some("Effect") {
            if string(fields.get("basis")).is_none() {
                report.error("scope_schema.invalid_effect_basis", "basis");
            }
            if !string(fields.get("last_checked_at")).is_some_and(timestamp) {
                report.error("scope_schema.invalid_effect_last_check", "last_checked_at");
            }
        }
        if kind == Some("Claim")
            && !fields
                .get("confidence")
                .and_then(Value::as_f64)
                .is_some_and(|number| (0.0..=1.0).contains(&number))
        {
            report.error("scope_schema.invalid_confidence", "confidence");
        }
        if matches!(kind, Some("Claim" | "Observation"))
            && let Some(conflict) = fields.get("conflict_status")
            && !matches!(conflict.as_str(), Some("unresolved" | "resolved"))
        {
            report.error("scope_schema.invalid_conflict_status", "conflict_status");
        }
        if kind == Some("Observation")
            && (fields.contains_key("conflict_status") || fields.contains_key("subject_refs"))
            && !strings(fields.get("subject_refs")).is_some_and(|values| {
                !values.is_empty()
                    && values
                        .iter()
                        .all(|value| references::openkit_reference(value, false))
            })
        {
            report.error("scope_schema.invalid_conflict_subjects", "subject_refs");
        }
        for &(_, _, field, code) in ALLOW_LISTS {
            if let Some(value) = string(fields.get(field))
                && !self.allowed[field].contains(value)
            {
                report.error(code, field);
            }
        }
        if string(fields.get("schema_version")) != Some(VERSION) {
            report.error("scope_schema.version_mismatch", "schema_version");
        }
        if let Some(value) = fields.get("supersedes")
            && !strings(Some(value)).is_some_and(|ids| ids.iter().all(|id| references::page_id(id)))
        {
            report.error("scope_schema.invalid_supersedes", "supersedes");
        }
        if let Some(value) = fields.get("decision_level")
            && !matches!(value.as_str(), Some("L0" | "L1" | "L2"))
        {
            report.error("scope_schema.invalid_decision_level", "decision_level");
        }
        if let Some(value) = fields.get("enforced_by")
            && !strings(Some(value)).is_some_and(|entries| {
                entries == ["none"]
                    || (!entries.is_empty()
                        && entries.iter().all(|entry| {
                            entry
                                .strip_prefix("check:")
                                .is_some_and(|target| !target.trim().is_empty())
                        }))
            })
        {
            report.error("scope_schema.invalid_enforced_by", "enforced_by");
        }
        if let Some(value) = fields.get("review_by")
            && !string(Some(value)).is_some_and(timestamp)
        {
            report.error("scope_schema.invalid_review_by", "review_by");
        }
        if let Some(value) = fields.get("valid_until_event") {
            match string(Some(value)) {
                None => report.error(
                    "scope_schema.invalid_valid_until_event",
                    "valid_until_event",
                ),
                Some(key) if self.fired_events.contains(key) => report.fired_event = Some(true),
                Some(_) => {}
            }
        }
        if check == Check::Authoring
            && let Some(required) = kind.and_then(|kind| self.authoring.get(kind))
        {
            for &field in required {
                if !fields.contains_key(field) {
                    report.error("scope_schema.missing_authoring_field", field);
                }
            }
        }
    }
}
