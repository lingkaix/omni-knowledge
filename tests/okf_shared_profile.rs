//! OKF 0.3 §§5–8 and openkit-knowledge-profile-v2 through the public CLI.
#![cfg(unix)]

use serde_json::{Value, json};
use std::{fs, process::Command};

#[path = "support/okf_shared.rs"]
mod shared;
use shared::{LIBRARY, RULE, SCHEMA, WORKSPACE, fixture};

const CONCEPTS: [&str; 5] = [RULE, "basis.md", "retired.md", "restricted.md", "stale.md"];

/// Storage, Local OKF validation. Both conventions must preserve authored bytes even on refusal.
#[test]
fn cli_validates_without_rewriting_the_notebook() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("library");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_omni"))
            .env("OMNI_CACHE_DIR", dir.path().join("cache"))
            .env("OMNI_HISTORY_ROOT", dir.path().join("history"))
            .env("TMPDIR", dir.path())
            .arg("--root")
            .arg(&root)
            .arg("--json")
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["init", "--name", "Instrument care"]).status.success());
    let marker = root.join("omni-knowledge.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    let index = root.join("pages/index.md");
    let legacy = "---\nokf_version: \"0.2\"\n---\n# Instruments\n";
    fs::write(&index, legacy).unwrap();
    manifest["convention_version"] = json!("0.2");
    fs::write(&marker, manifest.to_string()).unwrap();
    let old = run(&["validate", "pages/index.md"]);
    assert!(old.status.success(), "{old:?}");
    assert_eq!(fs::read_to_string(index).unwrap(), legacy);

    manifest["library_id"] = json!(LIBRARY.to_string());
    manifest["convention_version"] = json!("0.3");
    fs::write(&marker, manifest.to_string()).unwrap();
    fs::create_dir_all(root.join("schema")).unwrap();
    fs::write(root.join(SCHEMA), fixture(SCHEMA)).unwrap();
    fs::create_dir_all(root.join("pages/rules")).unwrap();
    let paths = ["index.md", "log.md"].into_iter().chain(CONCEPTS);
    for name in paths.clone() {
        let path = format!("pages/{name}");
        fs::write(root.join(&path), fixture(&path)).unwrap();
    }
    for name in paths {
        let path = format!("pages/{name}");
        let output = run(&["validate", &path]);
        assert_eq!(
            fs::read_to_string(root.join(&path)).unwrap(),
            fixture(&path)
        );
        assert!(output.status.success(), "{path}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["workspace_id"], WORKSPACE);
        let expected = if CONCEPTS.contains(&name) {
            "scope-schema-valid"
        } else {
            "reserved"
        };
        assert_eq!(report["conformance"], expected, "{report}");
    }
    let outside = fixture(&format!("pages/{RULE}")).replace("../basis.md", "../../outside.md");
    let path = format!("pages/{RULE}");
    fs::write(root.join(&path), &outside).unwrap();
    let refused = run(&["validate", &path]);
    assert_eq!(refused.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(report["conformance"], "invalid");
    assert_eq!(fs::read_to_string(root.join(path)).unwrap(), outside);
    assert_eq!(fs::read_to_string(marker).unwrap(), manifest.to_string());
    assert_eq!(
        fs::read_to_string(root.join(SCHEMA)).unwrap(),
        fixture(SCHEMA)
    );
}
