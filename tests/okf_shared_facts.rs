//! Storage and Search eligibility for openkit-knowledge-profile-v2.
use knowledge_storage::okf::{self, Check, Conformance, Convention};
use time::OffsetDateTime;

#[path = "support/okf_shared.rs"]
mod shared;
use shared::{LIBRARY, RULE, SCHEMA, WORKSPACE, fixture};

/// Storage, Local OKF validation: check the rule, both forms of local link and the scoped citation.
#[test]
fn shared_rule_resolves_from_the_page_and_bundle_root() {
    let schema = fixture(SCHEMA);
    let content = fixture(&format!("pages/{RULE}"));
    let rule = okf::inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        RULE,
        &content,
        Some(&schema),
        |target| {
            assert!(matches!(target, "basis.md" | "retired.md"), "{target}");
            true
        },
    )
    .expect("a valid scoped 0.3 rule must yield read facts");
    assert!(rule.is_rule);
    assert_eq!(rule.applies_to, ["task:calibrate"]);
    assert_eq!(
        rule.local_links,
        std::collections::BTreeSet::from(["basis.md".to_owned(), "retired.md".to_owned()])
    );
    assert_eq!(
        rule.source_refs,
        [format!(
            "openkit:page/workspace/{WORKSPACE}/kb_018fd2fb-90e5-7000-8000-000000000001/basis"
        )]
    );
    assert!(rule.eligible(OffsetDateTime::UNIX_EPOCH, false));
}

/// Search, Freshness, eligibility and completeness: valid pages still have separate visibility rules.
#[test]
fn lifecycle_and_disclosure_survive_without_legacy_status() {
    let schema = fixture(SCHEMA);
    for (name, status, freshness, disclosed) in [
        ("retired.md", "deprecated", "evergreen", true),
        ("stale.md", "stable", "stale", true),
        ("restricted.md", "stable", "evergreen", false),
    ] {
        let content = fixture(&format!("pages/{name}"));
        let page = okf::inspect_published_page_with_convention(
            Convention::V0_3,
            LIBRARY,
            name,
            &content,
            Some(&schema),
            |_| true,
        )
        .unwrap_or_else(|| panic!("missing read facts for {name}"));
        assert_eq!(page.status, status);
        assert_eq!(page.freshness, freshness);
        assert_eq!(page.visible_sensitivity(), disclosed);
        assert!(!page.eligible(OffsetDateTime::UNIX_EPOCH, false), "{name}");
        if !disclosed {
            assert!(!page.eligible(OffsetDateTime::UNIX_EPOCH, true));
        }
    }
}

/// The profile requires exact scope, unique keys and understood features.
#[test]
fn validation_checks_identity_and_required_meaning_before_acceptance() {
    let schema = fixture(SCHEMA);
    let valid = fixture("pages/basis.md");
    let verdict = |text: &str| {
        okf::validate_with_convention(
            Convention::V0_3,
            LIBRARY,
            "basis.md",
            text,
            Some(&schema),
            Check::Existing,
            |_| false,
        )
        .conformance
    };
    assert_eq!(verdict(&valid), Conformance::ScopeSchemaValid);
    for invalid in [
        valid.replace(WORKSPACE, "ws_018fd2fb-90e5-7000-8000-000000000777"),
        valid.replace("features: [", "features: [unsupported.v1, "),
        valid.replace("status: stable", "status: draft\nstatus: stable"),
    ] {
        assert_ne!(invalid, valid);
        assert_ne!(verdict(&invalid), Conformance::ScopeSchemaValid);
    }
}
