//! Accepted History retrieval through the installed CLI and canonical stdio faces.

#[path = "support/canonical.rs"]
mod canonical;

use knowledge_core::{
    admission::{Account, Configuration, Scheduling},
    backend::Budget,
    data::ContentDigest,
    jobs::{Key, Outcome, Priority, Submission},
};
use knowledge_history::{Change, Destination, History, Mode, OwnerContext, Request};
use knowledge_storage::{Phase, Scope, Store, WriteContext, WritePolicy, okf};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, Permissions},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
    sync::{Mutex, OnceLock},
    time::Instant,
};

const MIB: u64 = 1024 * 1024;
const SCHEMA_PATH: &str = "schema/scope-schema.yaml";
const SCHEMA: &str = "schema_version: openkit-scope-knowledge-schema-v1
allowed_types: [Rule, Observation]
allowed_statuses: [draft, active, archived, superseded, invalid, deleted]
allowed_review_states: [unreviewed, user-authored, delegated, accepted, rejected, deferred, needs-review]
allowed_sensitivities: [public, normal, internal, confidential, restricted]
allowed_freshness: [evergreen, time-bound, stale, expired, unknown, current]
fired_events: ['tag:removed']
";
const KB: &str = "kb_018fd2fb-90e5-7000-8000-000000000001";
static PUBLISH: Mutex<()> = Mutex::new(());
static CACHE: OnceLock<tempfile::TempDir> = OnceLock::new();

/// Explicit owner admission for the disposable Storage publisher.
struct Policy(String);

impl WritePolicy for Policy {
    /// Supply the selected native write context for this fixture library.
    fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
        Ok(WriteContext {
            library_id: self.0.clone(),
            revision: 0,
            text_root: "pages".into(),
            writable: true,
            raw_original_writes: false,
            outside_scope: vec![],
        })
    }
}

/// Library home, private external History and separately selected query processes.
struct Fixture {
    dir: tempfile::TempDir,
    home: PathBuf,
    id: uuid::Uuid,
}

impl Fixture {
    /// Create only a disposable version-2 library and private History parent.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("library");
        let kb = omni_knowledge::KnowledgeBase::init(&home, "Published fixture").unwrap();
        let id = uuid::Uuid::parse_str(kb.config.library_id.as_deref().unwrap()).unwrap();
        for name in ["history", "empty-history"] {
            let path = dir.path().join(name);
            fs::create_dir(&path).unwrap();
            fs::set_permissions(path, Permissions::from_mode(0o700)).unwrap();
        }
        Self { dir, home, id }
    }

    /// Build a portable governed page with explicit default policy and caller-selected overrides.
    fn page(&self, term: &str, fields: Value) -> String {
        let mut header = json!({
            "type":"Rule", "title":"Fixture", "schema_version":"openkit-scope-knowledge-schema-v1",
            "scope":{"kind":"workspace","workspaceId":okf::workspace_id(self.id)},
            "required_features":["openkit.knowledge-owner-scope.v1","openkit.knowledge-git-notebook.v1"],
            "source_refs":[], "review_state":"user-authored", "openkit_status":"active",
            "sensitivity":"normal", "freshness":"current", "applies_to":["fixture"],
            "created_at":"2000-01-01T00:00:00Z", "updated_at":"2000-01-01T00:00:00Z",
        });
        header
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        header["status"] = json!(match header["openkit_status"].as_str().unwrap() {
            "active" => "stable",
            "draft" => "draft",
            _ => "deprecated",
        });
        format!(
            "---\n{}---\n{term}\n",
            serde_yaml::to_string(&header).unwrap()
        )
    }

    /// Address one canonical local page, optionally suffixing an exact digest pin at the call site.
    fn page_ref(&self, id: &str) -> String {
        format!(
            "openkit:page/workspace/{}/{KB}/{id}",
            okf::workspace_id(self.id)
        )
    }

    /// Install an accepted delta through real History and its synchronized Storage journal.
    /// Empty input creates a configured History with no accepted revision.
    fn publish(&self, edits: &[(&str, &str)]) {
        self.publish_at(&self.dir.path().join("history"), edits, false);
    }

    /// Use an isolated History root and optionally stop after the real Git publication,
    /// before Storage can record its saved proof. Normal fixture callers always settle.
    fn publish_at(&self, history_root: &std::path::Path, edits: &[(&str, &str)], interrupt: bool) {
        let _serial = PUBLISH.lock().unwrap_or_else(|error| error.into_inner());
        let cache = CACHE.get_or_init(|| {
            let cache = tempfile::tempdir().unwrap();
            fs::set_permissions(cache.path(), Permissions::from_mode(0o700)).unwrap();
            cache
        });
        let account = Account::current().unwrap_or_else(|_| {
            Account::start(
                File::open(cache.path()).unwrap(),
                Configuration {
                    memory_bytes: Some(512 * MIB),
                    storage_bytes: Some(1024 * MIB),
                },
                Scheduling {
                    max_pending: 8,
                    max_records: 32,
                    max_descriptor_bytes: 64 * 1024,
                    per_mount: 8,
                },
            )
            .unwrap()
        });
        let id = self.id.to_string();
        let identity = ContentDigest::new(sha(
            &fs::read(self.home.join("omni-knowledge.json")).unwrap()
        ))
        .unwrap();
        let operation = uuid::Uuid::new_v4().to_string();
        let key = Key {
            context: "published-query-test",
            library: &id,
            mount: None,
            source: "omni-knowledge.json",
            version: &identity,
            recipe: &identity,
            processor: &identity,
        };
        let budget = Budget {
            max_files: 128,
            max_bytes: 8 * MIB,
            max_millis: 60_000,
            max_memory_bytes: 96 * MIB,
        };
        let submission = account
            .submit(Submission {
                key,
                operation_id: &operation,
                job_id: &operation,
                budget,
                reservation: History::required_resources(&budget).unwrap(),
                priority: Priority::Normal,
                max_attempts: 1,
            })
            .unwrap();
        let claim = account.queue().claim(Instant::now()).unwrap().unwrap();
        assert_eq!(claim.job(), submission.job);
        let scope = Scope {
            claim: &claim,
            key,
            scratch_bytes: 16 * MIB,
        };
        let repo = history_root.join(&id);
        let owner = OwnerContext {
            name: "Fixture".into(),
            email: "fixture@example.invalid".into(),
            agent: None,
            tool: None,
            session: None,
            mode: Mode::UnsignedExplicit,
        };
        let history = if repo.exists() {
            History::open(&repo, &self.home, "pages", owner, &claim).unwrap()
        } else {
            let history = History::init(&repo, &self.home, "pages", owner, &claim).unwrap();
            fs::set_permissions(&repo, Permissions::from_mode(0o700)).unwrap();
            history
        };
        if !edits.is_empty() {
            let store = Store::open(&self.home, &id, "history", Policy(id.clone())).unwrap();
            let request = Request {
                operation_id: operation.clone(),
                base: history.head(&claim).unwrap(),
                destination: Destination::Accepted,
                changes: edits
                    .iter()
                    .map(|(path, text)| Change {
                        path: (*path).into(),
                        text: Some((*text).into()),
                    })
                    .collect(),
            };
            let expected: Vec<_> = edits
                .iter()
                .map(|(path, _)| knowledge_storage::Expected {
                    path: (*path).into(),
                    version: store.observe(path, &scope).unwrap(),
                })
                .collect();
            if interrupt {
                let prepared = store
                    .prepare(&history, &request, &expected, &scope)
                    .unwrap();
                store.install(&history, &operation, &scope).unwrap();
                history.publish(&operation, &claim).unwrap();
                assert_eq!(
                    history.head(&claim).unwrap(),
                    prepared.prepared.unwrap().candidate
                );
            } else {
                let saved = store.apply(&history, &request, &expected, &scope).unwrap();
                assert_eq!(saved.phase, Phase::SavedLocal);
            }
        }
        account
            .queue()
            .settle(&claim, key, Outcome::Completed)
            .unwrap();
        account.queue().retire(claim.job(), key).unwrap();
    }

    /// Apply native exclusions independently of the accepted notebook bytes.
    fn exclude(&self, paths: &[&str]) {
        let marker = self.home.join("omni-knowledge.json");
        let mut value: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        value["exposure"]["excluded_paths"] = json!(paths);
        fs::write(marker, serde_json::to_vec(&value).unwrap()).unwrap();
    }

    /// Run a foreground process with only the fixture's cache and History selection.
    fn command(&self, history: &str) -> Command {
        let binary =
            option_env!("OMNI_GOVERNED_QUERY_TEST_BIN").unwrap_or(env!("CARGO_BIN_EXE_omni"));
        let mut cmd = Command::new(binary);
        cmd.env("OMNI_CACHE_DIR", self.dir.path().join("cache"))
            .env("OMNI_HISTORY_ROOT", self.dir.path().join(history))
            .arg("--root")
            .arg(&self.home);
        cmd
    }

    /// Return a raw CLI result so refusal tests can require a nonzero exit.
    fn search(&self, history: &str, term: &str, extra: &[&str]) -> Output {
        self.command(history)
            .args(["search", term, "--canonical", "--json", "--mode", "bm25"])
            .args(extra)
            .output()
            .unwrap()
    }

    /// Read a successful canonical CLI SearchResult.
    fn cli(&self, term: &str, extra: &[&str]) -> Value {
        let output = self.search("history", term, extra);
        assert!(output.status.success(), "{:?}", output);
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Negotiate canonical stdio and return the typed result for one Query.
    fn mcp(&self, history: &str, term: &str, limit: usize, inactive: bool, sources: bool) -> Value {
        let mut frames = [
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"query","arguments":{"query":{
                "library_ids":[self.id.to_string()],"keywords":[term],"methods":["bm25"],
                "required_tags":[],"case_sensitive":false,"limit":limit,"image_query":null,
                "budget":{"max_files":1000,"max_bytes":"8388608","max_millis":60000,"max_memory_bytes":"536870912"}
            }}}}),
        ];
        let query = frames[1]["params"]["arguments"]["query"]
            .as_object_mut()
            .unwrap();
        if inactive {
            query.insert("include_inactive".into(), json!(true));
        }
        if sources {
            query.insert("include_sources".into(), json!(true));
        }
        self.tool_result(history, frames)
    }

    /// Complete one fresh canonical handshake and read the typed result for the supplied call.
    fn tool_result(&self, history: &str, frames: [Value; 2]) -> Value {
        let mut child = self
            .command(history)
            .args(["serve", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        for frame in frames {
            writeln!(input, "{frame}").unwrap();
        }
        drop(input);
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success(), "{:?}", output);
        let replies: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replies.len(), 2, "{replies:?}");
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-11-25");
        let result = &replies[1]["result"]["structuredContent"]["result"];
        assert_ne!(result, &Value::Null, "{replies:?}");
        result.clone()
    }
}

