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

const SCHEMA_V2: &str = "schema_version: openkit-scope-knowledge-schema-v2
status: \"active\"
allowed_types: [Entity, Rule, Decision, Observation, SourceSummary, Claim, Effect, Objective, Topic, KnowledgePage, Lesson, Proposal, Index, Log]
allowed_statuses: [draft, stable, deprecated]
allowed_review_states: [user-authored, delegated, accepted]
allowed_sensitivities: [public, normal, internal, confidential]
allowed_freshness: [evergreen, stale, unknown]
validation_rules: [openkit-knowledge-profile-v2]
fired_events: ['tag:v0.3.0']
required_authoring_fields: {Rule: [enforced_by]}
";

/// Builds a conforming OKF 0.3 (OpenKit profile v2) page for focused field and lifecycle checks.
fn page_v2(kind: &str, status: &str, extra: &str, body: &str) -> String {
    format!(
        "---
type: {kind}
title: Shared notebook rule
status: {status}
sources:
  - id: basis
    resource: openkit:page/workspace/{}/kb_018fd2fb-90e5-7000-8000-000000000001/rules/ground
    x-acme-source-rank: 42
generated: {{ by: \"human:curator\", at: \"2026-12-20T09:00:00Z\", x-acme-run: r7 }}
x-openkit-schema-version: openkit-scope-knowledge-schema-v2
x-openkit-scope: {{ kind: workspace, workspaceId: {} }}
x-openkit-required-features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]
x-openkit-review-state: accepted
x-openkit-sensitivity: normal
x-openkit-freshness: evergreen
{extra}---
{body}",
        workspace_id(LIBRARY),
        workspace_id(LIBRARY),
    )
}

/// OKF 0.3 root index admits bundle metadata and extensions while rejecting nested frontmatter.
#[test]
fn okf_0_3_reserved_documents_match_openkit_rules() {
    use knowledge_storage::okf::{Convention, validate_with_convention};

    let root_with_meta = "---
okf_version: \"0.3\"
title: Team notebook
description: Shared rules and decisions for one Workspace.
license: CC-BY-4.0
x-acme-owner: platform
---
# Team Knowledge

* [Rules](rules/index.md)
";
    let report = validate_with_convention(
        Convention::V0_3,
        LIBRARY,
        "index.md",
        root_with_meta,
        None,
        Check::Existing,
        |_| true,
    );
    assert_eq!(report.conformance, Conformance::Reserved);
    assert!(report.errors.is_empty());

    let root_bare = "# Team Knowledge\n";
    let bare_report = validate_with_convention(
        Convention::V0_3,
        LIBRARY,
        "index.md",
        root_bare,
        None,
        Check::Existing,
        |_| false,
    );
    assert_eq!(bare_report.conformance, Conformance::Reserved);

    let future_version = "---\nokf_version: \"0.4\"\ntitle: Future\n---\n# Future\n";
    let future_report = validate_with_convention(
        Convention::V0_3,
        LIBRARY,
        "index.md",
        future_version,
        None,
        Check::Existing,
        |_| false,
    );
    assert_eq!(future_report.conformance, Conformance::Reserved);

    let bad_title = "---\nokf_version: \"0.3\"\ntitle: 42\n---\n# Index\n";
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "index.md",
            bad_title,
            None,
            Check::Existing,
            |_| false,
        ),
        "okf.invalid_index_frontmatter",
        "title",
    );

    let nested_pages = validate_with_convention(
        Convention::V0_3,
        LIBRARY,
        "guide/pages/index.md",
        root_with_meta,
        None,
        Check::Existing,
        |_| false,
    );
    error(&nested_pages, "okf.reserved_frontmatter", "frontmatter");

    let log_valid = "# Update Log\n\n## 2026-12-26\n* **Update**: Synced notebook.\n";
    let log_report = validate_with_convention(
        Convention::V0_3,
        LIBRARY,
        "log.md",
        log_valid,
        None,
        Check::Existing,
        |_| false,
    );
    assert_eq!(log_report.conformance, Conformance::Reserved);
}

