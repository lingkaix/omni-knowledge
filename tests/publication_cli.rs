//! Process boundary checks for local curator publication.

use std::process::{Command, Stdio};

/// A valid publish tuple on a noninteractive process cannot obtain curator approval.
#[test]
fn noninteractive_publish_refuses_owner_confirmation() {
    let root = tempfile::tempdir().unwrap();
    omni_knowledge::KnowledgeBase::init(root.path(), "Publication boundary").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_omni"))
        .args(["--root"])
        .arg(root.path())
        .args([
            "--json",
            "publish",
            "draft",
            "--operation-id",
            "integrate",
            "--base",
            &"a".repeat(40),
            "--candidate",
            &"b".repeat(40),
            "--diff-digest",
            &"d".repeat(64),
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert!(error["error"].as_str().unwrap().contains("owner-required"));
    assert!(!root.path().join("journal").exists());
}