/// A real publication between preparation and first output invalidates a current query.
/// Keep paths, the marker and the credential unchanged to isolate the accepted head.
#[test]
fn moved_publication_refuses_before_first_output() {
    const CHILD: &str = "OMNI_MOVED_PUBLICATION_CASE";
    if std::env::var_os(CHILD).is_none() {
        let root = tempfile::tempdir().unwrap();
        for name in ["history", "cache"] {
            let path = root.path().join(name);
            fs::create_dir(&path).unwrap();
            fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
        }
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "moved_publication_refuses_before_first_output",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("OMNI_HISTORY_ROOT", root.path().join("history"))
            .env("OMNI_CACHE_DIR", root.path().join("cache"))
            .env("HOME", root.path())
            .output()
            .unwrap();
        assert!(child.status.success(), "{child:?}");
        assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
        return;
    }
    use omni_knowledge::mcp_native::{NativeQueryHost, notebook_error_code};
    let history = PathBuf::from(std::env::var_os("OMNI_HISTORY_ROOT").unwrap());
    // The callback holds a query and a publisher at once, unlike the CLI-only fixtures.
    Account::start(
        File::open(std::env::var_os("OMNI_CACHE_DIR").unwrap()).unwrap(),
        Configuration {
            memory_bytes: Some(2048 * MIB),
            storage_bytes: None,
        },
        Scheduling {
            max_pending: 8,
            max_records: 32,
            max_descriptor_bytes: 64 * 1024,
            per_mount: 8,
        },
    )
    .unwrap();
    let f = Fixture::new();
    let term = "movedheadquartz";
    let path = "pages/current.md";
    let text = f.page(term, json!({}));
    f.publish_at(&history, &[(SCHEMA_PATH, SCHEMA), (path, &text)], false);
    let host = NativeQueryHost::open(
        vec![omni_knowledge::KnowledgeBase::open(&f.home).unwrap()],
        true,
    )
    .unwrap();
    let request = omni_service::decode_request(&serde_json::to_vec(&json!({
        "wire_version":1, "request_id":"selected-head", "command":{"op":"query","query":{
            "library_ids":[f.id.to_string()],"keywords":[term],"methods":["literal"],
            "required_tags":[],"case_sensitive":false,"limit":1,"image_query":null,
            "budget":{"max_files":128,"max_bytes":"8388608","max_millis":60000,"max_memory_bytes":"536870912"}
        }}
    })).unwrap()).unwrap();
    let mut bytes = Vec::new();
    host.with_query(&request, |reply| {
        assert!(!reply.is_error(), "{:?}", reply.error_cause());
        reply.write_search(&mut bytes)
    })
    .unwrap();
    expect(&serde_json::from_slice(&bytes).unwrap(), &[path], &[]);
    bytes.clear();
    let mut prepared = false;
    let result = host.with_query(&request, |reply| {
        assert!(!reply.is_error());
        let restricted = f.page(term, json!({"sensitivity":"restricted"}));
        f.publish_at(&history, &[(path, &restricted)], false);
        prepared = true;
        reply.write_search(&mut bytes)
    });
    assert!(prepared);
    assert_eq!(
        notebook_error_code(&result.unwrap_err()),
        omni_service::ErrorCode::Changed
    );
    assert!(bytes.is_empty());
}

/// Missing Storage settlement is read uncertainty, not evidence of a possible capture.
#[test]
fn unproved_notebook_read_never_advises_capture_recovery() {
    let f = Fixture::new();
    let page = f.page("unfinishedquartz", json!({}));
    f.publish_at(
        &f.dir.path().join("history"),
        &[(SCHEMA_PATH, SCHEMA), ("pages/one.md", &page)],
        true,
    );
    let result = f.tool_result("history", [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"knowledge_notebook-read","arguments":{"library_id":f.id.to_string(),"page_id":"one"}}}),
    ]);
    assert_eq!(result["error"]["code"], "indeterminate", "{result}");
    let message = result["error"]["message"]
        .as_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(
        !message.contains("capture") && !message.contains("may have been saved"),
        "{message}"
    );
    assert!(!result.to_string().contains("unfinishedquartz"));
}

/// Return the exact SHA-256 expected from the known fixture bytes.
fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