/// OKF 0.3 pages distinguish active rules, deprecated/superseded pages, restricted pages, and trust tiers.
#[test]
fn okf_0_3_shared_examples_validate_and_project_lifecycle_and_trust() {
    use knowledge_storage::okf::{
        Convention, TrustTier, inspect_published_page_with_convention,
        local_rg_page_current_with_convention, observation_conflict_subjects_with_convention,
        schema_allows_bwm_with_convention, validate_scope_schema_with_convention,
        validate_with_convention,
    };
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};

    assert_eq!(
        validate_scope_schema_with_convention(Convention::V0_3, LIBRARY, SCHEMA_V2).conformance,
        Conformance::ScopeSchemaValid
    );
    assert!(schema_allows_bwm_with_convention(
        Convention::V0_3,
        SCHEMA_V2
    ));

    let now = OffsetDateTime::parse("2026-12-27T00:00:00Z", &Rfc3339).unwrap();

    // Active scoped Rule with applicability, citation, relative and root links, and unknown keys.
    let active_rule = page_v2(
        "Rule",
        "stable",
        "x-openkit-applies-to: [check:calibration]\n\
         verified:\n  - { by: \"human:reviewer\", at: \"2026-12-21T09:00:00Z\", x-ticket: T-1 }\n\
         scope: ordinary-unknown-key\n\
         freshness: quarterly\n\
         x-openkit-future-note: kept\n",
        "# Calibration rule\n\nEvidence.[^basis]\n\n[Rel](./ground.md) [Root](/rules/ground.md)\n",
    );
    let mut probed = Vec::new();
    let rule_page = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "rules/calibration.md",
        &active_rule,
        Some(SCHEMA_V2),
        |target| {
            probed.push(target.to_owned());
            target == "rules/ground.md"
        },
    )
    .expect("active v2 Rule must conform");
    assert_eq!(probed, ["rules/ground.md"]);
    assert!(rule_page.is_rule);
    assert_eq!(rule_page.status, "stable");
    assert_eq!(rule_page.openkit_status, "active");
    assert_eq!(rule_page.applies_to, ["check:calibration"]);
    assert_eq!(rule_page.trust_tier, TrustTier::HumanReviewed);
    assert!(rule_page.visible_sensitivity());
    assert!(rule_page.eligible(now, false));
    assert!(local_rg_page_current_with_convention(
        Convention::V0_3,
        LIBRARY,
        "rules/calibration.md",
        &active_rule,
        Some(SCHEMA_V2),
        now,
        |_| true,
    ));

    // Deprecated page with a successor projects to superseded and cannot become active.
    let deprecated = page_v2(
        "Decision",
        "deprecated",
        "superseded_by: /decisions/current.md\n\
         verified: { by: \"human:older\", at: \"2026-12-19T00:00:00Z\" }\n",
        "# Old decision\n",
    );
    let retired = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "decisions/old.md",
        &deprecated,
        Some(SCHEMA_V2),
        |target| target == "decisions/current.md",
    )
    .expect("deprecated page with successor must conform");
    assert_eq!(retired.status, "deprecated");
    assert_eq!(retired.openkit_status, "superseded");
    assert_eq!(
        retired.superseded_by.as_deref(),
        Some("/decisions/current.md")
    );
    // Older verification before generated.at stays as history and yields Unverified.
    assert_eq!(retired.trust_tier, TrustTier::Unverified);
    assert!(!retired.eligible(now, false));
    assert!(retired.eligible(now, true));
    assert!(!local_rg_page_current_with_convention(
        Convention::V0_3,
        LIBRARY,
        "decisions/old.md",
        &deprecated,
        Some(SCHEMA_V2),
        now,
        |_| true,
    ));

    // Restricted page fails default schema, passes explicit schema, yet stays invisible to search.
    let restricted_text = page_v2(
        "Entity",
        "stable",
        "verified: { by: \"process:nightly\", at: \"2026-12-21\" }\n",
        "# Restricted\n",
    )
    .replace(
        "x-openkit-sensitivity: normal",
        "x-openkit-sensitivity: restricted",
    );
    let default_rejected = validate_with_convention(
        Convention::V0_3,
        LIBRARY,
        "secret.md",
        &restricted_text,
        None,
        Check::Existing,
        |_| false,
    );
    error(
        &default_rejected,
        "scope_schema.sensitivity_not_allowed",
        "x-openkit-sensitivity",
    );
    let restricted_schema = SCHEMA_V2.replace(
        "[public, normal, internal, confidential]",
        "[public, normal, internal, confidential, restricted]",
    );
    let restricted = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "secret.md",
        &restricted_text,
        Some(&restricted_schema),
        |_| false,
    )
    .expect("restricted page conforms under explicit schema");
    assert_eq!(restricted.sensitivity, "restricted");
    assert_eq!(restricted.trust_tier, TrustTier::MachineConfirmed);
    assert!(!restricted.visible_sensitivity());
    assert!(!restricted.eligible(now, false));
    assert!(!restricted.eligible(now, true));

    // Stale page (via x-openkit-freshness: stale or date-only stale_after) cannot appear active.
    let stale_text = page_v2(
        "Entity",
        "stable",
        "stale_after: \"2026-12-27\"\n",
        "# Stale\n",
    );
    let stale = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "stale.md",
        &stale_text,
        Some(SCHEMA_V2),
        |_| false,
    )
    .unwrap();
    assert!(!stale.eligible(now, false));
    assert!(stale.eligible(now, true));
    let before = OffsetDateTime::parse("2026-12-26T23:59:59Z", &Rfc3339).unwrap();
    assert!(stale.eligible(before, false));

    // Unresolved v2 Observation retains its conflict subjects even in draft.
    let subject = format!(
        "openkit:page/workspace/{}/kb_018fd2fb-90e5-7000-8000-000000000001/rules/calibration",
        workspace_id(LIBRARY)
    );
    let obs = page_v2(
        "Observation",
        "draft",
        &format!("x-openkit-conflict-status: unresolved\nx-openkit-subject-refs: ['{subject}']\n"),
        "# Conflict\n",
    );
    assert_eq!(
        observation_conflict_subjects_with_convention(Convention::V0_3, "obs.md", &obs),
        [subject.as_str()]
    );
}

