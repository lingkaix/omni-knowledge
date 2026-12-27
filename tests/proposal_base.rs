//! History proposal confirmation and Storage installation require a draft made on the accepted tip.
#![cfg(target_os = "linux")]

use knowledge_core::{
    admission::{Account, Configuration, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::{Key, Outcome, Priority, Submission},
};
use knowledge_history::{Confirmation, History, Oid};
use knowledge_storage::{Phase, Scope, Store, WriteContext, WritePolicy};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    time::Instant,
};

/// Native identity of the shared OKF 0.3 notebook.
const LIBRARY: &str = "018fd2fb-90e5-7000-8000-000000000321";

/// Bind and publish through the same terminal journey as the shared OKF publication tests.
fn journey(root: &Path, case: &str) -> Vec<u8> {
    let result = Command::new("python3")
        .args([
            "-B",
            "tests/product_acceptance/proposal_base.py",
            env!("CARGO_BIN_EXE_omni"),
        ])
        .arg(root)
        .args([LIBRARY, case])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{case}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

/// History proposal list and diff distinguish the original base from the current accepted tip.
#[test]
fn pending_proposal_keeps_its_original_base() {
    journey(tempfile::tempdir().unwrap().path(), "display");
}

/// History requires refusal before a prompt even with a valid current diff and digest.
#[test]
fn reinspection_does_not_renew_curator_authority() {
    journey(tempfile::tempdir().unwrap().path(), "publish");
}

/// Allow writes only to the selected disposable library.
struct Policy;

impl WritePolicy for Policy {
    /// Match the native selection used to publish the completed operation.
    fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
        Ok(WriteContext {
            library_id: LIBRARY.into(),
            revision: 0,
            text_root: "pages".into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: vec![],
        })
    }
}

/// History and Storage both reject fresh approval while honoring an existing completed operation.
#[test]
fn native_confirmation_distinguishes_replay_from_an_obsolete_draft() {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
    let evidence: Value = serde_json::from_slice(&journey(dir.path(), "native")).unwrap();
    let home = dir.path().join("library");
    let repo = dir.path().join("history").join(LIBRARY);
    let account = Account::start(
        File::open(dir.path()).unwrap(),
        Configuration {
            memory_bytes: Some(512 << 20),
            storage_bytes: None,
        },
        Scheduling {
            max_pending: 8,
            max_records: 8,
            max_descriptor_bytes: 64 << 10,
            per_mount: 1,
        },
    )
    .unwrap();
    let digest = ContentDigest::new(hex::encode(Sha256::digest(LIBRARY.as_bytes()))).unwrap();
    let key = Key {
        context: "proposal-base-test",
        library: LIBRARY,
        mount: None,
        source: "omni-knowledge.json",
        version: &digest,
        recipe: &digest,
        processor: &digest,
    };
    let budget = Budget {
        max_files: 4096,
        max_bytes: 8 << 20,
        max_millis: 60_000,
        max_memory_bytes: 96 << 20,
    };
    account
        .submit(Submission {
            key,
            operation_id: "approval-test",
            job_id: "approval-test",
            budget,
            reservation: History::required_resources(&budget).unwrap(),
            priority: Priority::Normal,
            max_attempts: 1,
        })
        .unwrap();
    let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
    let scope = Scope {
        claim: &claim,
        key,
        scratch_bytes: 16 << 20,
    };
    let history = History::open_configured(&repo, &home, "pages", None, &claim).unwrap();
    let store = Store::open(&home, LIBRARY, "history", Policy).unwrap();
    let winner = &evidence["winner"];
    let completed = Confirmation {
        proposal_id: "winner".into(),
        base: Oid::parse(winner["base"].as_str().unwrap()).unwrap(),
        candidate: Oid::parse(winner["candidate"].as_str().unwrap()).unwrap(),
        diff_digest: winner["diff_digest"].as_str().unwrap().into(),
    };
    let head = history.head(&claim).unwrap().unwrap();
    assert_eq!(head.as_str(), evidence["head"].as_str().unwrap());
    let replay = history
        .prepare_confirmation("publish-winner", &completed, &claim)
        .unwrap();
    assert_eq!(replay.candidate.as_ref(), Some(&head));
    let retry = store
        .apply_confirmation(&history, "publish-winner", &completed, &scope)
        .unwrap();
    assert_eq!(retry.phase, Phase::SavedLocal);
    assert!(!retry.newly_prepared);
    assert_eq!(retry.prepared.unwrap().candidate.as_ref(), Some(&head));

    let diff = history.proposal_diff("pending", &claim).unwrap();
    assert_eq!(diff.proposal.original_base, Some(completed.base));
    assert_eq!(diff.expected_base.as_ref(), Some(&head));
    let stale = Confirmation {
        proposal_id: diff.proposal.proposal_id,
        base: head.clone(),
        candidate: diff.proposal.candidate,
        diff_digest: diff.comparison.diff_digest,
    };
    let state = || {
        let refs = Command::new("git")
            .arg("--git-dir")
            .arg(&repo)
            .arg("show-ref")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(refs.status.success());
        let files = [
            "journal/history.jsonl",
            "pages/basis.md",
            "pages/rules/calibration.md",
        ]
        .map(|path| fs::read(home.join(path)).unwrap());
        (refs.stdout, files)
    };
    let before = state();
    let prepared = history
        .prepare_confirmation("prepare-old", &stale, &claim)
        .map(|p| p.candidate);
    let installed = store
        .apply_confirmation(&history, "install-old", &stale, &scope)
        .map(|inspection| inspection.phase);
    assert!(
        matches!(prepared, Err(knowledge_history::Error::Conflict))
            && matches!(installed, Err(knowledge_storage::Error::Conflict)),
        "expected conflicts from both owners, got {prepared:?} and {installed:?}"
    );
    for operation in ["prepare-old", "install-old"] {
        assert!(
            history
                .inspect_confirmation(operation, &stale, &claim)
                .unwrap()
                .is_none()
        );
    }
    assert_eq!(state(), before);
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
}