/// Read unique path and governance pairs from the public result frames.
fn rows(search: &Value) -> BTreeMap<String, Option<String>> {
    let groups = search["groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1);
    let mut result = BTreeMap::new();
    for hit in groups[0]["files"].as_array().unwrap() {
        let path = hit["source"]["path"].as_str().unwrap().to_owned();
        assert!(!result.contains_key(&path));
        result.insert(path, hit["governance"].as_str().map(str::to_owned));
    }
    result
}

/// Require exact file admission and labels on both governed entry points.
fn expect(search: &Value, paths: &[&str], ungoverned: &[&str]) {
    let mut expected = BTreeMap::new();
    expected.extend(paths.iter().map(|path| ((*path).into(), None)));
    expected.extend(
        ungoverned
            .iter()
            .map(|path| ((*path).into(), Some("ungoverned_source".into()))),
    );
    assert_eq!(rows(search), expected);
}

/// Require the retained CLI array and text format to disclose the same source governance.
fn expect_legacy_sources(f: &Fixture, term: &str, ungoverned: &[&str]) {
    let search = || {
        let mut cmd = f.command("history");
        cmd.args(["search", term, "--include-sources", "--mode", "bm25"]);
        cmd
    };
    let json = search().arg("--json").output().unwrap();
    assert!(json.status.success(), "{json:?}");
    let hits: Vec<Value> = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(hits.len(), ungoverned.len() + 1);
    for hit in hits {
        let path = hit["path"].as_str().unwrap();
        if path == "pages/active.md" {
            assert!(hit.get("governance").is_none());
        } else {
            assert!(ungoverned.contains(&path));
            assert_eq!(hit["governance"], "ungoverned_source");
        }
    }

    let text = search().output().unwrap();
    assert!(text.status.success(), "{text:?}");
    let text = String::from_utf8(text.stdout).unwrap();
    let labels: Vec<_> = text
        .lines()
        .zip(text.lines().skip(1))
        .filter_map(|(header, next)| (next == "  ungoverned_source").then_some(header))
        .collect();
    assert_eq!(labels.len(), ungoverned.len());
    for path in ungoverned {
        let prefix = format!("{}  {path}  ", f.id);
        assert!(
            labels.iter().any(|header| header.starts_with(&prefix)),
            "{text}"
        );
    }
}

/// Protect pre-top-k ranking, current exclusions, source labels and immutable revision parity.
#[test]
fn governed_cli_and_stdio_use_the_same_accepted_snapshot() {
    let f = Fixture::new();
    let term = "eligibilityquartz";
    let stronger = format!("{term} ").repeat(100);
    let active = f.page(term, json!({"valid_until_event":"tag:future"}));
    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        ("pages/active.md", &active),
        (
            "pages/draft.md",
            &f.page(&stronger, json!({"openkit_status":"draft"})),
        ),
        (
            "pages/retired.md",
            &f.page(&stronger, json!({"openkit_status":"superseded"})),
        ),
        (
            "pages/invalid-status.md",
            &f.page(&stronger, json!({"openkit_status":"invalid"})),
        ),
        (
            "pages/deleted.md",
            &f.page(&stronger, json!({"openkit_status":"deleted"})),
        ),
        (
            "pages/expired.md",
            &f.page(&stronger, json!({"stale_after":"2000-01-01T00:00:00Z"})),
        ),
        (
            "pages/fired.md",
            &f.page(&stronger, json!({"valid_until_event":"tag:removed"})),
        ),
        (
            "pages/private.md",
            &f.page(&stronger, json!({"sensitivity":"restricted"})),
        ),
        (
            "pages/confidential.md",
            &f.page(&stronger, json!({"sensitivity":"confidential"})),
        ),
        ("pages/excluded.md", &f.page(&stronger, json!({}))),
        ("pages/bad.md", &format!("# {stronger}")),
        ("pages/folder/index.md", &format!("# {stronger}")),
        ("pages/folder/log.md", &format!("# {stronger}")),
    ]);
    f.exclude(&["pages/excluded.md", "raw/excluded.md", "sources/hidden.md"]);
    for path in [
        "raw/original.md",
        "sources/pointer.md",
        "raw/excluded.md",
        "sources/hidden.md",
    ] {
        fs::write(f.home.join(path), &stronger).unwrap();
    }
    let default = f.cli(term, &["--limit", "1"]);
    let live = default["groups"][0]["files"][0]["source"]["digest"]
        .as_str()
        .unwrap();
    assert_eq!(live.trim_start_matches("sha256:"), sha(active.as_bytes()));
    expect(&default, &["pages/active.md"], &[]);
    expect(
        &f.mcp("history", term, 1, false, false)["search"],
        &["pages/active.md"],
        &[],
    );

    fs::write(f.home.join("pages/active.md"), "unpublishedopal").unwrap();
    fs::write(f.home.join("pages/new.md"), &stronger).unwrap();
    fs::write(
        f.home.join(SCHEMA_PATH),
        SCHEMA.replace("tag:removed", "tag:future"),
    )
    .unwrap();
    let after = f.cli(term, &["--limit", "1"]);
    assert_eq!(after["groups"], default["groups"]);
    let after_stdio = f.mcp("history", term, 1, false, false);
    assert_eq!(after_stdio["search"]["groups"], default["groups"]);
    expect(&f.cli("unpublishedopal", &[]), &[], &[]);

    let inactive = [
        "pages/active.md",
        "pages/draft.md",
        "pages/retired.md",
        "pages/expired.md",
        "pages/fired.md",
    ];
    expect(&f.cli(term, &["--include-inactive"]), &inactive, &[]);
    let source_paths = ["raw/original.md", "sources/pointer.md"];
    expect_legacy_sources(&f, term, &source_paths);
    expect(
        &f.cli(term, &["--include-sources"]),
        &["pages/active.md"],
        &source_paths,
    );
    expect(
        &f.mcp("history", term, 30, true, true)["search"],
        &inactive,
        &source_paths,
    );
}

/// Distinguish located header evidence from real regex passages on both governed inputs.
/// The included original has a different header length and a non-`.md` Markdown suffix.
#[test]
fn governed_grep_preserves_page_and_original_locations() {
    let f = Fixture::new();
    let path = "pages/passage.md";
    let raw = "raw/note.markdown";
    let long = "Z".repeat(700);
    let body = format!("前置 item42!\nitem7 end\n{long}");
    let page = f.page(&body, json!({"title":"PassageHeaderOnly"}));
    let original = format!("---\ntitle: OriginalOnly\n---\n{body}\n");
    f.publish(&[(SCHEMA_PATH, SCHEMA), (path, &page)]);
    fs::write(f.home.join(raw), &original).unwrap();

    let check = |pattern: &str, matches: &[&str]| {
        let output = f
            .command("history")
            .args([
                "search",
                pattern,
                "--mode",
                "grep",
                "--canonical",
                "--json",
                "--include-sources",
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let result: Value = serde_json::from_slice(&output.stdout).unwrap();
        expect(&result, &[path], &[raw]);
        let group = &result["groups"][0];
        for hit in group["files"].as_array().unwrap() {
            let source = if hit["source"]["path"] == path {
                assert!(group["generation_id"].is_string());
                assert_eq!(hit["notebook_revision"], group["generation_id"]);
                assert_eq!(hit["content_digest"], sha(page.as_bytes()));
                &page
            } else {
                &original
            };
            let evidence = hit["evidence"].as_array().unwrap();
            assert_eq!(evidence.len(), matches.len(), "{hit}");
            for (item, &needle) in evidence.iter().zip(matches) {
                // Locate the authored fixture tokens independently of the returned snippet.
                let matched = if needle == "title:" {
                    source
                        .lines()
                        .find(|line| line.starts_with(needle))
                        .unwrap()
                } else {
                    needle
                };
                let start = source.find(matched).unwrap();
                let line = source[..start].matches('\n').count() + 1;
                assert_eq!(
                    item["locator"],
                    json!({"type":"original_lines", "start_line":line,
                    "end_line":line,"start_byte":start.to_string(),"end_byte":(start+matched.len()).to_string()})
                );
                assert_eq!(item["source_digest"], sha(source.as_bytes()));
                assert_eq!(item["method"], "regex");
                assert_eq!(item["keyword"], pattern);
                if needle == "title:" {
                    assert_eq!(item["kind"], "metadata_observation", "{item}");
                    assert_eq!(item["snippet"], "");
                } else {
                    assert_eq!(item["kind"], "verified_match");
                    assert_eq!(
                        item["snippet"],
                        matched.chars().take(500).collect::<String>()
                    );
                }
            }
        }
    };
    check("item[0-9]+", &["item42", "item7"]);
    check("Z{700}", &[&long]);
    check("^title: (PassageHeaderOnly|OriginalOnly)$", &["title:"]);
}

/// Prove the governed hit contract carries exact page evidence without widening source access.
#[test]
fn governed_hits_carry_page_evidence() {
    let f = Fixture::new();
    let term = "evidencemetadataopal";
    let predecessor = f.page(term, json!({"review_by":"2000-01-01T00:00:00Z"}));
    let successor = f.page(term, json!({"supersedes":["predecessor"]}));
    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        ("pages/predecessor.md", &predecessor),
        ("pages/successor.md", &successor),
    ]);
    let search = f.cli(term, &["--limit", "10"]);
    let files = search["groups"][0]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{search}");
    let revision = &search["groups"][0]["generation_id"];
    for hit in files {
        assert_eq!(hit["notebook_revision"], *revision);
        assert_eq!(hit["content_digest"], hit["source"]["digest"]);
        assert_eq!(hit["representation_digest"], hit["source"]["digest"]);
        assert_eq!(hit["source_refs"], json!([]));
    }
    let hit = |path: &str| {
        files
            .iter()
            .find(|hit| hit["source"]["path"] == path)
            .unwrap()
    };
    let predecessor = hit("pages/predecessor.md");
    assert_eq!(predecessor["page_id"], "predecessor");
    assert_eq!(predecessor["superseded_by"], json!(["successor"]));
    assert_eq!(predecessor["stale_review"], true);
    let successor = hit("pages/successor.md");
    assert_eq!(successor["page_id"], "successor");
    assert_eq!(successor["superseded_by"], json!([]));
    assert!(successor.get("stale_review").is_none());
}

