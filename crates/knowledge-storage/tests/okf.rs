//! Public conformance checks for the portable OKF profile and local schema.

use knowledge_storage::okf::{
    Check, Conformance, Diagnostic, Report, inspect_published_page, validate, workspace_id,
};
use uuid::Uuid;

const LIBRARY: Uuid = Uuid::from_u128(0x3615329f_98aa_4041_a10f_aa26532ce75d);
const SCHEMA: &str = "schema_version: openkit-scope-knowledge-schema-v1
allowed_types: [Entity, Rule, Effect, Observation]
allowed_statuses: [active]
allowed_review_states: [user-authored]
allowed_sensitivities: [normal]
allowed_freshness: [current]
fired_events: ['tag:v0.2.0']
required_authoring_fields: {Rule: [enforced_by]}
";

/// Builds an otherwise conforming active page for focused field checks.
fn page(kind: &str, fields: &str, body: &str) -> String {
    format!(
        "---
type: {kind}
title: Test page
schema_version: openkit-scope-knowledge-schema-v1
openkit_status: active
scope: {{kind: workspace, workspaceId: {}}}
required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]
source_refs: []
review_state: user-authored
sensitivity: normal
freshness: current
created_at: 2026-12-04T00:00Z
updated_at: 2026-12-04T00:00:00.301+11:00
{fields}---
{body}",
        workspace_id(LIBRARY),
    )
}

/// Checks for one stable reason without depending on diagnostic order.
fn error(report: &Report, code: &'static str, field: &'static str) {
    assert_eq!(report.conformance, Conformance::Invalid);
    assert!(
        report.errors.contains(&Diagnostic {
            code,
            field: Some(field)
        }),
        "{report:?}"
    );
}

/// A project can require enforcement for new Rules without changing existing conformance.
#[test]
fn authoring_requirements_are_explicit_and_existing_values_remain_unknown() {
    let unknown = page("Rule", "applies_to: [build]\n", "# Rule\n");
    let existing = validate(
        LIBRARY,
        "rule.md",
        &unknown,
        Some(SCHEMA),
        Check::Existing,
        |_| false,
    );
    assert_eq!(existing.conformance, Conformance::ScopeSchemaValid);
    assert_eq!(existing.fired_event, None);
    let without_schema = validate(LIBRARY, "rule.md", &unknown, None, Check::Authoring, |_| {
        false
    });
    assert_eq!(without_schema.conformance, Conformance::ScopeSchemaValid);
    let authoring = validate(
        LIBRARY,
        "rule.md",
        &unknown,
        Some(SCHEMA),
        Check::Authoring,
        |_| false,
    );
    error(
        &authoring,
        "scope_schema.missing_authoring_field",
        "enforced_by",
    );
    let known = page(
        "Rule",
        "applies_to: [build]\nenforced_by: [none]\nvalid_until_event: 'tag:v0.2.0'\n",
        "# Rule\n",
    );
    let authoring = validate(
        LIBRARY,
        "rule.md",
        &known,
        Some(SCHEMA),
        Check::Authoring,
        |_| false,
    );
    assert_eq!(authoring.conformance, Conformance::ScopeSchemaValid);
    assert_eq!(authoring.fired_event, Some(true));
}

/// Existing pages remain readable until their clock or published event deadline takes effect.
#[test]
fn published_eligibility_uses_the_selected_event_state_and_exact_expiry_boundary() {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};

    let text = page(
        "Rule",
        "applies_to: [build]\nstale_after: 2026-12-05T00:00+11:00\nvalid_until_event: 'tag:v0.2.0'\n",
        "# Rule\n",
    );
    let before = OffsetDateTime::parse("2026-12-04T12:59:59Z", &Rfc3339).unwrap();
    let expiry = OffsetDateTime::parse("2026-12-04T13:00:00Z", &Rfc3339).unwrap();
    let pending_schema = SCHEMA.replace("['tag:v0.2.0']", "[]");
    let pending =
        inspect_published_page(LIBRARY, "rule.md", &text, Some(&pending_schema), |_| false)
            .unwrap();
    assert!(pending.eligible(before, false));
    assert!(!pending.eligible(expiry, false));
    assert!(pending.eligible(expiry, true));
    let fired = inspect_published_page(LIBRARY, "rule.md", &text, Some(SCHEMA), |_| false).unwrap();
    assert!(!fired.eligible(before, false));
    assert!(fired.eligible(before, true));
}

