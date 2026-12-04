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
    let index = "---\r\nokf_version: \"0.2\"\r\n---\r\n# Index\r\n";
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
