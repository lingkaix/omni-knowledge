//! Real cold CLI/MCP callers mapped to native labelled Query results and refusal data.
#[path = "support/canonical.rs"]
mod canonical;
#[path = "support/okf_home.rs"]
mod home;
use omni_knowledge::{CONFIG_FILE, KnowledgeBase};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// One exclusively owned process environment; no real home, cache or library is contacted.
struct Fixture {
    directory: tempfile::TempDir,
    root: PathBuf,
    id: String,
}
impl Fixture {
    /// Isolate the process before selecting a library setup.
    fn empty() -> Self {
        let directory = tempfile::tempdir().unwrap();
        for name in ["process-home", "os-cache", "temporary"] {
            fs::create_dir(directory.path().join(name)).unwrap();
        }
        let root = directory.path().join("library");
        Self {
            directory,
            root,
            id: String::new(),
        }
    }
    /// Initialize one text policy and its exposure through the Storage owner.
    fn with_limit(extension: &str, limit: usize, sensitive: bool, excluded: &[String]) -> Self {
        let mut f = Self::empty();
        f.id = home::LIBRARY.into();
        fs::create_dir(&f.root).unwrap();
        let marker = serde_json::to_vec(&json!({
            "version":2,"name":"Example","library_id":home::LIBRARY,
            "text_root":"pages","mounts":[],"convention_version":"0.3",
            "exposure":{"mode":"off","sensitive":sensitive,"excluded_paths":excluded,"transports":[]},
            "index_text_limit":{"max_bytes":limit,"extensions":[extension]}
        }))
        .unwrap();
        let store =
            knowledge_storage::Store::open(&f.root, home::LIBRARY, "setup", home::Policy).unwrap();
        home::with_preflight(|pre| {
            store
                .initialize(
                    "setup",
                    &[knowledge_storage::Seed {
                        path: CONFIG_FILE,
                        bytes: &marker,
                    }],
                    pre,
                )
                .unwrap();
        });
        fs::create_dir(f.root.join("raw")).unwrap();
        f
    }
    /// Seed through the actual CLI init, then reconcile the static native corpus once.
    fn new() -> Self {
        let mut fixture = Self::empty();
        fixture.initialize(&fixture.root);
        let kb = KnowledgeBase::open(&fixture.root).unwrap();
        fixture.id = kb.config.library_id.clone().unwrap();
        for (name, tags, body) in [
            ("alpha", "AlphaTag, Both", "facealpha\nExactCase needle\n"),
            ("beta", "AlphaTag", "facebeta\nExactCase needle\n"),
            (
                "prefix",
                "AlphaTagSuffix, Both",
                "facealpha\nExactCase needle\n",
            ),
            ("lower", "alphatag, Both", "facelower\nexactcase needle\n"),
        ] {
            fs::write(
                fixture.root.join(format!("pages/face-{name}.md")),
                format!("---\ntags: [{tags}]\n---\n{body}"),
            )
            .unwrap();
        }
        fixture.index(&fixture.root);
        fixture
    }
    /// Every product child uses the same fixture-selected namespace and isolated OS directories.
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_omni"));
        self.environment(&mut command);
        command
    }
    /// Apply fixture isolation to the real binary or an exact public-SDK test subprocess.
    fn environment(&self, command: &mut Command) {
        command
            .env("OMNI_CACHE_DIR", self.directory.path().join("native-cache"))
            .env("HOME", self.directory.path().join("process-home"))
            .env("XDG_CACHE_HOME", self.directory.path().join("os-cache"))
            .env("TMPDIR", self.directory.path().join("temporary"));
    }
    /// Create a real independently identified home and explicitly omit any model from setup.
    fn initialize(&self, root: &Path) {
        let output = self
            .command()
            .arg("init")
            .arg(root)
            .args(["--name", "Synthetic query face"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "init: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let marker = root.join(CONFIG_FILE);
        let mut document: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        document["embedding"] = Value::Null;
        fs::write(marker, serde_json::to_vec(&document).unwrap()).unwrap();
    }
    /// Reconcile one fixture library through the explicit writer.
    fn index(&self, root: &Path) {
        let output = self
            .command()
            .arg("--root")
            .arg(root)
            .args(["index", "--json"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "index {}: {}",
            root.display(),
            String::from_utf8_lossy(&output.stderr)
        );
    }
    /// Inspect only the diagnostics of a successful search that did not match.
    fn lexical_notice(&self, flags: &[&str]) -> String {
        let out = self
            .command()
            .env_remove("OMNI_NATIVE_TRACE")
            .arg("--root")
            .arg(&self.root)
            .args([
                "search",
                "absentword",
                "--mode",
                "bm25",
                "--canonical",
                "--json",
            ])
            .args(flags)
            .output()
            .unwrap();
        let notice = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{notice}");
        let result: omni_service::SearchResult = serde_json::from_slice(&out.stdout).unwrap();
        assert!(result.groups.iter().all(|group| group.files.is_empty()));
        notice
    }
    /// Execute one cold search and require the full public labelled result shape.
    fn search(&self, arguments: &[&str]) -> Value {
        let output = self
            .command()
            .arg("--root")
            .arg(&self.root)
            .args(["search"])
            .args(arguments)
            .arg("--canonical")
            .arg("--json")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "search {arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: omni_service::SearchResult = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|error| {
                panic!(
                    "CLI must emit labelled SearchResult: {error}; {}",
                    String::from_utf8_lossy(&output.stdout)
                )
            });
        serde_json::to_value(result).unwrap()
    }
}

/// Display BM25 scores in descending order even when equally ranked shards have different scores.
#[test]
fn cli_bm25_orders_retained_files_by_displayed_score() {
    let fixture = Fixture::new();
    for index in 0..72 {
        let body = match index {
            0..52 => "rankingwitness filler filler filler\n",
            70.. => "rankingwitness rankingwitness rankingwitness\n",
            _ => "unrelated filler filler filler\n",
        };
        fs::write(fixture.root.join(format!("pages/rank-{index:03}.md")), body).unwrap();
    }
    fixture.index(&fixture.root);

    let response = fixture.search(&["rankingwitness", "--mode", "bm25", "--limit", "8"]);
    let files = response["groups"][0]["files"].as_array().unwrap();
    assert!(files.len() > 2, "{files:?}");
    let scores: Vec<_> = files
        .iter()
        .map(|file| file["score"].as_f64().unwrap())
        .collect();
    assert!(scores.first() > scores.last(), "{scores:?}");
    assert!(
        scores.windows(2).all(|pair| pair[0] >= pair[1]),
        "{scores:?}"
    );
    for (index, file) in files.iter().enumerate() {
        assert_eq!(file["rank"].as_u64(), Some(index as u64 + 1));
    }
}

/// Cite the matching Markdown body line and keep a front-matter-only match unlocated.
#[test]
fn cli_bm25_excerpts_never_use_markdown_frontmatter() {
    let fixture = Fixture::new();
    for (name, body) in [
        (
            "body-match",
            "# Heading\nThe passage contains excerptwitness.\n",
        ),
        (
            "header-match",
            "# Another heading\nThe body has unrelated text.\n",
        ),
    ] {
        fs::write(
            fixture.root.join(format!("pages/{name}.md")),
            format!("---\ntitle: excerptwitness YAML title\n---\n{body}"),
        )
        .unwrap();
    }
    fixture.index(&fixture.root);
    let response = fixture.search(&["excerptwitness", "--mode", "bm25"]);
    let files = response["groups"][0]["files"].as_array().unwrap();
    let evidence = |name: &str| {
        &files
            .iter()
            .find(|row| row["source"]["path"] == name)
            .unwrap()["evidence"][0]
    };
    let body = evidence("pages/body-match.md");
    assert_eq!(body["snippet"], "The passage contains excerptwitness.");
    assert_eq!(body["locator"]["start_line"], 5);
    let header = evidence("pages/header-match.md");
    assert_eq!(header["snippet"], "");
    assert_eq!(header["kind"], "metadata_observation");
}

