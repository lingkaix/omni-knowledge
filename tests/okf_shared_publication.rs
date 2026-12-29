//! History confirmation and Storage eligibility for the shared OKF 0.3 fixture on Linux.
#![cfg(target_os = "linux")]

#[path = "support/okf_home.rs"]
mod home;

use knowledge_storage::okf::{self, Convention, TrustTier};
use omni_knowledge::{
    KnowledgeBase,
    mcp_native::{NativeQueryHost, NotebookCommand},
    publication::{CuratorSave, CuratorSaveOutcome},
};
use serde_json::{Value, json};
use std::{env, fs, process::Command};

#[path = "support/okf_shared.rs"]
mod shared;
use shared::{LIBRARY, RULE, SCHEMA, WORKSPACE, fixture};

/// The PTY journey owns the temporary roots and invokes native checks in its private environment.
fn journey(action: &str) {
    let root = tempfile::tempdir().unwrap();
    home::initialize(root.path(), &[]);
    let result = Command::new("python3")
        .args([
            "-B",
            "tests/product_acceptance/okf_shared_publication.py",
            env!("CARGO_BIN_EXE_omni"),
        ])
        .arg(root.path())
        .args([WORKSPACE, action])
        .arg(env::current_exe().unwrap())
        .status()
        .expect("start the public CLI and stdio journey");
    assert!(result.success(), "shared notebook {action}: {result}");
}

/// Search and Service, issue 7. A v2 notebook retains both hits and honest partial misses.
#[test]
fn shared_source_capacity() {
    journey("capacity");
}

/// Resolve only the temporary selection passed back by this test's curator journey.
fn fixture_root() -> std::path::PathBuf {
    env::var_os("OMNI_SHARED_HOME").unwrap().into()
}

/// Inspect exact published bytes through the authorized inactive notebook view.
fn inspect(id: &str, revision: &str) -> Option<Value> {
    let mut bytes = Vec::new();
    let command = NotebookCommand::Read {
        page_id: id,
        revision: Some(revision),
        include_inactive: true,
    };
    let kb = KnowledgeBase::open(&fixture_root()).unwrap();
    if NativeQueryHost::write_notebook_cli(kb, command, true, &mut bytes).is_err() {
        assert!(bytes.is_empty());
        return None;
    }
    Some(serde_json::from_slice(&bytes).unwrap())
}

/// Parse the authored header independently of the public page projection.
fn header(text: &str) -> Value {
    let yaml = text
        .strip_prefix("---\n")
        .unwrap()
        .split_once("\n---")
        .unwrap()
        .0;
    serde_yaml::from_str(yaml).unwrap()
}

/// Storage and History. The accepted rule carries the actor of the edit and its original evidence.
#[test]
fn shared_rule_publication() {
    let Ok(revision) = env::var("OMNI_SHARED_REVISION") else {
        return journey("shared_rule_publication");
    };
    let original = fixture(&format!("pages/{RULE}"));
    let accepted = inspect("rules/calibration", &revision).unwrap();
    let text = accepted["content"].as_str().unwrap();
    let fields = header(text);
    assert_eq!(fields["generated"]["by"], "agent:calibration");
    assert_ne!(
        fields["generated"]["at"],
        header(&original)["generated"]["at"]
    );
    assert_eq!(fields["generated"]["x-lab"]["batch"], 7);
    assert_eq!(fields["sources"], header(&original)["sources"]);
    assert_eq!(fields["x-openkit-review-state"], "accepted");
    assert!(text.contains("[^weight]: [Reference weight](../basis.md)"));

    let retired = &inspect("retired", &revision).unwrap()["facts"];
    assert_eq!(retired["superseded_by"], json!(["rules/calibration"]));
    assert_eq!(retired["openkit_status"], "superseded");
    assert_eq!(retired["freshness"], "evergreen");
    assert_eq!(retired["status"], "deprecated");
    assert_eq!(retired["eligible"], false);
    let stale = &inspect("stale", &revision).unwrap()["facts"];
    assert_eq!(stale["status"], "stable");
    assert_eq!(stale["openkit_status"], "active");
    assert_eq!(stale["freshness"], "stale");
    assert_eq!(stale["eligible"], false);
    assert!(inspect("restricted", &revision).is_none());
}

/// Save one approved page through the native host and return its accepted revision.
fn save(revision: &str, text: &str, changed: bool) -> String {
    let request = CuratorSave::bind(
        &fixture_root(),
        &LIBRARY.to_string(),
        "rules/calibration",
        revision,
        text,
    )
    .unwrap();
    let CuratorSaveOutcome::Saved {
        version,
        changed: actual,
        ..
    } = request.publish().unwrap()
    else {
        panic!("approved curator save conflicted")
    };
    assert_eq!(actual, changed);
    version.as_str().to_owned()
}

/// Storage, trust and attribution. Confirmation does not renew an older human verification.
#[test]
fn shared_rule_authorship() {
    let Ok(revision) = env::var("OMNI_SHARED_REVISION") else {
        return journey("shared_rule_authorship");
    };
    let target = fixture_root().join("pages").join(RULE);
    let text = fs::read_to_string(&target).unwrap();
    let facts = okf::inspect_published_page_with_convention(
        Convention::V0_3,
        LIBRARY,
        RULE,
        &text,
        Some(&fixture(SCHEMA)),
        |_| true,
    )
    .unwrap();
    assert_eq!(facts.trust_tier, TrustTier::Unverified);
    assert_eq!(header(&text)["verified"]["by"], "human:curator");
    assert_eq!(save(&revision, &text, false), revision);
    assert_eq!(fs::read_to_string(&target).unwrap(), text);
    let changed = text
        .replace("batchquartz", "curatorquartz")
        .replace("human:curator", "human:reviewer");
    let version = save(&revision, &changed, true);
    let result = inspect("rules/calibration", &version).unwrap();
    let saved = header(result["content"].as_str().unwrap());
    assert_eq!(saved["generated"]["by"], "human:curator");
    assert_eq!(saved["x-openkit-review-state"], "user-authored");
    assert_eq!(saved["verified"]["by"], "human:reviewer");
    let restored = save(&version, &text, true);
    let prior = inspect("rules/calibration", &restored).unwrap();
    assert_eq!(
        header(prior["content"].as_str().unwrap())["generated"],
        header(&text)["generated"]
    );
}