/// A JSON target read lists one visible source per accepted link, including local resources and citations.
#[test]
fn accepted_page_links_follow_publication() {
    let f = Fixture::new();
    let target = f.page("Target", json!({}));
    let request = |id: &str| {
        f.command("history")
            .env_remove("OMNI_NATIVE_TRACE")
            .args(["--json", "read", id])
            .output()
            .unwrap()
    };
    let read = |id: &str| {
        let output = request(id);
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        ("pages/target.md", &target),
        ("pages/other.md", &f.page("Other", json!({}))),
        (
            "pages/hidden-origin.md",
            &f.page(
                "[link](target.md)",
                json!({"title":"Withheld title", "sensitivity":"confidential"}),
            ),
        ),
        (
            "pages/retired.md",
            &f.page("[link](target.md)", json!({"openkit_status":"archived"})),
        ),
    ]);
    let empty = read("target");
    assert_eq!(empty["facts"]["linked_from"], json!([]), "{empty}");
    assert!(!empty.to_string().contains("Withheld title"));

    let source = |body: &str| f.page(body, json!({"title":"Team note"}));
    let path = "pages/team/note.md";
    f.publish(&[
        (
            path,
            &source("[first](../target.md) [again](../target.md#section)"),
        ),
        (
            "pages/resource.md",
            &f.page(
                "Resource",
                json!({"title":"Manual", "sources":[{"resource":"./target.md"}]}),
            ),
        ),
        (
            "pages/citation.md",
            &f.page(
                "Citation",
                json!({"title":"Evidence", "source_refs":[f.page_ref("target")]}),
            ),
        ),
    ]);
    let note = json!({"page_id":"team/note", "title":"Team note", "eligible":true});
    let manual = json!({"page_id":"resource", "title":"Manual", "eligible":true});
    let evidence = json!({"page_id":"citation", "title":"Evidence", "eligible":true});
    let linked = read("target");
    for hidden in ["hidden-origin", "Withheld title"] {
        assert!(!linked.to_string().contains(hidden), "{linked}");
    }
    let rows = linked["facts"]["linked_from"].as_array().unwrap();
    assert_eq!(rows.len(), 3, "{linked}");
    for expected in [&note, &manual, &evidence] {
        assert!(rows.contains(expected), "{linked}");
    }
    f.publish(&[(path, &source("[replacement](../other.md)"))]);
    let updated = read("target");
    let rows = updated["facts"]["linked_from"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.contains(&manual) && rows.contains(&evidence));
    assert_eq!(read("other")["facts"]["linked_from"], json!([note]));
    f.publish(&[(
        "pages/other.md",
        &f.page("Withheld target", json!({"sensitivity":"confidential"})),
    )]);
    assert_eq!(
        read("team/note")["content"],
        source("[replacement](../other.md)")
    );
    let denied = request("other");
    assert!(
        !denied.status.success() && denied.stdout.is_empty(),
        "{denied:?}"
    );
    let error: Value = serde_json::from_slice(&denied.stderr).unwrap();
    assert_eq!(error["code"], "not_exposed");
    for hidden in ["Withheld target", "team/note", "Team note", "linked_from"] {
        assert!(!error.to_string().contains(hidden), "{error}");
    }
    f.publish(&[
        ("pages/other.md", &f.page("Other", json!({}))),
        (path, &source("No link")),
    ]);
    assert_eq!(read("other")["facts"]["linked_from"], json!([]));
}

/// A version-specific unresolved subject matches the accepted bytes even when the directive is hidden.
#[test]
fn pinned_observation_releases_a_changed_published_target() {
    let f = Fixture::new();
    let term = "pinnedtargetjade";
    let target = f.page(term, json!({}));
    let subject = format!("{}@sha256:{}", f.page_ref("target"), sha(target.as_bytes()));
    let observation = f.page(
        "observation",
        json!({
            "type":"Observation", "conflict_status":"unresolved", "subject_refs":[subject],
        }),
    );
    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        ("pages/target.md", &target),
        ("pages/observation.md", &observation),
    ]);
    expect(&f.cli(term, &[]), &[], &[]);
    f.exclude(&["pages/observation.md"]);
    expect(&f.cli(term, &[]), &[], &[]);
    let later = f.page(&format!("{term} updated"), json!({}));
    f.publish(&[("pages/target.md", &later)]);
    expect(&f.cli(term, &[]), &["pages/target.md"], &[]);
    f.exclude(&[]);
    expect(&f.cli(term, &[]), &["pages/target.md"], &[]);
}

/// A draft unresolved Observation holds a current subject independently of ranking.
#[test]
fn draft_observation_holds_current_subject() {
    let f = Fixture::new();
    let term = "drafttargetjade";
    let observation = f.page(
        "draft observation",
        json!({
            "type":"Observation", "openkit_status":"draft", "conflict_status":"unresolved",
            "subject_refs":[f.page_ref("target")],
        }),
    );
    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        ("pages/target.md", &f.page(term, json!({}))),
        ("pages/observation.md", &observation),
    ]);
    expect(&f.cli(term, &["--include-inactive"]), &[], &[]);
}

/// Reconcile an ordinary change, import a separate source and publish a page citing its real ID.
fn publish_after_change(initial: &str, change: impl FnOnce(&std::path::Path)) {
    let f = Fixture::new();
    let original = f.home.join(initial);
    fs::create_dir_all(original.parent().unwrap()).unwrap();
    fs::write(&original, "existing").unwrap();
    let scan = || {
        let output = f
            .command("history")
            .args(["index", "--json"])
            .output()
            .unwrap();
        assert!(output.status.success(), "index: {output:?}");
    };
    scan();
    change(&original);
    scan();
    let incoming = f.dir.path().join("arrival.txt");
    fs::write(&incoming, "separate original").unwrap();
    let added = f
        .command("history")
        .arg("add")
        .arg(&incoming)
        .output()
        .unwrap();
    assert!(added.status.success(), "add: {added:?}");
    let (pointer, _) = canonical::pointer(&f.home);
    let id = pointer.file_stem().unwrap().to_str().unwrap();
    let digest = sha(&fs::read(&incoming).unwrap());
    let citation = format!("source:{id}@sha256:{digest}");
    let page = f.page("arrivalword", json!({"source_refs":[citation]}));
    f.publish(&[(SCHEMA_PATH, SCHEMA), ("pages/arrival.md", &page)]);
    expect(&f.cli("arrivalword", &[]), &["pages/arrival.md"], &[]);
}

/// A folder can take the name of a tracked file before the next import and publication.
#[test]
fn publication_after_a_file_becomes_a_folder() {
    publish_after_change("raw/item", |path| {
        fs::remove_file(path).unwrap();
        fs::create_dir(path).unwrap();
        fs::write(path.join("inside.md"), "nested").unwrap();
    });
}

/// A covering file can take a tracked subtree's place without blocking another source.
#[test]
fn publication_after_a_folder_becomes_a_file() {
    publish_after_change("raw/item/inside.md", |path| {
        let folder = path.parent().unwrap();
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
        fs::write(folder, "covering file").unwrap();
    });
}

/// A child library can take over a tracked subtree without blocking the parent.
#[test]
fn publication_after_a_child_takes_ownership() {
    publish_after_change("nested/inside.md", |path| {
        omni_knowledge::KnowledgeBase::init(path.parent().unwrap(), "Child").unwrap();
    });
}

