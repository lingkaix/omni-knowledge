//! Check the UI save message against real bound History and Storage publication.

use knowledge_core::{
    admission::{Account, Configuration, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::{Key, Outcome, Priority, Submission},
};
use knowledge_history::{
    Change, Confirmation, Destination, History, Mode, Oid, OwnerContext, Request, State,
};
use knowledge_storage::{Expected, Phase, Scope, Store, WriteContext, WritePolicy, okf};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};

const FIXTURE_ENV: &str = "OMNI_UI_PUBLISH_FIXTURE";
const MIB: u64 = 1024 * 1024;
const PAGE: &str = "notebook/cited";
const PAGE_PATH: &str = "pages/notebook/cited.md";
const NESTED_PAGE: &str = "research/sources/cited";
const NESTED_PAGE_PATH: &str = "pages/research/sources/cited.md";
const NAVIGATION: [(&str, &str); 2] = [
    (
        "pages/index.md",
        "---\nokf_version: \"0.2\"\n---\n# Fixture navigation\n",
    ),
    (
        "pages/log.md",
        "# Fixture update log\n\n## 2024-01-01\n\n* Published fixture pages.\n",
    ),
];
const PROPOSED_PAGE: &str = "proposals/retained";
const PROPOSED_PATH: &str = "pages/proposals/retained.md";

/// Use a separate test process for each case because Core owns one account per process.
/// Set the native cache and History roots on the child command without changing the test runner's environment.
fn isolated(test: &str, exercise: impl FnOnce(Fixture)) {
    isolated_at(test, "pages", exercise);
}