/// Profile, domain and schema diagnostics identify the governing field.
#[test]
fn invalid_governance_and_domain_values_fail_conformance() {
    for (kind, fields, code, field) in [
        ("Rule", "", "scope_schema.invalid_applies_to", "applies_to"),
        (
            "Procedure",
            "",
            "scope_schema.procedure_owned_by_skill",
            "type",
        ),
        (
            "Playbook",
            "",
            "scope_schema.procedure_owned_by_skill",
            "type",
        ),
        (
            "Effect",
            "applies_to: [build]\nbasis: Measured\nlast_checked_at: 2026-02-30T00:00Z\n",
            "scope_schema.invalid_effect_last_check",
            "last_checked_at",
        ),
        (
            "Claim",
            "confidence: 1.1\n",
            "scope_schema.invalid_confidence",
            "confidence",
        ),
        (
            "Observation",
            "conflict_status: unresolved\nsubject_refs: [https://example.test/page]\n",
            "scope_schema.invalid_conflict_subjects",
            "subject_refs",
        ),
        (
            "Entity",
            "status: active\n",
            "profile.status_projection_mismatch",
            "status",
        ),
        (
            "Rule",
            "applies_to: [build]\nenforced_by: [none, 'check:build']\n",
            "scope_schema.invalid_enforced_by",
            "enforced_by",
        ),
    ] {
        let text = page(kind, fields, "# Page\n");
        let report = validate(LIBRARY, "page.md", &text, None, Check::Existing, |_| false);
        error(&report, code, field);
    }
    let claim = page("Claim", "confidence: 0.5\n", "# Claim\n");
    let narrowed = validate(
        LIBRARY,
        "claim.md",
        &claim,
        Some(SCHEMA),
        Check::Existing,
        |_| false,
    );
    error(&narrowed, "scope_schema.type_not_allowed", "type");
}

/// Links use bundle paths and citations use source labels even without a footnote definition.
#[test]
fn link_and_citation_checks_use_markdown_events_and_owned_targets() {
    let text = page(
        "Entity",
        "sources: [{id: evidence, resource: ./near.md, ext: {rank: 42}}]\n",
        "Text.[^evidence]\n\n[A](/root.md) [B](./near.md#tag) [C](./missing.md)\n\n`[^literal]`\n",
    );
    let mut targets = Vec::new();
    let report = validate(
        LIBRARY,
        "nested/page.md",
        &text,
        None,
        Check::Existing,
        |target| {
            targets.push(target.to_owned());
            target != "nested/missing.md"
        },
    );
    assert_eq!(report.conformance, Conformance::ScopeSchemaValid);
    assert_eq!(targets, ["nested/near.md", "root.md", "nested/missing.md"]);
    assert_eq!(
        report.warnings,
        [Diagnostic {
            code: "okf.unresolved_link",
            field: Some("body")
        }]
    );

    let text = page(
        "Entity",
        "",
        "Text.[^missing]\n\n[Escape](%2E%2E/%2E%2E/other.md)\n",
    );
    let report = validate(
        LIBRARY,
        "nested/page.md",
        &text,
        None,
        Check::Existing,
        |_| panic!("an escaped target cannot reach the library reader"),
    );
    error(&report, "okf.link_outside_bundle", "body");
    error(&report, "okf.unknown_source_id", "sources");
}

