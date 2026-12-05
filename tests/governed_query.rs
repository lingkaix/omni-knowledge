//! Accepted History retrieval through the installed CLI and canonical stdio faces.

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
        let repo = self.dir.path().join("history").join(&id);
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
            let saved = store.apply(&history, &request, &expected, &scope).unwrap();
            assert_eq!(saved.phase, Phase::SavedLocal);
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
        let mut child = self
            .command(history)
            .args(["serve", "--stdio"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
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

/// Only conforming page targets and admitted registered originals satisfy evidence references.
#[test]
fn source_refs_require_conformance_exact_pins_and_raw_access() {
    let f = Fixture::new();
    let term = "referencejade";
    let target = f.page("actual target", json!({}));
    let target_pin = sha(target.as_bytes());
    let source = "ks_018fd2fb-90e5-7000-8000-000000000001";
    let source_pin = sha(b"raw original");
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
    ]);
    fs::write(f.home.join("raw/original.txt"), "raw original").unwrap();
    fs::write(
        f.home.join(format!("sources/{source}.md")),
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