/// Run a publication case with the selected authored root under the same private process policy.
fn isolated_at(test: &str, text_root: &'static str, exercise: impl FnOnce(Fixture)) {
    if let Some(root) = std::env::var_os(FIXTURE_ENV) {
        exercise(Fixture::new(Path::new(&root), text_root));
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    for name in ["cache", "history", "process-home", "scratch"] {
        DirBuilder::new()
            .mode(0o700)
            .create(root.join(name))
            .unwrap();
    }
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(FIXTURE_ENV, &root)
        .env("HOME", root.join("process-home"))
        .env("XDG_DATA_HOME", root.join("process-home"))
        .env("OMNI_CACHE_DIR", root.join("cache"))
        .env("OMNI_HISTORY_ROOT", root.join("history"))
        .env("TMPDIR", root.join("scratch"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{test} failed ({})\n{}\n{}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    );
}

/// Authorize fixture bootstrap and verification under this one synthetic library.
struct SelectedFixture(String, &'static str);

impl WritePolicy for SelectedFixture {
    /// Select the same library identity and text root as the actual bridge fixture.
    fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
        Ok(WriteContext {
            library_id: self.0.clone(),
            revision: 0,
            text_root: self.1.into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: Vec::new(),
        })
    }
}

/// Bootstrap and reopen a real native library using distinct, settled owner claims.
struct Fixture {
    home: PathBuf,
    repo: PathBuf,
    library: String,
    text_root: &'static str,
    account: &'static Account,
    owner: OwnerContext,
    base: Oid,
    base_text: String,
}

impl Fixture {
    /// Publish the baseline through native Storage, including actual History and a saved journal proof.
    fn new(root: &Path, text_root: &'static str) -> Self {
        let home = root.join("library");
        let kb = omni_knowledge::KnowledgeBase::init(&home, "UI publish fixture").unwrap();
        let library = kb.config.library_id.unwrap();
        let repo = root.join("history").join(&library);
        let account = Account::start(
            File::open(root.join("cache")).unwrap(),
            Configuration {
                memory_bytes: Some(2048 * MIB),
                storage_bytes: None,
            },
            Scheduling {
                max_pending: 8,
                max_records: 64,
                max_descriptor_bytes: 128 * 1024,
                per_mount: 1,
            },
        )
        .unwrap();
        let owner = OwnerContext {
            name: "UI publish fixture".into(),
            email: "fixture@example.invalid".into(),
            agent: None,
            tool: None,
            session: None,
            mode: Mode::UnsignedExplicit,
        };
        let workspace = okf::workspace_id(library.parse().unwrap());
        let base_text = format!(
            "---\ntype: Decision\ntitle: Bound note\nschema_version: openkit-scope-knowledge-schema-v1\n\
             openkit_status: active\nreview_state: user-authored\nsensitivity: normal\nfreshness: current\n\
             created_at: 2024-01-01T00:00:00Z\nupdated_at: 2024-01-01T00:00:00Z\n\
             scope: {{kind: workspace, workspaceId: {workspace}}}\n\
             required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
             source_refs: []\nx-fixture: unchanged extension\n---\n# Section\r\n\r\nOriginal café",
        );
        let base = with_claim(account, &library, "bridge-bootstrap", |scope| {
            let history =
                History::init(&repo, &home, text_root, owner.clone(), scope.claim).unwrap();
            fs::set_permissions(&repo, fs::Permissions::from_mode(0o700)).unwrap();
            let store = open_store(&home, &library, text_root);
            let mut changes: Vec<_> = [
                (PAGE_PATH, base_text.as_str()),
                (NESTED_PAGE_PATH, base_text.as_str()),
            ]
            .into_iter()
            .chain(NAVIGATION)
            .map(|(path, text)| Change {
                path: path.replacen("pages", text_root, 1),
                text: Some(text.to_owned()),
            })
            .collect();
            if text_root == "wiki" {
                let path = "omni-knowledge.json";
                let mut marker: Value =
                    serde_json::from_slice(&fs::read(home.join(path)).unwrap()).unwrap();
                marker["text_root"] = json!(text_root);
                changes.push(Change {
                    path: path.into(),
                    text: Some(marker.to_string()),
                });
            }
            let expected: Vec<_> = changes
                .iter()
                .map(|change| Expected {
                    path: change.path.clone(),
                    version: store.observe(&change.path, scope).unwrap(),
                })
                .collect();
            let result = store
                .apply(
                    &history,
                    &Request {
                        operation_id: "bridge-baseline".into(),
                        base: None,
                        destination: Destination::Accepted,
                        changes,
                    },
                    &expected,
                    scope,
                )
                .unwrap();
            assert_eq!(result.phase, Phase::SavedLocal);
            assert!(result.current_matches);
            result.prepared.unwrap().candidate.unwrap()
        });
        Self {
            home,
            repo,
            library,
            text_root,
            account,
            owner,
            base,
            base_text,
        }
    }

    /// Reopen the durable owners under a fresh fixture claim independent of the bridge.
    fn check<T>(
        &self,
        id: &str,
        inspect: impl FnOnce(&History, &Store<SelectedFixture>, &Scope<'_>) -> T,
    ) -> T {
        with_claim(self.account, &self.library, id, |scope| {
            let history = History::open(
                &self.repo,
                &self.home,
                self.text_root,
                self.owner.clone(),
                scope.claim,
            )
            .unwrap();
            inspect(
                &history,
                &open_store(&self.home, &self.library, self.text_root),
                scope,
            )
        })
    }

    /// Open the same library type passed to the packaged shell's bridge function.
    fn bridge(&self) -> ui_bridge::Library {
        ui_bridge::open(&self.home).unwrap()
    }

    /// Encode the real WebView message for the selected library, page and authored version.
    fn message(&self, page: &str, version: &Oid, body: &str) -> Value {
        json!({"op":"saveText", "library_id":self.library, "page_id":page,
            "expected_version":version.as_str(), "body":body})
    }

    /// Read the actual authored file after the bridge returns.
    fn home_bytes(&self) -> Vec<u8> {
        fs::read(self.home.join(PAGE_PATH)).unwrap()
    }

    /// Count only actual accepted first-parent commits and keep their current head.
    fn accepted(&self, id: &str) -> Vec<Oid> {
        self.check(id, |history, _, scope| {
            let page = history.commits(None, 12, scope.claim).unwrap();
            assert!(page.next.is_none());
            page.entries
                .into_iter()
                .map(|commit| commit.version)
                .collect()
        })
    }

    /// Read the documented visible History writer journal as a no-effect oracle.
    fn journal(&self) -> String {
        fs::read_to_string(self.home.join("journal/history.jsonl")).unwrap()
    }

    /// Publish a competing header edit through the real native curator outside the body-only UI.
    fn publish_new_header(&self, text: &str) -> Oid {
        self.check("native-header-winner", |history, store, scope| {
            let proposal_id = "native-header";
            let request = Request {
                operation_id: "native-header-proposal".into(),
                base: Some(self.base.clone()),
                destination: Destination::Proposal {
                    proposal_id: proposal_id.into(),
                },
                changes: vec![Change {
                    path: PAGE_PATH.into(),
                    text: Some(text.to_owned()),
                }],
            };
            let prepared = history.prepare(&request, scope.claim).unwrap();
            assert_eq!(
                history.publish(&request.operation_id, scope.claim).unwrap(),
                State::Published(prepared.clone()),
            );
            let diff = history.proposal_diff(proposal_id, scope.claim).unwrap();
            assert_eq!(diff.expected_base.as_ref(), Some(&self.base));
            let candidate = prepared.candidate.unwrap();
            assert_eq!(diff.proposal.candidate, candidate);
            let approval = Confirmation {
                proposal_id: proposal_id.into(),
                base: self.base.clone(),
                candidate,
                diff_digest: diff.comparison.diff_digest,
            };
            let result = store
                .apply_confirmation(history, "native-header-integration", &approval, scope)
                .unwrap();
            assert_eq!(result.phase, Phase::SavedLocal);
            assert!(result.current_matches);
            result.prepared.unwrap().candidate.unwrap()
        })
    }

    /// Apply one native Storage change set to the cited page outside the body-only UI writer.
    fn apply_native(&self, id: &str, text: Option<String>) {
        self.check(id, |history, store, scope| {
            let request = Request {
                operation_id: id.into(),
                base: Some(self.base.clone()),
                destination: Destination::Accepted,
                changes: vec![Change {
                    path: PAGE_PATH.into(),
                    text,
                }],
            };
            let expected = vec![Expected {
                path: PAGE_PATH.into(),
                version: store.observe(PAGE_PATH, scope).unwrap(),
            }];
            let result = store.apply(history, &request, &expected, scope).unwrap();
            assert_eq!(result.phase, Phase::SavedLocal);
            assert!(result.current_matches);
        })
    }
}

/// Exclude one published page through the real manifest exposure boundary.
fn exclude_page(home: &Path, path: &str) {
    let marker = home.join("omni-knowledge.json");
    let mut value: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    value["exposure"]["excluded_paths"] = json!([path]);
    fs::write(&marker, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
}

/// Exercise public Storage with the same selected writer lane as the bridge.
fn open_store(home: &Path, library: &str, text_root: &'static str) -> Store<SelectedFixture> {
    Store::open(
        home,
        library,
        "history",
        SelectedFixture(library.to_owned(), text_root),
    )
    .unwrap()
}

/// Borrow a genuine Core job for fixture setup or verification, then return its credit.
fn with_claim<T>(
    account: &Account,
    library: &str,
    id: &str,
    work: impl FnOnce(&Scope<'_>) -> T,
) -> T {
    let descriptor = ContentDigest::new(digest(id.as_bytes())).unwrap();
    let key = Key {
        context: "ui-bridge-test",
        library,
        source: PAGE_PATH,
        mount: None,
        version: &descriptor,
        recipe: &descriptor,
        processor: &descriptor,
    };
    let budget = Budget {
        max_files: 192,
        max_bytes: 8 * MIB,
        max_millis: 120_000,
        max_memory_bytes: 96 * MIB,
    };
    let submission = account
        .submit(Submission {
            key,
            operation_id: id,
            job_id: id,
            budget,
            reservation: History::required_resources(&budget).unwrap(),
            priority: Priority::Normal,
            max_attempts: 1,
        })
        .unwrap();
    let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
    assert_eq!(claim.job(), submission.job);
    let result = work(&Scope {
        claim: &claim,
        key,
        scratch_bytes: 16 * MIB,
    });
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
    result
}

/// Compute expected exact byte and patch digests without reading the bridge response.
fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Dispatch the same raw string entry point as the packaged shell and require its JSON response.
fn answer(bridge: &ui_bridge::Library, message: &Value) -> Value {
    let message = message.to_string();
    let reply = ui_bridge::answer(bridge, &message).expect("shell bridge did not answer saveText");
    serde_json::from_str(&reply).unwrap()
}

/// Let trusted native code approve this exact save before delivering its WebView message.
fn approve(bridge: &mut ui_bridge::Library, message: &Value) {
    ui_bridge::bind_curator(bridge, &message.to_string()).unwrap();
}

/// Check the successful save outcome before using its immutable version as further evidence.
fn saved(reply: &Value, changed: bool) -> Oid {
    assert_eq!(reply["op"], "saveText", "unexpected save reply {reply}");
    assert_eq!(reply["changed"], changed, "unexpected save reply {reply}");
    Oid::parse(reply["version"].as_str().unwrap()).unwrap()
}

/// Require the specific typed refusal at the UI bridge boundary.
fn refuses(reply: &Value, code: &str) {
    assert_eq!(reply["op"], "error", "unexpected save reply {reply}");
    assert_eq!(reply["code"], code, "unexpected save reply {reply}");
}

/// The declared wiki remains browsable and readable, but the pages-only writer cannot edit it.
#[test]
fn mapped_wiki_reads_the_accepted_page_without_edit() {
    isolated_at(
        "mapped_wiki_reads_the_accepted_page_without_edit",
        "wiki",
        |fixture| {
            let bridge = fixture.bridge();
            let path = "wiki/notebook/cited.md";
            let root = answer(&bridge, &json!({"op":"browse", "path":""}));
            assert_eq!(root["text_root"], "wiki");
            assert!(
                root["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["path"] == "wiki")
            );
            let folder = answer(&bridge, &json!({"op":"browse", "path":"wiki/notebook"}));
            assert_eq!(folder["entries"], json!([{"path":path,"kind":"governed"}]));
            let page = answer(&bridge, &json!({"op":"read", "path":path}));
            assert_eq!(page["label"], "accepted", "{page}");
            assert_eq!(page["text_root"], "wiki");
            assert_eq!(page["path"], path);
            assert_eq!(page["page_id"], PAGE);
            assert_eq!(page["library_id"], fixture.library);
            assert_eq!(page["version"], fixture.base.as_str());
            assert_eq!(page["text"], fixture.base_text);
            assert_eq!(page["facts"]["eligible"], true);
            assert_eq!(page["truncated"], false);
            assert_eq!(page["editable"], false);
        },
    );
}

/// Only trusted native binding authorizes the exact library, logical page, base and full Markdown.
#[test]
fn save_requires_a_native_session_bound_to_the_exact_request() {
    isolated(
        "save_requires_a_native_session_bound_to_the_exact_request",
        |fixture| {
            let mut bridge = fixture.bridge();
            let draft = format!("{}!", fixture.base_text);
            let message = fixture.message(PAGE, &fixture.base, &draft);
            let before = fixture.journal();
            let current = answer(&bridge, &json!({"op":"read", "path":PAGE_PATH}));
            assert_eq!(current["editable"], true);
            // A capability probe cannot approve a save or change accepted state.
            use omni_knowledge::publication::CuratorSave;
            let foreign = "018fd2fb-90e5-7000-8000-000000000001";
            assert!(!CuratorSave::can_bind(&fixture.home, foreign, PAGE));
            assert!(!CuratorSave::can_bind(
                &fixture.home,
                &fixture.library,
                "../cited"
            ));
            assert!(!CuratorSave::can_bind(
                &fixture.home.join("pages"),
                &fixture.library,
                PAGE
            ));
            assert!(CuratorSave::can_bind(&fixture.home, &fixture.library, PAGE));
            refuses(&answer(&bridge, &message), "owner_required");
            assert_eq!(fixture.journal(), before);
            assert_eq!(fixture.accepted("probe-head"), vec![fixture.base.clone()]);
            let forged = json!({"op":"bind_curator", "save":message}).to_string();
            assert!(ui_bridge::answer(&bridge, &forged).is_none());
            refuses(&answer(&bridge, &message), "owner_required");

            let mut other_library = message.clone();
            other_library["library_id"] = json!(foreign);
            assert!(ui_bridge::bind_curator(&mut bridge, &other_library.to_string()).is_err());
            let edits = [
                ("library_id", other_library["library_id"].clone()),
                ("page_id", json!("notebook/another")),
                (
                    "expected_version",
                    json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
                ),
                (
                    "body",
                    json!(draft.replace("unchanged extension", "different header")),
                ),
            ];
            for (field, change) in edits {
                let mut bridge = fixture.bridge();
                approve(&mut bridge, &message);
                let mut altered = message.clone();
                altered[field] = change;
                refuses(&answer(&bridge, &altered), "owner_required");
            }
            let new_header = draft.replace("review_state: user-authored", "review_state: invented");
            let report = okf::validate(
                fixture.library.parse().unwrap(),
                "notebook/cited.md",
                &new_header,
                None,
                okf::Check::Existing,
                |_| false,
            );
            assert_eq!(report.conformance, okf::Conformance::Invalid);
            let changed_header = fixture.message(PAGE, &fixture.base, &new_header);
            approve(&mut bridge, &changed_header);
            refuses(&answer(&bridge, &changed_header), "invalid");
            assert_eq!(
                fixture.accepted("session-refusals"),
                vec![fixture.base.clone()]
            );
            assert_eq!(fixture.home_bytes(), fixture.base_text.as_bytes());
            assert_eq!(fixture.journal(), before);
            fixture.check("session-proposals", |history, _, scope| {
                assert!(
                    history
                        .proposals(None, 12, scope.claim)
                        .unwrap()
                        .entries
                        .is_empty()
                );
            });
        },
    );
}

/// A changed save to an authored `sources` subfolder creates one commit and keeps byte-for-byte Markdown.
#[test]
fn changed_save_publishes_one_commit_and_exact_home_bytes() {
    isolated(
        "changed_save_publishes_one_commit_and_exact_home_bytes",
        |fixture| {
            let mut bridge = fixture.bridge();
            let body = format!("{}!", fixture.base_text);
            let message = fixture.message(NESTED_PAGE, &fixture.base, &body);
            approve(&mut bridge, &message);
            let reply = answer(&bridge, &message);
            let published = saved(&reply, true);
            assert_eq!(reply["automatic_marks"], json!([]));
            assert_eq!(reply["content_digest"], digest(body.as_bytes()));
            let installed = fs::read(fixture.home.join(NESTED_PAGE_PATH)).unwrap();
            assert_eq!(installed, body.as_bytes());
            assert_eq!(fixture.home_bytes(), fixture.base_text.as_bytes());
            let listed = answer(
                &bridge,
                &json!({"op":"browse", "path":"pages/research/sources"}),
            );
            assert_eq!(
                listed["entries"],
                json!([{"path":NESTED_PAGE_PATH, "kind":"governed"}])
            );
            assert_eq!(
                fixture.accepted("changed-commits"),
                vec![published.clone(), fixture.base.clone()]
            );
            fixture.check("changed-blob", |history, _, scope| {
                let accepted_body = history
                    .version_text(&published, NESTED_PAGE_PATH, scope.claim)
                    .unwrap();
                assert_eq!(accepted_body, body);
                assert_eq!(digest(&installed), digest(accepted_body.as_bytes()));
            });
            refuses(&answer(&bridge, &message), "owner_required");
            assert_eq!(
                fixture.accepted("one-shot-commits"),
                vec![published, fixture.base.clone()]
            );
        },
    );
}

/// A4 requires the confirmed proposal's actual parents, exact patch and same-operation saved journal proof.
#[test]
fn save_uses_the_same_confirmed_integration_and_storage_operation() {
    isolated(
        "save_uses_the_same_confirmed_integration_and_storage_operation",
        |fixture| {
            let mut bridge = fixture.bridge();
            let body = format!("{} approved via bridge", fixture.base_text);
            let message = fixture.message(PAGE, &fixture.base, &body);
            approve(&mut bridge, &message);
            let integrated = saved(&answer(&bridge, &message), true);
            fixture.check("a4-evidence", |history, store, scope| {
                let integration = history.version(&integrated, scope.claim).unwrap();
                assert_eq!(integration.parents.len(), 2);
                assert_eq!(integration.parents[0], fixture.base);
                let candidate = &integration.parents[1];
                assert_ne!(candidate, &integrated);
                let proposal = history
                    .proposals(None, 12, scope.claim)
                    .unwrap()
                    .entries
                    .into_iter()
                    .find(|proposal| &proposal.candidate == candidate)
                    .expect("retained exact proposal");
                assert_eq!(proposal.original_base.as_ref(), Some(&fixture.base));
                let patch = history
                    .compare(Some(&fixture.base), candidate, scope.claim)
                    .unwrap();
                assert_eq!(patch.affected_paths, vec![PAGE_PATH]);
                let integration_patch = history
                    .compare(Some(&fixture.base), &integrated, scope.claim)
                    .unwrap();
                assert_eq!(patch.diff_digest, integration_patch.diff_digest);
                let approval = Confirmation {
                    proposal_id: proposal.proposal_id,
                    base: fixture.base.clone(),
                    candidate: candidate.clone(),
                    diff_digest: patch.diff_digest,
                };
                let operation = integration.attribution.operation_id.unwrap();
                assert_ne!(
                    proposal.commit.attribution.operation_id.as_deref(),
                    Some(operation.as_str())
                );
                let confirmed = history
                    .inspect_confirmation(&operation, &approval, scope.claim)
                    .unwrap()
                    .unwrap();
                let State::Published(prepared) = confirmed else {
                    panic!("expected confirmed publication, got {confirmed:?}");
                };
                assert_eq!(prepared.candidate.as_ref(), Some(&integrated));
                assert_eq!(prepared.operation_id, operation);
                let receipt = store.inspect(history, &operation, scope).unwrap();
                assert_eq!(receipt.phase, Phase::SavedLocal);
                assert!(receipt.current_matches);
                assert_eq!(receipt.prepared.as_ref(), Some(&prepared));
                let saved_records: Vec<Value> = fixture
                    .journal()
                    .lines()
                    .map(|line| serde_json::from_str::<Value>(line).unwrap())
                    .filter(|record| {
                        record["outcome"] == "saved_local" && record["operation_id"] == operation
                    })
                    .collect();
                assert_eq!(saved_records.len(), 1);
                assert_eq!(saved_records[0]["candidate"], integrated.as_str());
            });
        },
    );
}

/// A byte-identical save returns the same version and adds no history or proposal commit.
#[test]
fn unchanged_save_creates_no_commit() {
    isolated("unchanged_save_creates_no_commit", |fixture| {
        let mut bridge = fixture.bridge();
        let message = fixture.message(PAGE, &fixture.base, &fixture.base_text);
        approve(&mut bridge, &message);
        let reply = answer(&bridge, &message);
        assert_eq!(saved(&reply, false), fixture.base);
        assert_eq!(reply["automatic_marks"], json!([]));
        assert_eq!(
            fixture.accepted("unchanged-head"),
            vec![fixture.base.clone()]
        );
        assert_eq!(fixture.home_bytes(), fixture.base_text.as_bytes());
        fixture.check("unchanged-proposals", |history, _, scope| {
            assert!(
                history
                    .proposals(None, 12, scope.claim)
                    .unwrap()
                    .entries
                    .is_empty()
            );
        });
    });
}

/// A concurrent header-only publication invalidates the full authored base and leaves the losing draft intact in the conflict reply.
#[test]
fn stale_save_reports_the_winning_version_and_retains_the_losing_draft() {
    isolated(
        "stale_save_reports_the_winning_version_and_retains_the_losing_draft",
        |fixture| {
            let mut loser = fixture.bridge();
            let losing_body = format!("{} losing draft", fixture.base_text);
            let losing_request = fixture.message(PAGE, &fixture.base, &losing_body);
            approve(&mut loser, &losing_request);

            let winning_body = fixture
                .base_text
                .replace("unchanged extension", "winner header");
            let winning_version = fixture.publish_new_header(&winning_body);
            let journal_after_winner = fixture.journal();

            let conflict = answer(&loser, &losing_request);
            refuses(&conflict, "conflict");
            assert!(conflict.get("automatic_marks").is_none());
            assert_eq!(conflict["kind"], "version-conflict");
            assert_eq!(conflict["currentVersion"], winning_version.as_str());
            assert_eq!(conflict["draft"], losing_body);
            assert_eq!(fixture.home_bytes(), winning_body.as_bytes());
            assert_eq!(
                fixture.accepted("conflict-head"),
                vec![winning_version, fixture.base.clone()]
            );
            assert_eq!(fixture.journal(), journal_after_winner);
        },
    );
}

/// The trusted writer refuses non-pages and reserved entries even when sent through the normal save bridge.
#[test]
fn writer_refuses_originals_pointers_reserved_pages_and_proposals() {
    isolated(
        "writer_refuses_originals_pointers_reserved_pages_and_proposals",
        |fixture| {
            let original = fixture.home.parent().unwrap().join("original.md");
            let raw_bytes = b"Original fixture supplied by the user";
            fs::write(&original, raw_bytes).unwrap();
            let library = omni_knowledge::KnowledgeBase::open(&fixture.home).unwrap();
            let raw_path = library.import(&original, &["fixture".into()]).unwrap();
            assert_eq!(raw_path, "raw/original.md");
            let pointer_file = fs::read_dir(fixture.home.join("sources"))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .find(|path| path.extension().is_some_and(|ext| ext == "md"))
                .unwrap();
            let pointer_path = format!(
                "sources/{}",
                pointer_file.file_name().unwrap().to_str().unwrap()
            );
            let pointer_bytes = fs::read(&pointer_file).unwrap();
            let library_id = fixture.library.parse().unwrap();
            let proposal_text = format!("{} pending proposal", fixture.base_text);
            let proposal_report = okf::validate(
                library_id,
                PROPOSED_PATH.strip_prefix("pages/").unwrap(),
                &proposal_text,
                None,
                okf::Check::Existing,
                |_| false,
            );
            assert_eq!(
                proposal_report.conformance,
                okf::Conformance::ScopeSchemaValid
            );
            let pending = fixture.check("denied-proposal-setup", |history, _, scope| {
                for (path, text) in NAVIGATION {
                    let report = okf::validate(
                        library_id,
                        path.strip_prefix("pages/").unwrap(),
                        text,
                        None,
                        okf::Check::Existing,
                        |_| false,
                    );
                    assert_eq!(report.conformance, okf::Conformance::Reserved);
                    assert_eq!(
                        history
                            .version_text(&fixture.base, path, scope.claim)
                            .unwrap(),
                        text
                    );
                }
                let request = Request {
                    operation_id: "pending-proposal".into(),
                    base: Some(fixture.base.clone()),
                    destination: Destination::Proposal {
                        proposal_id: "retained".into(),
                    },
                    changes: vec![Change {
                        path: PROPOSED_PATH.into(),
                        text: Some(proposal_text.clone()),
                    }],
                };
                let prepared = history.prepare(&request, scope.claim).unwrap();
                assert_eq!(
                    history.publish(&request.operation_id, scope.claim).unwrap(),
                    State::Published(prepared.clone())
                );
                let proposal = history.proposal_diff("retained", scope.claim).unwrap();
                assert_eq!(
                    prepared.candidate.as_ref(),
                    Some(&proposal.proposal.candidate)
                );
                assert_eq!(proposal.expected_base.as_ref(), Some(&fixture.base));
                assert_eq!(proposal.comparison.affected_paths, vec![PROPOSED_PATH]);
                assert_eq!(
                    history
                        .version_text(&proposal.proposal.candidate, PROPOSED_PATH, scope.claim)
                        .unwrap(),
                    proposal_text
                );
                assert_eq!(
                    history
                        .read_optional_text(&fixture.base, PROPOSED_PATH, scope.claim)
                        .unwrap(),
                    None
                );
                proposal
            });
            let before = fixture.journal();
            for page in [
                "raw/original",
                &raw_path,
                pointer_path.strip_suffix(".md").unwrap(),
                &pointer_path,
                "index",
                "log",
                "notebook/index",
                "notebook/log",
                PROPOSED_PAGE,
                "proposals/retained.md",
            ] {
                let mut bridge = fixture.bridge();
                let message = fixture.message(page, &fixture.base, &fixture.base_text);
                match ui_bridge::bind_curator(&mut bridge, &message.to_string()) {
                    Ok(()) => refuses(&answer(&bridge, &message), "not_a_page"),
                    Err(ui_bridge::Error::Publish(error)) => {
                        assert_eq!(error.code(), "not_a_page", "wrong refusal for {page}");
                    }
                    Err(error) => panic!("wrong refusal for {page}: {error:?}"),
                }
            }
            assert_eq!(
                fixture.accepted("denied-paths-head"),
                vec![fixture.base.clone()]
            );
            assert_eq!(fixture.home_bytes(), fixture.base_text.as_bytes());
            assert_eq!(fs::read(fixture.home.join(raw_path)).unwrap(), raw_bytes);
            assert_eq!(fs::read(pointer_file).unwrap(), pointer_bytes);
            assert_eq!(fixture.journal(), before);
            for (path, text) in NAVIGATION {
                assert_eq!(fs::read(fixture.home.join(path)).unwrap(), text.as_bytes());
            }
            assert!(!fixture.home.join(PROPOSED_PATH).exists());
            fixture.check("denied-proposal-retained", |history, _, scope| {
                for (path, text) in NAVIGATION {
                    assert_eq!(
                        history
                            .version_text(&fixture.base, path, scope.claim)
                            .unwrap(),
                        text
                    );
                }
                assert_eq!(
                    history.proposal_diff("retained", scope.claim).unwrap(),
                    pending
                );
                assert_eq!(
                    history.proposals(None, 12, scope.claim).unwrap().entries,
                    vec![pending.proposal.clone()]
                );
                assert_eq!(
                    history
                        .version_text(&pending.proposal.candidate, PROPOSED_PATH, scope.claim)
                        .unwrap(),
                    proposal_text
                );
            });
        },
    );
}

/// Published bytes stay the accepted revision after the working file changes.
#[test]
fn accepted_page_ignores_later_home_bytes() {
    isolated("accepted_page_ignores_later_home_bytes", |fixture| {
        fs::write(fixture.home.join(PAGE_PATH), "WORKING-BODY-B\n").unwrap();
        fs::write(fixture.home.join("raw/note.md"), "bridge raw hello\n").unwrap();
        fs::write(fixture.home.join("pages/only-home.md"), "ONLY-HOME-B\n").unwrap();
        let inactive = fixture
            .base_text
            .replace("openkit_status: active", "openkit_status: archived");
        fixture.check("archive-page", |history, store, scope| {
            let result = store
                .apply(
                    history,
                    &Request {
                        operation_id: "archive-page".into(),
                        base: history.head(scope.claim).unwrap(),
                        destination: Destination::Accepted,
                        changes: vec![Change {
                            path: "pages/inactive.md".into(),
                            text: Some(inactive.replace("Original café", "INACTIVE-BODY")),
                        }],
                    },
                    &[Expected {
                        path: "pages/inactive.md".into(),
                        version: store.observe("pages/inactive.md", scope).unwrap(),
                    }],
                    scope,
                )
                .unwrap();
            assert_eq!(result.phase, Phase::SavedLocal);
        });
        let bridge = fixture.bridge();
        let read = answer(
            &bridge,
            &json!({"op":"read","path":PAGE_PATH,"length":524288}),
        );
        let text = read["text"].as_str().unwrap_or("");
        assert_eq!(read["label"], "accepted", "{read}");
        assert!(text.contains("Original café"), "{read}");
        assert!(!text.contains("WORKING-BODY-B"), "{read}");
        let raw = answer(&bridge, &json!({"op":"read","path":"raw/note.md"}));
        assert_eq!(raw["label"], "ungoverned_source", "{raw}");
        assert_eq!(raw["text"], "bridge raw hello\n", "{raw}");
        let hidden = answer(&bridge, &json!({"op":"read","path":"pages/only-home.md"}));
        assert_eq!(hidden["code"], "not_landed", "{hidden}");
        assert!(!hidden.to_string().contains("ONLY-HOME-B"), "{hidden}");
        let listed = answer(&bridge, &json!({"op":"browse","path":"","limit":1000}));
        let entries = listed["entries"].as_array().expect("browse entries");
        assert!(
            entries
                .iter()
                .any(|entry| entry["path"] == "pages" && entry["kind"] == "directory"),
            "{listed}"
        );
        assert!(
            entries.iter().all(|entry| entry["path"] != PAGE_PATH
                && entry["path"] != "pages/only-home.md"
                && entry["path"] != "pages/inactive.md"
                && entry["path"] != "journal"),
            "{listed}"
        );
        let notebook = answer(
            &bridge,
            &json!({"op":"browse","path":"pages/notebook","limit":1000}),
        );
        assert!(
            notebook["entries"].as_array().is_some_and(|entries| entries
                .iter()
                .any(|entry| entry["path"] == PAGE_PATH && entry["kind"] == "governed")),
            "{notebook}"
        );
        let inactive_read = answer(&bridge, &json!({"op":"read","path":"pages/inactive.md"}));
        assert_eq!(inactive_read["code"], "not_landed", "{inactive_read}");
        assert!(
            !inactive_read.to_string().contains("INACTIVE-BODY"),
            "{inactive_read}"
        );
        let found = answer(&bridge, &json!({"op":"search","query":"Original"}));
        let hits = found["hits"]
            .as_array()
            .unwrap_or_else(|| panic!("search hits: {found}"));
        assert!(
            hits.iter().any(|hit| hit["path"] == PAGE_PATH
                && hit["text"].as_str().unwrap_or("").contains("Original")),
            "{found}"
        );
        assert!(!found.to_string().contains("WORKING-BODY-B"), "{found}");
        fs::remove_dir_all(&fixture.repo).unwrap();
        let offline = answer(&bridge, &json!({"op":"browse","path":"","limit":1000}));
        assert_eq!(offline["op"], "error", "{offline}");
        assert_eq!(offline["code"], "offline", "{offline}");
        assert!(!offline.to_string().contains("Original"), "{offline}");
    });
}

/// The acceptance page: `title: One`, an unknown key, and the two body lines, with `\n` endings.
fn fixture_page(library: &str) -> String {
    let workspace = okf::workspace_id(library.parse().unwrap());
    format!(
        "---\ntype: Decision\ntitle: One\nschema_version: openkit-scope-knowledge-schema-v1\n\
         openkit_status: active\nreview_state: user-authored\nsensitivity: normal\nfreshness: current\n\
         created_at: 2024-01-01T00:00:00Z\nupdated_at: 2024-01-01T00:00:00Z\n\
         scope: {{kind: workspace, workspaceId: {workspace}}}\n\
         required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
         source_refs: []\nx-kept: yes\n---\n# Section\nsecond line\n"
    )
}

/// Replace the cited page through native Storage so the UI save starts from those exact bytes.
fn install_page(fixture: &Fixture, id: &str, text: &str) -> Oid {
    fixture.check(id, |history, store, scope| {
        let result = store
            .apply(
                history,
                &Request {
                    operation_id: id.into(),
                    base: history.head(scope.claim).unwrap(),
                    destination: Destination::Accepted,
                    changes: vec![Change {
                        path: PAGE_PATH.into(),
                        text: Some(text.to_owned()),
                    }],
                },
                &[Expected {
                    path: PAGE_PATH.into(),
                    version: store.observe(PAGE_PATH, scope).unwrap(),
                }],
                scope,
            )
            .unwrap();
        assert_eq!(result.phase, Phase::SavedLocal);
        result.prepared.unwrap().candidate.unwrap()
    })
}

/// The message the editor posts, including the transport id the page uses to match the reply.
fn editor_save(read: &Value, body: &str) -> Value {
    json!({
        "op": "saveText",
        "id": "r-edit",
        "library_id": read["library_id"],
        "page_id": read["page_id"],
        "expected_version": read["version"],
        "body": body,
    })
}

/// End, type `!`, save, and reopen: one commit, and the only added byte is that character.
#[test]
fn fixture_edit_appends_one_character_and_keeps_line_endings() {
    isolated(
        "fixture_edit_appends_one_character_and_keeps_line_endings",
        |fixture| {
            let page = fixture_page(&fixture.library);
            assert!(page.contains("title: One"), "{page}");
            assert!(page.contains("x-kept: yes"), "{page}");
            assert!(page.contains("# Section\nsecond line\n"), "{page}");
            assert!(!page.contains('\r'), "{page}");
            let installed = install_page(&fixture, "install-fixture-edit", &page);
            let mut bridge = fixture.bridge();
            let read = answer(&bridge, &json!({"op":"read","path":PAGE_PATH}));
            assert_eq!(read["label"], "accepted", "{read}");
            assert_eq!(read["text"], page, "{read}");
            assert_eq!(read["version"], installed.as_str(), "{read}");
            assert_eq!(read["page_id"], PAGE, "{read}");
            assert_eq!(read["library_id"], fixture.library, "{read}");
            let draft = format!("{page}!");
            let message = editor_save(&read, &draft);
            let before = fixture.accepted("before-fixture-edit");
            approve(&mut bridge, &message);
            let reply = answer(&bridge, &message);
            let published = saved(&reply, true);
            assert_eq!(fixture.home_bytes(), draft.as_bytes());
            let reopened = answer(&bridge, &json!({"op":"read","path":PAGE_PATH}));
            assert_eq!(reopened["text"], draft, "{reopened}");
            let shown = reopened["text"].as_str().unwrap();
            assert!(shown.contains("x-kept: yes"), "{shown}");
            assert!(shown.contains("# Section\nsecond line\n!"), "{shown}");
            assert!(!shown.contains('\r'), "{shown}");
            let commits = fixture.accepted("after-fixture-edit");
            assert_eq!(commits.first(), Some(&published));
            assert_eq!(commits.len(), before.len() + 1);
            let same = editor_save(&reopened, &draft);
            approve(&mut bridge, &same);
            assert_eq!(saved(&answer(&bridge, &same), false), published);
            assert_eq!(
                fixture.accepted("unchanged-fixture-edit").len(),
                commits.len()
            );
        },
    );
}

/// A stale base returns the typed conflict and leaves the losing draft out of the saved file.
#[test]
fn stale_fixture_save_keeps_the_draft_and_reports_the_typed_conflict() {
    isolated(
        "stale_fixture_save_keeps_the_draft_and_reports_the_typed_conflict",
        |fixture| {
            let page = fixture_page(&fixture.library);
            install_page(&fixture, "install-fixture-stale", &page);
            let mut bridge = fixture.bridge();
            let read = answer(&bridge, &json!({"op":"read","path":PAGE_PATH}));
            let draft = format!("{page}!");
            let message = editor_save(&read, &draft);
            approve(&mut bridge, &message);
            let winner = page.replace("second line\n", "winner line\n");
            let winning = install_page(&fixture, "fixture-stale-winner", &winner);
            let conflict = answer(&bridge, &message);
            refuses(&conflict, "conflict");
            assert_eq!(conflict["kind"], "version-conflict", "{conflict}");
            assert_eq!(conflict["currentVersion"], winning.as_str(), "{conflict}");
            assert_eq!(conflict["draft"], draft, "{conflict}");
            assert_eq!(fixture.home_bytes(), winner.as_bytes());
            assert_ne!(fixture.home_bytes(), draft.as_bytes());
        },
    );
}

/// A governed subdirectory listing must come from History even if the working tree has more nodes.
#[test]
fn governed_browse_ignores_unpublished_working_paths_and_budget() {
    isolated(
        "governed_browse_ignores_unpublished_working_paths_and_budget",
        |fixture| {
            fs::create_dir_all(fixture.home.join("pages/notebook/work-only")).unwrap();
            fs::write(
                fixture.home.join("pages/notebook/work-only/draft.md"),
                "not published",
            )
            .unwrap();
            let bridge = fixture.bridge();
            let roomy = answer(
                &bridge,
                &json!({"op":"browse","path":"pages/notebook","limit":20}),
            );
            let bounded = answer(
                &bridge,
                &json!({"op":"browse","path":"pages/notebook","limit":1}),
            );
            let expected = json!([{"path":PAGE_PATH,"kind":"governed"}]);
            assert_eq!(
                (roomy["entries"].clone(), bounded["entries"].clone()),
                (expected.clone(), expected),
                "roomy {roomy}; limit 1 {bounded}"
            );
        },
    );
}

/// The selected accepted page returns the ui-edit publishing commit with only id, time, and paths.
#[test]
fn history_returns_the_redacted_ui_edit_commit() {
    isolated("history_returns_the_redacted_ui_edit_commit", |fixture| {
        let mut bridge = fixture.bridge();
        let body = format!("{} ui-edit history", fixture.base_text);
        let message = fixture.message(PAGE, &fixture.base, &body);
        approve(&mut bridge, &message);
        let published = saved(&answer(&bridge, &message), true);
        let reply = answer(&bridge, &json!({"op":"history","path":PAGE_PATH}));
        assert_eq!(reply["op"], "history", "{reply}");
        assert_eq!(reply["status"], "ok", "{reply}");
        let entries = reply["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2, "{reply}");
        let entry = &entries[0];
        assert_eq!(entry["commit"], published.as_str(), "{reply}");
        assert_eq!(entries[1]["commit"], fixture.base.as_str(), "{reply}");
        assert!(entry["time"].as_i64().unwrap() > 0, "{reply}");
        assert!(
            entry["paths"]
                .as_array()
                .unwrap()
                .iter()
                .any(|path| path == PAGE_PATH),
            "{reply}"
        );
        let encoded = reply.to_string();
        assert!(!encoded.contains("author"), "{encoded}");
        assert!(!encoded.contains("committer"), "{encoded}");
        assert!(!encoded.contains("UI publish fixture"), "{encoded}");
        assert!(!encoded.contains("fixture@example.invalid"), "{encoded}");
    });
}

/// A library without accepted history reports the fixed absent outcome, not a generic failure.
#[test]
fn history_without_governance_is_absent() {
    isolated("history_without_governance_is_absent", |fixture| {
        let ungoverned = fixture.home.with_file_name("ungoverned-history-control");
        omni_knowledge::KnowledgeBase::init(&ungoverned, "Ungoverned history control").unwrap();
        fs::write(
            ungoverned.join("raw/plain.md"),
            "plain
",
        )
        .unwrap();
        for path in ["raw/plain.md", PAGE_PATH] {
            let reply = answer(
                &ui_bridge::open(&ungoverned).unwrap(),
                &json!({"op":"history","path":path}),
            );
            assert_eq!(reply["status"], "absent", "{path}: {reply}");
            assert_eq!(reply["entries"], json!([]), "{reply}");
        }
    });
}

/// A current exposure exclusion stays typed as denied rather than failed or absent.
#[test]
fn history_exclusion_is_denied() {
    isolated("history_exclusion_is_denied", |fixture| {
        exclude_page(&fixture.home, PAGE_PATH);
        let reply = answer(&fixture.bridge(), &json!({"op":"history","path":PAGE_PATH}));
        assert_eq!(reply["status"], "denied", "{reply}");
        assert_eq!(reply["entries"], json!([]), "{reply}");
    });
}

/// A corrupt readable repository is a failed read, distinct from both absence and denial.
#[test]
fn corrupt_history_is_failed() {
    isolated("corrupt_history_is_failed", |fixture| {
        let objects = fixture.repo.join("objects");
        let held = fixture.repo.join("objects-held");
        fs::rename(&objects, &held).unwrap();
        let reply = answer(&fixture.bridge(), &json!({"op":"history","path":PAGE_PATH}));
        fs::rename(&held, &objects).unwrap();
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["entries"], json!([]), "{reply}");
    });
}

/// After accepting one byte, transfer the referring directory to a separate library.
struct ShortDelivery {
    directory: PathBuf,
    received: Vec<u8>,
}

impl std::io::Write for ShortDelivery {
    /// Accept one byte on the first nonempty write and retain any later disclosure for inspection.
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.received.is_empty() && !bytes.is_empty() {
            self.received.push(bytes[0]);
            omni_knowledge::KnowledgeBase::init(&self.directory, "Child").unwrap();
            return Ok(1);
        }
        self.received.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    /// All accepted bytes are immediately observable.
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Stop a short JSON reply before another write can reveal a newly inaccessible referrer.
#[test]
fn backlink_delivery_stops_when_a_child_takes_the_source() {
    isolated(
        "backlink_delivery_stops_when_a_child_takes_the_source",
        |fixture| {
            use omni_knowledge::mcp_native::{NativeQueryHost, NotebookCommand};
            let source = format!(
                "{}\n[Target](../research/sources/cited.md)",
                fixture.base_text
            );
            fixture.apply_native("link-target", Some(source));
            let mut output = ShortDelivery {
                directory: fixture.home.join("pages/notebook"),
                received: Vec::new(),
            };
            let result = NativeQueryHost::write_notebook_cli(
                omni_knowledge::KnowledgeBase::open(&fixture.home).unwrap(),
                NotebookCommand::Read {
                    page_id: NESTED_PAGE,
                    revision: None,
                    include_inactive: false,
                },
                true,
                &mut output,
            );
            assert_eq!(
                output.received.len(),
                1,
                "delivery continued after revocation"
            );
            assert!(result.is_err(), "revocation must stop the read");
        },
    );
}

/// Inactive inspection reports a real link to the successor, never the succession alone.
#[test]
fn inactive_successor_needs_an_authored_link() {
    isolated("inactive_successor_needs_an_authored_link", |fixture| {
        let workspace = okf::workspace_id(fixture.library.parse().unwrap());
        let local =
            |page: &str| page.replace("ws_d953712d-d6e7-56e6-ac64-f3b17f59f442", &workspace);
        let target = local(include_str!(
            "../../../tests/fixtures/okf-shared/pages/basis.md"
        ));
        let retired = local(include_str!(
            "../../../tests/fixtures/okf-shared/pages/retired.md"
        ))
        .replace("rules/calibration.md", "basis.md");
        let linked = format!("{retired}\n[Reference](basis.md)\n");
        let initial =
            fixture.adopt_profile(&[("pages/basis.md", &target), ("pages/retired.md", &retired)]);
        let bridge = fixture.bridge();
        let read = |path: &str| answer(&bridge, &json!({"op":"read", "path":path}));
        let links = |revision: &Oid| {
            let reply = read("pages/basis.md");
            assert_eq!(reply["version"], revision.as_str(), "{reply}");
            reply["facts"]["linked_from"].clone()
        };
        let source = read("pages/retired.md");
        assert_eq!(
            source["facts"]["superseded_by"],
            json!(["basis"]),
            "{source}"
        );
        assert_eq!(links(&initial), json!([]));
        let added = fixture.publish("add-body-link", &[("pages/retired.md", &linked)]);
        assert_eq!(
            links(&added),
            json!([{"page_id":"retired", "title":"Previous rule", "eligible":false}])
        );
        let removed = fixture.publish("remove-body-link", &[("pages/retired.md", &retired)]);
        assert_eq!(links(&removed), json!([]));
    });
}

impl Fixture {
    /// Commit the supplied text changes through Storage and return the accepted candidate.
    fn publish(&self, id: &str, edits: &[(&str, &str)]) -> Oid {
        self.check(id, |history, store, scope| {
            let request = Request {
                operation_id: id.into(),
                base: history.head(scope.claim).unwrap(),
                destination: Destination::Accepted,
                changes: edits
                    .iter()
                    .map(|&(path, text)| Change {
                        path: path.into(),
                        text: Some(text.into()),
                    })
                    .collect(),
            };
            let expected: Vec<_> = edits
                .iter()
                .map(|&(path, _)| Expected {
                    path: path.into(),
                    version: store.observe(path, scope).unwrap(),
                })
                .collect();
            let result = store.apply(history, &request, &expected, scope).unwrap();
            assert_eq!(result.phase, Phase::SavedLocal);
            assert!(result.current_matches);
            result.prepared.unwrap().candidate.unwrap()
        })
    }

    /// Publish the OKF 0.3 marker, navigation and supplied pages in one accepted revision.
    fn adopt_profile(&self, pages: &[(&str, &str)]) -> Oid {
        let marker = "omni-knowledge.json";
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(self.home.join(marker)).unwrap()).unwrap();
        manifest["convention_version"] = json!("0.3");
        let manifest = manifest.to_string();
        let mut edits = vec![
            (marker, manifest.as_str()),
            (
                "pages/index.md",
                include_str!("../../../tests/fixtures/okf-shared/pages/index.md"),
            ),
        ];
        edits.extend_from_slice(pages);
        self.publish("adopt-profile", &edits)
    }
}

/// A trusted save reports only actual substitutions and preserves every unrelated submitted byte.
#[test]
fn save_reports_installed_marks_and_owned_only_corrections() {
    isolated(
        "save_reports_installed_marks_and_owned_only_corrections",
        |fixture| {
            let workspace = okf::workspace_id(fixture.library.parse().unwrap());
            let old = "2026-01-02T12:00:00Z";
            let original = include_str!("../../../tests/fixtures/okf-shared/pages/basis.md")
            .replace("ws_d953712d-d6e7-56e6-ac64-f3b17f59f442", &workspace)
            .replace("generated: {by: \"process:omni\", at: \"2026-01-02T12:00:00Z\", x-lab: {batch: 7}}",
                "generated:\n  by:  'process:omni' # original\n  at: '2026-01-02T12:00:00Z'\n  x-lab: {batch: 7, by: 'process:omni'}")
            .replace("ten grams.\n", "ten grams.\r\nCafe\u{301}\rLast line");
            let initial = fixture.adopt_profile(&[
                (PAGE_PATH, &original),
                (
                    "schema/scope-schema.yaml",
                    include_str!("../../../tests/fixtures/okf-shared/schema/scope-schema.yaml"),
                ),
            ]);
            let mut bridge = fixture.bridge();
            let mut submit = |base: &Oid, text: &str| {
                let message = fixture.message(PAGE, base, text);
                approve(&mut bridge, &message);
                answer(&bridge, &message)
            };
            let comment = original.replace("# original", "# corrected");
            let reply = submit(&initial, &comment);
            let annotated = saved(&reply, true);
            assert_eq!(fixture.home_bytes(), comment.as_bytes());
            assert_eq!(reply["automatic_marks"], json!([]));
            let draft = comment.replace("ten grams", "eleven grams");
            let reply = submit(&annotated, &draft);
            let published = saved(&reply, true);
            let installed = String::from_utf8(fixture.home_bytes()).unwrap();
            let at = installed
                .split_once("\n  at: '")
                .unwrap()
                .1
                .split_once('\'')
                .unwrap()
                .0;
            assert_ne!(at, old);
            let expected = draft
                .replace("by:  'process:omni'", "by:  'human:curator'")
                .replace(old, at)
                .replace(
                    "x-openkit-review-state: accepted",
                    "x-openkit-review-state: user-authored",
                );
            assert_eq!(installed, expected);
            assert_eq!(reply["content_digest"], digest(installed.as_bytes()));
            let marks = reply["automatic_marks"].as_array().unwrap();
            assert_eq!(marks.len(), 3);
            for (field, submitted, saved) in [
                ("generated.by", "process:omni", "human:curator"),
                ("generated.at", old, at),
                ("x-openkit-review-state", "accepted", "user-authored"),
            ] {
                assert!(
                    marks.contains(&json!({"field":field, "submitted":submitted, "saved":saved})),
                    "{marks:?}"
                );
            }
            fixture.check("saved-mark-blob", |history, _, scope| {
                assert_eq!(
                    history
                        .version_text(&published, PAGE_PATH, scope.claim)
                        .unwrap(),
                    installed
                );
            });
            let corrected = submit(
                &published,
                &installed.replace("human:curator", "human:other"),
            );
            assert_eq!(saved(&corrected, false), published);
            assert_eq!(corrected["content_digest"], reply["content_digest"]);
            assert_eq!(
                corrected["automatic_marks"],
                json!([{"field":"generated.by", "submitted":"human:other", "saved":"human:curator"}])
            );
            assert_eq!(fixture.home_bytes(), installed.as_bytes());
            assert_eq!(
                fixture.accepted("no-correction-commit"),
                vec![published.clone(), annotated, initial, fixture.base.clone()]
            );

            let next = installed
                .replace(at, old)
                .replace("eleven grams", "twelve grams");
            let reply = submit(&published, &next);
            let second = saved(&reply, true);
            let second_text = String::from_utf8(fixture.home_bytes()).unwrap();
            let time = second_text
                .split_once("\n  at: '")
                .unwrap()
                .1
                .split_once('\'')
                .unwrap()
                .0;
            assert_ne!(time, old);
            assert_eq!(second_text, next.replace(old, time));
            assert_eq!(
                reply["automatic_marks"],
                json!([{"field":"generated.at", "submitted":old, "saved":time}])
            );

            let journal = fixture.journal();
            let commits = fixture.accepted("before-unsafe");
            let count = |id| {
                fixture.check(id, |history, _, scope| {
                    history
                        .proposals(None, 12, scope.claim)
                        .unwrap()
                        .entries
                        .len()
                })
            };
            let proposals = count("before-unsafe-proposals");
            let shared = second_text
                .replace("by:  'human:curator'", "by:  &actor 'human:other'")
                .replace("by: 'process:omni'", "by: *actor");
            let failure = submit(&second, &shared);
            refuses(&failure, "attribution_unsafe");
            assert!(failure.get("automatic_marks").is_none());
            assert_eq!(fixture.home_bytes(), second_text.as_bytes());
            assert_eq!(fixture.journal(), journal);
            assert_eq!(fixture.accepted("after-unsafe"), commits);
            assert_eq!(count("after-unsafe-proposals"), proposals);
        },
    );
}

/// A multi-page commit never lists a sibling path that current exposure excludes.
#[test]
fn history_drops_sibling_paths_the_reader_cannot_see() {
    isolated(
        "history_drops_sibling_paths_the_reader_cannot_see",
        |fixture| {
            exclude_page(&fixture.home, NESTED_PAGE_PATH);
            let reply = answer(&fixture.bridge(), &json!({"op":"history","path":PAGE_PATH}));
            assert_eq!(reply["status"], "ok", "{reply}");
            let encoded = reply.to_string();
            assert!(
                !encoded.contains("research/sources/cited"),
                "excluded sibling path leaked into the history payload: {encoded}"
            );
            let entries = reply["entries"].as_array().unwrap();
            assert!(
                entries.iter().any(|entry| entry["paths"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|path| path == PAGE_PATH)),
                "the visible requested path stays listed: {reply}"
            );
        },
    );
}

/// A governed page withheld from the current reader view gets the denied result, never rows.
#[test]
fn history_of_a_withheld_page_is_denied() {
    isolated("history_of_a_withheld_page_is_denied", |fixture| {
        let withheld = fixture
            .base_text
            .replace("sensitivity: normal", "sensitivity: confidential");
        fixture.apply_native("native-confidential", Some(withheld));
        let reply = answer(&fixture.bridge(), &json!({"op":"history","path":PAGE_PATH}));
        assert_eq!(reply["status"], "denied", "{reply}");
        assert_eq!(reply["entries"], json!([]), "{reply}");
    });
}

/// A page missing from the current accepted tree reports absent rather than exposing its past.
#[test]
fn history_of_a_deleted_page_is_absent() {
    isolated("history_of_a_deleted_page_is_absent", |fixture| {
        fixture.apply_native("native-deletion", None);
        let reply = answer(&fixture.bridge(), &json!({"op":"history","path":PAGE_PATH}));
        assert_eq!(reply["status"], "absent", "{reply}");
        assert_eq!(reply["entries"], json!([]), "{reply}");
    });
}

/// A governed library whose external History repository is missing reports failed, not absent.
#[test]
fn missing_history_repository_is_failed_not_absent() {
    isolated(
        "missing_history_repository_is_failed_not_absent",
        |fixture| {
            let held = fixture.repo.with_file_name("repository-held");
            fs::rename(&fixture.repo, &held).unwrap();
            let reply = answer(&fixture.bridge(), &json!({"op":"history","path":PAGE_PATH}));
            fs::rename(&held, &fixture.repo).unwrap();
            assert_eq!(reply["status"], "failed", "{reply}");
            assert_eq!(reply["entries"], json!([]), "{reply}");
        },
    );
}

/// Commit paths the bridge read never exposes (navigation, sources, manifest) stay unlisted.
#[test]
fn history_omits_paths_the_bridge_read_does_not_expose() {
    isolated(
        "history_omits_paths_the_bridge_read_does_not_expose",
        |fixture| {
            let reply = answer(&fixture.bridge(), &json!({"op":"history","path":PAGE_PATH}));
            assert_eq!(reply["status"], "ok", "{reply}");
            let encoded = reply.to_string();
            for hidden in ["pages/index.md", "pages/log.md", "omni-knowledge.json"] {
                assert!(
                    !encoded.contains(hidden),
                    "read-invisible path {hidden} leaked into the history payload: {encoded}"
                );
            }
            let entries = reply["entries"].as_array().unwrap();
            assert!(
                entries.iter().any(|entry| entry["paths"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|path| path == PAGE_PATH)),
                "the visible requested path stays listed: {reply}"
            );
        },
    );
}

/// Unopenable History must fail with the same offline status on each governed bridge operation.
#[test]
fn unopenable_history_is_offline_on_all_bridge_operations() {
    isolated(
        "unopenable_history_is_offline_on_all_bridge_operations",
        |fixture| {
            let old = fixture.repo.with_extension("review-held");
            fs::rename(&fixture.repo, &old).unwrap();
            DirBuilder::new().mode(0o700).create(&fixture.repo).unwrap();
            let bridge = fixture.bridge();
            let operations = [
                json!({"op":"browse","path":"pages/notebook","limit":1000}),
                json!({"op":"read","path":PAGE_PATH}),
                json!({"op":"search","query":"Original"}),
            ];
            let replies = operations.map(|req| answer(&bridge, &req));
            let codes = replies.each_ref().map(|reply| reply["code"].as_str());
            assert_eq!(codes, [Some("offline"); 3], "{replies:?}");
        },
    );
}

/// Raw grep remains usable in the shared reader after the library opts into History.
#[test]
fn shared_reader_search_keeps_hits_from_raw_originals() {
    isolated(
        "shared_reader_search_keeps_hits_from_raw_originals",
        |fixture| {
            let ungoverned = fixture.home.with_file_name("ungoverned-control");
            omni_knowledge::KnowledgeBase::init(&ungoverned, "Ungoverned control").unwrap();
            for root in [&fixture.home, &ungoverned] {
                fs::write(root.join("raw/find-me.md"), "reviewrawonlybeacon\n").unwrap();
            }
            let control_kb = omni_knowledge::KnowledgeBase::open(&ungoverned).unwrap();
            omni_knowledge::mcp_native::index_cli(
                &control_kb,
                &omni_knowledge::IndexOptions::default(),
            )
            .unwrap();
            let request = json!({"op":"search","query":"reviewrawonlybeacon"});
            let control = answer(&ui_bridge::open(&ungoverned).unwrap(), &request);
            assert!(
                control["hits"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|hit| hit["path"] == "raw/find-me.md"),
                "{control}"
            );
            let governed = answer(&fixture.bridge(), &request);
            assert!(
                governed["hits"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|hit| hit["path"] == "raw/find-me.md"),
                "{governed}"
            );
        },
    );
}

/// A BM25 term accepted by U2 must remain searchable even if it is not a valid regex.
#[test]
fn bm25_search_is_not_rejected_by_the_raw_grep_fallback() {
    isolated(
        "bm25_search_is_not_rejected_by_the_raw_grep_fallback",
        |fixture| {
            let needle = "Original [";
            let control = omni_knowledge::native_service::reader_filters::query(
                &fixture.home,
                needle,
                "bm25",
                &[],
            )
            .unwrap();
            assert!(control.hits.iter().any(|hit| hit.path == PAGE_PATH));
            let reply = answer(&fixture.bridge(), &json!({"op":"search","query":needle}));
            assert!(
                reply["hits"]
                    .as_array()
                    .is_some_and(|hits| hits.iter().any(|hit| hit["path"] == PAGE_PATH)),
                "{reply}"
            );
        },
    );
}

/// Select the exact native home and check its identity before the first request.
fn select(home: &Path, id: &str, text_root: &str) -> ui_bridge::Library {
    let library = ui_bridge::open(home).unwrap();
    ui_bridge::check_selection(&library).unwrap();
    assert_eq!(ui_bridge::root(&library), home);
    assert_eq!(ui_bridge::library_id(&library), id);
    assert_eq!(library.text_root, text_root);
    library
}

/// Require a synchronous post with the selected identity and a currently usable receipt.
fn posted(library: &ui_bridge::Library, request: &Value) -> (Value, ui_bridge::Access) {
    let delivery = ui_bridge::prepare(library, &request.to_string()).unwrap();
    let mut message = None;
    let access = ui_bridge::deliver(library, delivery, |value| message = Some(value)).unwrap();
    let reply = message.expect("successful delivery must post the reply");
    assert_eq!(reply["op"], request["op"], "{reply}");
    assert_eq!(reply["root"], ui_bridge::root(library).to_str().unwrap());
    assert_eq!(reply["library_id"], ui_bridge::library_id(library));
    assert_eq!(reply["text_root"], library.text_root);
    ui_bridge::check_access(library, &access).unwrap();
    (reply, access)
}

/// Keep the displayed receipt and its clone alongside an equivalent worker reply awaiting post.
struct PendingReply {
    delivery: ui_bridge::Delivery,
    displayed: ui_bridge::Access,
    retained: ui_bridge::Access,
}

impl PendingReply {
    /// Post one real result and prepare a second under the same permission.
    fn prepare(library: &ui_bridge::Library, request: &Value) -> (Value, Self) {
        let (reply, displayed) = posted(library, request);
        let retained = displayed.clone();
        ui_bridge::check_access(library, &retained).unwrap();
        let delivery = ui_bridge::prepare(library, &request.to_string()).unwrap();
        (
            reply,
            Self {
                delivery,
                displayed,
                retained,
            },
        )
    }

    /// Refuse both retained views and the pending handoff without invoking the post callback.
    fn refused(self, library: &ui_bridge::Library) {
        assert!(ui_bridge::check_access(library, &self.displayed).is_err());
        assert!(ui_bridge::check_access(library, &self.retained).is_err());
        let mut called = false;
        let result = ui_bridge::deliver(library, self.delivery, |_| called = true);
        assert!(!called, "withdrawn reply posted");
        assert!(result.is_err());
    }
}

/// Move the disposable home's entries intact so the directory identity can change independently.
fn move_entries(from: &Path, to: &Path) {
    let entries: Vec<_> = fs::read_dir(from).unwrap().map(Result::unwrap).collect();
    for entry in entries {
        fs::rename(entry.path(), to.join(entry.file_name())).unwrap();
    }
}

/// A shared relative name cannot authorize a different selection or a replacement directory.
#[test]
fn delivery_requires_the_selected_directory() {
    isolated("delivery_requires_the_selected_directory", |f| {
        let other = f.home.with_file_name("other");
        let kb = omni_knowledge::KnowledgeBase::init(&other, "Other").unwrap();
        let id = kb.config.library_id.unwrap();
        let path = "raw/shared.txt";
        fs::write(f.home.join(path), "first").unwrap();
        fs::write(other.join(path), "second").unwrap();
        let a = select(&f.home, &f.library, "pages");
        let b = select(&other, &id, "pages");
        let read = json!({"op":"read","path":path});
        let (first, wrong_pick) = PendingReply::prepare(&a, &read);
        let (second, replaced) = PendingReply::prepare(&b, &read);
        assert_eq!(first["text"], "first");
        assert_eq!(second["text"], "second");
        wrong_pick.refused(&b);
        assert_eq!(posted(&a, &read).0["text"], "first");
        ui_bridge::check_access(&b, &replaced.displayed).unwrap();

        let original = other.with_file_name("original");
        fs::rename(&other, &original).unwrap();
        fs::create_dir(&other).unwrap();
        move_entries(&original, &other);
        assert!(ui_bridge::check_selection(&b).is_err());
        assert!(ui_bridge::prepare(&b, &read.to_string()).is_err());
        replaced.refused(&b);
        let fresh = select(&other, &id, "pages");
        assert_eq!(posted(&fresh, &read).0["text"], "second");
    });
}

/// Removing a child marker must neither select the parent nor admit a new lineage at the same inode.
#[test]
fn delivery_requires_the_selected_library_id() {
    isolated("delivery_requires_the_selected_library_id", |f| {
        let child = f.home.join("raw/child");
        let kb = omni_knowledge::KnowledgeBase::init(&child, "Child").unwrap();
        let id = kb.config.library_id.unwrap();
        let path = "raw/shared.txt";
        fs::write(f.home.join(path), "parent").unwrap();
        fs::write(child.join(path), "child").unwrap();
        let pick = select(&child, &id, "pages");
        let read = json!({"op":"read","path":path});
        let (reply, missing) = PendingReply::prepare(&pick, &read);
        assert_eq!(reply["text"], "child");
        // This selection never observes the missing marker between the two valid identities.
        let original = select(&child, &id, "pages");
        let (_, changed) = PendingReply::prepare(&original, &read);
        let saved = f.home.with_file_name("saved-child");
        fs::create_dir(&saved).unwrap();
        let marker = "omni-knowledge.json";
        fs::rename(child.join(marker), saved.join(marker)).unwrap();
        assert_eq!(
            omni_knowledge::KnowledgeBase::open(&child).unwrap().root,
            f.home
        );
        assert!(ui_bridge::open(&child).is_err());
        assert!(ui_bridge::check_selection(&pick).is_err());
        assert!(ui_bridge::prepare(&pick, &read.to_string()).is_err());
        missing.refused(&pick);

        move_entries(&child, &saved);
        let new = omni_knowledge::KnowledgeBase::init(&child, "Replacement").unwrap();
        let new_id = new.config.library_id.unwrap();
        assert_ne!(new_id, id);
        fs::rename(saved.join(path), child.join(path)).unwrap();
        assert!(ui_bridge::check_selection(&original).is_err());
        assert!(ui_bridge::prepare(&original, &read.to_string()).is_err());
        changed.refused(&original);
        let fresh = select(&child, &new_id, "pages");
        assert_eq!(posted(&fresh, &read).0["text"], "child");
    });
}

/// A Storage publication changing only the declared text root withdraws even an unchanged raw read.
#[test]
fn delivery_requires_the_selected_text_root() {
    isolated("delivery_requires_the_selected_text_root", |f| {
        let path = "raw/note.txt";
        fs::write(f.home.join(path), "original").unwrap();
        let read = json!({"op":"read","path":path});
        let pick = select(&f.home, &f.library, "pages");
        let (reply, pending) = PendingReply::prepare(&pick, &read);
        assert_eq!(reply["text"], "original");
        let marker = "omni-knowledge.json";
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(f.home.join(marker)).unwrap()).unwrap();
        manifest["text_root"] = json!("wiki");
        f.publish("switch-text-root", &[(marker, &manifest.to_string())]);
        assert!(ui_bridge::check_selection(&pick).is_err());
        assert!(ui_bridge::prepare(&pick, &read.to_string()).is_err());
        pending.refused(&pick);
        let fresh = select(&f.home, &f.library, "wiki");
        assert_eq!(posted(&fresh, &read).0["text"], "original");
    });
}

/// Raw reads depend on their source version and listings depend on the children they disclose.
#[test]
fn working_delivery_rechecks_the_source_and_returned_children() {
    isolated(
        "working_delivery_rechecks_the_source_and_returned_children",
        |f| {
            let path = "raw/note.txt";
            let folder = "raw/collection";
            fs::write(f.home.join(path), "before").unwrap();
            fs::create_dir(f.home.join(folder)).unwrap();
            let library = select(&f.home, &f.library, "pages");
            let read = json!({"op":"read","path":path});
            let (original, pending) = PendingReply::prepare(&library, &read);
            assert_eq!(original["label"], "ungoverned_source");
            assert_eq!(original["text"], "before");
            fs::write(f.home.join(path), "second").unwrap();
            pending.refused(&library);
            let (fresh, retained) = posted(&library, &read);
            assert_eq!(fresh["text"], "second");

            let browse = json!({"op":"browse","path":"raw"});
            let (listing, pending) = PendingReply::prepare(&library, &browse);
            assert!(
                listing["entries"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["path"] == folder && entry["kind"] == "directory")
            );
            omni_knowledge::KnowledgeBase::init(&f.home.join(folder), "Child").unwrap();
            pending.refused(&library);
            let fresh = posted(&library, &browse).0;
            let entries = fresh["entries"].as_array().unwrap();
            assert!(entries.iter().all(|entry| entry["path"] != folder));
            assert!(entries.iter().any(|entry| entry["path"] == path));
            ui_bridge::check_access(&library, &retained).unwrap();
        },
    );
}

/// A new publication withdraws the current reply. A child taking a referrer withdraws its pinned edge.
#[test]
fn accepted_delivery_rechecks_the_head_and_pinned_backlinks() {
    isolated(
        "accepted_delivery_rechecks_the_head_and_pinned_backlinks",
        |f| {
            let marker = "omni-knowledge.json";
            let manifest = fs::read_to_string(f.home.join(marker)).unwrap();
            let title = "Earlier referring note";
            let source = format!(
                "{}\n[Target](../research/sources/cited.md)",
                f.base_text.replace("Bound note", title)
            );
            let earlier = f.publish("link-target", &[(marker, &manifest), (PAGE_PATH, &source)]);
            fs::write(f.home.join(NESTED_PAGE_PATH), "Unpublished working bytes").unwrap();
            let library = select(&f.home, &f.library, "pages");
            let read = json!({"op":"read","path":NESTED_PAGE_PATH});
            let (current, pending) = PendingReply::prepare(&library, &read);
            assert_eq!(current["label"], "accepted");
            assert_eq!(current["page_id"], NESTED_PAGE);
            assert_eq!(current["version"], earlier.as_str());
            assert_eq!(current["text"], f.base_text);
            assert_eq!(current["truncated"], false);
            assert_eq!(current["editable"], true);

            let latest = f.publish("remove-link", &[(PAGE_PATH, &f.base_text)]);
            assert_ne!(latest, earlier);
            pending.refused(&library);
            let fresh = posted(&library, &read).0;
            assert_eq!(fresh["version"], latest.as_str());
            assert_eq!(fresh["facts"]["linked_from"], json!([]));

            let pinned = json!({"op":"read","path":NESTED_PAGE_PATH,"revision":earlier.as_str()});
            let (old, pending) = PendingReply::prepare(&library, &pinned);
            assert_eq!(old["version"], earlier.as_str());
            assert_eq!(old["text"], f.base_text);
            assert_eq!(old["editable"], false);
            assert_eq!(
                old["facts"]["linked_from"],
                json!([{"page_id":PAGE,"title":title,"eligible":true}])
            );
            omni_knowledge::KnowledgeBase::init(&f.home.join("pages/notebook"), "Child").unwrap();
            pending.refused(&library);
            let redacted = posted(&library, &pinned).0;
            assert_eq!(redacted["version"], earlier.as_str());
            assert_eq!(redacted["text"], f.base_text);
            assert_eq!(redacted["facts"]["linked_from"], json!([]));
            assert!(!redacted.to_string().contains(title));
            assert_eq!(posted(&library, &read).0["version"], latest.as_str());
        },
    );
}