/// The version marker belongs to the bundle root and the log keeps newest entries first.
#[test]
fn reserved_documents_have_their_own_structure() {
    let crlf_index = "---\r\nokf_version: \"0.2\"\r\n---\r\n# Index\r\n";
    let root = validate(
        LIBRARY,
        "index.md",
        crlf_index,
        None,
        Check::Existing,
        |_| false,
    );
    error(&root, "okf.invalid_index_frontmatter", "okf_version");

    let index = "---\nokf_version: \"0.2\"\n---\n# Index\n";
    let root = validate(LIBRARY, "index.md", index, None, Check::Existing, |_| false);
    assert_eq!(root.conformance, Conformance::Reserved);
    let nested = validate(
        LIBRARY,
        "dir/index.md",
        index,
        None,
        Check::Existing,
        |_| false,
    );
    error(&nested, "okf.reserved_frontmatter", "frontmatter");

    let log = "# Log\n\n## 2026-12-04\n* First\n\n## 2026-12-05\n* Second\n";
    let report = validate(LIBRARY, "log.md", log, None, Check::Existing, |_| false);
    error(&report, "okf.invalid_log_structure", "body");
}

/// Concept framing requires exact LF delimiters and preserves the original body.
#[test]
fn concept_frontmatter_requires_two_lf_delimiter_boundaries() {
    let page = page("Entity", "", "# Entity\r\n");
    let valid = validate(LIBRARY, "entity.md", &page, None, Check::Existing, |_| {
        false
    });
    assert_eq!(valid.conformance, Conformance::ScopeSchemaValid);

    let crlf = page.replace('\n', "\r\n");
    let report = validate(LIBRARY, "entity.md", &crlf, None, Check::Existing, |_| {
        false
    });
    error(&report, "okf.missing_frontmatter", "frontmatter");
}

/// The closing delimiter needs an independent preceding LF and a trailing LF.
#[test]
fn reserved_frontmatter_closing_line_must_be_complete() {
    check_reserved(
        "index.md",
        &[
            (
                "---\nokf_version: \"0.2\"\n---",
                Some(("okf.unclosed_frontmatter", "frontmatter")),
            ),
            (
                "---\nokf_version: \"0.2\"\n---\r\n# Index\n",
                Some(("okf.unclosed_frontmatter", "frontmatter")),
            ),
            (
                "---\n---\n# Index\n",
                Some(("okf.unclosed_frontmatter", "frontmatter")),
            ),
            (
                "---\n# Comment\r\nokf_version: \"0.2\"\n---\n# Index\r\n",
                None,
            ),
        ],
    );
}

/// Checks the parser's reserved-index paths and the notebook's root version rule.
#[test]
fn reserved_index_frontmatter_follows_concept_id_and_notebook_root() {
    let versioned = "---\nokf_version: \"0.2\"\n---\n# Index\n";
    check_reserved(
        "index.md",
        &[
            (
                "# Index\n",
                Some(("okf.invalid_index_frontmatter", "okf_version")),
            ),
            (
                "---\nokf_version: 0.2\n---\n# Index\n",
                Some(("okf.invalid_index_frontmatter", "okf_version")),
            ),
            (
                "---\nokf_version: \"0.2\"\nextension: value\n---\n# Index\n",
                Some(("okf.invalid_index_frontmatter", "okf_version")),
            ),
            (
                "---\n[0.2]\n---\n# Index\n",
                Some(("okf.frontmatter_not_mapping", "frontmatter")),
            ),
        ],
    );
    check_reserved(
        "pages/index.md",
        &[(versioned, Some(("okf.reserved_frontmatter", "frontmatter")))],
    );
    check_reserved(
        "nested/pages/index.md",
        &[(versioned, None), ("# Index\n", None)],
    );
    check_reserved(
        "nested/index.md",
        &[("---\r\nokf_version: \"0.2\"\r\n---\r\n# Index\r\n", None)],
    );
    check_reserved(
        "log.md",
        &[(
            "---\nkey: value\n---\n# Log\n## 2026-12-04\n* Entry\n",
            Some(("okf.reserved_frontmatter", "frontmatter")),
        )],
    );
}