/// Keep original scan ranges through Markdown front matter and clipped matches.
/// Only a verified body match supplies text that the caller can mark as a passage.
#[test]
fn cli_grep_preserves_markdown_match_locations() {
    let fixture = Fixture::new();
    let path = "pages/passage.md";
    let title = "title: PassageHeaderOnly";
    let long = "Z".repeat(700);
    let page = format!("---\n{title}\n---\n前置 item42!\nitem7 end\n{long}\n");
    fs::write(fixture.root.join(path), &page).unwrap();
    fixture.index(&fixture.root);

    // Each tuple describes a known source line and its exact match, not the rendered snippet.
    let check = |pattern: &str, occurrences: &[(usize, &str)]| {
        let result = fixture.search(&[pattern, "--mode", "grep"]);
        let hit = result["groups"][0]["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|hit| hit["source"]["path"] == path)
            .unwrap_or_else(|| panic!("missing {path} for {pattern}: {result}"));
        let evidence = hit["evidence"].as_array().unwrap();
        assert_eq!(evidence.len(), occurrences.len(), "{hit}");
        for (item, &(line, matched)) in evidence.iter().zip(occurrences) {
            let prefix: String = page.split_inclusive('\n').take(line - 1).collect();
            let start = prefix.len() + page.lines().nth(line - 1).unwrap().find(matched).unwrap();
            assert_eq!(item["method"], "regex");
            assert_eq!(item["keyword"], pattern);
            assert_eq!(
                item["locator"],
                json!({"type":"original_lines", "start_line":line,
                "end_line":line,"start_byte":start.to_string(),"end_byte":(start+matched.len()).to_string()})
            );
            if line == 2 {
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
    };
    check("item[0-9]+", &[(4, "item42"), (5, "item7")]);
    check("Z{700}", &[(6, &long)]);
    check("^title:.*", &[(2, title)]);
}

/// Extract path data while checking every group/file remains labelled with its actual library.
fn paths(search: &Value, id: &str) -> BTreeSet<String> {
    let group = search["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["library_id"] == id)
        .expect("actual selected library group");
    assert!(
        group["generation_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty())
    );
    assert_eq!(group["coverage"]["enumeration"], "complete");
    let files = group["files"].as_array().unwrap();
    assert_eq!(
        group["returned_files"].as_u64().unwrap(),
        files.len() as u64
    );
    files
        .iter()
        .map(|file| {
            assert_eq!(file["source"]["library_id"], id);
            file["source"]["path"].as_str().unwrap().to_owned()
        })
        .collect()
}

/// Compare sets without making cross-library score or incidental ranking assumptions.
fn expected(values: &[&str]) -> BTreeSet<String> {
    values.iter().map(|value| (*value).to_owned()).collect()
}

/// Cold ordinary CLI searches preserve whole-tag AND, explicit case and legacy grep=regex.
#[test]
fn cold_cli_query_preserves_labels_tags_case_and_grep() {
    let fixture = Fixture::new();
    let insensitive = fixture.search(&[
        "face-", "--mode", "files", "--tag", "alphatag", "--tag", "Both", "--limit", "5",
    ]);
    assert_eq!(insensitive["applied"]["methods"], json!(["files"]));
    assert_eq!(
        insensitive["applied"]["required_tags"],
        json!(["alphatag", "Both"])
    );
    assert_eq!(
        paths(&insensitive, &fixture.id),
        expected(&["pages/face-alpha.md", "pages/face-lower.md"])
    );
    let sensitive = fixture.search(&[
        "face-",
        "--mode",
        "files",
        "--tag",
        "alphatag",
        "--tag",
        "Both",
        "--case-sensitive",
        "--limit",
        "5",
    ]);
    assert_eq!(sensitive["applied"]["case_sensitive"], true);
    assert_eq!(
        paths(&sensitive, &fixture.id),
        expected(&["pages/face-lower.md"])
    );
    let regex = fixture.search(&[
        "^ExactCase needle$",
        "--mode",
        "grep",
        "--tag",
        "AlphaTag",
        "--tag",
        "Both",
        "--case-sensitive",
        "--limit",
        "5",
    ]);
    assert_eq!(regex["applied"]["methods"], json!(["regex"]));
    assert_eq!(regex["applied"]["keywords"], json!(["^ExactCase needle$"]));
    assert_eq!(
        paths(&regex, &fixture.id),
        expected(&["pages/face-alpha.md"])
    );
    assert!(
        regex["groups"][0]["files"][0]["evidence"]
            .as_array()
            .unwrap()
            .iter()
            .any(|evidence| evidence["method"] == "regex" && evidence["kind"] == "verified_match")
    );
    let lexical = fixture.search(&[
        "facealpha",
        "--mode",
        "bm25",
        "--tag",
        "AlphaTag",
        "--tag",
        "Both",
        "--limit",
        "5",
    ]);
    assert_eq!(
        paths(&lexical, &fixture.id),
        expected(&["pages/face-alpha.md"])
    );
    let legacy = fixture
        .command()
        .arg("--root")
        .arg(&fixture.root)
        .args([
            "search",
            "facealpha",
            "--mode",
            "bm25",
            "--tag",
            "AlphaTag",
            "--tag",
            "Both",
            "--limit",
            "5",
            "--json",
        ])
        .output()
        .unwrap();
    assert!(
        legacy.status.success(),
        "default CLI array: {}",
        String::from_utf8_lossy(&legacy.stderr)
    );
    let hits: Value = serde_json::from_slice(&legacy.stdout).unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["path"], "pages/face-alpha.md");

    let child = fixture.root.join("nested");
    fixture.initialize(&child);
    fs::write(
        child.join("pages/face-child.md"),
        "---\ntags: [AlphaTag, Both]\n---\nfacechild\n",
    )
    .unwrap();
    fixture.index(&child);
    let child_id = KnowledgeBase::open(&child)
        .unwrap()
        .config
        .library_id
        .unwrap();
    let recursive = fixture.search(&[
        "face-",
        "--mode",
        "files",
        "--tag",
        "alphatag",
        "--tag",
        "Both",
        "--recursive",
        "--limit",
        "5",
    ]);
    assert_eq!(recursive["groups"].as_array().unwrap().len(), 2);
    assert_eq!(
        paths(&recursive, &fixture.id),
        expected(&["pages/face-alpha.md", "pages/face-lower.md"])
    );
    assert_eq!(
        paths(&recursive, &child_id),
        expected(&["pages/face-child.md"])
    );
}

/// Real stdio child plus bounded response acquisition; this carries no substitute service handler.
struct Mcp {
    child: Option<Child>,
    input: Option<ChildStdin>,
    replies: Receiver<std::io::Result<String>>,
    reader: Option<std::thread::JoinHandle<()>>,
    stderr: File,
    next_id: u64,
    instructions: Option<String>,
}
impl Mcp {
    /// Start the actual product with either retained legacy framing or canonical service framing.
    fn start(fixture: &Fixture, legacy: bool) -> Self {
        Self::start_selected(fixture, legacy, false)
    }
    /// Select native child libraries through the actual canonical product flag.
    fn start_selected(fixture: &Fixture, legacy: bool, recursive: bool) -> Self {
        assert!(!recursive || !legacy);
        let mut command = fixture.command();
        command.arg("--root").arg(&fixture.root);
        if legacy {
            command.arg("serve-mcp");
        } else {
            command.args(["serve", "--stdio"]);
            if recursive {
                command.arg("--recursive");
            }
        }
        Self::connect(command, legacy)
    }
    /// Start the selected stdio transport and complete the public initialization handshake.
    fn connect(mut command: Command, legacy: bool) -> Self {
        let stderr = tempfile::tempfile().unwrap();
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr.try_clone().unwrap()))
            .spawn()
            .unwrap();
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (send, replies) = channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let mut session = Self {
            child: Some(child),
            input: Some(input),
            replies,
            reader: Some(reader),
            stderr,
            next_id: 0,
            instructions: None,
        };
        let revision = if legacy { "2024-11-05" } else { "2025-11-25" };
        let initialized = session.request("initialize", json!({"protocolVersion":revision,"capabilities":{},"clientInfo":{"name":"synthetic-query-face","version":"1"}}));
        assert_eq!(initialized["result"]["protocolVersion"], revision);
        session.instructions = initialized["result"]["instructions"]
            .as_str()
            .map(str::to_owned);
        writeln!(
            session.input.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","method":"notifications/initialized"})
        )
        .unwrap();
        session
    }
    /// Read only this owned child's task-local diagnostic file.
    fn diagnostic(&mut self) -> String {
        self.stderr.seek(SeekFrom::Start(0)).unwrap();
        let mut diagnostic = String::new();
        self.stderr.read_to_string(&mut diagnostic).unwrap();
        diagnostic
    }
    /// Round-trip one actual JSON-RPC message with a finite native response wait.
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        writeln!(
            self.input.as_mut().unwrap(),
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )
        .unwrap();
        self.input.as_mut().unwrap().flush().unwrap();
        let line = self
            .replies
            .recv_timeout(Duration::from_secs(180))
            .unwrap_or_else(|error| {
                panic!(
                    "product MCP response {method}: {error}; {}",
                    self.diagnostic()
                )
            })
            .unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        reply
    }
    /// Call one catalog tool through the real MCP transport.
    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request("tools/call", json!({"name":name,"arguments":arguments}))
    }
    /// Require identical native notebook JSON in both successful direct result representations.
    #[cfg(target_os = "linux")]
    fn notebook(&mut self, name: &str, arguments: Value) -> Value {
        let reply = self.tool(name, arguments);
        assert_eq!(reply["result"]["isError"], false, "{reply}");
        let text: Value =
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(reply["result"]["structuredContent"], text);
        text
    }
    /// Require typed canonical structured content and its exact text mirror, including errors.
    fn canonical(&mut self, name: &str, arguments: Value) -> Value {
        let reply = self.tool(name, arguments);
        Self::canonical_result(&reply)
    }
    /// Check the existing JSON contract even when the transport carries an extra text item.
    fn canonical_result(reply: &Value) -> Value {
        assert!(
            reply.get("error").is_none(),
            "canonical tool envelope: {reply}"
        );
        let content = &reply["result"]["structuredContent"];
        let text: Value =
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(&text, content);
        serde_json::from_value::<omni_service::Response>(content.clone()).unwrap();
        assert_eq!(
            reply["result"]["isError"],
            content["result"]["type"] == "error"
        );
        content["result"].clone()
    }
    /// Close input and require normal product shutdown; this is not a native settlement receipt.
    fn finish(mut self) {
        self.input.take();
        let status = self.child.as_mut().unwrap().wait().unwrap();
        assert!(status.success(), "product MCP exit: {}", self.diagnostic());
        self.child.take();
        self.reader.take().unwrap().join().unwrap();
    }
}
impl Drop for Mcp {
    /// Failure cleanup signals only the exact task-owned Child, never a process-name search.
    fn drop(&mut self) {
        self.input.take();
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Exact frozen Query DTO arguments; data ceilings stay explicit on every request.
fn query(id: &str, keywords: &[&str], methods: &[&str], tags: &[&str], sensitive: bool) -> Value {
    json!({"query":{"library_ids":[id],"keywords":keywords,"methods":methods,"required_tags":tags,"case_sensitive":sensitive,"limit":5,
        "budget":{"max_files":1000,"max_bytes":"67108864","max_millis":60000,"max_memory_bytes":"536870912"},"image_query":null}})
}

/// Require the whole byte count on the named entry, independent of surrounding prose.
fn check_omission(notice: &str, path: &str, omitted: usize) {
    assert_eq!(notice.matches(path).count(), 1, "{notice}");
    let line = notice.lines().find(|line| line.contains(path)).unwrap();
    assert!(
        line.split(|c: char| !c.is_ascii_digit())
            .any(|n| n.parse::<usize>() == Ok(omitted)),
        "{notice}"
    );
}

/// Return diagnostic lines that carry no named example.
fn other_lines(notice: &str) -> BTreeSet<&str> {
    notice
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains("raw/"))
        .collect()
}

/// A successful lexical miss can still leave part of the selected original unsearched.
#[test]
fn lexical_misses_report_the_unindexed_suffix() {
    let mut fixture = Fixture::empty();
    home::initialize(fixture.directory.path(), &["raw/excluded.jsonl"]);
    fixture.id = home::LIBRARY.into();
    let file = "raw/events.jsonl";
    let word = "cobaltlantern";
    let last = format!("{{\"item\":\"{word}\"}}\n");
    let mut body = "{}\n".repeat(11000);
    body.push_str(&" ".repeat(34_460 - body.len() - last.len()));
    body.push_str(&last);
    for path in [file, "raw/excluded.jsonl"] {
        fs::write(fixture.root.join(path), &body).unwrap();
    }
    fixture.index(&fixture.root);
    let check_miss = |search: &Value| {
        assert!(paths(search, &fixture.id).is_empty());
        let coverage = &search["groups"][0]["coverage"];
        assert_eq!(coverage["pending_extraction"], "1");
        assert!(coverage["stopped_reason"].is_null());
    };
    let mut notices = Vec::new();
    for flags in [&["--canonical", "--json"][..], &["--json"], &[]] {
        let out = fixture
            .command()
            .arg("--root")
            .arg(&fixture.root)
            .args(["search", word, "--mode", "literal"])
            .args(flags)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        match flags {
            [] => assert!(out.stdout.trim_ascii().is_empty()),
            ["--json"] => assert_eq!(
                serde_json::from_slice::<Value>(&out.stdout).unwrap(),
                json!([])
            ),
            _ => check_miss(&serde_json::from_slice(&out.stdout).unwrap()),
        }
        notices.push(String::from_utf8(out.stderr).unwrap());
    }
    for legacy in [false, true] {
        let mut session = Mcp::start(&fixture, legacy);
        let reply = if legacy {
            session.tool("search", json!({"query":word,"mode":"bm25","limit":5}))
        } else {
            session.tool(
                "query",
                query(&fixture.id, &[word], &["bm25", "literal"], &[], false),
            )
        };
        let items = reply["result"]["content"].as_array().unwrap();
        if legacy {
            assert_eq!(reply["result"]["isError"], false);
            assert_eq!(
                serde_json::from_str::<Value>(items[0]["text"].as_str().unwrap()).unwrap(),
                json!([])
            );
        } else {
            check_miss(&Mcp::canonical_result(&reply)["search"]);
        }
        session.finish();
        if let [_, item] = &items[..] {
            assert_eq!(item["type"], "text");
            notices.push(item["text"].as_str().unwrap().to_owned());
        } else {
            assert_eq!(items.len(), 1);
            notices.push(String::new());
        }
    }
    assert!(
        notices.iter().all(|s| !s.is_empty()),
        "missing coverage on CLI or MCP miss: {notices:?}"
    );
    for notice in notices {
        check_omission(&notice, file, 18_076);
        assert!(notice.contains(&fixture.id), "{notice}");
        assert!(!notice.contains("excluded") && !notice.contains(word));
        assert!(!notice.contains(fixture.root.to_str().unwrap()));
    }
}

/// Exercise zero and multi-part prefixes through the Storage marker owner.
#[test]
fn omitted_bytes_use_the_entire_direct_representation() {
    let body = "ordinary line\n".repeat(90_000);
    let notices = [0, 1_100_000].map(|limit| {
        let f = Fixture::with_limit("ndjson", limit, false, &[]);
        fs::write(f.root.join("raw/log.ndjson"), &body).unwrap();
        fs::write(f.root.join("raw/complete.txt"), "ordinary line").unwrap();
        fs::write(f.root.join("raw/opaque.ndjson"), b"%PDF-1.7\n\0").unwrap();
        f.index(&f.root);
        (f.lexical_notice(&[]), body.len() - limit)
    });
    for (notice, gap) in notices {
        check_omission(&notice, "raw/log.ndjson", gap);
        assert!(
            !notice.contains("complete.txt") && !notice.contains("opaque.ndjson"),
            "{notice}"
        );
    }
}

/// Current exposure bounds both named examples and any indication of additional examples.
#[test]
fn exposure_limits_lexical_notices() {
    let names: Vec<_> = (0..5).map(|i| format!("raw/event{i}.jsonl")).collect();
    let observe = |sensitive, excluded: &[String]| {
        let f = Fixture::with_limit("jsonl", 16_384, sensitive, excluded);
        for name in &names {
            fs::write(f.root.join(name), "{}\n".repeat(6000)).unwrap();
        }
        f.index(&f.root);
        let notice = f.lexical_notice(&[]);
        let mut session = Mcp::start(&f, false);
        let reply = session.tool(
            "query",
            query(&f.id, &["absentword"], &["bm25"], &[], false),
        );
        assert!(paths(&Mcp::canonical_result(&reply)["search"], &f.id).is_empty());
        session.finish();
        (notice, reply["result"]["content"].as_array().unwrap().len())
    };
    let open = observe(false, &[]);
    let sensitive = observe(true, &[]);
    let excluded = observe(false, &names);
    assert!(open.0.contains("raw/"));
    assert_eq!(open.1, 2);
    assert_eq!(sensitive, (String::new(), 1));
    assert_eq!(excluded, (String::new(), 1));
}

/// Only examples admitted by the request can be named or trigger overflow.
#[test]
fn required_tags_filter_unindexed_examples_before_the_limit() {
    let f = Fixture::empty();
    home::initialize(f.directory.path(), &[]);
    let source = f.directory.path().join("selected.jsonl");
    let body = "public entry\n".repeat(1500);
    fs::write(&source, &body).unwrap();
    let add = f
        .command()
        .arg("--root")
        .arg(&f.root)
        .args(["add", "--tag", "Selected"])
        .arg(source)
        .output()
        .unwrap();
    assert!(
        add.status.success(),
        "{}",
        String::from_utf8_lossy(&add.stderr)
    );
    f.index(&f.root);
    let before = f.lexical_notice(&["--tag", "Selected"]);
    for i in 0..5 {
        fs::write(f.root.join(format!("raw/other{i}.jsonl")), &body).unwrap();
    }
    f.index(&f.root);
    let selected = f.lexical_notice(&["--tag", "Selected"]);
    assert!(f.lexical_notice(&["--tag", "Missing"]).is_empty());
    assert!(selected.contains("raw/selected.jsonl"), "{selected}");
    assert_eq!(selected, before);
}

/// Shared names stay qualified, and neither example count nor escaping can overflow the diagnostic.
#[test]
fn recursive_notices_bound_complete_escaped_examples() {
    let f = Fixture::empty();
    let child = f.root.join("nested");
    let mut ids = Vec::new();
    let relative = "raw/shared.jsonl";
    let body = "privatepayload\n".repeat(1200);
    for root in [&f.root, &child] {
        ids.push(
            KnowledgeBase::init(root, "Sample")
                .unwrap()
                .config
                .library_id
                .unwrap(),
        );
        fs::write(root.join(relative), &body).unwrap();
    }
    f.index(&child);
    f.index(&f.root);
    let both = f.lexical_notice(&["--recursive"]);
    for i in 0..3 {
        fs::write(f.root.join(format!("raw/extra{i}.jsonl")), &body).unwrap();
    }
    f.index(&f.root);
    let short = f.lexical_notice(&["--recursive"]);

    // Four individually valid paths exceed the byte budget after JSON escaping.
    let long = Fixture::empty();
    KnowledgeBase::init(&long.root, "Sample").unwrap();
    let dir = format!("raw/{}", format!("{}/", "\"".repeat(155)).repeat(4));
    fs::create_dir_all(long.root.join(&dir)).unwrap();
    let mut names = Vec::new();
    for i in 0..4 {
        let name = format!("{dir}item{i}.jsonl");
        fs::write(long.root.join(&name), &body).unwrap();
        names.push(serde_json::to_string(&name).unwrap());
    }
    long.index(&long.root);
    let escaped = long.lexical_notice(&[]);
    for id in ids {
        assert_eq!(
            both.lines()
                .filter(|line| line.contains(&id) && line.contains(relative))
                .count(),
            1,
            "{both}"
        );
    }
    assert_eq!(short.matches(".jsonl").count(), 4, "{short}");
    let normal = other_lines(&both);
    let shown = names
        .iter()
        .filter(|name| escaped.contains(name.as_str()))
        .count();
    assert!((1..4).contains(&shown));
    assert_eq!(escaped.matches("raw/").count(), shown);
    for notice in [&short, &escaped] {
        assert!(notice.len() <= 4096);
        let lines = other_lines(notice);
        let extra = lines.difference(&normal).collect::<Vec<_>>();
        assert_eq!(extra.len(), 1, "{notice}");
        assert!(!extra[0].contains(|c: char| c.is_ascii_digit()), "{notice}");
        assert!(!notice.contains("privatepayload") && !notice.contains("absentword"));
    }
}

/// Approve one exact summary on a private terminal and return the registration receipt.
fn register_summary(fixture: &Fixture, title: &str, content: &str) -> Value {
    // Leave both protocol pipes intact and answer only this synthetic terminal's fresh challenge.
    const TERMINAL: &str = r#"
import errno, fcntl, os, pty, re, select, subprocess, sys, termios, time
master, slave = pty.openpty()
def attach():
    """Give only this server a private controlling terminal."""
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

server = None
try:
    server = subprocess.Popen(sys.argv[3:], preexec_fn=attach)
    display = b""
    deadline = time.monotonic() + 45
    while not (answer := re.search(rb"Type (yes \w+) to register", display)):
        if not select.select([master], [], [], max(0, deadline - time.monotonic()))[0]:
            raise TimeoutError("missing terminal prompt")
        part = os.read(master, 4096)
        if not part or len(display) > 65536:
            raise RuntimeError("incomplete terminal prompt")
        display += part
    if not all(value.encode() in display for value in sys.argv[1:3]):
        raise RuntimeError("unexpected registration intent")
    os.write(master, answer[1] + b"\n")
    # Keep both protocol pipes separate. Drain terminal echo through exit without waiting
    # for EOF, which cannot arrive while the driver owns the slave.
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("registration server did not exit")
        status = server.poll()
        timeout = min(remaining, 0.05) if status is None else 0
        if select.select([master], [], [], timeout)[0]:
            try:
                data = os.read(master, 4096)
            except OSError as error:
                if error.errno != errno.EIO:
                    raise
                data = b""
            if not data:
                sys.exit(server.wait(timeout=max(0, deadline - time.monotonic())))
        elif status is not None:
            sys.exit(status)
finally:
    os.close(slave)
    os.close(master)
    if server is not None and server.poll() is None:
        server.kill()
        server.wait(timeout=5)
"#;
    let mut command = Command::new("python3");
    fixture.environment(&mut command);
    command
        .args([
            "-c",
            TERMINAL,
            title,
            content,
            env!("CARGO_BIN_EXE_omni"),
            "--root",
        ])
        .arg(&fixture.root)
        .args(["serve", "--stdio"]);
    let mut session = Mcp::connect(command, false);
    let reply = session.tool(
        "knowledge_source-register",
        json!({"libraryId":fixture.id, "title":title, "content":content}),
    );
    session.finish();
    assert_eq!(reply["result"]["isError"], false, "{reply}");
    reply["result"]["structuredContent"].clone()
}

/// The title approved on the controlling terminal belongs to the registered source annotation.
#[test]
fn registered_summary_keeps_the_approved_title() {
    let fixture = Fixture::new();
    let title = "Approved heading";
    let content = "A separate summary body.";
    let receipt = register_summary(&fixture, title, content);
    let id = receipt["sourceId"].as_str().unwrap();
    let (pointer, annotation) = canonical::pointer(&fixture.root);
    assert_eq!(pointer, fixture.root.join(format!("sources/{id}.md")));
    assert_eq!(annotation["title"], title);
}

impl knowledge_local::LocalReadPolicy for home::Policy {
    /// Inspect the notebook's stored identities independently of its corpus selection.
    fn decide(&self) -> knowledge_local::ReadDecision {
        knowledge_local::ReadDecision::Admit(knowledge_local::CurrentAdmission {
            library_id: home::LIBRARY.into(),
            mount_id: None,
            revision: 0,
            locality: knowledge_local::LocalityPremise::OrdinaryLocal,
            outside_scope: vec![],
        })
    }
}

/// A direct capture tracks just the approved original through a later filtered index.
#[test]
fn excluded_capture_keeps_its_identity_without_expanding_search() {
    let mut fixture = Fixture::empty();
    home::initialize(fixture.directory.path(), &["raw"]);
    fixture.id = home::LIBRARY.into();
    let root = &fixture.root;
    let token = "capturewitness";
    fs::write(root.join("raw/sibling.md"), token).unwrap();
    fs::create_dir(root.join("pages")).unwrap();
    fs::write(root.join("pages/visible.md"), token).unwrap();

    let receipt = register_summary(&fixture, "Approved heading", token);
    let id = receipt["sourceId"].as_str().unwrap();
    let path = receipt["path"].as_str().unwrap();
    assert!(path.starts_with("raw/"));
    assert_eq!(fs::read_to_string(root.join(path)).unwrap(), token);
    assert_eq!(
        canonical::pointer(root).0,
        root.join(format!("sources/{id}.md"))
    );

    fixture.index(root);
    home::with_preflight(|preflight| {
        let store =
            knowledge_storage::Store::open(root, home::LIBRARY, "observer", home::Policy).unwrap();
        let mount =
            knowledge_local::LocalMount::open(root, home::LIBRARY, None, home::Policy).unwrap();
        let state = store.snapshot(&mount, preflight).unwrap();
        let capture = state
            .records
            .iter()
            .find(|row| row.source_id == id)
            .expect("filtered index lost the approved identity");
        assert_eq!(capture.paths, [path]);
        assert_eq!(
            capture.availability,
            knowledge_core::backend::Availability::Available
        );
        assert!(
            !state
                .records
                .iter()
                .any(|row| row.paths.iter().any(|name| name == "raw/sibling.md")),
            "unapproved sibling was tracked"
        );
    });

    let result = fixture.search(&[token, "--mode", "literal"]);
    assert_eq!(
        paths(&result, &fixture.id),
        BTreeSet::from(["pages/visible.md".into()])
    );
}

/// Canonical stdio discovers actual selected IDs, preserves its catalog and refuses write widening.
#[test]
fn canonical_mcp_catalog_selection_and_readonly_are_real() {
    let fixture = Fixture::new();
    let foreign = fixture.directory.path().join("foreign-library");
    fixture.initialize(&foreign);
    fs::write(
        foreign.join("pages/foreign-secret.md"),
        "syntheticforeignsecret\n",
    )
    .unwrap();
    let foreign_id = KnowledgeBase::open(&foreign)
        .unwrap()
        .config
        .library_id
        .unwrap();
    let mut session = Mcp::start(&fixture, false);
    let catalog = session.request("tools/list", json!({}));
    let actual = catalog["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect::<BTreeSet<_>>();
    let wanted = knowledge_daemon::mcp_tool_names()
        .chain([
            "knowledge_retrieval",
            "knowledge_notebook-list",
            "knowledge_notebook-read",
            "knowledge_rules",
            "knowledge_proposal-draft",
            "catalog_skill-list",
            "catalog_skill-content-read",
            "knowledge_source-register",
        ])
        .map(str::to_owned)
        .collect::<BTreeSet<_>>();
    assert_eq!(actual, wanted);
    assert_eq!(
        catalog["result"]["tools"].as_array().unwrap().len(),
        actual.len()
    );
    assert!(!actual.contains("exposure_set"));
    assert!(!actual.contains("library_open"));
    assert!(!actual.contains("confirm_merge"));

    let instructions = session.instructions.as_deref().unwrap();
    assert!(instructions.len() <= 1536);
    assert!(instructions.contains("ENG-CAPTURE-1204"));
    assert!(instructions.contains("applies_to"));
    assert!(instructions.contains("catalog_skill-content-read"));
    let tool = |name: &str| {
        catalog["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["name"] == name)
            .unwrap()
    };
    let draft = tool("knowledge_proposal-draft")["description"]
        .as_str()
        .unwrap();
    assert!(draft.contains("omni propose"), "{draft}");
    assert!(
        draft.contains("unavailable") || draft.contains("cannot"),
        "{draft}"
    );
    for (name, fields) in [
        ("knowledge_retrieval", &["query"][..]),
        ("knowledge_notebook-list", &["library_id"]),
        ("knowledge_notebook-read", &["library_id", "page_id"]),
        (
            "knowledge_rules",
            &["library_id", "paths", "role", "type", "phase"],
        ),
    ] {
        let schema = &tool(name)["inputSchema"];
        for field in fields {
            assert!(
                schema["properties"].get(*field).is_some(),
                "{name}: {field}"
            );
            assert!(
                schema["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(field)),
                "{name}: {field}"
            );
        }
    }
    for (name, args) in [
        (
            "knowledge_retrieval",
            query(&fixture.id, &["facealpha"], &["literal"], &[], false),
        ),
        ("knowledge_notebook-list", json!({"library_id":fixture.id})),
        (
            "knowledge_notebook-read",
            json!({"library_id":fixture.id,"page_id":"face-alpha"}),
        ),
        ("knowledge_rules", scoped_rules(&fixture.id)),
        ("knowledge_proposal-draft", json!({})),
    ] {
        let unavailable = session.canonical(name, args);
        assert_eq!(unavailable["error"]["code"], "unsupported", "{name}");
    }
    // Independently pinned digests for the reviewed bundled KM Skill (not derived from include_bytes!).
    const EXPECTED_KM_SKILL_DIGEST: &str =
        "sha256:9934d9ad31b36ce906683703e9bf8a85026887d78bb8ebd63464b55b2fb4fc67";
    const EXPECTED_KM_SKILL_SHA256: &str =
        "74bfeff635c1dffcf0c0952839a2379fdd62d61976526730c5bffeff093ec385";
    let skill_list = session.tool("catalog_skill-list", json!({}));
    assert_eq!(skill_list["result"]["isError"], false, "{skill_list}");
    let skills = skill_list["result"]["structuredContent"]["skills"]
        .as_array()
        .unwrap();
    let km = skills
        .iter()
        .find(|entry| entry["skillId"] == "km")
        .unwrap();
    assert_eq!(km["digestFormat"], "openkit-tree-v1");
    assert_eq!(km["digest"].as_str().unwrap(), EXPECTED_KM_SKILL_DIGEST);
    let km_read = session.tool(
        "catalog_skill-content-read",
        json!({"skillId": "km", "digest": EXPECTED_KM_SKILL_DIGEST, "path": "SKILL.md"}),
    );
    assert_eq!(km_read["result"]["isError"], false, "{km_read}");
    let km_bytes = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        km_read["result"]["structuredContent"]["contentBase64"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert!(km_bytes.len() <= 6 * 1024);
    assert_eq!(
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&km_bytes)),
        EXPECTED_KM_SKILL_SHA256
    );
    let km_text = std::str::from_utf8(&km_bytes).unwrap();
    for heading in [
        "## When To Use",
        "## Read Rules",
        "## Write Path",
        "## Capture Of Discussion Records",
        "## Memory Bridge",
        "## Maintenance",
    ] {
        assert!(km_text.contains(heading), "{heading}");
    }
    let wrong_digest = session.tool(
        "catalog_skill-content-read",
        json!({
            "skillId": "km",
            "digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            "path": "SKILL.md"
        }),
    );
    assert_eq!(wrong_digest["result"]["isError"], true);
    assert_eq!(
        wrong_digest["result"]["structuredContent"]["result"]["error"]["code"],
        "not_found"
    );

    // An ungoverned OKF 0.2 library with a >64 KiB JSON manifest (65,537 bytes, within the 1 MiB
    // native control-frame limit) still discovers and reads its opted-in BWM Skill.
    let bwm_fixture = Fixture::new();
    let bwm_root = &bwm_fixture.root;
    fs::create_dir_all(bwm_root.join("schema")).unwrap();
    fs::write(
        bwm_root.join("schema/scope-schema.yaml"),
        "schema_version: openkit-scope-knowledge-schema-v1\n\
status: active\n\
allowed_types: [Entity, Rule, Claim, Effect, Objective]\n\
allowed_statuses: [draft, active, archived, superseded, invalid, deleted]\n\
allowed_review_states: [unreviewed, user-authored, delegated, accepted, rejected, deferred, needs-review]\n\
allowed_sensitivities: [public, normal, internal, confidential]\n\
allowed_freshness: [evergreen, time-bound, stale, expired, unknown, current]\n",
    )
    .unwrap();
    fs::create_dir_all(bwm_root.join("skills/bwm")).unwrap();
    fs::write(bwm_root.join("skills/bwm/SKILL.md"), "# BWM Skill\n").unwrap();
    let marker_path = bwm_root.join("omni-knowledge.json");
    let mut padded = fs::read_to_string(&marker_path).unwrap();
    assert!(padded.len() < 65_537);
    padded.push_str(&" ".repeat(65_537 - padded.len()));
    assert_eq!(padded.len(), 65_537);
    fs::write(&marker_path, &padded).unwrap();
    let mut bwm_session = Mcp::start(&bwm_fixture, false);
    let bwm_list = bwm_session.tool("catalog_skill-list", json!({}));
    assert_eq!(bwm_list["result"]["isError"], false, "{bwm_list}");
    let bwm_skills = bwm_list["result"]["structuredContent"]["skills"]
        .as_array()
        .unwrap();
    let bwm_entry = bwm_skills
        .iter()
        .find(|entry| entry["skillId"] == "bwm")
        .expect("bwm skill must stay visible on a 65,537-byte ungoverned 0.2 manifest");
    let bwm_read = bwm_session.tool(
        "catalog_skill-content-read",
        json!({
            "skillId": "bwm",
            "digest": bwm_entry["digest"].as_str().unwrap(),
            "path": "SKILL.md"
        }),
    );
    assert_eq!(bwm_read["result"]["isError"], false, "{bwm_read}");
    let bwm_bytes = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        bwm_read["result"]["structuredContent"]["contentBase64"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bwm_bytes, b"# BWM Skill\n");
    drop(bwm_session);
    let libraries = session.canonical("library_list", json!({}));
    let selected = libraries["libraries"].as_array().unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["library_id"], fixture.id);
    assert_eq!(selected[0]["exposure"]["mode"], "read_only");
    let result = session.canonical(
        "query",
        query(
            &fixture.id,
            &["facealpha"],
            &["bm25"],
            &["AlphaTag", "Both"],
            false,
        ),
    );
    assert_eq!(
        paths(&result["search"], &fixture.id),
        expected(&["pages/face-alpha.md"])
    );
    let refused = session.canonical(
        "query",
        query(
            &foreign_id,
            &["syntheticforeignsecret"],
            &["bm25"],
            &[],
            false,
        ),
    );
    assert_eq!(refused["error"]["code"], "not_exposed");
    assert!(!refused.to_string().contains("syntheticforeignsecret"));
    let mut override_query = query(
        &fixture.id,
        &["syntheticforeignsecret"],
        &["bm25"],
        &[],
        false,
    );
    override_query
        .as_object_mut()
        .unwrap()
        .insert("root".into(), json!(foreign));
    let refused = session.tool("query", override_query);
    assert!(refused.get("error").is_some() || refused["result"]["isError"] == true);
    assert!(!refused.to_string().contains("foreign-secret.md"));
    let write = session.canonical("refresh", json!({"library_id":fixture.id,"mount_ids":[],"verification":"full_hash","embeddings":false,
        "budget":{"max_files":1000,"max_bytes":"67108864","max_millis":60000,"max_memory_bytes":"536870912"},"operation_id":"unapproved-mcp-refresh"}));
    assert_eq!(write["error"]["code"], "read_only");
    let owner = session.tool(
        "exposure_set",
        json!({"library_id":fixture.id,"mode":"read_write"}),
    );
    assert!(owner.get("error").is_some());
    session.finish();
}

/// Request a pointer to guidance for a new descendant, without a content budget.
fn scoped_rules(library: &str) -> Value {
    json!({"library_id":library,"paths":["src/a/new.rs"],"role":"builder","type":"repair","phase":"derive","budget_bytes":0})
}

/// Direct stdio follows an accepted 0.3 pointer across publication but not a revoked path.
/// The Linux curator fixture performs the actual CLI bind and human publication outside MCP.
#[cfg(target_os = "linux")]
#[test]
fn direct_stdio_reads_the_cited_revision_under_current_access() {
    const CASE: &str = "direct_stdio_reads_the_cited_revision_under_current_access";
    let Some(root) = std::env::var_os("OMNI_RULES_HOME") else {
        let directory = tempfile::tempdir().unwrap();
        home::initialize(directory.path(), &[]);
        let result = Command::new("python3")
            .args([
                "-B",
                "tests/product_acceptance/governed_rules.py",
                "--direct",
                env!("CARGO_BIN_EXE_omni"),
            ])
            .arg(directory.path())
            .arg(std::env::current_exe().unwrap())
            .arg(CASE)
            .status()
            .unwrap();
        assert!(result.success(), "direct rules journey: {result}");
        return;
    };
    let root = PathBuf::from(root);
    let initial = std::env::var("OMNI_RULES_INITIAL").unwrap();
    let current = std::env::var("OMNI_RULES_CURRENT").unwrap();
    let id = home::LIBRARY;
    let page = "rules/calibration";
    let mut command = Command::new(env!("CARGO_BIN_EXE_omni"));
    command.arg("--root").arg(&root).args(["serve", "--stdio"]);
    let mut session = Mcp::connect(command, false);
    let pin = json!({"library_id":id,"page_id":page,"revision":initial});
    let view = session.notebook("knowledge_rules", scoped_rules(id));
    assert_eq!(view["notebook_revision"], current);
    if std::env::var("OMNI_RULES_DENIED").unwrap() == "1" {
        assert_eq!(view["items"], json!([]));
        assert_eq!(view["complete"], true);
        let denied = session.canonical("knowledge_notebook-read", pin);
        assert_eq!(denied["error"]["code"], "not_exposed");
        assert!(!denied.to_string().contains("reference weight"));
        session.finish();
        return;
    }
    let original = include_str!("fixtures/okf-shared/pages/rules/calibration.md")
        .replace("\"task:calibrate\"", "\"task:calibrate\", \"path:src/a\"");
    let installed = fs::read_to_string(root.join("pages/rules/calibration.md")).unwrap();
    assert_eq!(installed.contains("each revised batch"), current != initial);
    let digest = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(installed.as_bytes()));
    assert_eq!(
        view,
        json!({"library_id":id,"notebook_revision":current,"complete":false,
        "items":[{"page_id":page,"kind":"rule","matched":["path:src/a"],"content_digest":digest}]})
    );
    let cli = Command::new(env!("CARGO_BIN_EXE_omni"))
        .arg("--root")
        .arg(&root)
        .args([
            "--json",
            "rules",
            "view",
            "--path",
            "src/a/new.rs",
            "--role",
            "builder",
            "--type",
            "repair",
            "--phase",
            "derive",
            "--budget-bytes",
            "0",
        ])
        .output()
        .unwrap();
    assert!(
        cli.status.success(),
        "{}",
        String::from_utf8_lossy(&cli.stderr)
    );
    assert_eq!(serde_json::from_slice::<Value>(&cli.stdout).unwrap(), view);
    let listing = session.notebook("knowledge_notebook-list", json!({"library_id":id}));
    assert_eq!(listing["notebook_revision"], current);
    assert!(
        listing["pages"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["page_id"] == page)
    );
    assert!(!listing.to_string().contains("restricted"));
    let read = session.notebook(
        "knowledge_notebook-read",
        json!({"library_id":id,"page_id":page}),
    );
    assert_eq!(read["notebook_revision"], current);
    assert_eq!(read["content"], installed);
    let pinned = session.notebook("knowledge_notebook-read", pin);
    assert_eq!(pinned["notebook_revision"], initial);
    assert_eq!(pinned["page_id"], page);
    assert_eq!(pinned["content"], original);
    assert_eq!(
        pinned["content_digest"],
        hex::encode(<sha2::Sha256 as sha2::Digest>::digest(original.as_bytes()))
    );
    let retrieval = query(id, &["before each"], &["literal"], &[], false);
    for flag in ["include_sources", "include_inactive"] {
        let mut forbidden = retrieval.clone();
        forbidden["query"][flag] = json!(true);
        let refusal = session.canonical("knowledge_retrieval", forbidden);
        assert_eq!(refusal["type"], "error", "{flag}");
        assert!(!refusal.to_string().contains("syntheticrawonly"));
    }
    let search = session.canonical("knowledge_retrieval", retrieval);
    assert_eq!(
        paths(&search["search"], id),
        expected(&["pages/rules/calibration.md"])
    );
    assert!(!search.to_string().contains("syntheticrawonly"));
    let foreign = session.canonical(
        "knowledge_rules",
        scoped_rules("018fd2fb-90e5-7000-8000-000000000002"),
    );
    assert_eq!(foreign["error"]["code"], "not_exposed");
    let draft = session.canonical(
        "knowledge_proposal-draft",
        json!({"library_id":id,"approve":true}),
    );
    assert_eq!(draft["error"]["code"], "unsupported");
    assert!(
        draft["error"]["message"]
            .as_str()
            .unwrap()
            .contains("omni propose")
    );
    let over = session.canonical(
        "knowledge_notebook-read",
        json!({"library_id":id,"page_id":"large"}),
    );
    assert_eq!(over["error"]["code"], "budget_exhausted");
    assert_eq!(session.notebook("knowledge_rules", scoped_rules(id)), view);
    session.finish();
}

/// One actual recursive stdio selection queries parent/child corpora as independent labelled groups.
#[test]
fn canonical_mcp_recursive_selection_preserves_independent_library_groups() {
    let fixture = Fixture::new();
    let child = fixture.root.join("nested");
    fixture.initialize(&child);
    fs::write(
        child.join("pages/face-child.md"),
        "---\ntags: [AlphaTag, Both]\n---\nfacechild\n",
    )
    .unwrap();
    fixture.index(&child);
    let child_id = KnowledgeBase::open(&child)
        .unwrap()
        .config
        .library_id
        .unwrap();
    let foreign = fixture.directory.path().join("foreign-library");
    fixture.initialize(&foreign);
    fs::write(
        foreign.join("pages/foreign-secret.md"),
        "syntheticrecursiveforeignsecret\n",
    )
    .unwrap();
    let foreign_id = KnowledgeBase::open(&foreign)
        .unwrap()
        .config
        .library_id
        .unwrap();
    let mut session = Mcp::start_selected(&fixture, false, true);
    let libraries = session.canonical("library_list", json!({}));
    let selected = libraries["libraries"].as_array().unwrap();
    assert_eq!(selected.len(), 2);
    let selected_ids = selected
        .iter()
        .map(|library| {
            assert_eq!(library["exposure"]["mode"], "read_only");
            library["library_id"].as_str().unwrap().to_owned()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        selected_ids.iter().cloned().collect::<BTreeSet<_>>(),
        expected(&[&fixture.id, &child_id])
    );
    let child_status = session.canonical("library_status", json!({"library_id":child_id}));
    assert_eq!(child_status["type"], "status");
    assert_eq!(child_status["status"]["library"]["library_id"], child_id);
    let mut arguments = query(
        &fixture.id,
        &["facealpha", "facechild"],
        &["bm25"],
        &["AlphaTag", "Both"],
        false,
    );
    arguments["query"]["library_ids"] = json!(selected_ids);
    let result = session.canonical("query", arguments.clone());
    assert_eq!(result["type"], "search");
    assert_eq!(result["search"]["applied"], arguments["query"]);
    assert_eq!(result["search"]["groups"].as_array().unwrap().len(), 2);
    assert_eq!(
        paths(&result["search"], &fixture.id),
        expected(&["pages/face-alpha.md"])
    );
    assert_eq!(
        paths(&result["search"], &child_id),
        expected(&["pages/face-child.md"])
    );
    let refused = session.canonical(
        "query",
        query(
            &foreign_id,
            &["syntheticrecursiveforeignsecret"],
            &["bm25"],
            &[],
            false,
        ),
    );
    assert_eq!(refused["error"]["code"], "not_exposed");
    assert!(!refused.to_string().contains("foreign-secret.md"));
    session.finish();
}

/// Failed methods retain typed data and do not erase or poison a previous applied result.
#[test]
fn canonical_mcp_repeated_queries_preserve_keywords_errors_and_prior_results() {
    let fixture = Fixture::new();
    let mut session = Mcp::start(&fixture, false);
    let arguments = query(
        &fixture.id,
        &["facealpha", "facelower"],
        &["literal", "bm25"],
        &["alphatag", "Both"],
        false,
    );
    let first = session.canonical("query", arguments.clone());
    assert_eq!(first["type"], "search");
    assert_eq!(first["search"]["applied"], arguments["query"]);
    assert_eq!(
        paths(&first["search"], &fixture.id),
        expected(&["pages/face-alpha.md", "pages/face-lower.md"])
    );
    let keywords = first["search"]["groups"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|file| file["evidence"].as_array().unwrap())
        .filter_map(|evidence| evidence["keyword"].as_str())
        .collect::<BTreeSet<_>>();
    assert_eq!(keywords, BTreeSet::from(["facealpha", "facelower"]));
    for (methods, keywords, code, method) in [
        (
            vec!["literal", "regex"],
            vec!["["],
            "invalid_request",
            "regex",
        ),
        (
            vec!["bm25", "semantic"],
            vec!["facealpha"],
            "provider_unavailable",
            "semantic",
        ),
    ] {
        let refusal =
            session.canonical("query", query(&fixture.id, &keywords, &methods, &[], false));
        assert_eq!(refusal["type"], "error");
        assert_eq!(refusal["error"]["code"], code);
        assert_eq!(refusal["error"]["method"], method);
        let again = session.canonical("query", arguments.clone());
        assert_eq!(
            again, first,
            "failed query changed the previous applied result or selected generation"
        );
    }
    let sensitive = session.canonical(
        "query",
        query(
            &fixture.id,
            &["face-"],
            &["files"],
            &["alphatag", "Both"],
            true,
        ),
    );
    assert_eq!(
        paths(&sensitive["search"], &fixture.id),
        expected(&["pages/face-lower.md"])
    );
    let missing = session.canonical(
        "query",
        query(
            &fixture.id,
            &["face-"],
            &["files"],
            &["AlphaTag", "absent-tag"],
            false,
        ),
    );
    assert!(paths(&missing["search"], &fixture.id).is_empty());
    session.finish();

    let mut legacy = Mcp::start(&fixture, true);
    let catalog = legacy.request("tools/list", json!({}));
    assert_eq!(catalog["result"]["tools"].as_array().unwrap().len(), 7);
    let response = legacy.tool(
        "search",
        json!({"query":"facealpha","mode":"bm25","tags":["AlphaTag","Both"],"limit":5}),
    );
    assert_eq!(response["result"]["isError"], false);
    let hits: Value =
        serde_json::from_str(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["path"], "pages/face-alpha.md");
    legacy.finish();
}

/// An output consumer that can change a source after accepting only the first byte.
struct BoundaryWriter {
    mutate: Option<PathBuf>,
    bytes: Vec<u8>,
    writes: usize,
    flushes: usize,
    fail_flush: bool,
}
impl Write for BoundaryWriter {
    /// Observe the real active Claim and make the next controlled write require fresh validation.
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        assert_eq!(
            knowledge_core::admission::Account::current()
                .unwrap()
                .status()
                .unwrap()
                .queue
                .unsettled,
            1
        );
        self.writes += 1;
        if let Some(source) = &self.mutate {
            assert_eq!(
                self.writes, 1,
                "changed source reached another uncontrolled output write"
            );
            assert!(!bytes.is_empty());
            self.bytes.push(bytes[0]);
            fs::write(source, "changed by the actual first output consumer\n")?;
            Ok(1)
        } else {
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
    }
    /// Fail the real final consumer boundary after the encoded bytes have reached it.
    fn flush(&mut self) -> std::io::Result<()> {
        assert_eq!(
            knowledge_core::admission::Account::current()
                .unwrap()
                .status()
                .unwrap()
                .queue
                .unsettled,
            1
        );
        self.flushes += 1;
        assert!(
            self.mutate.is_none(),
            "changed source reached the output flush"
        );
        if self.fail_flush {
            Err(std::io::Error::other("synthetic output flush failure"))
        } else {
            Ok(())
        }
    }
}

/// Build requests only through the frozen public codec, preserving actual library selection.
fn direct_request(id: &str, request_id: &str, keyword: &str) -> omni_service::Request {
    direct_query(
        request_id,
        query(id, &[keyword], &["bm25"], &["AlphaTag"], false),
    )
}

/// Admit the exact requested filters through the public wire codec.
fn direct_query(request_id: &str, mut arguments: Value) -> omni_service::Request {
    arguments
        .as_object_mut()
        .unwrap()
        .insert("op".into(), json!("query"));
    omni_service::decode_request(
        &serde_json::to_vec(&json!({
            "wire_version":1,"request_id":request_id,"command":arguments
        }))
        .unwrap(),
    )
    .unwrap()
}

/// Deliver a real healthy query after a failed output consumer, without substituting its owner.
fn healthy_direct(host: &omni_knowledge::mcp_native::NativeQueryHost, id: &str, name: &str) {
    let request = direct_request(id, name, "facebeta");
    let mut bytes = Vec::new();
    host.with_query(&request, |reply| {
        assert!(!reply.is_error());
        reply.write_wire(&mut bytes)
    })
    .unwrap();
    let wire: omni_service::Response = serde_json::from_slice(&bytes).unwrap();
    let value = serde_json::to_value(wire).unwrap();
    assert_eq!(
        paths(&value["result"]["search"], id),
        expected(&["pages/face-beta.md"])
    );
    assert_eq!(
        knowledge_core::admission::Account::current()
            .unwrap()
            .status()
            .unwrap()
            .queue
            .unsettled,
        0
    );
}

/// Observe the ONE account's actual outstanding memory and generated-storage promises.
fn account_reservation() -> (u64, u64) {
    let reserved = knowledge_core::admission::Account::current()
        .unwrap()
        .status()
        .unwrap()
        .reserved;
    (reserved.memory_bytes, reserved.temporary_bytes)
}

/// Per-write source checks stop a changed winner, and either output failure collects its actual Claim.
#[test]
fn public_native_reply_rechecks_writes_and_collects_after_flush_failure() {
    const CHILD_ROOT: &str = "OMNI_QUERY_FACE_WRITER_ROOT";
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        use knowledge_core::admission::Account;
        use omni_knowledge::mcp_native::NativeQueryHost;
        assert!(Account::current().is_err());
        let root = PathBuf::from(root);
        let host = NativeQueryHost::open(vec![KnowledgeBase::open(&root).unwrap()], true).unwrap();
        assert_eq!(
            Account::current()
                .unwrap()
                .status()
                .unwrap()
                .queue
                .unsettled,
            0
        );
        let id = host.library_ids().pop().unwrap();
        let baseline = account_reservation();
        let mut arguments = query(id.as_str(), &["["], &["regex"], &[], false);
        arguments
            .as_object_mut()
            .unwrap()
            .insert("op".into(), json!("query"));
        let regex = omni_service::decode_request(
            &serde_json::to_vec(&json!({
                "wire_version":1,"request_id":"actual-regex-failure","command":arguments
            }))
            .unwrap(),
        )
        .unwrap();
        let mut bytes = Vec::new();
        host.with_query(&regex, |reply| {
            assert!(
                reply.is_error(),
                "invalid regex must reach the actual failed native run"
            );
            reply.write_wire(&mut bytes)
        })
        .unwrap();
        let response: omni_service::Response = serde_json::from_slice(&bytes).unwrap();
        let response = serde_json::to_value(response).unwrap();
        assert_eq!(response["result"]["type"], "error");
        assert_eq!(response["result"]["error"]["code"], "invalid_request");
        assert_eq!(response["result"]["error"]["method"], "regex");
        assert_eq!(
            Account::current()
                .unwrap()
                .status()
                .unwrap()
                .queue
                .unsettled,
            0
        );
        assert_eq!(
            account_reservation(),
            baseline,
            "failed regex retained actual native credit"
        );
        healthy_direct(&host, id.as_str(), "healthy-after-regex");
        assert_eq!(
            account_reservation(),
            baseline,
            "retry after regex retained actual native credit"
        );
        let source = root.join("pages/face-alpha.md");
        let original = fs::read(&source).unwrap();
        let request = direct_request(id.as_str(), "actual-writer-mutation", "facealpha");
        let mut writer = BoundaryWriter {
            mutate: Some(source.clone()),
            bytes: Vec::new(),
            writes: 0,
            flushes: 0,
            fail_flush: false,
        };
        let result = host.with_query(&request, |reply| {
            assert!(
                !reply.is_error(),
                "mutation fixture must first produce an actual native result"
            );
            reply.write_wire(&mut writer)
        });
        assert!(result.is_err(), "changed winner was delivered successfully");
        assert_eq!(writer.writes, 1);
        assert_eq!(
            writer.bytes.len(),
            1,
            "no subsequent bytes may pass the changed-source check"
        );
        assert_eq!(writer.flushes, 0);
        assert_eq!(
            Account::current()
                .unwrap()
                .status()
                .unwrap()
                .queue
                .unsettled,
            0,
            "with_query must collect its real owner before returning the write failure"
        );
        assert_eq!(
            account_reservation(),
            baseline,
            "mutation refusal retained actual native credit"
        );
        fs::write(&source, original).unwrap();
        // Restored bytes have a new native stat version. The unchanged beta source proves this
        // same host remains usable without manufacturing alpha's old version or a new Refresh.
        healthy_direct(&host, id.as_str(), "healthy-after-mutation");
        assert_eq!(
            account_reservation(),
            baseline,
            "retry after mutation retained actual native credit"
        );

        let request = direct_request(id.as_str(), "actual-flush-failure", "facebeta");
        let mut writer = BoundaryWriter {
            mutate: None,
            bytes: Vec::new(),
            writes: 0,
            flushes: 0,
            fail_flush: true,
        };
        let result = host.with_query(&request, |reply| {
            assert!(!reply.is_error());
            reply.write_wire(&mut writer)
        });
        assert!(
            result.is_err(),
            "failed output flush was reported as delivered"
        );
        assert!(writer.writes > 0);
        assert!(!writer.bytes.is_empty());
        assert_eq!(writer.flushes, 1);
        assert_eq!(
            Account::current()
                .unwrap()
                .status()
                .unwrap()
                .queue
                .unsettled,
            0,
            "flush failure must not strand the actual Claim"
        );
        assert_eq!(
            account_reservation(),
            baseline,
            "failed flush retained actual native credit"
        );
        healthy_direct(&host, id.as_str(), "healthy-after-flush");
        assert_eq!(
            account_reservation(),
            baseline,
            "retry after flush retained actual native credit"
        );
        // A source with no hit still owns its name until the notice is fully delivered.
        let miss = direct_query(
            "suffix",
            query(id.as_str(), &["absentword"], &["literal"], &[], false),
        );
        let mut writer = BoundaryWriter {
            mutate: Some(root.join("raw/events.jsonl")),
            bytes: Vec::new(),
            writes: 0,
            flushes: 0,
            fail_flush: false,
        };
        let result = host.with_query(&miss, |reply| {
            assert!(!reply.is_error());
            reply.write_mcp(&mut writer, &json!(1), false)
        });
        assert_eq!(writer.bytes.len(), 1);
        assert!(result.is_err(), "changed non-hit was delivered");
        assert_eq!(
            Account::current()
                .unwrap()
                .status()
                .unwrap()
                .queue
                .unsettled,
            0
        );
        assert_eq!(account_reservation(), baseline);

        // CLI diagnostics have a separate consumer after successful stdout delivery.
        let mut stderr = Vec::new();
        let result = host.with_query(&miss, |reply| {
            let mut stdout = Vec::new();
            reply.write_search(&mut stdout).unwrap();
            let search: omni_service::SearchResult = serde_json::from_slice(&stdout).unwrap();
            assert!(search.groups[0].files.is_empty());
            fs::write(root.join("raw/second.jsonl"), "changed after stdout\n").unwrap();
            reply.write_index_notice(&mut stderr)
        });
        assert!(result.is_err(), "notice no longer has a current source");
        assert!(stderr.is_empty(), "stale source reached stderr");
        assert_eq!(
            Account::current()
                .unwrap()
                .status()
                .unwrap()
                .queue
                .unsettled,
            0
        );
        assert_eq!(account_reservation(), baseline);
        return;
    }
    let fixture = Fixture::new();
    for path in ["raw/events.jsonl", "raw/second.jsonl"] {
        fs::write(fixture.root.join(path), "entry\n".repeat(3000)).unwrap();
    }
    fixture.index(&fixture.root);
    let mut command = Command::new(std::env::current_exe().unwrap());
    fixture.environment(&mut command);
    let output = command
        .args([
            "--exact",
            "public_native_reply_rechecks_writes_and_collects_after_flush_failure",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_ROOT, &fixture.root)
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&output.stdout).contains("running 1 test"));
    assert!(
        output.status.success(),
        "actual native writer child: {}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
