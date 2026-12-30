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

/// Direct human saves after an intervening accepted publication.
mod sibling_save {
    use super::*;
    use knowledge_core::{
        admission::Account,
        backend::Budget,
        data::ContentDigest,
        jobs::{Key, Outcome, Priority, Submission},
    };
    use knowledge_history::{Change, Destination, History, Mode, Oid, OwnerContext, Request};
    use knowledge_storage::{Expected, Phase, Scope, Store};
    use sha2::{Digest, Sha256};
    use std::{os::unix::fs::PermissionsExt, path::PathBuf, time::Instant};

    const PAGE: &str = "pages/basis.md";
    const SIBLING: &str = "pages/rules/calibration.md";
    const MARKER: &str = "omni-knowledge.json";

    /// Keep the process-wide admission account and selected repository local to one notebook.
    fn isolated(check: impl FnOnce(Notebook)) {
        const ROOT: &str = "OMNI_SAVE_TEST_DIRECTORY";
        if let Some(root) = env::var_os(ROOT) {
            let root = PathBuf::from(root);
            home::initialize(&root, &[]);
            check(Notebook(root.join("library")));
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        for name in ["history", "cache", "home"] {
            let path = root.join(name);
            fs::create_dir(&path).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let result = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(ROOT, &root)
            .env("HOME", root.join("home"))
            .env("XDG_DATA_HOME", root.join("home"))
            .env("XDG_CACHE_HOME", root.join("cache"))
            .env("OMNI_CACHE_DIR", root.join("cache"))
            .env("OMNI_HISTORY_ROOT", root.join("history"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("running 1 test"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    /// The shared portable notebook, reopened for each independent observation.
    struct Notebook(PathBuf);

    impl Notebook {
        /// Run one owner operation under a real claim and settle it before the next save.
        fn with_history<T>(
            &self,
            run: impl FnOnce(&History, &Store<home::Policy>, &Scope<'_>) -> T,
        ) -> T {
            let account = Account::current().unwrap();
            let identity = ContentDigest::new(hex::encode(Sha256::digest(home::LIBRARY))).unwrap();
            let key = Key {
                context: "notebook-save",
                library: home::LIBRARY,
                source: MARKER,
                mount: None,
                version: &identity,
                recipe: &identity,
                processor: &identity,
            };
            let budget = Budget {
                max_files: 128,
                max_bytes: 8 << 20,
                max_millis: 60_000,
                max_memory_bytes: 96 << 20,
            };
            let id = uuid::Uuid::new_v4().to_string();
            let submitted = account
                .submit(Submission {
                    key,
                    operation_id: &id,
                    job_id: &id,
                    budget,
                    reservation: History::required_resources(&budget).unwrap(),
                    priority: Priority::Normal,
                    max_attempts: 1,
                })
                .unwrap();
            let queue = account.queue();
            let claim = queue.claim(Instant::now()).unwrap().unwrap();
            assert_eq!(claim.job(), submitted.job);
            let scope = Scope {
                claim: &claim,
                key,
                scratch_bytes: 16 << 20,
            };
            let repo = self.0.with_file_name("history").join(home::LIBRARY);
            let history = if repo.exists() {
                History::open_configured(&repo, &self.0, "pages", None, &claim).unwrap()
            } else {
                let owner = OwnerContext {
                    name: "Curator".into(),
                    email: "curator@example.invalid".into(),
                    agent: None,
                    tool: None,
                    session: None,
                    mode: Mode::UnsignedExplicit,
                };
                let history = History::init(&repo, &self.0, "pages", owner, &claim).unwrap();
                fs::set_permissions(repo, fs::Permissions::from_mode(0o700)).unwrap();
                history
            };
            let store = Store::open(&self.0, home::LIBRARY, "history", home::Policy).unwrap();
            let result = run(&history, &store, &scope);
            queue.settle(&claim, key, Outcome::Completed).unwrap();
            queue.retire(claim.job(), key).unwrap();
            result
        }

        /// Publish exact entries through Storage with the current native file witnesses.
        fn publish(&self, operation: &str, entries: &[(&str, Option<String>)]) -> Oid {
            self.with_history(|history, store, scope| {
                let request = Request {
                    operation_id: operation.into(),
                    base: history.head(scope.claim).unwrap(),
                    destination: Destination::Accepted,
                    changes: entries
                        .iter()
                        .map(|(path, text)| Change {
                            path: (*path).into(),
                            text: text.clone(),
                        })
                        .collect(),
                };
                let expected: Vec<_> = request
                    .changes
                    .iter()
                    .map(|change| Expected {
                        path: change.path.clone(),
                        version: store.observe(&change.path, scope).unwrap(),
                    })
                    .collect();
                let saved = store.apply(history, &request, &expected, scope).unwrap();
                assert_eq!(saved.phase, Phase::SavedLocal);
                assert!(saved.current_matches);
                saved.prepared.unwrap().candidate.unwrap()
            })
        }

        /// Read both complete texts at one proven head and compare them to their installed bytes.
        fn pages(&self, head: &Oid) -> [String; 2] {
            self.with_history(|history, store, scope| {
                let snapshot = store.accepted_snapshot(history, scope).unwrap().unwrap();
                assert_eq!(snapshot.revision(), head);
                [PAGE, SIBLING].map(|path| {
                    let text = snapshot.page(path).unwrap().unwrap();
                    assert_eq!(fs::read(self.0.join(path)).unwrap(), text.as_bytes());
                    text
                })
            })
        }

        /// Open both pages before the Rule is edited and accepted by a human.
        fn edit_rule(&self) -> (Oid, String, Oid, String) {
            let seen = self.publish(
                "initial",
                &[
                    (PAGE, Some(fixture(PAGE))),
                    (SIBLING, Some(fixture(SIBLING))),
                    (SCHEMA, Some(fixture(SCHEMA))),
                ],
            );
            let [page, rule] = self.pages(&seen);
            let edited = rule.replace("each batch", "each new batch");
            let result = CuratorSave::bind(
                &self.0,
                home::LIBRARY,
                "rules/calibration",
                seen.as_str(),
                &edited,
            )
            .unwrap()
            .publish()
            .unwrap();
            let CuratorSaveOutcome::Saved {
                version,
                changed: true,
                ..
            } = result
            else {
                panic!("Rule edit failed: {result:?}")
            };
            let [current, saved] = self.pages(&version);
            assert_eq!(current, page);
            assert!(saved.contains("each new batch"));
            (seen, page, version, saved)
        }

        /// Bind the approved bytes to the revision read by the editor.
        fn approve(&self, seen: &Oid, text: &str) -> CuratorSave {
            CuratorSave::bind(&self.0, home::LIBRARY, "basis", seen.as_str(), text).unwrap()
        }

        /// A refusal must leave the accepted tip, visible text and publication journal intact.
        fn refused(&self, request: CuratorSave, head: &Oid, conflict: bool) {
            let before =
                || [PAGE, "journal/history.jsonl"].map(|p| fs::read(self.0.join(p)).unwrap());
            let bytes = before();
            let result = request.publish();
            if conflict {
                assert_eq!(
                    result,
                    Ok(CuratorSaveOutcome::Conflict {
                        current_version: head.clone()
                    })
                );
            } else {
                result.unwrap_err();
            }
            assert_eq!(before(), bytes);
            self.with_history(|history, _, scope| {
                assert_eq!(history.head(scope.claim).unwrap().as_ref(), Some(head));
            });
        }
    }

    /// History and Storage require one integration on the Rule tip and exact scalar substitutions.
    #[test]
    fn edited_page_preserves_the_accepted_rule() {
        isolated(|book| {
            let (seen, page, head, rule) = book.edit_rule();
            let draft = format!("{page}\nA second measurement.\r\n");
            let outcome = book.approve(&seen, &draft).publish().unwrap();
            let CuratorSaveOutcome::Saved {
                version,
                content_digest,
                changed: true,
                ..
            } = outcome
            else {
                panic!("independent page edit refused: {outcome:?}")
            };
            let [saved, sibling] = book.pages(&version);
            assert_eq!(sibling, rule);
            let fields = header(&saved);
            let stamp = fields["generated"]["at"].as_str().unwrap();
            let original = header(&page);
            let before = original["generated"]["at"].as_str().unwrap();
            assert_ne!(stamp, before);
            let expected = draft
                .replace("process:omni", "human:curator")
                .replace("review-state: accepted", "review-state: user-authored")
                .replace(before, stamp);
            assert_eq!(saved, expected);
            assert_eq!(content_digest, hex::encode(Sha256::digest(&expected)));
            book.with_history(|history, _, scope| {
                let commit = history.version(&version, scope.claim).unwrap();
                assert_eq!(commit.parents.len(), 2);
                assert_eq!(commit.parents[0], head);
                assert_eq!(commit.affected_paths, [PAGE]);
            });
        });
    }

    /// Correcting only a generated actor returns the newer head without publishing again.
    #[test]
    fn corrected_marks_keep_the_rule_tip() {
        isolated(|book| {
            let (seen, page, head, rule) = book.edit_rule();
            let draft = page.replace("process:omni", "human:other");
            assert_eq!(
                book.approve(&seen, &draft).publish().unwrap(),
                CuratorSaveOutcome::Saved {
                    version: head.clone(),
                    content_digest: hex::encode(Sha256::digest(&page)),
                    changed: false,
                    automatic_marks: vec![okf::AutomaticMark {
                        field: "generated.by",
                        submitted: "human:other".into(),
                        saved: "process:omni".into(),
                    }],
                }
            );
            assert_eq!(book.pages(&head), [page, rule]);
        });
    }

    /// Neither a header edit nor a restored file or governing entry can authorize a stale no-op.
    #[test]
    fn unchanged_submission_requires_continuous_page_and_rules() {
        isolated(|book| {
            let marker = fs::read_to_string(book.0.join(MARKER)).unwrap();
            let initial = book.publish(
                "initial",
                &[
                    (PAGE, Some(fixture(PAGE))),
                    (SIBLING, Some(fixture(SIBLING))),
                    (MARKER, Some(marker.clone())),
                ],
            );
            let [original, _] = book.pages(&initial);
            let title = original.replace("title: Reference weight", "title: Updated weight");
            let renamed = book.publish("retitle", &[(PAGE, Some(title.clone()))]);
            book.refused(book.approve(&initial, &original), &renamed, true);
            let [page, _] = book.pages(&renamed);
            assert_eq!(page, title);

            book.publish("remove-page", &[(PAGE, None)]);
            let recreated = book.publish("restore-page", &[(PAGE, Some(page.clone()))]);
            book.refused(book.approve(&renamed, &page), &recreated, true);
            assert_eq!(book.pages(&recreated)[0], page);

            book.publish("add-schema", &[(SCHEMA, Some(fixture(SCHEMA)))]);
            let removed = book.publish("remove-schema", &[(SCHEMA, None)]);
            book.refused(book.approve(&recreated, &page), &removed, true);
            assert_eq!(book.pages(&removed)[0], page);

            // Withdrawing access invalidates an already bound gesture, even before a new read.
            let bound = book.approve(&removed, &format!("{page}\nNew text.\n"));
            let mut excluded: Value = serde_json::from_str(&marker).unwrap();
            excluded["exposure"]["excluded_paths"] = json!([PAGE]);
            let hidden = book.publish("exclude", &[(MARKER, Some(excluded.to_string()))]);
            book.refused(bound, &hidden, false);
            let restored = book.publish("restore-access", &[(MARKER, Some(marker))]);
            book.refused(book.approve(&removed, &page), &restored, true);
            assert_eq!(book.pages(&restored)[0], page);
        });
    }

    /// A later Rule cannot override a competing edit even when submitting the original text.
    #[test]
    fn intervening_home_edit_survives_an_unchanged_submission() {
        isolated(|book| {
            let (seen, page, head, _) = book.edit_rule();
            fs::write(book.0.join(PAGE), format!("{page}\nOutside edit.\n")).unwrap();
            book.refused(book.approve(&seen, &page), &head, true);
        });
    }

    /// A valid current publication cannot replace the lost proof of the editor's own revision.
    #[test]
    fn current_receipt_cannot_stand_in_for_the_seen_receipt() {
        isolated(|book| {
            let (seen, page, head, rule) = book.edit_rule();
            let initial = hex::encode(Sha256::digest("initial"));
            fs::remove_file(
                book.0
                    .join("journal/recovery")
                    .join(initial)
                    .join("prepared.json"),
            )
            .unwrap();
            assert_eq!(book.pages(&head), [page.clone(), rule]);
            book.refused(
                book.approve(&seen, &format!("{page}\nNew text.\n")),
                &head,
                false,
            );
        });
    }
}