/// Index headings use OpenKit's multiline textual grammar.
#[test]
fn reserved_index_requires_a_nonempty_atx_heading_match() {
    const STRUCTURE: Option<(&str, &str)> = Some(("okf.invalid_index_structure", "body"));
    check_reserved(
        "nested/index.md",
        &[
            ("# \n", STRUCTURE),
            ("Index\n=====\n", STRUCTURE),
            ("  ## Index\n", STRUCTURE),
            ("> ## Index\n", STRUCTURE),
            ("####### Index\n", STRUCTURE),
            ("##\u{0085}Index\n", STRUCTURE),
            ("# #\n", None),
            ("###### Index\n", None),
            ("```\n## Index\n```\n", None),
            ("---\r# Index\r", None),
            ("Text\u{2028}##\u{feff}Index\u{2029}", None),
            ("##\nIndex\n", None),
        ],
    );
}

/// Log headings and entries use source text and require a group for each matched date.
#[test]
fn reserved_log_checks_literal_heading_and_entry_patterns() {
    const STRUCTURE: Option<(&str, &str)> = Some(("okf.invalid_log_structure", "body"));
    check_reserved(
        "log.md",
        &[
            ("Log\n===\n## 2026-12-04\n* Entry\n", STRUCTURE),
            ("  # Log\n## 2026-12-04\n* Entry\n", STRUCTURE),
            ("# Log\n## *2026-12-04*\n* Entry\n", STRUCTURE),
            ("# Log\n## 2026-12-04 ##\n* Entry\n", STRUCTURE),
            ("# Log\n## 2026-12-04 \n* Entry\n", STRUCTURE),
            ("# Log\n  ## 2026-12-04\n* Entry\n", STRUCTURE),
            ("# Log\n## 2026-12-04\n- Entry\n", STRUCTURE),
            ("# Log\n## 2026-12-04\n+ Entry\n", STRUCTURE),
            ("# Log\n## 2026-12-04\n1. Entry\n", STRUCTURE),
            ("# Log\n## 2026-12-04\n* \n", STRUCTURE),
            ("# Log\n## 2026-12-04\n  * Entry\n", STRUCTURE),
            ("# Log\n* Entry\n## 2026-12-04\n", STRUCTURE),
            ("# Log\n## 2026-12-04\n* Entry\n##    \n", STRUCTURE),
            ("# Log\n## 2026-12-04\n* Entry\n## \n", None),
            ("# \n## 2026-12-04\n* Entry\n", None),
            ("```\n# Log\n## 2026-12-04\n* Entry\n```", None),
            ("# Log\n##\u{feff}2026-12-04\n*\u{a0}Entry\n", None),
        ],
    );
}

/// Log date and entry checks split on LF while the title uses multiline anchors.
#[test]
fn reserved_log_distinguishes_crlf_title_date_and_entry_lines() {
    const STRUCTURE: Option<(&str, &str)> = Some(("okf.invalid_log_structure", "body"));
    check_reserved(
        "dir/log.md",
        &[
            ("# Log\r\n## 2026-12-04\n* Entry\n", None),
            ("# Log\n## 2026-12-04\r\n* Entry\n", STRUCTURE),
            ("# Log\n## 2026-12-04\n* Entry\r\n", STRUCTURE),
            ("# Log\n## 2026-12-04\u{2028}\n* Entry\n", STRUCTURE),
            ("# Log\n## 2026-12-04\n* Entry\u{2029}\n", STRUCTURE),
            (
                "# Log\n## 2026-12-03\n* Entry\n## 2026-12-04\r\n* Entry\n",
                None,
            ),
            ("# Log\n## 2026-12-03\n* Entry\n## \r\n", None),
        ],
    );
}

