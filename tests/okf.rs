//! CLI acceptance for the local OKF bundle and its portable Workspace identity.
#![cfg(unix)]

use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use tempfile::TempDir;
use uuid::Uuid;

const VALID: &str = "pages/rules/calibration.md";
const LEGACY: &str = "pages/rules/legacy.md";
const MALFORMED: &str = "pages/rules/malformed.md";
const GROUND: &str = "pages/rules/ground.md";
const CLAIM: &str = "pages/rules/claim.md";
const SCHEMA: &str = "schema/scope-schema.yaml";
const PROFILE_VERSION: &str = "openkit-scope-knowledge-schema-v1";
const WORKSPACE_NAMESPACE: Uuid = Uuid::from_u128(0x41710f31_94f8_5e51_9589_1744ce75680d);

const RULE_FIELDS: &str = "applies_to: ['check:calibration']
decision_level: L1
enforced_by: ['check:test-calibration']
review_by: 2027-01-15T06:00:00Z
valid_until_event: 'tag:v0.2.0'
sources:
  - id: basis
    resource: ./ground.md
    example_extension: retain me
x-custom-audit:
  evidence: [alpha, 42]
";

const RULE_BODY: &str = "# Sensor calibration

Calibration evidence.[^basis]

* [Bundle root link](/rules/ground.md#basis)
* [Document-relative link](./ground.md)

[^basis]: Documented sensor calibration basis.

~~~markdown
These examples are literal syntax.[^example]
[Literal link](./literal-example.md)
~~~
";

/// Own a synthetic initialized library and isolate derived data and child temporary files.
struct Library {
    scratch: TempDir,
    root: PathBuf,
    workspace: String,
}

impl Library {
    /// Initialize through the CLI, then derive the expected A2 identity from the authored manifest.
    fn init() -> Self {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("library");
        let mut fixture = Self {
            scratch,
            root,
            workspace: String::new(),
        };
        fs::create_dir(fixture.scratch.path().join("tmp")).unwrap();
        fixture.run_json(&["init", "--name", "Synthetic OKF library"]);
        let config: Value =
            serde_json::from_slice(&fs::read(fixture.root.join("omni-knowledge.json")).unwrap())
                .unwrap();
        let native_id = Uuid::parse_str(config["library_id"].as_str().unwrap()).unwrap();
        fixture.workspace = format!(
            "ws_{}",
            Uuid::new_v5(
                &WORKSPACE_NAMESPACE,
                format!("omni:library:{native_id}").as_bytes()
            )
        );
        fixture
    }

    /// Run the built CLI with an explicit root and return its exit status and both streams.
    fn cli(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_omni"))
            .arg("--root")
            .arg(&self.root)
            .arg("--json")
            .args(arguments)
            .current_dir(self.scratch.path())
            .env("OMNI_CACHE_DIR", self.scratch.path().join("cache"))
            .env("TMPDIR", self.scratch.path().join("tmp"))
            .output()
            .unwrap()
    }

    /// Check that an operation succeeded and decode its JSON report.
    fn run_json(&self, arguments: &[&str]) -> Value {
        let output = self.cli(arguments);
        assert_eq!(output.status.code(), Some(0), "{arguments:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Check a validation command's exact exit code, conformance and portable Workspace ID.
    fn validate(&self, path: &str, authoring: bool, expected: &str) -> Value {
        let mut args = vec!["validate", path];
        if authoring {
            args.push("--authoring");
        }
        let output = self.cli(&args);
        assert_eq!(
            output.status.code(),
            Some(i32::from(expected == "invalid")),
            "{args:?}: {output:?}"
        );
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| panic!("{args:?}: {error}: {output:?}"));
        assert_eq!(report["workspace_id"], self.workspace, "{path}: {report}");
        assert_eq!(report["conformance"], expected, "{path}: {report}");
        assert!(report["warnings"].is_array(), "{path}: {report}");
        if expected != "invalid" {
            assert_eq!(report["errors"], json!([]), "{path}: {report}");
        }
        report
    }

    /// Write synthetic authored bytes and create the containing directory if needed.
    fn write(&self, path: &str, bytes: impl AsRef<[u8]>) {
        write_fixture(&self.root.join(path), bytes);
    }

    /// Return a complete active profile using this library's portable Workspace ID.
    fn profile(&self, kind: &str) -> String {
        profile(&self.workspace, kind)
    }
}

/// Create synthetic authored bytes at a selected disposable path.
fn write_fixture(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// Return the twelve fields of an active OpenKit Knowledge Profile.
fn profile(workspace: &str, kind: &str) -> String {
    format!(
        "type: {kind}
title: Calibration procedure
schema_version: {PROFILE_VERSION}
openkit_status: active
scope: {{kind: workspace, workspaceId: {workspace}}}
required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]
source_refs: []
review_state: user-authored
sensitivity: normal
freshness: current
created_at: 2026-12-04T17:20:00+11:00
updated_at: 2026-12-04T06:35:00Z
"
    )
}

/// Frame exact authored metadata and Markdown as an OKF document.
fn document(fields: &str, body: &str) -> String {
    format!("---\n{fields}---\n{body}")
}

/// Require a typed diagnostic on its owning field without pinning report ordering.
fn diagnostic(report: &Value, code: &str, field: &str) {
    let expected = json!({"code": code, "field": field});
    assert!(
        report["errors"].as_array().unwrap().contains(&expected),
        "{report}"
    );
}

/// A fresh CLI init creates an OKF 0.2 bundle and both navigation documents validate.
#[test]
fn init_seeds_reserved_okf_bundle_documents() {
    let library = Library::init();
    let index = fs::read_to_string(library.root.join("pages/index.md")).unwrap();
    let (fields, _) = index
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---\n")
        .unwrap();
    let yaml: serde_yaml::Value = serde_yaml::from_str(fields).unwrap();
    assert_eq!(yaml["okf_version"].as_str(), Some("0.2"));
    for path in ["pages/index.md", "pages/log.md"] {
        library.validate(path, false, "reserved");
    }
}

/// Concept, root-index and log framing follows the OpenKit parser at the CLI boundary.
#[test]
fn validate_rejects_incompatible_document_framing() {
    let library = Library::init();
    let rule = document(
        &format!("{}applies_to: [calibration]\n", library.profile("Rule")),
        "# Rule\n",
    );
    for (path, text, code, field) in [
        (
            "pages/crlf.md",
            rule.replace('\n', "\r\n"),
            "okf.missing_frontmatter",
            "frontmatter",
        ),
        (
            "pages/eof.md",
            rule.strip_suffix("\n# Rule\n").unwrap().to_owned(),
            "okf.unclosed_frontmatter",
            "frontmatter",
        ),
        (
            "pages/log.md",
            "# Log\n\n## 2026-12-04\n- Entry\n".into(),
            "okf.invalid_log_structure",
            "body",
        ),
    ] {
        library.write(path, text);
        diagnostic(&library.validate(path, false, "invalid"), code, field);
    }
}

/// Validation confines source and schema opens to the selected library and bounds input size.
#[test]
fn validate_refuses_bad_paths_symlinks_and_oversized_inputs() {
    let library = Library::init();
    let outside = library.scratch.path().join("outside");
    let outside_index = outside.join("index.md");
    let index = b"# Outside directory\n";
    write_fixture(&outside_index, index);

    for path in [
        "index.md",
        "raw/llm-wiki.source.txt",
        "pages/../index.md",
        "pages//index.md",
        "pages/./index.md",
        "pages\\index.md",
        outside_index.to_str().unwrap(),
    ] {
        diagnostic(
            &library.validate(path, false, "invalid"),
            "okf.invalid_path",
            "path",
        );
    }

    library.write("pages/owned/index.md", "# Owned directory\n");
    fs::create_dir(library.root.join("pages/linked-file")).unwrap();
    symlink(
        "../owned/index.md",
        library.root.join("pages/linked-file/index.md"),
    )
    .unwrap();
    symlink(&outside, library.root.join("pages/linked-dir")).unwrap();
    for path in ["pages/linked-file/index.md", "pages/linked-dir/index.md"] {
        let arguments = ["validate", path];
        let output = library.cli(&arguments);
        assert_eq!(output.status.code(), Some(1), "{arguments:?}: {output:?}");
        assert!(output.stdout.is_empty(), "{arguments:?}: {output:?}");
        let error: Value = serde_json::from_slice(&output.stderr).unwrap();
        assert!(
            error["error"]
                .as_str()
                .is_some_and(|message| !message.is_empty()),
            "{arguments:?}: {error}"
        );
    }
    assert_eq!(fs::read(&outside_index).unwrap(), index);

    library.write("pages/oversized.md", []);
    fs::OpenOptions::new()
        .write(true)
        .open(library.root.join("pages/oversized.md"))
        .unwrap()
        .set_len(8 * 1024 * 1024 + 1)
        .unwrap();
    diagnostic(
        &library.validate("pages/oversized.md", false, "invalid"),
        "okf.input_too_large",
        "body",
    );

    let outside_schema = outside.join("scope-schema.yaml");
    write_fixture(&outside_schema, "allowed_types: [Rule]\n");
    fs::create_dir(library.root.join("schema")).unwrap();
    symlink(&outside_schema, library.root.join(SCHEMA)).unwrap();
    library.write(
        VALID,
        document(
            &format!("{}{RULE_FIELDS}", library.profile("Rule")),
            RULE_BODY,
        ),
    );
    diagnostic(
        &library.validate(VALID, false, "invalid"),
        "scope_schema.unreadable",
        "scope_schema",
    );
}

/// A malformed unit is isolated while valid and retained pages survive authoring and relocation.
#[test]
fn validation_authoring_index_and_relocation_preserve_authored_units() {
    let mut library = Library::init();
    let rule = library.profile("Rule");
    let authored = [
        (VALID, document(&format!("{rule}{RULE_FIELDS}"), RULE_BODY)),
        (
            LEGACY,
            document(
                &format!("{rule}applies_to: [review]\n"),
                "# Legacy profile\n\nlegacyprobeunicorn\n",
            ),
        ),
        (
            MALFORMED,
            document(&rule, "# Malformed Rule\n\nmalformedprobeunicorn\n"),
        ),
        (GROUND, document(&library.profile("Entity"), "# Basis\n")),
        (
            CLAIM,
            document(
                &format!("{}confidence: 0.8\n", library.profile("Claim")),
                "# Claim\n",
            ),
        ),
    ];
    for (path, bytes) in &authored {
        library.write(path, bytes);
    }

    diagnostic(
        &library.validate(MALFORMED, false, "invalid"),
        "scope_schema.invalid_applies_to",
        "applies_to",
    );
    let initial = library.validate(VALID, false, "scope-schema-valid");
    assert_eq!(initial["warnings"], json!([]), "{initial}");
    assert!(initial.get("fired_event").is_none());
    library.validate(CLAIM, false, "scope-schema-valid");
    let legacy_without_opt_in = library.validate(LEGACY, true, "scope-schema-valid");
    assert!(legacy_without_opt_in.get("fired_event").is_none());

    let schema = format!(
        "schema_version: {PROFILE_VERSION}
status: active
allowed_types: [Entity, Rule]
allowed_statuses: [active]
allowed_review_states: [user-authored]
allowed_sensitivities: [normal]
allowed_freshness: [current]
fired_events: ['tag:v0.2.0']
required_authoring_fields:
  Rule: [enforced_by]
"
    );
    library.write(SCHEMA, &schema);
    diagnostic(
        &library.validate(CLAIM, false, "invalid"),
        "scope_schema.type_not_allowed",
        "type",
    );
    let legacy_existing = library.validate(LEGACY, false, "scope-schema-valid");
    assert!(legacy_existing.get("fired_event").is_none());
    diagnostic(
        &library.validate(LEGACY, true, "invalid"),
        "scope_schema.missing_authoring_field",
        "enforced_by",
    );
    let authored_before_move = library.validate(VALID, true, "scope-schema-valid");
    assert_eq!(authored_before_move["fired_event"], true);
    assert_eq!(authored_before_move["warnings"], json!([]));

    let moved = library.scratch.path().join("relocated-library");
    fs::rename(&library.root, &moved).unwrap();
    library.root = moved;
    let authored_after_move = library.validate(VALID, true, "scope-schema-valid");
    assert_eq!(authored_after_move, authored_before_move);
    let index = library.run_json(&["index"]);
    assert!(
        index[0]["report"]["files"].as_u64().unwrap() >= authored.len() as u64,
        "{index}"
    );
    for (path, term) in [
        (LEGACY, "legacyprobeunicorn"),
        (MALFORMED, "malformedprobeunicorn"),
    ] {
        let results = library.run_json(&["search", term, "--mode", "bm25", "--canonical"]);
        assert!(
            results["groups"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|group| group["files"].as_array().unwrap())
                .any(|hit| hit["source"]["path"] == path),
            "index lost {path}: {results}"
        );
    }
    for (path, bytes) in &authored {
        assert_eq!(
            fs::read(library.root.join(path)).unwrap(),
            bytes.as_bytes(),
            "{path}"
        );
    }
    assert_eq!(
        fs::read(library.root.join(SCHEMA)).unwrap(),
        schema.as_bytes()
    );
}

/// Every profile field is required, and present extension values must be governed.
#[test]
fn validate_checks_profile_and_extension_fields() {
    let library = Library::init();
    library.write(GROUND, document(&library.profile("Entity"), "# Basis\n"));
    let fields = format!("{}{RULE_FIELDS}", library.profile("Rule"));
    let path = "pages/rules/candidate.md";
    for field in [
        "type",
        "title",
        "schema_version",
        "openkit_status",
        "scope",
        "required_features",
        "source_refs",
        "review_state",
        "sensitivity",
        "freshness",
        "created_at",
        "updated_at",
    ] {
        let prefix = format!("{field}:");
        let incomplete = fields
            .split_inclusive('\n')
            .filter(|line| !line.starts_with(&prefix))
            .collect::<String>();
        library.write(path, document(&incomplete, RULE_BODY));
        let report = library.validate(path, false, "invalid");
        assert!(
            report["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["field"] == field),
            "{field}: {report}"
        );
    }
    for (value, replacement, code, field) in [
        (
            "L1",
            "L3",
            "scope_schema.invalid_decision_level",
            "decision_level",
        ),
        (
            "['check:test-calibration']",
            "['none', 'check:calibration']",
            "scope_schema.invalid_enforced_by",
            "enforced_by",
        ),
        (
            "2027-01-15T06:00:00Z",
            "2027-01-15T06:00:00",
            "scope_schema.invalid_review_by",
            "review_by",
        ),
        (
            "'tag:v0.2.0'",
            "''",
            "scope_schema.invalid_valid_until_event",
            "valid_until_event",
        ),
        (
            "git-notebook.v1]",
            "git-notebook.v1, overflow.v1]",
            "profile.unsupported_required_feature",
            "required_features",
        ),
    ] {
        library.write(
            path,
            document(&fields.replacen(value, replacement, 1), RULE_BODY),
        );
        diagnostic(&library.validate(path, false, "invalid"), code, field);
    }

    library.write(
        path,
        document(&format!("{fields}status: active\n"), RULE_BODY),
    );
    diagnostic(
        &library.validate(path, false, "invalid"),
        "profile.status_projection_mismatch",
        "status",
    );
    for (workspace, code) in [
        (
            library.workspace.strip_prefix("ws_").unwrap(),
            "profile.invalid_scope",
        ),
        (
            "ws_00000000-0000-5000-8000-000000000001",
            "profile.scope_mismatch",
        ),
    ] {
        library.write(
            path,
            document(&fields.replace(&library.workspace, workspace), RULE_BODY),
        );
        diagnostic(&library.validate(path, false, "invalid"), code, "scope");
    }
    for kind in ["Procedure", "Playbook"] {
        library.write(
            path,
            document(&library.profile(kind), "# Skills-owned page\n"),
        );
        diagnostic(
            &library.validate(path, false, "invalid"),
            "scope_schema.procedure_owned_by_skill",
            "type",
        );
    }
    let observation = format!(
        "{}conflict_status: unresolved\n",
        library.profile("Observation")
    );
    library.write(path, document(&observation, "# Observation\n"));
    diagnostic(
        &library.validate(path, false, "invalid"),
        "scope_schema.invalid_conflict_subjects",
        "subject_refs",
    );
}

/// Bundle links can be unresolved, but cannot escape, and citations need a matching source ID.
#[test]
fn validate_checks_citations_and_bundle_links() {
    let library = Library::init();
    library.write(GROUND, document(&library.profile("Entity"), "# Basis\n"));
    let fields = format!("{}{RULE_FIELDS}", library.profile("Rule"));

    let future = format!("{RULE_BODY}\n[Future](./future.md)\n");
    library.write(VALID, document(&fields, &future));
    let report = library.validate(VALID, false, "scope-schema-valid");
    assert_eq!(
        report["warnings"],
        json!([{"code": "okf.unresolved_link", "field": "body"}])
    );

    let outside = format!("{RULE_BODY}\n[Outside](../../index.md)\n");
    library.write(VALID, document(&fields, &outside));
    diagnostic(
        &library.validate(VALID, false, "invalid"),
        "okf.link_outside_bundle",
        "body",
    );

    let broken_join = RULE_BODY.replace("[^basis]", "[^other]");
    library.write(VALID, document(&fields, &broken_join));
    diagnostic(
        &library.validate(VALID, false, "invalid"),
        "okf.unknown_source_id",
        "sources",
    );
}
