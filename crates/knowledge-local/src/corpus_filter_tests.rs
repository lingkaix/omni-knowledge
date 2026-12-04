//! Storage-contract controls for finite corpus rules and protected paths.

use super::{CorpusFilter, CorpusFilterError};
use knowledge_core::manifest::TextRoot;

/// Builds one authored rule at the public compilation boundary.
fn rule(pattern: &str, root: TextRoot) -> Result<CorpusFilter, CorpusFilterError> {
    CorpusFilter::compile(&[pattern.to_owned()], root)
}

/// Checks that overlap refuses compilation and identifies the actual offending rule.
fn assert_reserved(pattern: &str, root: TextRoot) {
    match rule(pattern, root) {
        Err(CorpusFilterError::ReservedPath { rule }) => assert_eq!(rule, pattern),
        Err(error) => panic!("{root:?} rule {pattern:?} lost its reserved-path reason: {error}"),
        Ok(_) => panic!("{root:?} rule {pattern:?} can remove a protected path"),
    }
}

/// Journal and pointer descendants, selector metadata and the package schema stay protected.
#[test]
fn rejects_reserved_library_paths_and_their_glob_overlaps() {
    for root in [TextRoot::Pages, TextRoot::Wiki] {
        for pattern in [
            "omni-knowledge.json",
            "omni-knowledg?.json",
            ".omni",
            ".om?i",
            ".git",
            ".g?t",
            "journal",
            "journal/**",
            "journal/runs/memento.jsonl",
            "jour*/runs/**/mement?.jsonl",
            "sources",
            "sources/**",
            "sources/moved-id.md",
            "sour?es/**/moved*.m?",
            "schema",
            "sch?ma",
            "schema/scope-schema.yaml",
            "schema/**/scope-*.y?ml",
            "*",
            "**",
        ] {
            assert_reserved(pattern, root);
        }
    }
}

/// The declared tree protects arbitrary Markdown paths, including glob intersections.
#[test]
fn rejects_active_text_root_and_nested_markdown_rules() {
    for (root, directory) in [(TextRoot::Pages, "pages"), (TextRoot::Wiki, "wiki")] {
        for suffix in [
            "",
            "/index.md",
            "/log.md",
            "/network/runbooks/cold-restart.md",
            "/network/**/cold-*.m?",
            "/network/runbooks/cold-*",
            "/network/**/cold-restart.??",
            "/**/*.md",
        ] {
            assert_reserved(&format!("{directory}{suffix}"), root);
        }
    }
    assert_reserved("pa?es/network/**/cold-*.md", TextRoot::Pages);
    assert_reserved("w?ki/network/**/cold-*.md", TextRoot::Wiki);
}

/// Valid rules can prune owned dump entries while the declared Markdown tree remains eligible.
#[test]
fn admits_dump_rules_and_uses_only_the_declared_text_root() {
    let rules = ["logs", "tools", "wiki/**/*.json"].map(str::to_owned);
    let filter = CorpusFilter::compile(&rules, TextRoot::Wiki).unwrap();
    for excluded in [
        "logs",
        "logs/old/deep/note.md",
        "tools/run.md",
        "wiki/dump.json",
        "wiki/section/dump.json",
    ] {
        assert!(filter.excludes(excluded), "retained {excluded}");
    }
    for retained in [
        "wiki",
        "wiki/index.md",
        "wiki/section/cold-restart.md",
        "wiki/dump.json/cold-restart.md",
        "wiki/section/dump.JSON",
        "raw/dump.json",
        "raw/logs/note.md",
        "logs-backup/deep/note.md",
    ] {
        assert!(!filter.excludes(retained), "excluded {retained}");
    }
    for (root, inactive) in [(TextRoot::Pages, "wiki"), (TextRoot::Wiki, "pages")] {
        let filter = rule(inactive, root).unwrap();
        assert!(filter.excludes(&format!("{inactive}/retained-copy.md")));
        let inactive_markdown = format!("{inactive}/archive/**/*.md");
        let filter = rule(&inactive_markdown, root).unwrap();
        assert!(filter.excludes(&format!("{inactive}/archive/chapter/old.md")));
    }
    assert!(rule("schema/notes.yaml", TextRoot::Pages).is_ok());
}

/// Syntax and normalization errors remain distinct from overlap with protected paths.
#[test]
fn rejects_invalid_glob_syntax_and_path_components() {
    for invalid in [
        "",
        ".",
        "..",
        "../outside",
        "raw/../outside",
        "raw/./note",
        "raw//note",
        "/outside",
        "raw/",
        "!raw/note",
        "raw\\note",
        "raw/{note,log}",
        "raw/[nl]ote",
        "raw/note\n",
        "raw/note\0",
        "raw/note\u{0085}",
    ] {
        assert!(
            matches!(
                rule(invalid, TextRoot::Pages),
                Err(CorpusFilterError::Invalid)
            ),
            "rule {invalid:?} did not refuse invalid syntax"
        );
    }
}

/// Rule count and UTF-8 byte limits admit their exact endpoints.
#[test]
fn enforces_rule_count_and_utf8_byte_boundaries() {
    let empty = CorpusFilter::compile(&[], TextRoot::Pages).unwrap();
    assert!(empty.fingerprint().is_none());
    assert!(!empty.excludes("logs/subfolder"));

    let mut rules: Vec<_> = (0..64).map(|item| format!("safe-rule-{item}")).collect();
    let filter = CorpusFilter::compile(&rules, TextRoot::Pages).unwrap();
    assert!(filter.excludes("safe-rule-0"));
    assert!(filter.excludes("safe-rule-63"));
    rules.push("safe-rule-64".into());
    assert!(matches!(
        CorpusFilter::compile(&rules, TextRoot::Pages),
        Err(CorpusFilterError::Invalid)
    ));

    let mut pattern = format!("outside/{}", "é".repeat(124));
    assert_eq!(pattern.len(), 256);
    assert!(rule(&pattern, TextRoot::Pages).unwrap().excludes(&pattern));
    pattern.push('x');
    assert_eq!(pattern.len(), 257);
    assert!(matches!(
        rule(&pattern, TextRoot::Pages),
        Err(CorpusFilterError::Invalid)
    ));
}
