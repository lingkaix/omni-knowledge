//! History recovery and OKF 0.3 attribution through the Linux CLI and curator terminal.
#![cfg(target_os = "linux")]

#[path = "support/okf_home.rs"]
mod home;

use std::process::{Command, Stdio};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// Run one isolated publication journey and return the page it emits for YAML inspection.
fn journey(action: &str) -> String {
    let root = tempfile::tempdir().unwrap();
    home::initialize(root.path(), &[]);
    let result = Command::new("python3")
        .args([
            "-B",
            "tests/product_acceptance/okf_history_cli.py",
            env!("CARGO_BIN_EXE_omni"),
        ])
        .arg(root.path())
        .arg(action)
        .stderr(Stdio::inherit())
        .output()
        .expect("start the History CLI journey");
    assert!(result.status.success(), "{action}: {}", result.status);
    String::from_utf8(result.stdout).unwrap()
}

/// History and Storage require fresh marks for edits and exact accepted bytes for restores.
#[test]
fn long_history_distinguishes_edits_from_restores() {
    let start = OffsetDateTime::now_utc().unix_timestamp();
    let page = journey("history");
    let yaml = page
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---")
        .unwrap()
        .0;
    let fields: serde_json::Value = serde_yaml::from_str(yaml).unwrap();
    assert_eq!(fields["generated"]["by"], "agent:calibration");
    assert_eq!(fields["x-openkit-review-state"], "accepted");
    let at = fields["generated"]["at"].as_str().unwrap();
    let stamp = OffsetDateTime::parse(at, &Rfc3339)
        .unwrap()
        .unix_timestamp();
    assert!((start..=OffsetDateTime::now_utc().unix_timestamp()).contains(&stamp));
}

/// History recovery must finish the original proposal once and refuse changed requests.
#[test]
fn retry_after_a_proposal_ref_lock_preserves_one_candidate() {
    journey("retry");
}