/// Legacy v1 callers stay pinned to OKF 0.2 and never let cross-convention keys drop conflict holds.
#[test]
fn convention_isolation_preserves_conflict_holds_and_v1_callers() {
    use knowledge_storage::okf::{
        Convention, inspect_published_page_with_convention, local_rg_page_current,
        observation_conflict_subjects, observation_conflict_subjects_with_convention,
        schema_allows_bwm, validate_scope_schema,
    };
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};

    let now = OffsetDateTime::parse("2026-12-27T00:00:00Z", &Rfc3339).unwrap();
    let subject = format!(
        "openkit:page/workspace/{}/kb_018fd2fb-90e5-7000-8000-000000000001/rules/calibration",
        workspace_id(LIBRARY)
    );

    // V1 visible and hidden unresolved Observations keep their subject holds even with inert v2 keys.
    let v1_visible_obs = page(
        "Observation",
        &format!(
            "conflict_status: unresolved\n\
             subject_refs: ['{subject}']\n\
             x-openkit-conflict-status: resolved\n\
             x-openkit-schema-version: openkit-scope-knowledge-schema-v2\n"
        ),
        "# Visible v1 conflict\n",
    );
    let projected_v1 =
        inspect_published_page(LIBRARY, "obs.md", &v1_visible_obs, Some(SCHEMA), |_| false)
            .expect("v1 Observation with inert v2 keys stays valid in v1");
    assert_eq!(projected_v1.conflict_subjects, [subject.as_str()]);
    assert_eq!(
        observation_conflict_subjects("obs.md", &v1_visible_obs),
        [subject.as_str()]
    );

    let v1_hidden_obs = format!(
        "---\n\
type: Observation\n\
openkit_status: draft\n\
conflict_status: unresolved\n\
subject_refs: ['{subject}']\n\
x-openkit-conflict-status: resolved\n\
---\n\
# Hidden v1 conflict\n"
    );
    assert!(
        inspect_published_page(LIBRARY, "obs-hidden.md", &v1_hidden_obs, None, |_| false).is_none()
    );
    assert_eq!(
        observation_conflict_subjects("obs-hidden.md", &v1_hidden_obs),
        [subject.as_str()]
    );

    // Inverse: V2 visible and hidden unresolved Observations keep their subject holds with inert v1 keys.
    let v2_visible_obs = page_v2(
        "Observation",
        "stable",
        &format!(
            "x-openkit-conflict-status: unresolved\n\
             x-openkit-subject-refs: ['{subject}']\n\
             conflict_status: resolved\n\
             openkit_status: archived\n"
        ),
        "# Visible v2 conflict\n",
    );
    let projected_v2 = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "obs-v2.md",
        &v2_visible_obs,
        Some(SCHEMA_V2),
        |_| false,
    )
    .expect("v2 Observation with inert v1 keys stays valid in v2");
    assert_eq!(projected_v2.conflict_subjects, [subject.as_str()]);
    assert_eq!(
        observation_conflict_subjects_with_convention(
            Convention::V0_3,
            "obs-v2.md",
            &v2_visible_obs
        ),
        [subject.as_str()]
    );

    let v2_hidden_obs = format!(
        "---\n\
type: Observation\n\
status: draft\n\
x-openkit-conflict-status: unresolved\n\
x-openkit-subject-refs: ['{subject}']\n\
conflict_status: resolved\n\
---\n\
# Hidden v2 conflict\n"
    );
    assert!(
        inspect_published_page_with_convention(
            Convention::V0_3,
            LIBRARY,
            "obs-v2-hidden.md",
            &v2_hidden_obs,
            None,
            |_| false
        )
        .is_none()
    );
    assert_eq!(
        observation_conflict_subjects_with_convention(
            Convention::V0_3,
            "obs-v2-hidden.md",
            &v2_hidden_obs
        ),
        [subject.as_str()]
    );

    // V1 Entity with an inert x-openkit-freshness key and inert custom YAML tag stays valid in v1.
    let v1_with_inert_keys = page(
        "Entity",
        "x-openkit-freshness: stale\nx-custom-tag: !custom inert\n",
        "# Retained v1 page\n",
    );
    let report = validate(
        LIBRARY,
        "entity.md",
        &v1_with_inert_keys,
        None,
        Check::Existing,
        |_| false,
    );
    assert_eq!(
        report.conformance,
        Conformance::ScopeSchemaValid,
        "{report:?}"
    );
    let projected =
        inspect_published_page(LIBRARY, "entity.md", &v1_with_inert_keys, None, |_| false)
            .expect("v1 Entity with inert v2 key and custom tag remains readable");
    assert!(projected.eligible(now, false));
    assert!(local_rg_page_current(
        LIBRARY,
        "entity.md",
        &v1_with_inert_keys,
        None,
        now,
        |_| false
    ));

    // Legacy v1 callers must NOT accept v2 pages or v2 scope schemas implicitly.
    let v2_entity = page_v2("Entity", "stable", "", "# V2 page\n");
    assert_eq!(
        validate(LIBRARY, "v2.md", &v2_entity, None, Check::Existing, |_| {
            false
        })
        .conformance,
        Conformance::Invalid
    );
    assert!(inspect_published_page(LIBRARY, "v2.md", &v2_entity, None, |_| false).is_none());
    assert_eq!(
        validate_scope_schema(LIBRARY, SCHEMA_V2).conformance,
        Conformance::Invalid
    );
    assert!(!schema_allows_bwm(SCHEMA_V2));
}