/// Only conforming page targets and admitted registered originals satisfy evidence references.
#[test]
fn source_refs_require_conformance_exact_pins_and_raw_access() {
    let f = Fixture::new();
    let term = "referencejade";
    let target = f.page("actual target", json!({}));
    let target_pin = sha(target.as_bytes());
    let original = f.dir.path().join("original.txt");
    fs::write(&original, "raw original").unwrap();
    let added = f
        .command("history")
        .arg("add")
        .arg(&original)
        .arg("--json")
        .output()
        .unwrap();
    assert!(added.status.success(), "{added:?}");
    let (pointer, _) = canonical::pointer(&f.home);
    let source = pointer.file_stem().unwrap().to_str().unwrap();
    let source_pin = sha(&fs::read(&original).unwrap());
    let unregistered = "ks_018fd2fb-90e5-7000-8000-000000000001";
    let cite = |value: String| f.page(term, json!({"source_refs":[value]}));
    let wrong = "0".repeat(64);
    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        ("pages/target.md", &target),
        ("pages/invalid.md", "# Invalid"),
        (
            "pages/page-valid.md",
            &cite(format!("{}@sha256:{target_pin}", f.page_ref("target"))),
        ),
        (
            "pages/page-wrong.md",
            &cite(format!("{}@sha256:{wrong}", f.page_ref("target"))),
        ),
        ("pages/page-invalid.md", &cite(f.page_ref("invalid"))),
        (
            "pages/raw-valid.md",
            &cite(format!("source:{source}@sha256:{source_pin}")),
        ),
        (
            "pages/raw-wrong.md",
            &cite(format!("source:{source}@sha256:{wrong}")),
        ),
        ("pages/raw-unpinned.md", &cite(format!("source:{source}"))),
        (
            "pages/raw-unregistered.md",
            &cite(format!("source:{unregistered}@sha256:{source_pin}")),
        ),
    ]);
    // A stray annotation that copies every legacy tracking field cannot authorize another ID.
    fs::write(
        f.home.join(format!("sources/{unregistered}.md")),
        format!("---\nmount_id: null\npath: raw/original.txt\ndigest_state: verified\ndigest: {source_pin}\navailability: available\n---\n"),
    ).unwrap();
    let before = f.cli(term, &[]);
    f.exclude(&["raw/original.txt"]);
    let after = f.cli(term, &["--include-inactive"]);
    expect(
        &before,
        &[
            "pages/page-valid.md",
            "pages/raw-valid.md",
            "pages/raw-unpinned.md",
        ],
        &[],
    );
    expect(&after, &["pages/page-valid.md"], &[]);
}

/// Require the same typed unavailable-History refusal through CLI and stdio.
fn expect_offline(f: &Fixture, history: &str, term: &str) {
    let cli = f.search(history, term, &[]);
    let stdio = f.mcp(history, term, 30, false, false);
    assert!(!cli.status.success(), "{cli:?}");
    let payload: Value = serde_json::from_slice(&cli.stdout).unwrap();
    assert_eq!(payload["result"]["type"], "error", "{payload}");
    assert_eq!(
        payload["result"]["error"]["code"], "offline",
        "{history}: {payload}"
    );
    assert_eq!(stdio["type"], "error", "{stdio}");
    assert_eq!(stdio["error"]["code"], "offline", "{history}: {stdio}");
}

/// A schema-only library remains searchable until publication establishes governed History.
#[test]
fn schema_only_library_keeps_ordinary_search_until_publication() {
    const PAGE: &str = "pages/schema-only.md";
    const TERM: &str = "schemaonlyretrievalprobe";
    let f = Fixture::new();
    fs::create_dir(f.home.join("schema")).unwrap();
    fs::write(f.home.join(SCHEMA_PATH), SCHEMA).unwrap();
    fs::write(f.home.join(PAGE), f.page(TERM, json!({}))).unwrap();
    let index = f
        .command("history")
        .args(["index", "--json"])
        .output()
        .unwrap();
    assert!(index.status.success(), "{index:?}");
    expect(&f.cli(TERM, &[]), &[PAGE], &[]);

    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        (PAGE, &f.page(&format!("{TERM} published"), json!({}))),
    ]);
    assert!(f.home.join("journal/history.jsonl").is_file());
    expect_offline(&f, "empty-history", TERM);
}

/// A selected governed library refuses missing History or an unproven accepted head on both faces.
#[test]
fn unavailable_history_is_a_typed_query_failure() {
    let f = Fixture::new();
    let check = |history| expect_offline(&f, history, "needlediamond");
    f.publish(&[]);
    let journal = f.home.join("journal");
    let stream = journal.join("history.jsonl");
    fs::create_dir(&journal).unwrap();
    fs::write(&stream, "").unwrap();
    check("history");
    fs::remove_file(stream).unwrap();
    fs::remove_dir(journal).unwrap();
    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        ("pages/admitted.md", &f.page("needlediamond", json!({}))),
    ]);
    expect(&f.cli("needlediamond", &[]), &["pages/admitted.md"], &[]);
    check("empty-history");
    fs::set_permissions(f.dir.path().join("history"), Permissions::from_mode(0o755)).unwrap();
    check("history");
}