/// Dates must round-trip as Gregorian dates and every group needs an entry.
#[test]
fn reserved_log_requires_valid_nonincreasing_dates() {
    const STRUCTURE: Option<(&str, &str)> = Some(("okf.invalid_log_structure", "body"));
    check_reserved(
        "log.md",
        &[
            ("# Log\n## 2026-2-01\n* Entry\n", STRUCTURE),
            ("# Log\n## 2026-02-29\n* Entry\n", STRUCTURE),
            ("# Log\n## 2024-02-29\n## 0000-02-29\n* Entry\n", STRUCTURE),
            (
                "# Log\n## 2024-02-29\n* Entry\n## 2024-02-29\n* Entry\n## 0000-02-29\n* Entry\n",
                None,
            ),
        ],
    );
}

/// Checks every synthetic case and shows their reports together when any verdict differs.
fn check_reserved(path: &str, cases: &[(&str, Option<(&'static str, &'static str)>)]) {
    let mut mismatches = Vec::new();
    for &(text, expected) in cases {
        let report = validate(LIBRARY, path, text, None, Check::Existing, |_| false);
        let matches = match expected {
            Some((code, field)) => {
                report.conformance == Conformance::Invalid
                    && report.errors.contains(&Diagnostic {
                        code,
                        field: Some(field),
                    })
            }
            None => report.conformance == Conformance::Reserved && report.errors.is_empty(),
        };
        if !matches {
            mismatches.push((text, expected, report));
        }
    }
    assert!(mismatches.is_empty(), "{path}: {mismatches:#?}");
}

/// Malformed or over-expanded YAML fails without silently choosing a default schema.
#[test]
fn yaml_checks_reject_duplicate_keys_and_bound_alias_expansion() {
    let text = page("Entity", "title: Duplicate\n", "# Page\n");
    let report = validate(LIBRARY, "page.md", &text, None, Check::Existing, |_| false);
    error(&report, "okf.invalid_yaml", "frontmatter");

    let fields = format!(
        "x-text: &text {}\nx-expanded: [{}]\n",
        "a".repeat(4096),
        vec!["*text"; 300].join(", ")
    );
    let text = page("Entity", &fields, "# Page\n");
    let report = validate(LIBRARY, "page.md", &text, None, Check::Existing, |_| false);
    error(&report, "okf.invalid_yaml", "frontmatter");

    let text = page("Entity", "", "# Page\n");
    let report = validate(
        LIBRARY,
        "page.md",
        &text,
        Some("[]"),
        Check::Existing,
        |_| false,
    );
    error(&report, "okf.frontmatter_not_mapping", "scope_schema");
}