/// Wrong scope, unknown features, duplicate keys, custom tags, bad citations, and escaping paths fail.
#[test]
fn okf_0_3_rejects_identity_authority_yaml_and_escape_violations() {
    use knowledge_storage::okf::{Convention, validate_with_convention};

    // Wrong workspace scope.
    let wrong_ws = page_v2("Entity", "stable", "", "# Wrong\n").replace(
        &workspace_id(LIBRARY),
        "ws_00000000-0000-5000-8000-000000000001",
    );
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "wrong.md",
            &wrong_ws,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| false,
        ),
        "profile.scope_mismatch",
        "x-openkit-scope",
    );

    // Unknown required feature.
    let unknown_feat = page_v2("Entity", "stable", "", "# Feat\n").replace(
        "openkit.knowledge-git-notebook.v1]",
        "openkit.knowledge-git-notebook.v1, openkit.future.v1]",
    );
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "feat.md",
            &unknown_feat,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| false,
        ),
        "profile.unsupported_required_feature",
        "x-openkit-required-features",
    );

    // Duplicate YAML key.
    let dup = page_v2("Entity", "stable", "title: Duplicate\n", "# Dup\n");
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "dup.md",
            &dup,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| false,
        ),
        "okf.invalid_yaml",
        "frontmatter",
    );

    // Custom YAML tag.
    let custom_tag = page_v2("Entity", "stable", "x-tag: !custom value\n", "# Tag\n");
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "tag.md",
            &custom_tag,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| false,
        ),
        "okf.custom_yaml_tag",
        "frontmatter",
    );

    // Relative path in governed sources[].resource is rejected (must use scoped reference or URL).
    let local_source = page_v2("Entity", "stable", "", "# Local source\n").replace(
        &format!(
            "openkit:page/workspace/{}/kb_018fd2fb-90e5-7000-8000-000000000001/rules/ground",
            workspace_id(LIBRARY)
        ),
        "./ground.md",
    );
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "local-src.md",
            &local_source,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| panic!("governed source ref must not probe filesystem"),
        ),
        "reference.invalid_source_ref",
        "sources",
    );

    // superseded_by on stable page is rejected; escaping superseded_by makes no outside read.
    let bad_superseded = page_v2("Entity", "stable", "superseded_by: /next.md\n", "# Bad\n");
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "bad-sup.md",
            &bad_superseded,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| false,
        ),
        "profile.invalid_superseded_by",
        "superseded_by",
    );
    let escaping_superseded = page_v2(
        "Entity",
        "deprecated",
        "superseded_by: ../../outside.md\n",
        "# Escape\n",
    );
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "dir/escape.md",
            &escaping_superseded,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| panic!("escaping superseded_by cannot read outside bundle"),
        ),
        "okf.link_outside_bundle",
        "superseded_by",
    );

    // V1 page cannot pass against a V2 schema.
    let v1_page = page("Entity", "", "# Old v1 page\n");
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "old.md",
            &v1_page,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| false,
        ),
        "profile.missing_required_field",
        "x-openkit-schema-version",
    );
}