/// Issue #7 scale (23 pages + 2,407 sources): bounded source scans return ranked hits and truthful partial coverage.
#[test]
fn include_sources_returns_bounded_results_at_issue_7_scale() {
    let f = Fixture::new();
    let hit_term = "issue7boundedquartz";
    let miss_term = "issue7absentobsidian";

    let mut page_files = vec![(SCHEMA_PATH.to_owned(), SCHEMA.to_owned())];
    for idx in 0..23 {
        let body = if idx == 0 {
            format!(
                "# {hit_term}\n\nPrimary accepted rule {hit_term} {hit_term} {hit_term} {hit_term} {hit_term}."
            )
        } else {
            format!("Accepted notebook page {idx} without the probe term.")
        };
        page_files.push((format!("pages/page-{idx:02}.md"), f.page(&body, json!({}))));
    }
    let refs: Vec<(&str, &str)> = page_files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_str()))
        .collect();
    f.publish(&refs);

    // Exclude one matching raw source so hidden material cannot leak name, count, or snippet.
    f.exclude(&["raw/a-hidden-secret.md"]);
    fs::write(
        f.home.join("raw/a-hidden-secret.md"),
        format!("Hidden raw {hit_term} secret-canary-999"),
    )
    .unwrap();
    // Seed 2,407 total source entries (2,406 visible + 1 excluded) to exceed the 1,000-object cap.
    // Put the match term in >1,500 visible raw files with typical prose length so accepted page-00
    // and admitted raw hits both rank inside --limit 5 regardless of readdir order.
    for idx in 0..2406 {
        let body = if idx < 1600 {
            format!(
                "Admitted raw source document {idx} containing ordinary background notes, calibration logs, sensor telemetry readings, archive details, and one reference to {hit_term}.\n"
            )
        } else {
            format!("ordinary raw source {idx}\n")
        };
        fs::write(f.home.join(format!("raw/src-{idx:04}.txt")), body).unwrap();
    }

    // Default page-only search remains complete and unaffected.
    let page_only = f.cli(hit_term, &["--limit", "5"]);
    assert_eq!(
        page_only["groups"][0]["coverage"]["enumeration"],
        "complete"
    );
    assert_eq!(
        page_only["groups"][0]["coverage"]["stopped_reason"],
        Value::Null
    );
    expect(&page_only, &["pages/page-00.md"], &[]);

    // Canonical CLI with --include-sources returns ranked hits and marks partial enumeration.
    let canonical = f.cli(hit_term, &["--include-sources", "--limit", "5"]);
    let group = &canonical["groups"][0];
    assert_eq!(group["coverage"]["enumeration"], "partial", "{canonical}");
    assert_eq!(
        group["coverage"]["stopped_reason"], "budget_exhausted",
        "{canonical}"
    );
    let canonical_json = canonical.to_string();
    assert!(!canonical_json.contains("a-hidden-secret.md"));
    assert!(!canonical_json.contains("secret-canary-999"));
    let canonical_rows = rows(&canonical);
    assert!(
        canonical_rows.len() <= 5,
        "result limit must still bound returned hits: {canonical}"
    );
    assert_eq!(
        canonical_rows.get("pages/page-00.md"),
        Some(&None),
        "accepted page hit must survive partial source scan: {canonical}"
    );
    assert!(
        canonical_rows
            .values()
            .any(|gov| gov.as_deref() == Some("ungoverned_source")),
        "admitted raw hits must be returned and labelled ungoverned_source: {canonical}"
    );
    assert_eq!(group["limit_reached"], true, "{canonical}");

    // Canonical stdio MCP reports the same partial enumeration and keeps page + raw hits.
    let stdio = f.mcp("history", hit_term, 5, false, true);
    let stdio_group = &stdio["search"]["groups"][0];
    assert_eq!(stdio_group["coverage"]["enumeration"], "partial", "{stdio}");
    assert_eq!(
        stdio_group["coverage"]["stopped_reason"], "budget_exhausted",
        "{stdio}"
    );
    let stdio_rows = rows(&stdio["search"]);
    assert_eq!(stdio_rows.get("pages/page-00.md"), Some(&None));
    assert!(
        stdio_rows
            .values()
            .any(|gov| gov.as_deref() == Some("ungoverned_source"))
    );

    // Legacy CLI --include-sources --json keeps its result array on stdout and warns on stderr.
    let legacy = f
        .command("history")
        .args([
            "search",
            hit_term,
            "--include-sources",
            "--mode",
            "bm25",
            "--limit",
            "5",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(legacy.status.success(), "{legacy:?}");
    let legacy_hits: Vec<Value> = serde_json::from_slice(&legacy.stdout).unwrap();
    assert!(
        legacy_hits.iter().any(|h| h["path"] == "pages/page-00.md"),
        "{legacy_hits:?}"
    );
    let stderr = String::from_utf8(legacy.stderr).unwrap();
    assert!(
        stderr.contains("incomplete") && stderr.contains("partial"),
        "legacy stderr must report partial scan: {stderr:?}"
    );

    // An exhausted scan with zero matches still reports partial enumeration (and limit_reached=false).
    let empty_canonical = f.cli(miss_term, &["--include-sources", "--limit", "5"]);
    let empty_group = &empty_canonical["groups"][0];
    assert_eq!(empty_group["files"].as_array().unwrap().len(), 0);
    assert_eq!(empty_group["limit_reached"], false);
    assert_eq!(empty_group["coverage"]["enumeration"], "partial");
    assert_eq!(
        empty_group["coverage"]["stopped_reason"],
        "budget_exhausted"
    );

    let empty_legacy = f
        .command("history")
        .args([
            "search",
            miss_term,
            "--include-sources",
            "--mode",
            "bm25",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(empty_legacy.status.success(), "{empty_legacy:?}");
    let empty_array: Vec<Value> = serde_json::from_slice(&empty_legacy.stdout).unwrap();
    assert!(empty_array.is_empty());
    assert!(
        String::from_utf8(empty_legacy.stderr)
            .unwrap()
            .contains("incomplete")
    );
}

/// Small complete scans stay complete; input and projection limits mark partial; access loss refuses.
#[test]
fn include_sources_distinguishes_complete_input_projection_and_access_failure() {
    let f = Fixture::new();
    let term = "capacityboundaryjasper";
    f.publish(&[
        (SCHEMA_PATH, SCHEMA),
        ("pages/active.md", &f.page(term, json!({}))),
    ]);
    fs::write(f.home.join("raw/small.md"), format!("Small raw {term}")).unwrap();

    // Small complete scan stays complete and produces no legacy stderr notice.
    let small = f.cli(term, &["--include-sources"]);
    assert_eq!(small["groups"][0]["coverage"]["enumeration"], "complete");
    assert_eq!(
        small["groups"][0]["coverage"]["stopped_reason"],
        Value::Null
    );
    expect(&small, &["pages/active.md"], &["raw/small.md"]);
    let small_legacy = f
        .command("history")
        .env_remove("OMNI_NATIVE_TRACE")
        .args([
            "search",
            term,
            "--include-sources",
            "--mode",
            "bm25",
            "--json",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8(small_legacy.stderr).unwrap();
    assert!(small_legacy.status.success(), "{stderr:?}");
    assert!(
        stderr.is_empty(),
        "unexpected stderr for a complete legacy scan: {stderr:?}"
    );

    // Input byte capacity (> 8 MiB read spend) keeps admitted work and marks budget_exhausted.
    let big = "x".repeat(4 * 1024 * 1024);
    fs::write(f.home.join("raw/zzz-large.txt"), &big).unwrap();
    let input_capped = f.cli(term, &["--include-sources"]);
    assert_eq!(
        input_capped["groups"][0]["coverage"]["enumeration"],
        "partial"
    );
    assert_eq!(
        input_capped["groups"][0]["coverage"]["stopped_reason"],
        "budget_exhausted"
    );
    expect(&input_capped, &["pages/active.md"], &["raw/small.md"]);
    fs::remove_file(f.home.join("raw/zzz-large.txt")).unwrap();

    // Projection capacity (> 4 MiB JSON ScopeView within 8 MiB input spend) marks budget_exhausted
    // for lexical queries (BM25), while files-only queries never pay the unused lexical frame ceiling.
    let quoted_2_4m = "\"".repeat(2_400_000);
    fs::write(f.home.join("raw/aa-scopecheck.txt"), &quoted_2_4m).unwrap();
    fs::write(f.home.join("raw/zz-scopecheck.txt"), "scopecheck").unwrap();

    let files_output = f
        .command("history")
        .args([
            "search",
            "scopecheck",
            "--canonical",
            "--json",
            "--mode",
            "files",
            "--include-sources",
            "--limit",
            "5",
        ])
        .output()
        .unwrap();
    assert!(files_output.status.success(), "{files_output:?}");
    let files_only: Value = serde_json::from_slice(&files_output.stdout).unwrap();
    assert_eq!(
        files_only["groups"][0]["coverage"]["enumeration"], "complete",
        "{files_only}"
    );
    assert_eq!(
        files_only["groups"][0]["coverage"]["stopped_reason"],
        Value::Null,
        "{files_only}"
    );
    expect(
        &files_only,
        &[],
        &["raw/aa-scopecheck.txt", "raw/zz-scopecheck.txt"],
    );

    let proj_capped = f.cli(term, &["--include-sources"]);
    assert_eq!(
        proj_capped["groups"][0]["coverage"]["enumeration"], "partial",
        "{proj_capped}"
    );
    assert_eq!(
        proj_capped["groups"][0]["coverage"]["stopped_reason"], "budget_exhausted",
        "{proj_capped}"
    );
    assert!(rows(&proj_capped).contains_key("pages/active.md"));
    fs::remove_file(f.home.join("raw/aa-scopecheck.txt")).unwrap();
    fs::remove_file(f.home.join("raw/zz-scopecheck.txt")).unwrap();

    // Access failure on a readable raw file still stops delivery rather than returning partial success.
    fs::set_permissions(f.home.join("raw/small.md"), Permissions::from_mode(0o000)).unwrap();
    let denied = f.search("history", term, &["--include-sources"]);
    fs::set_permissions(f.home.join("raw/small.md"), Permissions::from_mode(0o644)).unwrap();
    assert!(
        !denied.status.success(),
        "access failure must stop delivery: {denied:?}"
    );
}

/// OKF 0.3 governed search, rules, health, inactive inspection, hidden conflict holds, and
/// the full 23-page + 2,407-source Issue #7 capacity replay through CLI and stdio MCP.
#[test]
fn okf_03_search_rules_health_inactive_and_capacity_replay() {
    let fixture_root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/okf-shared");
    let f = Fixture::new();
    let library_id = uuid::Uuid::parse_str("018fd2fb-90e5-7000-8000-000000000321").unwrap();
    let f = Fixture {
        dir: f.dir,
        home: f.home,
        id: library_id,
    };
    let manifest_path = f.home.join("omni-knowledge.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    manifest["library_id"] = json!(library_id.to_string());
    manifest["convention_version"] = json!("0.3");
    fs::write(&manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    let schema_v2 = fs::read_to_string(fixture_root.join(SCHEMA_PATH)).unwrap();
    let index_v2 = fs::read_to_string(fixture_root.join("pages/index.md")).unwrap();
    let log_v2 = fs::read_to_string(fixture_root.join("pages/log.md")).unwrap();
    let basis_v2 = fs::read_to_string(fixture_root.join("pages/basis.md")).unwrap();
    let rule_v2 = fs::read_to_string(fixture_root.join("pages/rules/calibration.md")).unwrap();
    let retired_v2 = fs::read_to_string(fixture_root.join("pages/retired.md")).unwrap();
    let stale_v2 = fs::read_to_string(fixture_root.join("pages/stale.md")).unwrap();
    let restricted_v2 = fs::read_to_string(fixture_root.join("pages/restricted.md")).unwrap();
    f.publish(&[
        (SCHEMA_PATH, &schema_v2),
        ("pages/index.md", &index_v2),
        ("pages/log.md", &log_v2),
        ("pages/basis.md", &basis_v2),
        ("pages/rules/calibration.md", &rule_v2),
        ("pages/retired.md", &retired_v2),
        ("pages/stale.md", &stale_v2),
        ("pages/restricted.md", &restricted_v2),
    ]);

    // Live edit on disk must not stand in for the accepted OKF 0.3 revision.
    fs::write(
        f.home.join("pages/rules/calibration.md"),
        rule_v2.replace("reference weight", "liveunacceptedquartz"),
    )
    .unwrap();
    let live_miss = f.cli("liveunacceptedquartz", &[]);
    expect(&live_miss, &[], &[]);

    // Canonical CLI and stdio MCP find the accepted rule and basis, excluding retired/stale/restricted.
    let cli_hit = f.cli("reference weight", &[]);
    let cli_rows = rows(&cli_hit);
    assert!(
        cli_rows.contains_key("pages/rules/calibration.md"),
        "{cli_hit}"
    );
    assert!(cli_rows.contains_key("pages/basis.md"), "{cli_hit}");
    assert!(!cli_rows.contains_key("pages/retired.md"), "{cli_hit}");
    assert!(!cli_rows.contains_key("pages/stale.md"), "{cli_hit}");
    assert!(!cli_rows.contains_key("pages/restricted.md"), "{cli_hit}");
    let cal_hit = cli_hit["groups"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|hit| hit["source"]["path"] == "pages/rules/calibration.md")
        .unwrap();
    assert_eq!(cal_hit["source_refs"], json!([f.page_ref("basis")]));

    let mcp_hit = f.mcp("history", "reference weight", 20, false, false)["search"].clone();
    assert!(
        rows(&mcp_hit).contains_key("pages/rules/calibration.md"),
        "{mcp_hit}"
    );
    assert!(
        !rows(&mcp_hit).contains_key("pages/restricted.md"),
        "{mcp_hit}"
    );

    // Restricted content never leaks in ordinary or inactive retrieval.
    assert!(rows(&f.cli("service log", &[])).is_empty());
    assert!(rows(&f.cli("service log", &["--include-inactive"])).is_empty());

    // `omni rules` selects the matching OKF 0.3 Rule for `task:calibrate`.
    let rules_out = f
        .command("history")
        .args([
            "rules",
            "--applies-to",
            "task:calibrate",
            "--budget-bytes",
            "4096",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(rules_out.status.success(), "{rules_out:?}");
    let rules_json: Value = serde_json::from_slice(&rules_out.stdout).unwrap();
    assert_eq!(rules_json["complete"], true);
    assert_eq!(rules_json["rules"].as_array().unwrap().len(), 1);
    assert_eq!(rules_json["rules"][0]["id"], "pages/rules/calibration.md");
    assert_eq!(rules_json["rules"][0]["content"], rule_v2);

    // `omni health` returns valid counts on the clean OKF 0.3 bundle.
    let health_out = f
        .command("history")
        .args(["health", "--json"])
        .output()
        .unwrap();
    assert!(health_out.status.success(), "{health_out:?}");
    let health_json: Value = serde_json::from_slice(&health_out.stdout).unwrap();
    assert_eq!(health_json["broken_links"], 0, "{health_json}");
    assert_eq!(health_json["unresolved_conflicts"], 0, "{health_json}");

    // Active notebook CLI lists and reads only eligible pages; retired/stale/restricted stay hidden.
    let list_out = f
        .command("history")
        .args(["list", "--pages", "--json"])
        .output()
        .unwrap();
    assert!(list_out.status.success(), "{list_out:?}");
    let list_json: Value = serde_json::from_slice(&list_out.stdout).unwrap();
    let listed_ids: Vec<&str> = list_json["pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["page_id"].as_str().unwrap())
        .collect();
    assert_eq!(listed_ids, vec!["basis", "rules/calibration"]);

    let read_rule = f
        .command("history")
        .args(["read", "rules/calibration", "--json"])
        .output()
        .unwrap();
    assert!(read_rule.status.success(), "{read_rule:?}");
    let read_rule_json: Value = serde_json::from_slice(&read_rule.stdout).unwrap();
    assert_eq!(read_rule_json["facts"]["type"], "Rule");
    assert_eq!(read_rule_json["facts"]["status"], "stable");
    assert_eq!(read_rule_json["facts"]["openkit_status"], "active");
    assert_eq!(read_rule_json["facts"]["freshness"], "evergreen");
    assert_eq!(read_rule_json["facts"]["eligible"], true);

    for hidden_id in ["retired", "stale", "restricted"] {
        let denied = f
            .command("history")
            .args(["read", hidden_id, "--json"])
            .output()
            .unwrap();
        assert!(!denied.status.success(), "{hidden_id} must not be active");
    }

    // Authorized inactive search through CLI and stdio MCP preserves v2 `superseded_by`
    // and keeps retired and stale inspectable while withholding restricted pages.
    let inactive_search = f.cli("updated calibration rule", &["--include-inactive"]);
    let retired_hit = inactive_search["groups"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|hit| hit["source"]["path"] == "pages/retired.md")
        .unwrap();
    assert_eq!(retired_hit["superseded_by"], json!(["rules/calibration"]));

    let inactive_mcp =
        f.mcp("history", "updated calibration rule", 20, true, false)["search"].clone();
    let retired_mcp_hit = inactive_mcp["groups"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|hit| hit["source"]["path"] == "pages/retired.md")
        .unwrap();
    assert_eq!(
        retired_mcp_hit["superseded_by"],
        json!(["rules/calibration"])
    );
    let stale_inactive = f.cli("new reading", &["--include-inactive"]);
    assert!(
        rows(&stale_inactive).contains_key("pages/stale.md"),
        "{stale_inactive}"
    );

    // Hidden unresolved OKF 0.3 Observation holds its target without disclosing the hidden note.
    let hidden_obs = format!(
        "---\n\
type: Observation\n\
title: Hidden conflict\n\
status: draft\n\
sources: []\n\
generated: {{by: \"agent:fixture\", at: \"2026-01-02T12:00:00Z\"}}\n\
x-openkit-schema-version: openkit-scope-knowledge-schema-v2\n\
x-openkit-scope: {{kind: workspace, workspaceId: {ws}}}\n\
x-openkit-required-features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
x-openkit-review-state: accepted\n\
x-openkit-sensitivity: restricted\n\
x-openkit-freshness: evergreen\n\
x-openkit-conflict-status: unresolved\n\
x-openkit-subject-refs: [\"{target}\"]\n\
---\n\
Hidden observation text conflictquartz.\n",
        ws = okf::workspace_id(library_id),
        target = f.page_ref("rules/calibration"),
    );
    let schema_with_obs = schema_v2.replace(
        "allowed_types: [Rule, KnowledgePage]",
        "allowed_types: [Rule, KnowledgePage, Observation]",
    );
    f.publish(&[
        (SCHEMA_PATH, &schema_with_obs),
        ("pages/hidden-conflict.md", &hidden_obs),
    ]);
    let held_cli = f.cli("reference weight", &[]);
    let held_rows = rows(&held_cli);
    assert!(
        !held_rows.contains_key("pages/rules/calibration.md"),
        "unresolved v2 Observation must hold its subject: {held_cli}"
    );
    assert!(held_rows.contains_key("pages/basis.md"), "{held_cli}");
    assert!(rows(&f.cli("conflictquartz", &["--include-inactive"])).is_empty());

    // Issue #7 replay on a disposable OKF 0.3 library: 23 pages + 2,407 raw/sources.
    let cap = Fixture::new();
    let cap_manifest_path = cap.home.join("omni-knowledge.json");
    let mut cap_manifest: Value =
        serde_json::from_slice(&fs::read(&cap_manifest_path).unwrap()).unwrap();
    cap_manifest["convention_version"] = json!("0.3");
    fs::write(
        &cap_manifest_path,
        serde_json::to_vec(&cap_manifest).unwrap(),
    )
    .unwrap();
    let cap_ws = okf::workspace_id(cap.id);
    let cap_schema = "schema_version: openkit-scope-knowledge-schema-v2\n\
status: active\n\
allowed_types: [Rule, KnowledgePage, Observation]\n\
allowed_statuses: [stable, draft, deprecated]\n\
allowed_review_states: [accepted, user-authored, delegated]\n\
allowed_sensitivities: [public, normal, internal, confidential, restricted]\n\
allowed_freshness: [evergreen, stale, unknown]\n";
    let v2_page = |kind: &str, title: &str, sensitivity: &str, extra: &str, body: &str| {
        format!(
            "---\n\
type: {kind}\n\
title: \"{title}\"\n\
status: stable\n\
sources: []\n\
generated: {{by: \"agent:fixture\", at: \"2026-01-02T12:00:00Z\"}}\n\
x-openkit-schema-version: openkit-scope-knowledge-schema-v2\n\
x-openkit-scope: {{kind: workspace, workspaceId: {cap_ws}}}\n\
x-openkit-required-features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
x-openkit-review-state: accepted\n\
x-openkit-sensitivity: {sensitivity}\n\
x-openkit-freshness: evergreen\n\
{extra}\
---\n\
{body}\n"
        )
    };
    let mut pages_owned: Vec<(String, String)> = vec![
        (SCHEMA_PATH.into(), cap_schema.into()),
        ("pages/index.md".into(), index_v2),
        ("pages/log.md".into(), log_v2),
        (
            "pages/scale.md".into(),
            v2_page(
                "Rule",
                "Scale calibration",
                "normal",
                "x-openkit-applies-to: [\"task:scale\"]\n",
                "# Scale\n\ncalibrationquartz governed page.\n",
            ),
        ),
        (
            "pages/restricted.md".into(),
            v2_page(
                "KnowledgePage",
                "Restricted scale",
                "restricted",
                "",
                "# Restricted\n\ncalibrationquartz restricted.\n",
            ),
        ),
    ];
    for idx in 1..=19 {
        pages_owned.push((
            format!("pages/note-{idx:02}.md"),
            v2_page(
                "KnowledgePage",
                &format!("Filler {idx:02}"),
                "normal",
                "",
                &format!("# Filler {idx:02}\n\nfiller page calibrationquartz{idx:02}.\n"),
            ),
        ));
    }
    let edits: Vec<(&str, &str)> = pages_owned
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_str()))
        .collect();
    cap.publish(&edits);

    // Small complete scan control and page-only + top-k controls before adding 2,407 sources.
    fs::write(
        cap.home.join("raw/weight.md"),
        "calibrationquartz raw weight\n",
    )
    .unwrap();
    let small_complete = cap.cli("calibrationquartz", &["--include-sources"]);
    assert_eq!(
        small_complete["groups"][0]["coverage"]["enumeration"],
        "complete"
    );
    assert_eq!(
        small_complete["groups"][0]["coverage"]["stopped_reason"],
        Value::Null
    );
    expect(&small_complete, &["pages/scale.md"], &["raw/weight.md"]);

    let topk_page_only = cap.cli("filler", &["--limit", "1"]);
    assert_eq!(topk_page_only["groups"][0]["limit_reached"], true);
    assert_eq!(
        topk_page_only["groups"][0]["coverage"]["enumeration"],
        "complete"
    );
    assert_eq!(
        topk_page_only["groups"][0]["coverage"]["stopped_reason"],
        Value::Null
    );

    // Remove init-seeded sample pages/raw files so recursive file counts match exact Issue #7 scale
    // (23 pages including navigation + 2,407 raw/sources entries).
    for seeded in [
        "pages/sources",
        "pages/concepts",
        "raw/llm-wiki.source.txt",
        "raw/open-knowledge-format.source.txt",
    ] {
        let path = cap.home.join(seeded);
        if path.is_dir() {
            fs::remove_dir_all(&path).unwrap();
        } else if path.exists() {
            fs::remove_file(&path).unwrap();
        }
    }
    let count_files = |root: std::path::PathBuf| -> usize {
        let mut stack = vec![root];
        let mut total = 0;
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    total += 1;
                }
            }
        }
        total
    };

    // Populate to exactly 2,407 entries across raw/ and sources/ (including raw/weight.md + 200 raw samples).
    // Every pointer file carries `pointerquartz` so positive pointer admission is independent of
    // filesystem `readdir` order when `sources/` stops at the 1,000-object limit.
    for idx in 1..=200 {
        fs::write(
            cap.home.join(format!("raw/sample-{idx:04}.txt")),
            format!("raw sample {idx}\n"),
        )
        .unwrap();
    }
    let existing_sources =
        count_files(cap.home.join("raw")) + count_files(cap.home.join("sources"));
    assert!(
        existing_sources < 2407,
        "existing_sources={existing_sources}"
    );
    for idx in 1..=(2407 - existing_sources) {
        fs::write(
            cap.home.join(format!("sources/pointer-{idx:04}.md")),
            format!("pointerquartz admitted pointer {idx}\n"),
        )
        .unwrap();
    }
    assert_eq!(count_files(cap.home.join("pages")), 23);
    assert_eq!(
        count_files(cap.home.join("raw")) + count_files(cap.home.join("sources")),
        2407
    );

    // calibrationquartz: returns pages/scale.md + raw/weight.md (ungoverned_source), partial/budget_exhausted.
    let cli_cal = cap.cli("calibrationquartz", &["--include-sources"]);
    assert_eq!(cli_cal["groups"][0]["coverage"]["enumeration"], "partial");
    assert_eq!(
        cli_cal["groups"][0]["coverage"]["stopped_reason"],
        "budget_exhausted"
    );
    expect(&cli_cal, &["pages/scale.md"], &["raw/weight.md"]);

    let mcp_cal = cap.mcp("history", "calibrationquartz", 20, false, true)["search"].clone();
    assert_eq!(mcp_cal["groups"][0]["coverage"]["enumeration"], "partial");
    assert_eq!(
        mcp_cal["groups"][0]["coverage"]["stopped_reason"],
        "budget_exhausted"
    );
    expect(&mcp_cal, &["pages/scale.md"], &["raw/weight.md"]);

    // pointerquartz: returns admitted sources/pointer-*.md labelled ungoverned_source.
    let cli_ptr = cap.cli("pointerquartz", &["--include-sources"]);
    assert_eq!(cli_ptr["groups"][0]["coverage"]["enumeration"], "partial");
    assert_eq!(
        cli_ptr["groups"][0]["coverage"]["stopped_reason"],
        "budget_exhausted"
    );
    let ptr_rows = rows(&cli_ptr);
    assert!(
        ptr_rows
            .iter()
            .any(|(p, gov)| p.starts_with("sources/pointer-")
                && gov.as_deref() == Some("ungoverned_source")),
        "{cli_ptr}"
    );

    // absentquartz: empty hits still report partial + budget_exhausted in CLI and stdio MCP.
    for empty in [
        cap.cli("absentquartz", &["--include-sources"]),
        cap.mcp("history", "absentquartz", 20, false, true)["search"].clone(),
    ] {
        assert_eq!(empty["groups"][0]["coverage"]["enumeration"], "partial");
        assert_eq!(
            empty["groups"][0]["coverage"]["stopped_reason"],
            "budget_exhausted"
        );
        expect(&empty, &[], &[]);
    }

    // Page-only search stays complete even with 2,407 raw/sources present.
    let page_only = cap.cli("calibrationquartz", &[]);
    assert_eq!(
        page_only["groups"][0]["coverage"]["enumeration"],
        "complete"
    );
    assert_eq!(
        page_only["groups"][0]["coverage"]["stopped_reason"],
        Value::Null
    );
    expect(&page_only, &["pages/scale.md"], &[]);

    // Legacy JSON stays an array on stdout with an incomplete/partial notice on stderr.
    let legacy = cap
        .command("history")
        .args([
            "search",
            "calibrationquartz",
            "--include-sources",
            "--mode",
            "bm25",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(legacy.status.success(), "{legacy:?}");
    let legacy_json: Value = serde_json::from_slice(&legacy.stdout).unwrap();
    assert!(legacy_json.is_array(), "{legacy_json}");
    let legacy_err = String::from_utf8(legacy.stderr).unwrap().to_lowercase();
    assert!(
        legacy_err.contains("partial") || legacy_err.contains("incomplete"),
        "expected partial/incomplete stderr notice, got: {legacy_err:?}"
    );

    // Access failure on a readable raw file still stops delivery.
    fs::set_permissions(
        cap.home.join("raw/weight.md"),
        Permissions::from_mode(0o000),
    )
    .unwrap();
    let denied = cap.search("history", "calibrationquartz", &["--include-sources"]);
    fs::set_permissions(
        cap.home.join("raw/weight.md"),
        Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(
        !denied.status.success(),
        "access failure must stop delivery"
    );
}