/// Lifecycle inspection retains the sensitivity, review and conflict gates and shares freshness policy.
#[test]
fn published_page_governance_predicates_are_independent() {
    let base = page("Rule", "applies_to: [build]\n", "# Governed\n");
    let restricted_schema = SCHEMA.replace(
        "allowed_sensitivities: [normal]",
        "allowed_sensitivities: [restricted]",
    );
    let now = time::OffsetDateTime::UNIX_EPOCH;
    for (field, old, value, default, inactive) in [
        ("sensitivity", "normal", "public", true, true),
        ("sensitivity", "normal", "internal", true, true),
        ("sensitivity", "normal", "restricted", false, false),
        ("sensitivity", "normal", "confidential", false, false),
        ("review_state", "user-authored", "accepted", true, true),
        (
            "review_state",
            "user-authored",
            "needs-review",
            false,
            false,
        ),
        ("review_state", "user-authored", "unreviewed", false, false),
        ("review_state", "user-authored", "delegated", false, false),
        ("review_state", "user-authored", "rejected", false, false),
        ("review_state", "user-authored", "deferred", false, false),
        ("freshness", "current", "stale", false, true),
        ("freshness", "current", "expired", false, true),
        ("openkit_status", "active", "draft", false, true),
        ("openkit_status", "active", "archived", false, true),
        ("openkit_status", "active", "superseded", false, true),
        ("openkit_status", "active", "invalid", false, false),
        ("openkit_status", "active", "deleted", false, false),
    ] {
        let new_state = if field == "openkit_status" {
            let status = if value == "draft" {
                "draft"
            } else {
                "deprecated"
            };
            format!("{field}: {value}\nstatus: {status}\n")
        } else {
            format!("{field}: {value}\n")
        };
        let input = base.replace(&format!("{field}: {old}\n"), &new_state);
        let schema = (value == "restricted").then_some(restricted_schema.as_str());
        let published = inspect_published_page(LIBRARY, "rule.md", &input, schema, |_| false)
            .unwrap_or_else(|| panic!("{field} {value} did not conform"));
        assert_eq!(published.eligible(now, false), default, "{field} {value}");
        assert_eq!(published.eligible(now, true), inactive, "{field} {value}");
    }
    let reference = format!(
        "openkit:page/workspace/{}/kb_018fd2fb-90e5-7000-8000-000000000001/target",
        workspace_id(LIBRARY)
    );
    let observation = page(
        "Observation",
        &format!("conflict_status: unresolved\nsubject_refs: ['{reference}']\n"),
        "# Conflict\n",
    );
    let no_conflict = observation.replace("unresolved", "resolved");
    let resolved =
        inspect_published_page(LIBRARY, "observation.md", &no_conflict, None, |_| false).unwrap();
    assert!(resolved.eligible(now, false));
    assert!(resolved.conflict_subjects.is_empty());
    for status in ["active", "draft", "archived"] {
        let standard = match status {
            "active" => "stable",
            "draft" => "draft",
            _ => "deprecated",
        };
        let input = observation.replace(
            "openkit_status: active",
            &format!("openkit_status: {status}\nstatus: {standard}"),
        );
        let published =
            inspect_published_page(LIBRARY, "observation.md", &input, None, |_| false).unwrap();
        assert!(!published.eligible(now, false));
        assert!(!published.eligible(now, true));
        if status == "archived" {
            assert!(published.conflict_subjects.is_empty());
        } else {
            assert_eq!(published.conflict_subjects, [reference.as_str()]);
        }
    }
    let claim = page(
        "Claim",
        "confidence: 0.5\nconflict_status: unresolved\n",
        "# Claim\n",
    );
    let claim = inspect_published_page(LIBRARY, "claim.md", &claim, None, |_| false).unwrap();
    assert!(!claim.eligible(now, true));
    assert!(claim.conflict_subjects.is_empty());
}

/// The governed resolver keeps canonical identity and the optional digest as separate facts.
#[test]
fn published_reference_resolution_retains_canonical_pins() {
    use knowledge_storage::okf::{page_reference, registered_source_reference};
    let workspace = workspace_id(LIBRARY);
    let link = format!(
        "openkit:page/workspace/{workspace}/kb_018fd2fb-90e5-7000-8000-000000000001/nested/a%20page"
    );
    let pin = "a".repeat(64);
    let authored = format!("{link}@sha256:{pin}");
    let reference = page_reference(&authored, &workspace).unwrap();
    assert_eq!(reference.path, "pages/nested/a page.md");
    assert_eq!(reference.pin, Some(pin.as_str()));
    assert!(reference.matches_digest(&pin));
    assert!(!reference.matches_digest(&"b".repeat(64)));
    assert!(page_reference(&link, &workspace).unwrap().pin.is_none());
    assert!(page_reference(&authored, &workspace_id(Uuid::nil())).is_none());
    assert!(page_reference(&format!("{link}@sha256:bad"), &workspace).is_none());

    let source = "ks_018fd2fb-90e5-7000-8000-000000000001";
    assert_eq!(
        registered_source_reference(&format!("source:{source}")),
        Some((source, None))
    );
    assert_eq!(
        registered_source_reference(&format!("source:{source}@sha256:{pin}")),
        Some((source, Some(pin.as_str())))
    );
    assert!(registered_source_reference(&format!("source:{source}@sha256:bad")).is_none());
}