/// Custom v2 schemas may allow Playbook (refusing only Procedure) and v2 YAML expansion names its limit.
#[test]
fn okf_0_3_custom_playbook_and_reader_local_expansion_limits() {
    use knowledge_storage::okf::{
        Convention, validate_scope_schema, validate_scope_schema_with_convention,
        validate_with_convention,
    };

    let rule = page_v2(
        "Rule",
        "stable",
        "x-openkit-applies-to: [check:calibration]\n",
        "# Calibration rule\n",
    );
    let schema_with_playbook = SCHEMA_V2.replace(
        "allowed_types: [Entity, Rule, Decision, Observation, SourceSummary, Claim, Effect, Objective, Topic, KnowledgePage, Lesson, Proposal, Index, Log]",
        "allowed_types: [Rule, Playbook]",
    );
    assert_eq!(
        validate_scope_schema_with_convention(Convention::V0_3, LIBRARY, &schema_with_playbook)
            .conformance,
        Conformance::ScopeSchemaValid
    );
    let valid_rule = validate_with_convention(
        Convention::V0_3,
        LIBRARY,
        "rules/calibration.md",
        &rule,
        Some(&schema_with_playbook),
        Check::Existing,
        |_| false,
    );
    assert_eq!(
        valid_rule.conformance,
        Conformance::ScopeSchemaValid,
        "{valid_rule:?}"
    );

    // Default v2 schema does not include Playbook, while Procedure stays refused in both schema and page.
    let playbook_page = page_v2("Playbook", "stable", "", "# Custom playbook\n");
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "playbook.md",
            &playbook_page,
            None,
            Check::Existing,
            |_| false,
        ),
        "scope_schema.type_not_allowed",
        "type",
    );
    assert_eq!(
        validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "playbook.md",
            &playbook_page,
            Some(&schema_with_playbook),
            Check::Existing,
            |_| false,
        )
        .conformance,
        Conformance::ScopeSchemaValid
    );
    let schema_with_procedure = schema_with_playbook.replace("Playbook", "Procedure");
    error(
        &validate_scope_schema_with_convention(Convention::V0_3, LIBRARY, &schema_with_procedure),
        "scope_schema.procedure_owned_by_skill",
        "allowed_types",
    );
    let procedure_page = page_v2("Procedure", "stable", "", "# Procedure\n");
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "proc.md",
            &procedure_page,
            None,
            Check::Existing,
            |_| false,
        ),
        "scope_schema.procedure_owned_by_skill",
        "type",
    );

    // Retained v1 continues refusing Playbook in both schema and page checks.
    let v1_schema_with_playbook = SCHEMA.replace(
        "allowed_types: [Entity, Rule, Effect, Observation]",
        "allowed_types: [Rule, Playbook]",
    );
    assert!(v1_schema_with_playbook.contains("Playbook"));
    error(
        &validate_scope_schema(LIBRARY, &v1_schema_with_playbook),
        "scope_schema.procedure_owned_by_skill",
        "allowed_types",
    );

    // Over-expanded v2 YAML reports the reader safety limit while v1 preserves okf.invalid_yaml.
    let payload = "a".repeat(4096);
    let refs = vec!["*a"; 300].join(", ");
    let expanded_v2 = page_v2(
        "Rule",
        "stable",
        &format!(
            "x-openkit-applies-to: [check:calibration]\nx-seed: &a '{payload}'\nx-bomb: [{refs}]\n"
        ),
        "# Expanded v2\n",
    );
    error(
        &validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "expanded.md",
            &expanded_v2,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| false,
        ),
        "okf.yaml_expansion_limit",
        "frontmatter",
    );
    let expanded_v1 = page(
        "Entity",
        &format!("x-seed: &a '{payload}'\nx-bomb: [{refs}]\n"),
        "# Expanded v1\n",
    );
    error(
        &validate(
            LIBRARY,
            "expanded-v1.md",
            &expanded_v1,
            None,
            Check::Existing,
            |_| false,
        ),
        "okf.invalid_yaml",
        "frontmatter",
    );

    // Small 51-alias input stays inside Omni's byte/node budget (expected difference vs OpenKit's 50-alias cap).
    let small_refs = vec!["*a"; 51].join(", ");
    let aliases_51 = page_v2(
        "Rule",
        "stable",
        &format!(
            "x-openkit-applies-to: [check:calibration]\nx-note: &a yes\nx-notes: [{small_refs}]\n"
        ),
        "# Small aliases\n",
    );
    assert_eq!(
        validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "aliases-51.md",
            &aliases_51,
            Some(SCHEMA_V2),
            Check::Existing,
            |_| false,
        )
        .conformance,
        Conformance::ScopeSchemaValid
    );
}

/// OKF 0.3 trusted attribution stamps non-human/human actors, guards `human:` verification, and retains unchanged provenance.
#[test]
fn okf_03_attribution_stamping_guards_and_preservation() {
    use knowledge_storage::okf::{
        Actor, Convention, ReviewState, TrustTier, inspect_published_page_with_convention,
        prepare_page_attribution, validate_with_convention,
    };

    let t1 = time::OffsetDateTime::parse(
        "2026-01-02T12:00:00Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let t2 = time::OffsetDateTime::parse(
        "2026-12-27T06:00:00.123Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let t3 = time::OffsetDateTime::parse(
        "2026-12-27T07:00:00.456Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();

    let workspace = workspace_id(LIBRARY);
    let base_v2 = [
        "---",
        "type: Rule",
        "title: Calibration",
        "status: stable",
        "sources:",
        "  - id: weight",
        "    resource: \"https://example.invalid/weight\"",
        "    x-lab: {lot: 42}",
        "generated: {by: \"human:alice\", at: \"2026-01-02T12:00:00Z\", x-lab: {batch: 7}}",
        "verified:",
        "  - by: \"human:alice\"",
        "    at: \"2026-01-02T12:00:00Z\"",
        "x-openkit-schema-version: openkit-scope-knowledge-schema-v2",
        &format!("x-openkit-scope: {{kind: workspace, workspaceId: {workspace}}}"),
        "x-openkit-required-features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]",
        "x-openkit-review-state: user-authored",
        "x-openkit-sensitivity: normal",
        "x-openkit-freshness: evergreen",
        "x-openkit-applies-to: [\"task:calibrate\"]",
        "enforced_by: [none]",
        "---",
        "# Calibration",
        "",
        "Use the ten-gram weight.[^weight]",
        "",
    ]
    .join("\n");

    // Non-human actor claiming `human:` scheme is refused even on unchanged bytes.
    let human_spoof = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &base_v2,
        &Actor::NonHuman("human:alice".into()),
        ReviewState::Accepted,
        Some(&base_v2),
        t2,
    )
    .unwrap_err();
    assert_eq!(human_spoof.code, "generated.human_actor_forbidden");

    let upper_spoof = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &base_v2,
        &Actor::NonHuman("HUMAN:bob".into()),
        ReviewState::Accepted,
        Some(&base_v2),
        t2,
    )
    .unwrap_err();
    assert_eq!(upper_spoof.code, "generated.human_actor_forbidden");

    // Reserved conversion actor `process:omni` is refused on ordinary non-human edits.
    for reserved in ["process:omni", "PROCESS:OMNI"] {
        let err = prepare_page_attribution(
            Convention::V0_3,
            "rules/calibration.md",
            &base_v2.replace("Use the ten-gram weight.", "Use the fifteen-gram weight."),
            &Actor::NonHuman(reserved.into()),
            ReviewState::Accepted,
            Some(&base_v2),
            t2,
        )
        .unwrap_err();
        assert_eq!(err.code, "generated.reserved_conversion_actor");
    }

    // Non-human meaningful edit carrying a `human:` verification at an equal or future timestamp
    // is refused before proposal creation so new text never inherits human review.
    for (label, verified_at) in [
        ("equal", "2026-12-27T06:00:00.123Z"),
        ("future", "2099-01-01T00:00:00Z"),
    ] {
        let base_with_ts = base_v2.replace(
            "  - by: \"human:alice\"\n    at: \"2026-01-02T12:00:00Z\"",
            &format!("  - by: \"human:alice\"\n    at: \"{verified_at}\""),
        );
        let edited = base_with_ts.replace("Use the ten-gram weight.", "Use the edited weight.");
        let err = prepare_page_attribution(
            Convention::V0_3,
            "rules/calibration.md",
            &edited,
            &Actor::NonHuman("km".into()),
            ReviewState::Accepted,
            Some(&base_with_ts),
            t2,
        )
        .unwrap_err();
        assert_eq!(err.code, "verified.human_trust_ambiguous", "{label}");
        // Human curator save may resolve the ambiguous edit explicitly.
        let curator_ok = prepare_page_attribution(
            Convention::V0_3,
            "rules/calibration.md",
            &edited,
            &Actor::Human("curator".into()),
            ReviewState::UserAuthored,
            Some(&base_with_ts),
            t2,
        )
        .unwrap();
        let curator_facts = inspect_published_page_with_convention(
            Convention::V0_3,
            LIBRARY,
            "rules/calibration.md",
            &curator_ok.text,
            Some(SCHEMA_V2),
            |_| false,
        )
        .unwrap();
        assert_eq!(curator_facts.trust_tier, TrustTier::HumanReviewed);
    }

    // Unchanged bytes and edits differing only in Core-owned attribution return exact base bytes.
    let unchanged = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &base_v2,
        &Actor::NonHuman("km".into()),
        ReviewState::Accepted,
        Some(&base_v2),
        t2,
    )
    .unwrap();
    assert_eq!(unchanged.text, base_v2);
    assert!(unchanged.automatic_marks.is_empty());

    let core_only = base_v2
        .replace("human:alice", "agent:fake")
        .replace("2026-01-02T12:00:00Z", "2026-06-01T00:00:00Z")
        .replace(
            "x-openkit-review-state: user-authored",
            "x-openkit-review-state: accepted",
        )
        .replace(
            "  - by: \"agent:fake\"\n    at: \"2026-06-01T00:00:00Z\"",
            "  - by: \"human:alice\"\n    at: \"2026-01-02T12:00:00Z\"",
        );
    let preserved = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &core_only,
        &Actor::NonHuman("km".into()),
        ReviewState::Accepted,
        Some(&base_v2),
        t2,
    )
    .unwrap();
    assert_eq!(preserved.text, base_v2);

    // A human body edit must not re-emit YAML or change a matching verified event.
    let mixed = base_v2
        .replace(
            "# Calibration\n\nUse the ten-gram weight.[^weight]\n",
            "# Cafe\u{301}\r\n\rUse the ten-gram weight.[^weight]\nby: human:alice",
        )
        .replace("title: Calibration", "title:  'Calibration'  # human:alice");
    let draft = mixed.replace("ten-gram", "twenty-gram");
    let prepare = |submission: &str| {
        prepare_page_attribution(
            Convention::V0_3,
            "rules/calibration.md",
            submission,
            &Actor::Human("curator".into()),
            ReviewState::UserAuthored,
            Some(&mixed),
            t2,
        )
    };
    let attributed = prepare(&draft).unwrap();
    assert_eq!(
        attributed.text,
        draft.replace(
            "generated: {by: \"human:alice\", at: \"2026-01-02T12:00:00Z\"",
            "generated: {by: \"human:curator\", at: \"2026-12-27T06:00:00.123Z\"",
        )
    );
    assert_eq!(attributed.automatic_marks.len(), 2);
    let comment = mixed.replace("# human:alice", "# fixed comment");
    let retained = prepare(&comment).unwrap();
    assert_eq!(retained.text, comment);
    assert!(retained.automatic_marks.is_empty());
    let facts = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "rules/calibration.md",
        &retained.text,
        Some(SCHEMA_V2),
        |_| false,
    )
    .unwrap();
    assert_eq!(facts.trust_tier, TrustTier::HumanReviewed);

    // Replacing this shared value would also rewrite the verified actor.
    let shared = draft
        .replacen("by: \"human:alice\"", "by: &author \"human:alice\"", 1)
        .replace("- by: \"human:alice\"", "- by: *author");
    assert_eq!(prepare(&shared).unwrap_err().code, "attribution_unsafe");

    // Non-human edit adding or modifying a `human:` verified entry is refused.
    let added_human = base_v2
        .replace("Use the ten-gram weight.", "Use the twenty-gram weight.")
        .replace(
            "    at: \"2026-01-02T12:00:00Z\"\n",
            "    at: \"2026-01-02T12:00:00Z\"\n  - by: \"human:bob\"\n    at: \"2026-12-27T06:00:00Z\"\n",
        );
    let err = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &added_human,
        &Actor::NonHuman("km".into()),
        ReviewState::Accepted,
        Some(&base_v2),
        t2,
    )
    .unwrap_err();
    assert_eq!(err.code, "verified.human_actor_forbidden");

    let altered_human = base_v2
        .replace("Use the ten-gram weight.", "Use the twenty-gram weight.")
        .replace(
            "  - by: \"human:alice\"\n    at: \"2026-01-02T12:00:00Z\"",
            "  - by: \"human:alice\"\n    at: \"2026-12-27T06:00:00Z\"",
        );
    let err = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &altered_human,
        &Actor::NonHuman("km".into()),
        ReviewState::Accepted,
        Some(&base_v2),
        t2,
    )
    .unwrap_err();
    assert_eq!(err.code, "verified.human_actor_forbidden");

    // Meaningful agent edit overwrites spoofed frontmatter human authorship, preserves unknown
    // nested extensions, keeps older human verified in history, and drops trust tier to Unverified.
    let agent_draft = base_v2.replace("Use the ten-gram weight.", "Use the twenty-gram weight.");
    let stamped_agent = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &agent_draft,
        &Actor::NonHuman("km".into()),
        ReviewState::Accepted,
        Some(&base_v2),
        t2,
    )
    .unwrap()
    .text;
    assert_eq!(
        validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "rules/calibration.md",
            &stamped_agent,
            Some(SCHEMA_V2),
            Check::Authoring,
            |_| false,
        )
        .conformance,
        Conformance::ScopeSchemaValid
    );
    let facts = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "rules/calibration.md",
        &stamped_agent,
        Some(SCHEMA_V2),
        |_| false,
    )
    .unwrap();
    let generated = facts.generated.as_ref().unwrap();
    assert_eq!(generated.by, "agent:km");
    assert_eq!(generated.at, t2);
    assert_eq!(facts.review_state, "accepted");
    assert_eq!(facts.trust_tier, TrustTier::Unverified);
    assert!(stamped_agent.contains("x-lab:"));
    assert!(stamped_agent.contains("batch: 7"));
    assert!(stamped_agent.contains("lot: 42"));
    assert!(stamped_agent.contains("human:alice"));

    // Explicit non-human scheme (process:ci) stays non-human without double prefixing.
    let process_draft = stamped_agent.replace("twenty-gram", "thirty-gram");
    let stamped_process = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &process_draft,
        &Actor::NonHuman("process:ci".into()),
        ReviewState::Accepted,
        Some(&stamped_agent),
        t3,
    )
    .unwrap()
    .text;
    let process_facts = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "rules/calibration.md",
        &stamped_process,
        Some(SCHEMA_V2),
        |_| false,
    )
    .unwrap();
    assert_eq!(process_facts.generated.as_ref().unwrap().by, "process:ci");
    assert_eq!(process_facts.trust_tier, TrustTier::Unverified);

    // Human actor may add/update human: verified and stamps human:curator + user-authored.
    let human_verified_draft = stamped_process.replace(
        "verified:\n",
        "verified:\n- by: \"human:curator\"\n  at: \"2026-12-27T07:00:00.456Z\"\n",
    );
    let stamped_human = prepare_page_attribution(
        Convention::V0_3,
        "rules/calibration.md",
        &human_verified_draft,
        &Actor::Human("curator".into()),
        ReviewState::UserAuthored,
        Some(&stamped_process),
        t3,
    )
    .unwrap();
    let human_facts = inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        "rules/calibration.md",
        &stamped_human.text,
        Some(SCHEMA_V2),
        |_| false,
    )
    .unwrap();
    assert_eq!(human_facts.generated.as_ref().unwrap().by, "human:curator");
    assert_eq!(human_facts.review_state, "user-authored");
    assert_eq!(human_facts.trust_tier, TrustTier::HumanReviewed);

    // Convention::V0_2 and reserved index/log pages remain untouched.
    let v1_page = page("Rule", "applies_to: [x]\n", "# V1\n");
    assert_eq!(
        prepare_page_attribution(
            Convention::V0_2,
            "rules/v1.md",
            &v1_page,
            &Actor::NonHuman("human:ignored-in-v1".into()),
            ReviewState::Accepted,
            None,
            t1,
        )
        .unwrap()
        .text,
        v1_page
    );
    let root_index = "---\nokf_version: \"0.3\"\n---\n# Index\n";
    assert_eq!(
        prepare_page_attribution(
            Convention::V0_3,
            "index.md",
            root_index,
            &Actor::NonHuman("km".into()),
            ReviewState::Accepted,
            None,
            t2,
        )
        .unwrap()
        .text,
        root_index
    );
}
