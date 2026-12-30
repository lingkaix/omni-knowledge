//! Chromium runs the shell page and drives it the way a person would.
//!
//! Replies are computed after the page posts. The harness reads rendered nodes,
//! not the script that delivered them.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("--init-neighbor") => {
            init_neighbor(Path::new(&args.next().expect("private fixture")));
            return;
        }
        Some("--publish-intervening") => {
            publish_intervening(Path::new(&args.next().expect("private fixture")));
            return;
        }
        Some("--init-packaged") => {
            init_packaged(Path::new(&args.next().expect("private fixture")));
            return;
        }
        Some("--init-fixture") => {
            let dir = PathBuf::from(args.next().expect("fixture path"));
            omni_knowledge::KnowledgeBase::init(&dir, "Bridge").expect("init");
            return;
        }
        Some("--accepted") => {
            show_accepted_revision();
            return;
        }
        Some("--history-denied") => {
            show_history_denied();
            return;
        }
        Some("--history-failed") => {
            show_history_failed();
            return;
        }
        Some("--edit") => {
            show_fixture_edit();
            return;
        }
        Some("--endings") => {
            show_line_endings();
            return;
        }
        Some("--page-meta") => {
            show_page_meta();
            return;
        }
        Some("--filters") => {
            show_filter_hits();
            return;
        }
        Some("--settings") => {
            show_lexical_refresh();
            return;
        }
        Some("--libraries") => {
            show_library_switch();
            return;
        }
        Some("--import") => {
            show_import();
            return;
        }
        _ => {}
    }
    let work = env::temp_dir().join(format!("omni-shell-harness-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    for name in ["cache", "history"] {
        let path = work.join(name);
        fs::create_dir_all(&path).expect("harness private dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    unsafe {
        env::set_var("OMNI_CACHE_DIR", work.join("cache"));
        env::set_var("OMNI_HISTORY_ROOT", work.join("history"));
    }
    let dir = work.join("library");
    fs::create_dir_all(&dir).expect("harness dir");
    omni_knowledge::KnowledgeBase::init(&dir, "Filters").expect("library");
    fs::write(dir.join("raw/hello.md"), "bridge raw hello\n").expect("raw");
    fs::write(dir.join("pages/home.md"), "GOVERNED-BODY-B\n").expect("home");
    note(&dir, "raw/yes.md", "alpha, beta", "positive needle\n");
    note(&dir, "raw/missing-tag.md", "alpha", "positive needle\n");
    note(&dir, "raw/missing-needle.md", "alpha, beta", "quiet line\n");
    note(
        &dir,
        "pages/change.md",
        "alpha, beta",
        "positive needle GOVERNED-SNIPPET-B\n",
    );
    let kb = omni_knowledge::KnowledgeBase::open(&dir).expect("open fixture");
    omni_knowledge::mcp_native::index_cli(&kb, &omni_knowledge::IndexOptions::default())
        .expect("publish native fixture corpus");
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/reader.js"),
    )
    .expect("reader.js");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("reader.css");

    let library = ui_bridge::open(&dir).expect("open");
    drive(&work, &library, false);
    let hidden = drive(&work, &library, true);
    if !hidden.reader.contains("Disconnected")
        || hidden.reader.contains("bridge raw hello")
        || hidden.hits.contains("raw/yes.md")
    {
        eprintln!("disconnected rendering still showed the replies\n{hidden:?}");
        std::process::exit(1);
    }
    println!("chromium harness showed the raw original");
    println!("chromium harness showed absent history");
    println!("chromium harness showed the positive filter hits");
    println!("chromium harness showed the ungoverned pages");
    println!("chromium harness showed the search hit");
    let _ = fs::remove_dir_all(&work);
    let accepted = Command::new(env::current_exe().expect("harness"))
        .arg("--accepted")
        .status()
        .expect("accepted revision harness");
    if !accepted.success() {
        std::process::exit(accepted.code().unwrap_or(1));
    }
    for mode in ["--history-denied", "--history-failed"] {
        let status = Command::new(env::current_exe().expect("harness"))
            .arg(mode)
            .status()
            .expect("history outcome harness");
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
    }
    let edit = Command::new(env::current_exe().expect("harness"))
        .arg("--edit")
        .status()
        .expect("fixture edit harness");
    if !edit.success() {
        std::process::exit(edit.code().unwrap_or(1));
    }
    let endings = Command::new(env::current_exe().expect("harness"))
        .arg("--endings")
        .status()
        .expect("line ending harness");
    if !endings.success() {
        std::process::exit(endings.code().unwrap_or(1));
    }
    let meta = Command::new(env::current_exe().expect("harness"))
        .arg("--page-meta")
        .status()
        .expect("page metadata harness");
    if !meta.success() {
        std::process::exit(meta.code().unwrap_or(1));
    }
    let filters = Command::new(env::current_exe().expect("harness"))
        .arg("--filters")
        .status()
        .expect("filter harness");
    if !filters.success() {
        std::process::exit(filters.code().unwrap_or(1));
    }
    let settings = Command::new(env::current_exe().expect("harness"))
        .arg("--settings")
        .status()
        .expect("settings harness");
    if !settings.success() {
        std::process::exit(settings.code().unwrap_or(1));
    }
    let libraries = Command::new(env::current_exe().expect("harness"))
        .arg("--libraries")
        .status()
        .expect("library switch harness");
    if !libraries.success() {
        std::process::exit(libraries.code().unwrap_or(1));
    }
    let import = Command::new(env::current_exe().expect("harness"))
        .arg("--import")
        .status()
        .expect("import harness");
    if !import.success() {
        std::process::exit(import.code().unwrap_or(1));
    }
}

#[derive(Debug)]
struct Shown {
    query: String,
    hits: String,
    refresh: String,
    tags: String,
    reader: String,
    buttons: Vec<String>,
    paths: Vec<String>,
    history: String,
    fact_pairs: BTreeMap<String, String>,
    layout: String,
    settings: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Open,
    Body,
    Hits,
    Cleared,
}

fn drive(dir: &Path, library: &ui_bridge::Library, disconnect: bool) -> Shown {
    let mut page = omni_shell_page::document();
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    page = page.replacen("<head>", stub, 1);
    let html = dir.join(if disconnect {
        "disconnected.html"
    } else {
        "page.html"
    });
    fs::write(&html, page).expect("html");

    let profile = dir.join(if disconnect { "profile-off" } else { "profile" });
    let _ = fs::remove_dir_all(&profile);
    fs::create_dir_all(&profile).expect("profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--window-size=1280,800",
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("node failed to start: {error}");
            std::process::exit(2);
        });
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let mut stage = Stage::Open;
    let mut opening = Some(OpenPath::new("raw/hello.md"));
    let deadline = Instant::now();
    loop {
        if deadline.elapsed() > Duration::from_secs(40) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("harness timed out before the reader finished\n{snap:?}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            if disconnect && post_op(&post) != "browse" {
                continue;
            }
            if let Some(reply) = reply_for(library, &post) {
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        if disconnect
            && seen >= snap.posts.len()
            && snap
                .posts
                .iter()
                .any(|post| post.contains("\"op\":\"read\""))
            && snap.shown.reader.contains("Disconnected")
            && !snap.shown.reader.contains("bridge raw hello")
            && !snap.shown.hits.contains("raw/yes.md")
        {
            break;
        }
        if let Some(open) = opening.as_mut() {
            match open.step(&mut input, &snap.shown.buttons) {
                OpenStep::Command => {
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Waiting => {
                    std::thread::sleep(Duration::from_millis(50));
                    writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Done => {
                    opening = None;
                    stage = Stage::Body;
                }
            }
        }
        match stage {
            Stage::Body
                if snap.shown.reader.contains("bridge raw hello")
                    && snap
                        .shown
                        .history
                        .contains("No accepted history is available for this path") =>
            {
                assert!(!snap.shown.reader.contains("GOVERNED-BODY-B"));
                assert!(!snap.shown.reader.contains("published"));
                assert!(
                    snap.shown
                        .reader
                        .contains("Source text. No publication review.")
                );
                assert!(snap.shown.reader.contains("ungoverned_source"));
                assert!(
                    !snap
                        .shown
                        .buttons
                        .iter()
                        .any(|button| matches!(button.as_str(), "Edit" | "Import file"))
                );
                writeln!(input, "{}", serde_json::json!({"search": {"text":"positive needle", "sources":true, "tags":"alpha, beta"}})).expect("search sources");
                snap = read_snap(&mut lines);
                stage = Stage::Hits;
            }
            Stage::Hits if form_hits(&snap.shown) => {
                assert_shown(&snap.shown);
                writeln!(input, "{}", serde_json::json!({"click":"Clear search"}))
                    .expect("clear search");
                snap = read_snap(&mut lines);
                stage = Stage::Cleared;
            }
            Stage::Cleared
                if snap.shown.hits.is_empty()
                    && snap.shown.query.is_empty()
                    && snap.shown.tags.is_empty() =>
            {
                break;
            }
            _ => {
                std::thread::sleep(Duration::from_millis(50));
                writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                snap = read_snap(&mut lines);
            }
        }
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
    snap.shown
}

fn assert_shown(shown: &Shown) {
    if !shown.reader.contains("Search pages")
        || shown.buttons.iter().any(|button| button == "Edit")
        || !form_hits(shown)
        || shown.reader.contains("GOVERNED-SNIPPET-B")
        || shown.reader.contains("GOVERNED-BODY-B")
        || shown.reader.contains("Import file")
        || shown.reader.contains("published")
    {
        eprintln!("rendered nodes did not show the reader\n{shown:?}");
        std::process::exit(1);
    }
}

#[derive(Debug)]
struct Snap {
    posts: Vec<String>,
    shown: Shown,
    draft: String,
}

fn read_snap(lines: &mut impl Iterator<Item = std::io::Result<String>>) -> Snap {
    let line = lines.next().transpose().expect("line").expect("snapshot");
    let value: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
    Snap {
        posts: posts_of(&line),
        shown: Shown {
            query: text_at(&value, "/nodes/query"),
            hits: text_at(&value, "/nodes/hits"),
            refresh: text_at(&value, "/nodes/refresh"),
            tags: text_at(&value, "/nodes/tags"),
            reader: text_at(&value, "/nodes/reader"),
            buttons: string_list_at(&value, "/nodes/buttons"),
            paths: string_list_at(&value, "/nodes/paths"),
            history: text_at(&value, "/nodes/history"),
            fact_pairs: fact_pairs_at(&value, "/nodes/factPairs"),
            layout: text_at(&value, "/nodes/layout"),
            settings: text_at(&value, "/nodes/settings"),
        },
        draft: text_at(&value, "/nodes/draft"),
    }
}

/// Read structured fact rows captured from the rendered definition list.
fn fact_pairs_at(value: &serde_json::Value, pointer: &str) -> BTreeMap<String, String> {
    value
        .pointer(pointer)
        .and_then(|item| item.as_object())
        .map(|pairs| {
            pairs
                .iter()
                .filter_map(|(name, value)| {
                    value.as_str().map(|value| (name.clone(), value.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One mediated folder-path opening. Each click is separated so the harness can answer browse posts.
struct OpenPath {
    parts: Vec<String>,
    index: usize,
    reset: bool,
}

enum OpenStep {
    Command,
    Waiting,
    Done,
}

impl OpenPath {
    fn new(path: &str) -> Self {
        Self {
            parts: path.split('/').map(str::to_owned).collect(),
            index: 0,
            reset: true,
        }
    }

    /// Click one listed row and leave the current page selected.
    fn sibling(name: &str) -> Self {
        Self {
            parts: vec![name.to_owned()],
            index: 0,
            reset: false,
        }
    }

    fn step(&mut self, input: &mut impl Write, buttons: &[String]) -> OpenStep {
        if self.reset {
            writeln!(input, "{}", serde_json::json!({"reset": true})).expect("reset");
            self.reset = false;
            return OpenStep::Command;
        }
        if self.index == self.parts.len() {
            return OpenStep::Done;
        }
        let part = &self.parts[self.index];
        // Match the row label exactly.
        // "Search pages" contains the folder name.
        if !buttons.iter().any(|button| button == part) {
            return OpenStep::Waiting;
        }
        writeln!(input, "{}", serde_json::json!({"click": part})).expect("open path part");
        self.index += 1;
        OpenStep::Command
    }
}

fn string_list_at(value: &serde_json::Value, pointer: &str) -> Vec<String> {
    value
        .pointer(pointer)
        .and_then(|item| item.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn text_at(value: &serde_json::Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_owned()
}

/// Answer reader traffic without granting writes from a page post.
fn reply_for(library: &ui_bridge::Library, post: &str) -> Option<String> {
    assert!(!matches!(post_op(post).as_str(), "saveText" | "import"));
    let reply = ui_settings::answer(library, post).or_else(|| ui_bridge::answer(library, post))?;
    Some(omni_shell_page::with_request_id(post, reply))
}

fn post_op(post: &str) -> String {
    serde_json::from_str::<serde_json::Value>(post)
        .ok()
        .and_then(|value| {
            value
                .get("op")
                .and_then(|op| op.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

fn form_hits(shown: &Shown) -> bool {
    shown.hits.contains("raw/yes.md")
        && shown.hits.contains("positive needle")
        && !shown.hits.contains("missing-tag")
        && !shown.hits.contains("missing-needle")
        && !shown.hits.contains("GOVERNED-BODY-B")
        && !shown.hits.contains("GOVERNED-SNIPPET-B")
        && !shown.hits.contains("published")
}

fn posts_of(line: &str) -> Vec<String> {
    let value: serde_json::Value = serde_json::from_str(line).unwrap_or(serde_json::Value::Null);
    value
        .get("posts")
        .and_then(|item| item.as_array())
        .map(|posts| {
            posts
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Count complete commit spellings captured from the rendered history rows.
fn commit_tokens(text: &str) -> usize {
    text.split_whitespace()
        .filter(|part| part.len() == 40 && part.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .count()
}

/// Publish body A, replace the working file with B, and require the page to show A.
fn prepare_accepted_fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
    let work = env::temp_dir().join(format!("omni-shell-accepted-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("accepted dir");
    for name in ["cache", "history", "home", "scratch"] {
        let path = work.join(name);
        fs::create_dir(&path).expect("private dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    let work = work.canonicalize().expect("canonical");
    unsafe {
        env::set_var("OMNI_CACHE_DIR", work.join("cache"));
        env::set_var("OMNI_HISTORY_ROOT", work.join("history"));
    }
    let dir = work.join("library");
    let kb = omni_knowledge::KnowledgeBase::init(&dir, "Accepted").expect("library");
    let library_id = kb.config.library_id.clone().expect("library id");
    let repo = work.join("history").join(&library_id);
    publish_accepted(&dir, &repo, &library_id);
    fs::write(dir.join("pages/home.md"), "WORKING-BODY-B\n").expect("working bytes");
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/reader.js"),
    )
    .expect("reader");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("css");
    (work, dir, repo)
}

fn show_accepted_revision() {
    let (work, dir, _) = prepare_accepted_fixture("positive");
    let library = ui_bridge::open(&dir).expect("open");
    let shown = render_click_controlled(
        &work,
        &library,
        "pages/home.md",
        1280,
        Some("ACCEPTED-BODY-A"),
        "pages/home.md",
        &mut || {},
    );
    let commit_shown = commit_tokens(&shown.history) != 0;
    if !shown.reader.contains("ACCEPTED-BODY-A")
        || shown.reader.contains("WORKING-BODY-B")
        || shown.reader.contains("published")
        || shown.reader.contains("Import file")
        || !shown.history.contains("Accepted history")
        || !shown.history.contains("pages/home.md")
        || !shown.history.contains('T')
        || !shown.history.contains('Z')
        || !commit_shown
        || shown.history.contains("Accepted fixture")
        || shown.history.contains("fixture@example.invalid")
    {
        eprintln!("accepted revision or history was not the rendered page\n{shown:?}");
        std::process::exit(1);
    }
    println!("chromium harness showed the accepted revision");
    println!("chromium harness showed the publishing commit without author strings");
    let _ = fs::remove_dir_all(&work);
}

/// A selected governed page reports current exclusion as the distinct denied screen result.
fn show_history_denied() {
    let (work, dir, _) = prepare_accepted_fixture("denied");
    let library = ui_bridge::open(&dir).expect("open");
    let denied_dir = dir.clone();
    let shown = render_click_controlled(
        &work,
        &library,
        "pages/home.md",
        1280,
        None,
        "Reading history is denied.",
        &mut || {
            let marker = denied_dir.join("omni-knowledge.json");
            let mut value: serde_json::Value =
                serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
            value["exposure"]["excluded_paths"] = serde_json::json!(["pages/home.md"]);
            fs::write(&marker, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        },
    );
    if shown.history.contains("Accepted fixture")
        || shown.history.contains("fixture@example.invalid")
    {
        eprintln!("denied history exposed identity strings\n{shown:?}");
        std::process::exit(1);
    }
    println!("chromium harness showed denied history");
    let _ = fs::remove_dir_all(&work);
}

/// A corrupt readable History repository reports the distinct failed screen result.
fn show_history_failed() {
    let (work, dir, repo) = prepare_accepted_fixture("failed");
    let library = ui_bridge::open(&dir).expect("open");
    let objects = repo.join("objects");
    let held = repo.join("objects-held");
    let shown = render_click_controlled(
        &work,
        &library,
        "pages/home.md",
        1280,
        None,
        "Reading history failed.",
        &mut || {
            fs::rename(&objects, &held).unwrap();
        },
    );
    fs::rename(&held, &objects).unwrap();
    if shown.history.contains("Accepted fixture")
        || shown.history.contains("fixture@example.invalid")
    {
        eprintln!("failed history exposed identity strings\n{shown:?}");
        std::process::exit(1);
    }
    println!("chromium harness showed failed history");
    let _ = fs::remove_dir_all(&work);
}

fn publish_accepted(home: &Path, repo: &Path, library_id: &str) {
    use knowledge_core::{
        admission::{Account, Configuration, Scheduling},
        backend::Budget,
        data::ContentDigest,
        jobs::{Key, Outcome, Priority, Submission},
    };
    use knowledge_history::{Change, Destination, History, Mode, OwnerContext, Request};
    use knowledge_storage::{Expected, Phase, Scope, Store, WriteContext, WritePolicy, okf};
    struct Policy(String);
    impl WritePolicy for Policy {
        fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
            Ok(WriteContext {
                library_id: self.0.clone(),
                revision: 0,
                text_root: "pages".into(),
                writable: true,
                raw_original_writes: false,
                outside_scope: Vec::new(),
            })
        }
    }
    let cache = std::fs::File::open(std::env::var_os("OMNI_CACHE_DIR").expect("cache")).unwrap();
    let account = Account::start(
        cache,
        Configuration {
            memory_bytes: Some(2048 * 1024 * 1024),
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
        name: "Accepted fixture".into(),
        email: "fixture@example.invalid".into(),
        agent: None,
        tool: None,
        session: None,
        mode: Mode::UnsignedExplicit,
    };
    let workspace = okf::workspace_id(library_id.parse().unwrap());
    let body = format!(
        "---\ntype: Decision\ntitle: Home\nschema_version: openkit-scope-knowledge-schema-v1\n\
         openkit_status: active\nreview_state: user-authored\nsensitivity: normal\nfreshness: current\n\
         created_at: 2024-01-01T00:00:00Z\nupdated_at: 2024-01-01T00:00:00Z\n\
         scope: {{kind: workspace, workspaceId: {workspace}}}\n\
         required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
         source_refs: []\n---\nACCEPTED-BODY-A\n"
    );
    let id = "accepted-baseline";
    let descriptor = ContentDigest::new(hex_sha(id.as_bytes())).unwrap();
    let key = Key {
        context: "accepted-harness",
        library: library_id,
        source: "pages/home.md",
        mount: None,
        version: &descriptor,
        recipe: &descriptor,
        processor: &descriptor,
    };
    let budget = Budget {
        max_files: 192,
        max_bytes: 8 * 1024 * 1024,
        max_millis: 120_000,
        max_memory_bytes: 96 * 1024 * 1024,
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
    let scope = Scope {
        claim: &claim,
        key,
        scratch_bytes: 16 * 1024 * 1024,
    };
    let history = History::init(repo, home, "pages", owner, scope.claim).unwrap();
    fs::set_permissions(repo, fs::Permissions::from_mode(0o700)).unwrap();
    let store = Store::open(home, library_id, "history", Policy(library_id.to_owned())).unwrap();
    let paths = ["pages/home.md", "pages/index.md", "pages/log.md"];
    let expected: Vec<_> = paths
        .into_iter()
        .map(|path| Expected {
            path: path.into(),
            version: store.observe(path, &scope).unwrap(),
        })
        .collect();
    let index = "---\nokf_version: \"0.2\"\n---\n# Fixture navigation\n";
    let log = "# Fixture update log\n";
    let result = store
        .apply(
            &history,
            &Request {
                operation_id: id.into(),
                base: None,
                destination: Destination::Accepted,
                changes: vec![
                    Change {
                        path: "pages/home.md".into(),
                        text: Some(body),
                    },
                    Change {
                        path: "pages/index.md".into(),
                        text: Some(index.into()),
                    },
                    Change {
                        path: "pages/log.md".into(),
                        text: Some(log.into()),
                    },
                ],
            },
            &expected,
            &scope,
        )
        .unwrap();
    assert_eq!(result.phase, Phase::SavedLocal);
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
}

/// Use the native picker fixture's bytes, never a path or bytes supplied by the page.
fn import_choice(library: &mut ui_bridge::Library, source: &Path, request: &str) -> String {
    let bytes = fs::read(source).expect("bind source bytes");
    let name = source
        .file_name()
        .and_then(|item| item.to_str())
        .expect("bind source name");
    let encoded = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let message = serde_json::json!({"op":"import","name":name,"bytes_hex":encoded}).to_string();
    ui_bridge::bind_import(library, &message).expect("bind import");
    let reply = ui_bridge::answer(library, &message).expect("import result");
    omni_shell_page::with_request_id(request, reply)
}

/// Import from the authored text-root folder, reopen `raw`, and preserve a collision.
fn show_import() {
    let work = env::temp_dir().join(format!("omni-shell-import-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("import dir");
    for name in ["cache", "history", "home", "scratch"] {
        let path = work.join(name);
        fs::create_dir(&path).expect("private dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    let work = work.canonicalize().expect("canonical");
    unsafe {
        env::set_var("OMNI_CACHE_DIR", work.join("cache"));
        env::set_var("OMNI_HISTORY_ROOT", work.join("history"));
    }
    let dir = work.join("library");
    let kb = omni_knowledge::KnowledgeBase::init(&dir, "Import").expect("library");
    let library_id = kb.config.library_id.clone().expect("library id");
    let repo = work.join("history").join(&library_id);
    let original = fixture_text(&library_id);
    let index = "---\nokf_version: \"0.2\"\n---\n# Fixture navigation\n";
    let log = "# Fixture update log\n";
    let account = edit_account();
    publish_changes(
        account,
        &dir,
        &repo,
        &library_id,
        "import-init",
        true,
        &[
            ("pages/one.md", original.as_str()),
            ("pages/index.md", index),
            ("pages/log.md", log),
        ],
    );
    let first_dir = work.join("first");
    let second_dir = work.join("second");
    fs::create_dir(&first_dir).expect("first source dir");
    fs::create_dir(&second_dir).expect("second source dir");
    let first_bytes = b"imported bytes\x00with binary\xff\n".to_vec();
    let replacement_bytes = b"replacement bytes must not win\n".to_vec();
    let first_source = first_dir.join("alpha-import.bin");
    let second_source = second_dir.join("alpha-import.bin");
    fs::write(&first_source, &first_bytes).expect("first source");
    fs::write(&second_source, &replacement_bytes).expect("second source");
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/editor.js"),
    )
    .expect("editor");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("css");

    let page = omni_shell_page::document();
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    let page = page.replacen("<head>", stub, 1);
    let html = work.join("import.html");
    fs::write(&html, page).expect("html");
    let profile = work.join("profile-import");
    fs::create_dir_all(&profile).expect("profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--window-size=1100,800",
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node");
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let deadline = Instant::now();
    let mut library = ui_bridge::open(&dir).expect("open");
    let mut phase = 0u8;
    loop {
        if deadline.elapsed() > Duration::from_secs(60) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("import harness timed out at phase {phase}\n{snap:?}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            let reply = if post_op(&post) == "chooseImport" {
                let source = match phase {
                    2 => &first_source,
                    5 => &second_source,
                    _ => panic!("unexpected picker request"),
                };
                Some(import_choice(&mut library, source, &post))
            } else {
                reply_for(&library, &post)
            };
            if let Some(reply) = reply {
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        let reader = snap.shown.reader.as_str();
        if phase == 5 && reader.contains("A file with that name already exists.") {
            let imported = fs::read(dir.join("raw/alpha-import.bin")).unwrap_or_default();
            let second = fs::read(&second_source).unwrap_or_default();
            if imported != first_bytes || second != replacement_bytes {
                eprintln!("import collision changed an original");
                std::process::exit(1);
            }
            println!("chromium harness kept the existing original on a name collision");
            break;
        }
        let advance = match phase {
            0 if reader.contains("pages")
                && reader.contains("raw")
                && !reader.contains("one.md") =>
            {
                writeln!(input, "{}", serde_json::json!({"click": "pages"})).expect("pages");
                true
            }
            1 if reader.contains("one.md") && reader.contains("Import file") => {
                println!("chromium harness showed Import in the editor");
                writeln!(input, "{}", serde_json::json!({"click":"Import file"}))
                    .expect("choose file");
                true
            }
            2 if snap
                .shown
                .paths
                .iter()
                .any(|path| path == "raw/alpha-import.bin")
                && reader.contains("Imported raw/alpha-import.bin") =>
            {
                println!("chromium harness opened the real raw parent after import");
                writeln!(input, "{}", serde_json::json!({"click": "raw"})).expect("collapse raw");
                true
            }
            3 if reader.contains("pages")
                && reader.contains("raw")
                && !snap
                    .shown
                    .paths
                    .iter()
                    .any(|path| path == "raw/alpha-import.bin") =>
            {
                writeln!(input, "{}", serde_json::json!({"click": "raw"})).expect("raw");
                true
            }
            4 if snap
                .shown
                .paths
                .iter()
                .any(|path| path == "raw/alpha-import.bin") =>
            {
                let imported = fs::read(dir.join("raw/alpha-import.bin")).unwrap_or_default();
                if imported != first_bytes {
                    eprintln!("imported bytes differ");
                    std::process::exit(1);
                }
                println!("chromium harness preserved the imported bytes");
                println!("chromium harness reopened the real raw parent");
                writeln!(input, "{}", serde_json::json!({"click":"Import file"}))
                    .expect("choose collision");
                true
            }
            _ => false,
        };
        if advance {
            phase += 1;
            snap = read_snap(&mut lines);
            continue;
        }
        std::thread::sleep(Duration::from_millis(50));
        writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
        snap = read_snap(&mut lines);
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
    let _ = fs::remove_dir_all(&work);
}

fn hex_sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

fn render_click(
    dir: &Path,
    library: &ui_bridge::Library,
    target: &str,
    width: u32,
    expected: &str,
) -> Shown {
    render_click_controlled(dir, library, target, width, Some(expected), "", &mut || {})
}

/// Render one target under the supplied opening callback and return its observed page state.
/// Never reuse a profile: Chromium descendants can outlive their parent and its debug port.
fn render_click_controlled(
    dir: &Path,
    library: &ui_bridge::Library,
    target: &str,
    width: u32,
    body_marker: Option<&str>,
    history_marker: &str,
    before_click: &mut dyn FnMut(),
) -> Shown {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT_PROFILE: AtomicUsize = AtomicUsize::new(0);
    let page = omni_shell_page::document();
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    let page = page.replacen("<head>", stub, 1);
    let html = dir.join("accepted.html");
    fs::write(&html, page).expect("html");
    let render = NEXT_PROFILE.fetch_add(1, Ordering::Relaxed);
    let profile = dir.join(format!("profile-accepted-{render}"));
    fs::create_dir(&profile).expect("fresh render profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let window = format!("--window-size={width},800");
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            window.as_str(),
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node");
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let mut opening = Some(OpenPath::new(target));
    let mut opened = false;
    let mut before_open = true;
    let deadline = Instant::now();
    loop {
        if deadline.elapsed() > Duration::from_secs(40) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("harness timed out before the accepted page finished\n{snap:?}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            if let Some(reply) = reply_for(library, &post) {
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        if let Some(open) = opening.as_mut() {
            if before_open
                && open.index + 1 == open.parts.len()
                && snap.shown.reader.contains(&open.parts[open.index])
            {
                before_click();
                before_open = false;
            }
            match open.step(&mut input, &snap.shown.buttons) {
                OpenStep::Command => {
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Waiting => {
                    std::thread::sleep(Duration::from_millis(50));
                    writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Done => {
                    opening = None;
                    opened = true;
                }
            }
        }
        if opened
            && body_marker.is_none_or(|marker| snap.shown.reader.contains(marker))
            && snap.shown.history.contains(history_marker)
        {
            if width == 600 {
                writeln!(input, "{}", serde_json::json!({"inspectFacts": true}))
                    .expect("open and close Facts");
                snap = read_snap(&mut lines);
                assert_eq!(snap.shown.layout, "600:overlay");
            }
            break;
        } else {
            std::thread::sleep(Duration::from_millis(50));
            writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
            snap = read_snap(&mut lines);
        }
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
    snap.shown
}

/// Edit one frontmatter title through the editor build and return the settled rendered page.
fn save_frontmatter_edit(dir: &Path, library: &mut ui_bridge::Library, target: &str) -> Shown {
    let mut save = NativeSave::default();
    let page = omni_shell_page::document();
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    let page = page.replacen("<head>", stub, 1);
    let html = dir.join("meta-edit.html");
    fs::write(&html, page).expect("html");
    let profile = dir.join("profile-meta-edit");
    let _ = fs::remove_dir_all(&profile);
    fs::create_dir_all(&profile).expect("profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--window-size=1100,800",
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node");
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let mut opening = Some(OpenPath::new(target));
    let mut phase = 0usize;
    let deadline = Instant::now();
    loop {
        if deadline.elapsed() > Duration::from_secs(25) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("metadata save timed out in phase {phase}\n{snap:?}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            if let Some(reply) = reply_for(library, &post) {
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        if let Some(open) = opening.as_mut() {
            match open.step(&mut input, &snap.shown.buttons) {
                OpenStep::Command => {
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Waiting => {
                    std::thread::sleep(Duration::from_millis(50));
                    writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Done => {
                    opening = None;
                    phase = 1;
                }
            }
        }
        let command = match phase {
            1 if snap.shown.reader.contains("CURRENT-META-BODY")
                && snap.shown.reader.contains("Edit") =>
            {
                Some((serde_json::json!({"click": "Edit"}), 2))
            }
            2 if snap.draft.contains("title: Current\n") => {
                Some((serde_json::json!({"deleteText": "Current"}), 3))
            }
            3 if snap.draft.contains("title: \n") => Some((
                serde_json::json!({"insertBefore": {"selector": "textarea[aria-label=\"Page body\"]", "before": "\nschema_version", "text": "Current Revised"}}),
                4,
            )),
            4 if snap.draft.contains("title: Current Revised\n") => {
                Some((save.gesture(&snap, library), 5))
            }
            _ => None,
        };
        if let Some((command, next)) = command {
            writeln!(input, "{command}").expect("command");
            snap = read_snap(&mut lines);
            phase = next;
            continue;
        }
        if phase == 5
            && snap.shown.fact_pairs.get("title").map(String::as_str) == Some("Current Revised")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
        snap = read_snap(&mut lines);
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
    snap.shown
}

/// The acceptance page, plus the fields the existing owner requires before it will save.
fn fixture_text(library_id: &str) -> String {
    let workspace = knowledge_storage::okf::workspace_id(library_id.parse().unwrap());
    format!(
        "---\ntype: Decision\ntitle: One\nschema_version: openkit-scope-knowledge-schema-v1\n\
         openkit_status: active\nreview_state: user-authored\nsensitivity: normal\nfreshness: current\n\
         created_at: 2024-01-01T00:00:00Z\nupdated_at: 2024-01-01T00:00:00Z\n\
         scope: {{kind: workspace, workspaceId: {workspace}}}\n\
         required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
         source_refs: []\nx-kept: yes\n---\n# Section\nsecond line\n"
    )
}

/// One synthetic governed page with the exact lifecycle fields used by the metadata fixture.
fn meta_page(
    library_id: &str,
    title: &str,
    openkit_status: &str,
    status: &str,
    extra: &str,
    body: &str,
) -> String {
    let workspace = knowledge_storage::okf::workspace_id(library_id.parse().unwrap());
    format!(
        "---\ntype: Rule\ntitle: {title}\nschema_version: openkit-scope-knowledge-schema-v1\n\
         openkit_status: {openkit_status}\nstatus: {status}\nreview_state: user-authored\nsensitivity: normal\nfreshness: current\napplies_to: [fixture]\n\
         created_at: 2024-01-01T00:00:00Z\nupdated_at: 2024-01-01T00:00:00Z\n\
         scope: {{kind: workspace, workspaceId: {workspace}}}\n\
         required_features: [openkit.knowledge-owner-scope.v1, openkit.knowledge-git-notebook.v1]\n\
         source_refs: []\n{extra}---\n{body}\n"
    )
}

/// Open current, superseded, expired, and raw fixture pages at wide and narrow widths.
/// Structured fixture facts and exact absence expectations for one lifecycle page.
type FactCase = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
);

fn show_page_meta() {
    let work = env::temp_dir().join(format!("omni-shell-page-meta-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("metadata dir");
    for name in ["cache", "history", "home", "scratch"] {
        let path = work.join(name);
        fs::create_dir(&path).expect("private dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    let work = work.canonicalize().expect("canonical");
    unsafe {
        env::set_var("OMNI_CACHE_DIR", work.join("cache"));
        env::set_var("OMNI_HISTORY_ROOT", work.join("history"));
    }
    let dir = work.join("library");
    let kb = omni_knowledge::KnowledgeBase::init(&dir, "Page metadata").expect("library");
    let library_id = kb.config.library_id.clone().expect("library id");
    let repo = work.join("history").join(&library_id);
    fs::write(dir.join("raw/hello.md"), "RAW-META-BODY\n").expect("raw");
    let current = meta_page(
        &library_id,
        "Current",
        "active",
        "stable",
        "",
        "CURRENT-META-BODY",
    );
    let superseded = meta_page(
        &library_id,
        "Superseded",
        "superseded",
        "deprecated",
        "",
        "SUPERSEDED-META-BODY",
    );
    let successor = meta_page(
        &library_id,
        "Successor",
        "active",
        "stable",
        "supersedes: [superseded]\n",
        "SUCCESSOR-META-BODY",
    );
    let expired = meta_page(
        &library_id,
        "Expired",
        "active",
        "stable",
        "stale_after: 2000-01-01T00:00:00Z\n",
        "EXPIRED-META-BODY",
    );
    let index = "---\nokf_version: \"0.2\"\n---\n# Fixture navigation\n";
    let log = "# Fixture update log\n";
    publish_changes(
        edit_account(),
        &dir,
        &repo,
        &library_id,
        "page-meta-init",
        true,
        &[
            (
                "schema/scope-schema.yaml",
                "schema_version: openkit-scope-knowledge-schema-v1\nallowed_types: [Rule, Observation]\nallowed_statuses: [draft, active, archived, superseded, invalid, deleted]\nallowed_review_states: [unreviewed, user-authored, delegated, accepted, rejected, deferred, needs-review]\nallowed_sensitivities: [public, normal, internal, confidential, restricted]\nallowed_freshness: [evergreen, time-bound, stale, expired, unknown, current]\nfired_events: []\n",
            ),
            ("pages/current.md", current.as_str()),
            ("pages/superseded.md", superseded.as_str()),
            ("pages/successor.md", successor.as_str()),
            ("pages/expired.md", expired.as_str()),
            ("pages/index.md", index),
            ("pages/log.md", log),
        ],
    );
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/reader.js"),
    )
    .expect("reader");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("css");
    let mut library = ui_bridge::open(&dir).expect("open");
    let cases: [FactCase; 4] = [
        (
            "pages/current.md",
            "CURRENT-META-BODY",
            &[("openkit_status", "active"), ("eligible", "true")],
            &["stale_after_expired"],
        ),
        (
            "pages/superseded.md",
            "SUPERSEDED-META-BODY",
            &[
                ("openkit_status", "superseded"),
                ("superseded_by", "successor"),
                ("eligible", "false"),
            ],
            &["stale_after_expired"],
        ),
        (
            "pages/expired.md",
            "EXPIRED-META-BODY",
            &[
                ("openkit_status", "active"),
                ("stale_after", "2000-01-01T00:00:00Z"),
                ("stale_after_expired", "true"),
                ("eligible", "false"),
            ],
            &[],
        ),
        (
            "raw/hello.md",
            "RAW-META-BODY",
            &[("label", "ungoverned_source")],
            &["openkit_status"],
        ),
    ];
    for width in [1100_u32, 600] {
        for (path, body, required, forbidden) in cases {
            let shown = render_click(&work, &library, path, width, body);
            let missing = required
                .iter()
                .filter(|(name, value)| {
                    shown.fact_pairs.get(*name).map(String::as_str) != Some(*value)
                })
                .collect::<Vec<_>>();
            let invented = forbidden
                .iter()
                .filter(|fact| shown.fact_pairs.contains_key(**fact))
                .collect::<Vec<_>>();
            if !shown.reader.contains(body)
                || !missing.is_empty()
                || !invented.is_empty()
                || shown.layout
                    != format!(
                        "{width}:{}",
                        if width == 600 { "overlay" } else { "beside" }
                    )
            {
                eprintln!(
                    "page metadata failed for {path} at {width}; missing {missing:?}; invented {invented:?}
{shown:?}"
                );
                std::process::exit(1);
            }
        }
    }
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/editor.js"),
    )
    .expect("editor");
    for (path, edit) in [
        ("pages/current.md", true),
        ("pages/superseded.md", false),
        ("pages/expired.md", false),
        ("raw/hello.md", false),
    ] {
        let body = match path {
            "pages/current.md" => "CURRENT-META-BODY",
            "pages/superseded.md" => "SUPERSEDED-META-BODY",
            "pages/expired.md" => "EXPIRED-META-BODY",
            _ => "RAW-META-BODY",
        };
        if edit {
            let narrow = render_click(&work, &library, path, 600, body);
            assert!(narrow.buttons.iter().any(|button| button == "Edit"));
        }
        let shown = render_click(&work, &library, path, 1100, body);
        if shown.reader.contains("Edit") != edit {
            eprintln!(
                "editor eligibility failed for {path}: edit={edit}
{shown:?}"
            );
            std::process::exit(1);
        }
    }
    let saved = save_frontmatter_edit(&work, &mut library, "pages/current.md");
    if saved.fact_pairs.get("title").map(String::as_str) != Some("Current Revised")
        || saved.fact_pairs.get("openkit_status").map(String::as_str) != Some("active")
        || saved.fact_pairs.get("eligible").map(String::as_str) != Some("true")
        || !saved.reader.contains("CURRENT-META-BODY")
    {
        eprintln!(
            "saved facts did not come from a fresh governed read
{saved:?}"
        );
        std::process::exit(1);
    }
    println!("chromium harness showed page facts at 1100 and 600");
    let _ = fs::remove_dir_all(&work);
}

/// Seed a second private library with the same page path and two distinct accepted bodies.
/// Print its ID so the desktop runner can resolve both revisions from the separate repository.
fn init_neighbor(root: &Path) {
    let home = root.join("neighbor");
    assert!(!home.exists());
    let kb = omni_knowledge::KnowledgeBase::init(&home, "Neighbor").unwrap();
    let id = kb.config.library_id.unwrap();
    let repo = PathBuf::from(env::var_os("OMNI_HISTORY_ROOT").unwrap()).join(&id);
    let old = fixture_text(&id).replace("second line", "Earlier neighbor");
    let current = old.replace("Earlier neighbor", "Current neighbor");
    let account = edit_account();
    publish_changes(
        account,
        &home,
        &repo,
        &id,
        "neighbor-first",
        true,
        &[
            ("pages/one.md", &old),
            (
                "pages/index.md",
                "---\nokf_version: \"0.2\"\n---\n# Neighbor\n",
            ),
            ("pages/log.md", "# Fixture update log\n"),
        ],
    );
    publish_changes(
        account,
        &home,
        &repo,
        &id,
        "neighbor-next",
        false,
        &[("pages/one.md", &current)],
    );
    println!("{id}");
}

/// Build the known mixed-ending page for the two packaged publications.
fn packaged_text(id: &str) -> String {
    fixture_text(id)
        .replace("x-kept: yes\n", "x-kept: yes\ntags: [alpha, beta]\n")
        .replace(
            "second line\n",
            "quartztrail e\u{301}  \nFirst line\r\nSecond line\nLast line",
        )
}

/// Publish only over the disposable editor's exact first save while its second draft is open.
/// Refuse a different root, library, or body before invoking the fixture publisher.
fn publish_intervening(root: &Path) {
    let home = root.join("library");
    let history = root.join("history");
    assert_eq!(home.canonicalize().unwrap(), home);
    assert_eq!(history.canonicalize().unwrap(), history);
    let selected = PathBuf::from(env::var_os("OMNI_HISTORY_ROOT").unwrap());
    assert_eq!(selected, history);
    let kb = omni_knowledge::KnowledgeBase::open(&home).unwrap();
    let id = kb.config.library_id.unwrap();
    let saved = packaged_text(&id).replace("\r\n", "\n") + "你好";
    let installed = fs::read_to_string(home.join("pages/one.md")).unwrap();
    assert_eq!(installed, saved);
    publish_changes(
        edit_account(),
        &home,
        &history.join(&id),
        &id,
        "packaged-intervening",
        false,
        &[("pages/one.md", &(saved + " winner"))],
    );
}

/// Seed one disposable packaged journey through the same native publication as the editor test.
/// Return its library ID on stdout so the runner can observe accepted History independently.
fn init_packaged(root: &Path) {
    let home = root.join("library");
    assert!(!home.exists());
    let kb = omni_knowledge::KnowledgeBase::init(&home, "Notebook fixture").unwrap();
    let id = kb.config.library_id.unwrap();
    let history = PathBuf::from(env::var_os("OMNI_HISTORY_ROOT").unwrap());
    let page = packaged_text(&id);
    let other = page
        .replace("title: One", "title: Two")
        .replace("[alpha, beta]", "[alpha]")
        .replace("Last line", "Other result");
    publish_changes(
        edit_account(),
        &home,
        &history.join(&id),
        &id,
        "packaged-init",
        true,
        &[
            ("pages/one.md", &page),
            ("pages/two.md", &other),
            (
                "pages/index.md",
                "---\nokf_version: \"0.2\"\n---\n# Notebook\n",
            ),
            ("pages/log.md", "# Fixture update log\n"),
        ],
    );
    fs::write(home.join("raw/note.md"), "Unreviewed original\n").unwrap();
    println!("{id}");
}

struct EditWorld {
    home: PathBuf,
    repo: PathBuf,
    library_id: String,
    original: String,
    winner: String,
}

/// Publish `pages/one.md`, append `!`, reopen, then show a stale typed conflict. Both widths.
fn show_fixture_edit() {
    let work = env::temp_dir().join(format!("omni-shell-edit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("edit dir");
    for name in ["cache", "history", "home", "scratch"] {
        let path = work.join(name);
        fs::create_dir(&path).expect("private dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    let work = work.canonicalize().expect("canonical");
    unsafe {
        env::set_var("OMNI_CACHE_DIR", work.join("cache"));
        env::set_var("OMNI_HISTORY_ROOT", work.join("history"));
    }
    let dir = work.join("library");
    let kb = omni_knowledge::KnowledgeBase::init(&dir, "Edit").expect("library");
    let library_id = kb.config.library_id.clone().expect("library id");
    let repo = work.join("history").join(&library_id);
    let original = fixture_text(&library_id);
    let winner = original.replace("second line\n", "winner line\n");
    let index = "---\nokf_version: \"0.2\"\n---\n# Fixture navigation\n";
    let log = "# Fixture update log\n";
    let account = edit_account();
    publish_changes(
        account,
        &dir,
        &repo,
        &library_id,
        "edit-init",
        true,
        &[
            ("pages/one.md", original.as_str()),
            ("pages/index.md", index),
            ("pages/log.md", log),
        ],
    );
    fs::write(dir.join("raw/note.md"), "raw original line\n").expect("raw");
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/editor.js"),
    )
    .expect("editor");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("css");
    let world = EditWorld {
        home: dir,
        repo,
        library_id,
        original,
        winner,
    };
    let mut library = ui_bridge::open(&world.home).expect("open");
    for width in [1100_u32, 600] {
        if width == 600 {
            publish_changes(
                account,
                &world.home,
                &world.repo,
                &world.library_id,
                "edit-reset-600",
                false,
                &[("pages/one.md", world.original.as_str())],
            );
        }
        edit_at_width(&work, &world, account, &mut library, width);
    }
    println!("chromium harness showed the typed conflict");
    let _ = fs::remove_dir_all(&work);
}

fn edit_account() -> &'static knowledge_core::admission::Account {
    use knowledge_core::admission::{Account, Configuration, Scheduling};
    let cache = std::fs::File::open(std::env::var_os("OMNI_CACHE_DIR").expect("cache")).unwrap();
    Account::start(
        cache,
        Configuration {
            memory_bytes: Some(2048 * 1024 * 1024),
            storage_bytes: None,
        },
        Scheduling {
            max_pending: 8,
            max_records: 64,
            max_descriptor_bytes: 128 * 1024,
            per_mount: 1,
        },
    )
    .unwrap()
}

fn publish_changes(
    account: &knowledge_core::admission::Account,
    home: &Path,
    repo: &Path,
    library_id: &str,
    job: &str,
    init: bool,
    files: &[(&str, &str)],
) {
    use knowledge_core::{
        backend::Budget,
        data::ContentDigest,
        jobs::{Key, Outcome, Priority, Submission},
    };
    use knowledge_history::{Change, Destination, History, Mode, OwnerContext, Request};
    use knowledge_storage::{Expected, Phase, Scope, Store, WriteContext, WritePolicy};
    struct Policy(String);
    impl WritePolicy for Policy {
        fn current(&self) -> Result<WriteContext, knowledge_storage::Error> {
            Ok(WriteContext {
                library_id: self.0.clone(),
                revision: 0,
                text_root: "pages".into(),
                writable: true,
                raw_original_writes: false,
                outside_scope: Vec::new(),
            })
        }
    }
    let owner = OwnerContext {
        name: "Edit fixture".into(),
        email: "fixture@example.invalid".into(),
        agent: None,
        tool: None,
        session: None,
        mode: Mode::UnsignedExplicit,
    };
    let descriptor = ContentDigest::new(hex_sha(job.as_bytes())).unwrap();
    let key = Key {
        context: "edit-harness",
        library: library_id,
        source: "pages/one.md",
        mount: None,
        version: &descriptor,
        recipe: &descriptor,
        processor: &descriptor,
    };
    let budget = Budget {
        max_files: 192,
        max_bytes: 8 * 1024 * 1024,
        max_millis: 120_000,
        max_memory_bytes: 96 * 1024 * 1024,
    };
    let submission = account
        .submit(Submission {
            key,
            operation_id: job,
            job_id: job,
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
        scratch_bytes: 16 * 1024 * 1024,
    };
    let history = if init {
        let history = History::init(repo, home, "pages", owner, scope.claim).unwrap();
        fs::set_permissions(repo, fs::Permissions::from_mode(0o700)).unwrap();
        history
    } else {
        History::open(repo, home, "pages", owner, scope.claim).unwrap()
    };
    let store = Store::open(home, library_id, "history", Policy(library_id.to_owned())).unwrap();
    let expected: Vec<_> = files
        .iter()
        .map(|(path, _)| Expected {
            path: (*path).into(),
            version: store.observe(path, &scope).unwrap(),
        })
        .collect();
    let result = store
        .apply(
            &history,
            &Request {
                operation_id: job.into(),
                base: if init {
                    None
                } else {
                    history.head(scope.claim).unwrap()
                },
                destination: Destination::Accepted,
                changes: files
                    .iter()
                    .map(|(path, text)| Change {
                        path: (*path).into(),
                        text: Some((*text).to_owned()),
                    })
                    .collect(),
            },
            &expected,
            &scope,
        )
        .unwrap();
    assert_eq!(result.phase, Phase::SavedLocal);
    account
        .queue()
        .settle(&claim, key, Outcome::Completed)
        .unwrap();
    account.queue().retire(claim.job(), key).unwrap();
}

fn edit_at_width(
    dir: &Path,
    world: &EditWorld,
    account: &knowledge_core::admission::Account,
    library: &mut ui_bridge::Library,
    width: u32,
) {
    let page = omni_shell_page::document();
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    let page = page.replacen("<head>", stub, 1);
    let html = dir.join(format!("edit-{width}.html"));
    fs::write(&html, page).expect("html");
    let profile = dir.join(format!("profile-{width}"));
    fs::create_dir_all(&profile).expect("profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let window = format!("--window-size={width},800");
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            window.as_str(),
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node");
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let mut save = NativeSave::default();
    let mut opening: Option<OpenPath> = None;
    let deadline = Instant::now();
    let initial_edit = format!("{}!", world.original);
    let saved = format!("{initial_edit}!");
    let losing = format!("{saved}?");
    let mut next_base = None;
    let mut phase = 0u8;
    loop {
        if deadline.elapsed() > Duration::from_secs(90) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("edit harness timed out at {width}px phase {phase}\n{snap:?}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            if let Some(reply) = reply_for(library, &post) {
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        if let Some(open) = opening.as_mut() {
            match open.step(&mut input, &snap.shown.buttons) {
                OpenStep::Command => {
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Waiting => {
                    std::thread::sleep(Duration::from_millis(50));
                    writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Done => opening = None,
            }
        }
        let reader = snap.shown.reader.as_str();
        let command_phase = matches!(phase, 0 | 6 | 8 | 10 | 16 | 18 | 20);
        let advance = match phase {
            0 => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"viewport": {"width": width, "height": 800}})
                )
                .expect("viewport");
                true
            }
            1 => {
                reader.contains("pages")
                    && reader.contains("raw")
                    && !reader.contains("one.md")
                    && !reader.contains("note.md")
            }
            2 => {
                opening = Some(OpenPath::new("raw/note.md"));
                true
            }
            3 => reader.contains("raw original line") && !reader.contains("Edit"),
            4 => {
                opening = Some(OpenPath::new("pages/one.md"));
                true
            }
            5 => {
                reader.contains("Section")
                    && reader.contains("second line")
                    && !reader.contains("x-kept: yes")
                    && reader.contains("Edit")
                    && reader.contains("Import file")
            }
            6 => {
                writeln!(input, "{}", serde_json::json!({"click": "Edit"})).expect("click");
                true
            }
            7 => snap.draft == world.original && snap.draft.contains("x-kept: yes"),
            8 => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"append": {"selector": "textarea[aria-label=\"Page body\"]", "text": "!"}})
                )
                .expect("append");
                true
            }
            9 => snap.draft == initial_edit && reader.contains("Unsaved"),
            10 if next_base.is_none() => {
                let path = world.home.join("pages/one.md");
                assert_eq!(fs::read(&path).unwrap(), world.original.as_bytes());
                let [saving, reply] = save.take(&snap, library);
                let outcome: serde_json::Value = serde_json::from_str(&reply).unwrap();
                assert_eq!(outcome["op"], "saveText");
                next_base = Some(outcome["version"].as_str().unwrap().to_owned());
                writeln!(input, "{}", serde_json::json!({"deliver":saving})).expect("saving");
                let pending = read_snap(&mut lines);
                assert!(pending.shown.reader.contains("Saving"));
                writeln!(input, "{}", serde_json::json!({"append":{"selector":"textarea[aria-label=\"Page body\"]","text":"!"}})).expect("type during save");
                assert_eq!(read_snap(&mut lines).draft, saved);
                assert_eq!(fs::read(&path).unwrap(), initial_edit.as_bytes());
                writeln!(input, "{}", serde_json::json!({"deliver":reply}))
                    .expect("late settlement");
                snap = read_snap(&mut lines);
                continue;
            }
            10 if snap.draft == saved && reader.contains("Unsaved") => {
                let staged = snap
                    .posts
                    .iter()
                    .rev()
                    .find(|p| post_op(p) == "draft")
                    .unwrap();
                let draft: serde_json::Value = serde_json::from_str(staged).unwrap();
                if draft["command"]["expected_version"].as_str() != next_base.as_deref() {
                    false
                } else {
                    assert_eq!(
                        fs::read(world.home.join("pages/one.md")).unwrap(),
                        initial_edit.as_bytes()
                    );
                    writeln!(input, "{}", save.gesture(&snap, library)).expect("new native save");
                    true
                }
            }
            11 => {
                reader.contains("second line\n!!")
                    && reader.contains("Saved")
                    && commit_tokens(&snap.shown.history) >= 3
            }
            12 => {
                let bytes = fs::read(world.home.join("pages/one.md")).unwrap_or_default();
                if bytes != saved.as_bytes() {
                    eprintln!("saved bytes diverged at {width}px");
                    std::process::exit(1);
                }
                println!("chromium harness showed the fixture edit at {width}");
                println!("chromium harness showed the ui-edit commit in history at {width}");
                opening = Some(OpenPath::new("raw/note.md"));
                true
            }
            13 => reader.contains("raw original line") && !reader.contains("second line\n!"),
            14 => {
                opening = Some(OpenPath::new("pages/one.md"));
                true
            }
            15 => reader.contains("second line\n!") && !reader.contains("x-kept: yes"),
            16 => {
                writeln!(input, "{}", serde_json::json!({"click": "Edit"})).expect("edit");
                true
            }
            17 => snap.draft == saved && snap.draft.contains("x-kept: yes"),
            18 => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"append": {"selector": "textarea[aria-label=\"Page body\"]", "text": "?"}})
                )
                .expect("append");
                true
            }
            19 => snap.draft == losing,
            20 => {
                publish_changes(
                    account,
                    &world.home,
                    &world.repo,
                    &world.library_id,
                    &format!("edit-winner-{width}"),
                    false,
                    &[("pages/one.md", world.winner.as_str())],
                );
                writeln!(input, "{}", save.gesture(&snap, library)).expect("stale native save");
                true
            }
            21 => {
                reader.contains("This page changed. Current version")
                    && reader.contains("Copy draft")
                    && reader.contains("Compare")
                    && snap.draft == losing
            }
            _ => false,
        };
        if advance {
            phase += 1;
            if phase > 21 {
                let bytes = fs::read(world.home.join("pages/one.md")).unwrap_or_default();
                if bytes != world.winner.as_bytes()
                    || snap.draft != losing
                    || snap.shown.history.contains("Edit fixture")
                    || snap.shown.history.contains("fixture@example.invalid")
                {
                    eprintln!("stale draft or redaction was not kept at {width}px");
                    std::process::exit(1);
                }
                println!("chromium harness showed the typed conflict at {width}");
                break;
            }
            if command_phase {
                snap = read_snap(&mut lines);
            }
            continue;
        }
        std::thread::sleep(Duration::from_millis(50));
        writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
        snap = read_snap(&mut lines);
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
}

struct LibraryWorld {
    home: PathBuf,
    original: String,
}

/// Two governed roots share `pages/one.md`; a draft and save must remain with the first root.
fn show_library_switch() {
    let work = env::temp_dir().join(format!("omni-shell-libraries-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("libraries dir");
    for name in ["cache", "history", "home", "scratch"] {
        let path = work.join(name);
        fs::create_dir(&path).expect("private dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    let work = work.canonicalize().expect("canonical");
    unsafe {
        env::set_var("OMNI_CACHE_DIR", work.join("cache"));
        env::set_var("OMNI_HISTORY_ROOT", work.join("history"));
    }
    let account = edit_account();
    let mut worlds = Vec::new();
    for (name, marker) in [("alpha", "alpha line\n"), ("beta", "beta line\n")] {
        let home = work.join(format!("library-{name}"));
        let kb = omni_knowledge::KnowledgeBase::init(&home, "Libraries").expect("library");
        let library_id = kb.config.library_id.clone().expect("library id");
        let repo = work.join("history").join(&library_id);
        let original = fixture_text(&library_id)
            .replace("x-kept: yes\n", "x-kept: yes\ntags: [fixture]\n")
            .replace("second line\n", marker);
        let two = original
            .replace("title: One", "title: Two")
            .replace(marker, &format!("{name} two line\n"));
        publish_changes(
            account,
            &home,
            &repo,
            &library_id,
            &format!("library-{name}-init"),
            true,
            &[
                ("pages/one.md", original.as_str()),
                ("pages/two.md", two.as_str()),
                (
                    "pages/index.md",
                    "---\nokf_version: \"0.2\"\n---\n# Fixture navigation\n",
                ),
                ("pages/log.md", "# Fixture update log\n"),
            ],
        );
        fs::write(
            home.join(format!("raw/{name}-only.md")),
            format!("{name} marker\n"),
        )
        .expect("root marker");
        let kb = omni_knowledge::KnowledgeBase::open(&home).expect("open fixture");
        omni_knowledge::mcp_native::index_cli(&kb, &omni_knowledge::IndexOptions::default())
            .expect("index library fixture");
        worlds.push(LibraryWorld { home, original });
    }
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/editor.js"),
    )
    .expect("editor");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("css");
    let mut alpha = ui_bridge::open(&worlds[0].home).expect("open alpha");
    let mut beta = ui_bridge::open(&worlds[1].home).expect("open beta");
    drive_library_switch(&work, &worlds, &mut alpha, &mut beta);
    println!("chromium harness reset browser state at the library boundary");
    println!("chromium harness reset host chrome at the library boundary");
    println!("chromium harness kept the draft on the root where the edit began");
    println!("chromium harness kept the later save on the root where the edit began");
    println!("chromium harness dropped an in-flight save at the library boundary");
    println!("chromium harness dropped an in-flight read at the library boundary");
    println!("chromium harness dropped an in-flight search at the library boundary");
    let _ = fs::remove_dir_all(&work);
}

fn drive_library_switch(
    dir: &Path,
    worlds: &[LibraryWorld],
    alpha: &mut ui_bridge::Library,
    beta: &mut ui_bridge::Library,
) {
    let page = omni_shell_page::document();
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    let page = page.replacen("<head>", stub, 1);
    let html = dir.join("libraries.html");
    fs::write(&html, page).expect("html");
    let profile = dir.join("profile-libraries");
    fs::create_dir_all(&profile).expect("profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            "--window-size=1100,800",
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("chromium");
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node");
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let mut active = 0usize;
    let mut hold_filter = false;
    let mut held_filter: Option<String> = None;
    let mut hold_refresh = false;
    let mut held_refresh: Option<String> = None;
    let hold_history = true;
    let mut held_history: Option<String> = None;
    let mut save = NativeSave::default();
    let mut held_save: Option<String> = None;
    let mut hold_read = false;
    let mut held_read: Option<String> = None;
    let mut same_root_read = 0;
    let mut hold_search = false;
    let mut held_search: Option<String> = None;
    let mut hold_browse = false;
    let mut held_browse: Vec<String> = Vec::new();
    let deadline = Instant::now();
    let alpha_saved = format!("{}!", worlds[0].original);
    let alpha_final = format!("{alpha_saved}?");
    let mut opening: Option<OpenPath> = None;
    let mut phase = 0u8;
    loop {
        if deadline.elapsed() > Duration::from_secs(90) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("library harness timed out at phase {phase}\n{snap:?}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            let op = post_op(&post);
            let holds = (hold_filter && op == "search" && held_filter.is_none())
                || (hold_refresh && op == "refresh" && held_refresh.is_none())
                || (hold_history && op == "history" && held_history.is_none())
                || (hold_read && op == "read" && post.contains("pages/") && held_read.is_none())
                || (hold_search && op == "search" && held_search.is_none())
                || (hold_browse && op == "browse");
            let reply = if active == 0 {
                reply_for(alpha, &post)
            } else {
                reply_for(beta, &post)
            };
            if holds {
                let Some(reply) = reply else {
                    eprintln!("held library reply was unavailable for {post}");
                    std::process::exit(1);
                };
                match op.as_str() {
                    "search" if hold_filter && held_filter.is_none() => held_filter = Some(reply),
                    "refresh" => held_refresh = Some(reply),
                    "history" => held_history = Some(reply),
                    "read" => held_read = Some(reply),
                    "search" => held_search = Some(reply),
                    "browse" => held_browse.push(reply),
                    _ => unreachable!(),
                }
                continue;
            }
            if let Some(reply) = reply {
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        if let Some(open) = opening.as_mut() {
            match open.step(&mut input, &snap.shown.buttons) {
                OpenStep::Command => {
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Waiting => {
                    std::thread::sleep(Duration::from_millis(50));
                    writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Done => opening = None,
            }
        }
        let reader = snap.shown.reader.as_str();
        let command_phase = matches!(
            phase,
            2 | 4
                | 6
                | 7
                | 8
                | 9
                | 10
                | 11
                | 15
                | 17
                | 21
                | 23
                | 25
                | 27
                | 28
                | 30
                | 35
                | 37
                | 41
                | 42
                | 43
                | 44
        );
        let advance = match phase {
            0 => {
                reader.contains("pages")
                    && reader.contains("raw")
                    && !reader.contains("one.md")
                    && {
                        opening = Some(OpenPath::new("pages/one.md"));
                        true
                    }
            }
            1 => reader.contains("alpha line") && reader.contains("Edit"),
            2 => {
                writeln!(input, "{}", serde_json::json!({"click": "Edit"})).expect("edit alpha");
                true
            }
            3 => snap.draft == worlds[0].original,
            4 => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"append": {"selector": "textarea[aria-label=\"Page body\"]", "text": "!"}})
                )
                .expect("append alpha");
                true
            }
            5 => snap.draft == alpha_saved,
            6 => {
                writeln!(input, "{}", serde_json::json!({"search":{"text":"alpha line", "grep":true, "tags":"fixture"}})).expect("search alpha");
                true
            }
            7 => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"clickSelector":"#omni-switch-library"})
                )
                .expect("open chooser");
                true
            }
            8 => {
                snap.posts
                    .iter()
                    .any(|post| post_op(post) == "chooseLibrary")
                    && snap.shown.hits.contains("pages/one.md")
                    && snap.shown.query == "alpha line"
                    && snap.shown.tags == "fixture"
                    && snap.shown.history.starts_with("Loading history")
                    && {
                        writeln!(
                            input,
                            "{}",
                            serde_json::json!({"clickSelector": "#omni-refresh"})
                        )
                        .expect("refresh alpha");
                        true
                    }
            }
            9 => {
                settings_refreshed(&snap.shown) && {
                    hold_filter = true;
                    hold_refresh = true;
                    writeln!(input, "{}", serde_json::json!({"refreshAndSearch":true}))
                        .expect("hold alpha search and refresh");
                    true
                }
            }
            10 => {
                held_filter.is_some() && held_refresh.is_some() && {
                    active = 1;
                    let boundary = serde_json::json!({
                        "op": "library",
                        "root": worlds[1].home.to_string_lossy(),
                    })
                    .to_string();
                    writeln!(input, "{}", serde_json::json!({"deliver": boundary}))
                        .expect("boundary beta");
                    true
                }
            }
            11 => {
                let filter = held_filter.clone().expect("held filter");
                let refresh = held_refresh.clone().expect("held refresh");
                let history = held_history.clone().expect("held history");
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"deliverBatch": [filter, refresh, history]})
                )
                .expect("stale alpha host replies");
                true
            }
            12 => {
                let host_reset = snap.draft.is_empty()
                    && snap.shown.hits.is_empty()
                    && snap.shown.query.is_empty()
                    && snap.shown.tags.is_empty()
                    && snap.shown.refresh == "Index status unknown."
                    && !reader.contains("alpha-only.md")
                    && snap.shown.history.trim().is_empty()
                    && reader.contains("Select a page")
                    && !snap.shown.history.contains("pages/one.md")
                    && !reader.contains("alpha line")
                    && !reader.contains("beta line");
                if reader.contains("beta-only.md") && !reader.contains("alpha-only.md") {
                    true
                } else if host_reset {
                    opening = Some(OpenPath::new("raw/beta-only.md"));
                    false
                } else {
                    false
                }
            }
            13 => {
                opening = Some(OpenPath::new("pages/one.md"));
                true
            }
            14 => reader.contains("beta line") && !reader.contains("alpha line"),
            15 => {
                writeln!(input, "{}", serde_json::json!({"click": "Edit"})).expect("edit beta");
                true
            }
            16 => snap.draft == worlds[1].original,
            17 => {
                active = 0;
                let boundary = serde_json::json!({
                    "op": "library",
                    "root": worlds[0].home.to_string_lossy(),
                })
                .to_string();
                writeln!(input, "{}", serde_json::json!({"deliver": boundary}))
                    .expect("boundary alpha");
                true
            }
            18 => {
                let host_reset = snap.draft.is_empty()
                    && snap.shown.history.trim().is_empty()
                    && reader.contains("Select a page")
                    && !reader.contains("alpha line")
                    && !reader.contains("beta line");
                if reader.contains("alpha-only.md") && !reader.contains("beta-only.md") {
                    true
                } else if host_reset {
                    opening = Some(OpenPath::new("raw/alpha-only.md"));
                    false
                } else {
                    false
                }
            }
            19 => {
                opening = Some(OpenPath::new("pages/one.md"));
                true
            }
            // Reopen the first draft before delivering the sibling's earlier read.
            // The next explicit save must still address the visible page at this root.
            20 if same_root_read == 0 && snap.draft == alpha_saved => {
                hold_read = true;
                opening = Some(OpenPath::sibling("two.md"));
                same_root_read = 1;
                continue;
            }
            20 if same_root_read == 1 && held_read.is_some() => {
                hold_read = false;
                opening = Some(OpenPath::sibling("one.md"));
                same_root_read = 2;
                continue;
            }
            20 if same_root_read == 2 && snap.draft == alpha_saved => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"deliver":held_read.take().unwrap()})
                )
                .expect("late sibling read");
                snap = read_snap(&mut lines);
                same_root_read = 3;
                continue;
            }
            20 => {
                same_root_read == 3
                    && snap.draft == alpha_saved
                    && !reader.contains("alpha two line")
            }
            21 => {
                writeln!(input, "{}", save.gesture(&snap, alpha)).expect("native save alpha");
                true
            }
            22 => snap.draft.is_empty() && reader.contains("alpha line"),
            23 => {
                writeln!(input, "{}", serde_json::json!({"click": "Edit"}))
                    .expect("edit alpha raced save");
                true
            }
            24 => snap.draft == alpha_saved,
            25 => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"append": {"selector": "textarea[aria-label=\"Page body\"]", "text": "?"}})
                )
                .expect("append alpha raced save");
                true
            }
            26 => snap.draft == alpha_final,
            27 => {
                let [saving, reply] = save.take(&snap, alpha);
                held_save = Some(reply);
                writeln!(input, "{}", serde_json::json!({"deliver":saving}))
                    .expect("hold save settlement");
                true
            }
            28 => {
                held_save.is_some() && {
                    active = 1;
                    let boundary = serde_json::json!({
                        "op": "library",
                        "root": worlds[1].home.to_string_lossy(),
                    })
                    .to_string();
                    let save = held_save.clone().expect("held save");
                    writeln!(
                        input,
                        "{}",
                        serde_json::json!({"deliverBatch": [save, boundary]})
                    )
                    .expect("save boundary race");
                    true
                }
            }
            29 => {
                let host_reset = snap.draft.is_empty()
                    && !reader.contains("alpha line")
                    && !reader.contains("Could not save this page.");
                if reader.contains("beta-only.md") && !reader.contains("alpha-only.md") {
                    true
                } else if host_reset {
                    opening = Some(OpenPath::new("raw/beta-only.md"));
                    false
                } else {
                    false
                }
            }
            30 => {
                active = 0;
                let boundary = serde_json::json!({
                    "op": "library",
                    "root": worlds[0].home.to_string_lossy(),
                })
                .to_string();
                writeln!(input, "{}", serde_json::json!({"deliver": boundary}))
                    .expect("return alpha after save race");
                true
            }
            31 => {
                let host_reset = snap.draft.is_empty()
                    && !reader.contains("alpha line")
                    && !reader.contains("beta line");
                if reader.contains("alpha-only.md") && !reader.contains("beta-only.md") {
                    true
                } else if host_reset {
                    opening = Some(OpenPath::new("raw/alpha-only.md"));
                    false
                } else {
                    false
                }
            }
            32 => {
                opening = Some(OpenPath::new("pages/one.md"));
                true
            }
            33 => snap.draft == alpha_final,
            34 => {
                hold_read = true;
                opening = Some(OpenPath::sibling("two.md"));
                true
            }
            35 => {
                held_read.is_some() && {
                    active = 1;
                    let boundary = serde_json::json!({
                        "op": "library",
                        "root": worlds[1].home.to_string_lossy(),
                    })
                    .to_string();
                    let read = held_read.clone().expect("held read");
                    writeln!(
                        input,
                        "{}",
                        serde_json::json!({"deliverBatch": [read, boundary]})
                    )
                    .expect("read boundary race");
                    true
                }
            }
            36 => {
                let host_reset = snap.draft.is_empty()
                    && !reader.contains("alpha two line")
                    && !reader.contains("Could not open that page.");
                if reader.contains("beta-only.md") && !reader.contains("alpha-only.md") {
                    true
                } else if host_reset {
                    opening = Some(OpenPath::new("raw/beta-only.md"));
                    false
                } else {
                    false
                }
            }
            37 => {
                active = 0;
                let boundary = serde_json::json!({
                    "op": "library",
                    "root": worlds[0].home.to_string_lossy(),
                })
                .to_string();
                writeln!(input, "{}", serde_json::json!({"deliver": boundary}))
                    .expect("return alpha after read race");
                true
            }
            38 => {
                let host_reset = snap.draft.is_empty()
                    && !reader.contains("alpha two line")
                    && !reader.contains("beta line");
                if reader.contains("alpha-only.md") && !reader.contains("beta-only.md") {
                    true
                } else if host_reset {
                    opening = Some(OpenPath::new("raw/alpha-only.md"));
                    false
                } else {
                    false
                }
            }
            39 => {
                opening = Some(OpenPath::new("pages/one.md"));
                true
            }
            40 => snap.draft == alpha_final,
            41 => {
                hold_search = true;
                hold_browse = true;
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"search":{"text":"alpha line"}})
                )
                .expect("search in flight");
                true
            }
            42 => {
                held_search.is_some() && {
                    active = 1;
                    let boundary = serde_json::json!({
                        "op": "library",
                        "root": worlds[1].home.to_string_lossy(),
                    })
                    .to_string();
                    let search = held_search.clone().expect("held search");
                    writeln!(
                        input,
                        "{}",
                        serde_json::json!({"deliverBatch": [search, boundary]})
                    )
                    .expect("search boundary race");
                    true
                }
            }
            43 => {
                !held_browse.is_empty()
                    && !reader.contains("alpha line")
                    && !reader.contains("Could not search.")
                    && {
                        hold_browse = false;
                        for browse in held_browse.drain(..) {
                            writeln!(input, "{}", serde_json::json!({"deliver": browse}))
                                .expect("beta browse");
                        }
                        true
                    }
            }
            44 => {
                active = 0;
                let boundary = serde_json::json!({
                    "op": "library",
                    "root": worlds[0].home.to_string_lossy(),
                })
                .to_string();
                writeln!(input, "{}", serde_json::json!({"deliver": boundary}))
                    .expect("return alpha after search race");
                true
            }
            45 => {
                let host_reset = snap.draft.is_empty()
                    && !reader.contains("alpha line")
                    && !reader.contains("beta line");
                if reader.contains("alpha-only.md") && !reader.contains("beta-only.md") {
                    true
                } else if host_reset {
                    opening = Some(OpenPath::new("raw/alpha-only.md"));
                    false
                } else {
                    false
                }
            }
            46 => {
                opening = Some(OpenPath::new("pages/one.md"));
                true
            }
            47 => snap.draft == alpha_final,
            _ => false,
        };
        if advance {
            phase += 1;
            if phase > 47 {
                let alpha_bytes = fs::read(worlds[0].home.join("pages/one.md")).unwrap_or_default();
                let beta_bytes = fs::read(worlds[1].home.join("pages/one.md")).unwrap_or_default();
                if alpha_bytes != alpha_final.as_bytes()
                    || beta_bytes != worlds[1].original.as_bytes()
                {
                    eprintln!("library save crossed or missed its root");
                    std::process::exit(1);
                }
                break;
            }
            if command_phase {
                snap = read_snap(&mut lines);
            }
            continue;
        }
        std::thread::sleep(Duration::from_millis(50));
        writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
        snap = read_snap(&mut lines);
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
}

/// Simulate only the external native gesture. A page post never invokes this operation.
/// Consume the latest staged command once and correlate both replies to that exact draft.
#[derive(Default)]
struct NativeSave {
    consumed: usize,
}

impl NativeSave {
    /// Require the current read and visible text before submitting to the real selected owner.
    /// Return the two JSON messages separately so the switch journey can delay settlement.
    fn take(&mut self, snap: &Snap, library: &mut ui_bridge::Library) -> [String; 2] {
        let staged = snap.posts[self.consumed..]
            .iter()
            .rev()
            .find(|post| post_op(post) == "draft")
            .expect("new native draft");
        self.consumed = snap.posts.len();
        let draft: serde_json::Value = serde_json::from_str(staged).unwrap();
        let read: serde_json::Value = serde_json::from_str(
            snap.posts
                .iter()
                .rev()
                .find(|post| post_op(post) == "read")
                .expect("current read"),
        )
        .unwrap();
        assert!(!draft["id"].is_null() && !read["id"].is_null());
        assert_eq!(
            draft["root"],
            ui_bridge::root(library).to_string_lossy().as_ref()
        );
        assert!(draft["dirty"].is_boolean());
        assert_eq!(draft["readId"], read["id"]);
        assert_eq!(draft["path"], read["path"]);
        assert_eq!(draft["command"]["op"], "saveText");
        assert_eq!(
            lf_view(draft["command"]["body"].as_str().unwrap()),
            snap.draft
        );
        let command = draft["command"].to_string();
        ui_bridge::bind_curator(library, &command).expect("native save");
        let reply = ui_bridge::answer(library, &command).expect("bound save reply");
        [
            serde_json::json!({"op":"saving", "id":draft["id"]}).to_string(),
            omni_shell_page::with_request_id(staged, reply),
        ]
    }

    /// Package a single external action for delivery in the Chromium driver.
    fn gesture(&mut self, snap: &Snap, library: &mut ui_bridge::Library) -> serde_json::Value {
        serde_json::json!({"deliverBatch": self.take(snap, library)})
    }
}

/// LF front matter, with CRLF only on the two body lines.
fn mixed_fixture(library_id: &str) -> String {
    let text = fixture_text(library_id);
    let close = text.rfind("---\n").expect("closing front matter");
    let header = &text[..close + 4];
    let body = text[close + 4..].replace('\n', "\r\n");
    format!("{header}{body}")
}

fn crlf_count(bytes: &[u8]) -> usize {
    bytes.windows(2).filter(|pair| pair == b"\r\n").count()
}

fn lf_view(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

struct EndingCase {
    path: &'static str,
    original: String,
    expected: String,
    marker: &'static str,
    op: &'static str,
    label: &'static str,
}

fn require_shape(label: &str, bytes: &str, len: usize, crlfs: usize) {
    let found = crlf_count(bytes.as_bytes());
    if bytes.len() != len || found != crlfs {
        eprintln!(
            "{label} shape drifted: {} bytes and {found} CRLFs",
            bytes.len()
        );
        std::process::exit(1);
    }
}

fn edited_view(op: &str, view: &str) -> String {
    match op {
        "bang" => format!("{view}!"),
        "third" => format!("{view}\nthird line"),
        "drop" => view.strip_suffix('\n').expect("final break").to_string(),
        "repeat" => view.replacen("repeat\n", "", 1),
        "paste" => view.replacen("second line", "added line\nadded line\nsecond line", 1),
        "undo" => view.to_string(),
        other => panic!("unknown ending op {other}"),
    }
}

fn ending_command(op: &str) -> serde_json::Value {
    let area = "textarea[aria-label=\"Page body\"]";
    match op {
        "bang" => serde_json::json!({"append": {"selector": area, "text": "!"}}),
        "third" => serde_json::json!({"append": {"selector": area, "text": "\nthird line"}}),
        "drop" => serde_json::json!({"backspace": true}),
        "repeat" => serde_json::json!({"deleteText": "repeat\n"}),
        "paste" => {
            serde_json::json!({"insertBefore": {"selector": area, "before": "second line", "text": "added line\nadded line\n"}})
        }
        "undo" => serde_json::json!({"undoDelete": "second line\n"}),
        other => panic!("unknown ending op {other}"),
    }
}

/// Publish the line-ending pages and require each saved byte string.
fn show_line_endings() {
    let work = env::temp_dir().join(format!("omni-shell-endings-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("endings dir");
    for name in ["cache", "history", "home", "scratch"] {
        let path = work.join(name);
        fs::create_dir(&path).expect("private dir");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    let work = work.canonicalize().expect("canonical");
    unsafe {
        env::set_var("OMNI_CACHE_DIR", work.join("cache"));
        env::set_var("OMNI_HISTORY_ROOT", work.join("history"));
    }
    let dir = work.join("library");
    let kb = omni_knowledge::KnowledgeBase::init(&dir, "Endings").expect("library");
    let library_id = kb.config.library_id.clone().expect("library id");
    let repo = work.join("history").join(&library_id);
    let crlf = mixed_fixture(&library_id);
    let mixed = mixed_fixture(&library_id);
    if crlf_count(crlf.as_bytes()) != 2 || crlf_count(mixed.as_bytes()) != 2 {
        eprintln!(
            "fixture delimiters drifted: crlf {} mixed {}",
            crlf_count(crlf.as_bytes()),
            crlf_count(mixed.as_bytes())
        );
        std::process::exit(1);
    }
    let unterminated = mixed
        .strip_suffix("\r\n")
        .expect("mixed ends with a CRLF")
        .to_string();
    let extended = format!("{unterminated}\r\nthird line");
    let section = mixed.rfind("# Section\r\n").expect("section");
    let header = &mixed[..section];
    let repeat = format!("{header}# Section\r\nrepeat\nrepeat\r\nthird line\r\n");
    let repeat_kept = format!("{header}# Section\r\nrepeat\r\nthird line\r\n");
    let crlf_saved = format!("{crlf}!");
    let mixed_saved = format!("{mixed}!");
    require_shape("crlf saved", &crlf_saved, 461, 2);
    require_shape("mixed saved", &mixed_saved, 461, 2);
    require_shape("extended", &extended, 470, 2);
    require_shape("trimmed", &unterminated, 458, 1);
    require_shape("repeat kept", &repeat_kept, 467, 3);
    let mixed_undo = format!("{header}# Section\r\nsecond line\nthird line\r\n");
    let pasted = crlf.replacen(
        "# Section\r\nsecond line",
        "# Section\r\nadded line\r\nadded line\r\nsecond line",
        1,
    );
    require_shape("mixed undo", &mixed_undo, 471, 2);
    require_shape("crlf page", &crlf, 460, 2);
    require_shape("crlf paste", &pasted, 484, 4);
    let index = "---\nokf_version: \"0.2\"\n---\n# Fixture navigation\n";
    let log = "# Fixture update log\n";
    let account = edit_account();
    publish_changes(
        account,
        &dir,
        &repo,
        &library_id,
        "endings-init",
        true,
        &[
            ("pages/crlf.md", crlf.as_str()),
            ("pages/mixed.md", mixed.as_str()),
            ("pages/extend.md", unterminated.as_str()),
            ("pages/trim.md", mixed.as_str()),
            ("pages/repeat.md", repeat.as_str()),
            ("pages/paste.md", crlf.as_str()),
            ("pages/crlf-undo.md", crlf.as_str()),
            ("pages/mixed-undo.md", mixed_undo.as_str()),
            ("pages/index.md", index),
            ("pages/log.md", log),
        ],
    );
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/editor.js"),
    )
    .expect("editor");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("css");
    let world = EditWorld {
        home: dir,
        repo,
        library_id,
        original: crlf.clone(),
        winner: crlf.clone(),
    };
    let mut library = ui_bridge::open(&world.home).expect("open");
    let cases = [
        EndingCase {
            path: "pages/crlf.md",
            original: crlf.clone(),
            expected: crlf_saved,
            marker: "second line",
            op: "bang",
            label: "chromium harness kept every CRLF",
        },
        EndingCase {
            path: "pages/mixed.md",
            original: mixed.clone(),
            expected: mixed_saved,
            marker: "second line",
            op: "bang",
            label: "chromium harness kept the body CRLFs",
        },
        EndingCase {
            path: "pages/extend.md",
            original: unterminated.clone(),
            expected: extended,
            marker: "second line",
            op: "third",
            label: "chromium harness kept the inserted break",
        },
        EndingCase {
            path: "pages/trim.md",
            original: mixed,
            expected: unterminated,
            marker: "second line",
            op: "drop",
            label: "chromium harness dropped the final break",
        },
        EndingCase {
            path: "pages/repeat.md",
            original: repeat,
            expected: repeat_kept,
            marker: "repeat",
            op: "repeat",
            label: "chromium harness kept the surviving CRLF",
        },
        EndingCase {
            path: "pages/paste.md",
            original: crlf.clone(),
            expected: pasted,
            marker: "second line",
            op: "paste",
            label: "chromium harness kept the pasted CRLFs",
        },
        EndingCase {
            path: "pages/crlf-undo.md",
            original: crlf.clone(),
            expected: crlf,
            marker: "second line",
            op: "undo",
            label: "chromium harness undid the all-CRLF deletion",
        },
        EndingCase {
            path: "pages/mixed-undo.md",
            original: mixed_undo.clone(),
            expected: mixed_undo,
            marker: "third line",
            op: "undo",
            label: "chromium harness undid the mixed deletion",
        },
    ];
    prove_line_endings(&work, &world, &mut library, &cases);
    println!("chromium harness kept the original line endings");
    let _ = fs::remove_dir_all(&work);
}

/// Apply each edit in Chromium and compare the installed bytes with its independent fixture.
fn prove_line_endings(
    dir: &Path,
    world: &EditWorld,
    library: &mut ui_bridge::Library,
    cases: &[EndingCase],
) {
    let page = omni_shell_page::document();
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    let page = page.replacen("<head>", stub, 1);
    let html = dir.join("endings.html");
    fs::write(&html, page).expect("html");
    let profile = dir.join("profile-endings");
    fs::create_dir_all(&profile).expect("profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--window-size=1100,800",
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(&driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node");
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let deadline = Instant::now();
    let mut page_index = 0usize;
    let mut opening: Option<OpenPath> = None;
    let mut phase = 0u8;
    let mut failed = false;
    let mut page_ok = true;
    let mut save_seen = false;
    let mut save = NativeSave::default();
    loop {
        if deadline.elapsed() > Duration::from_secs(240) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("line-ending harness timed out on page {page_index} phase {phase}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            if let Some(reply) = reply_for(library, &post) {
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        if page_index >= cases.len() {
            break;
        }
        let case = &cases[page_index];
        let view = lf_view(&case.original);
        let typed = edited_view(case.op, &view);
        let expected = case.expected.as_bytes();
        let saved_path = world.home.join(case.path);
        if let Some(open) = opening.as_mut() {
            match open.step(&mut input, &snap.shown.buttons) {
                OpenStep::Command => {
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Waiting => {
                    std::thread::sleep(Duration::from_millis(50));
                    writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Done => opening = None,
            }
        }
        let command_phase = matches!(phase, 0 | 4 | 6 | 8);
        let advance = match phase {
            0 => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"viewport": {"width": 1100, "height": 800}})
                )
                .expect("viewport");
                true
            }
            1 => true,
            2 => {
                opening = Some(OpenPath::new(case.path));
                true
            }
            3 => {
                snap.shown.reader.contains("Edit")
                    && snap.shown.reader.contains(case.marker)
                    && !snap.shown.reader.contains("x-kept: yes")
            }
            4 => {
                writeln!(input, "{}", serde_json::json!({"click": "Edit"})).expect("edit");
                true
            }
            5 => snap.draft == view && snap.draft.contains("x-kept: yes"),
            6 => {
                writeln!(input, "{}", ending_command(case.op)).expect("edit");
                true
            }
            7 => snap.draft == typed,
            8 => {
                if case.op == "undo" {
                    assert!(!snap.shown.reader.contains("Unsaved"));
                    let [saving, reply] = save.take(&snap, library);
                    let receipt: serde_json::Value = serde_json::from_str(&reply).unwrap();
                    assert_eq!(receipt["op"], "saveText");
                    assert_eq!(receipt["changed"], false);
                    assert_eq!(receipt["content_digest"], hex_sha(case.original.as_bytes()));
                    writeln!(
                        input,
                        "{}",
                        serde_json::json!({"deliverBatch":[saving,reply]})
                    )
                    .expect("save restored draft");
                } else {
                    writeln!(input, "{}", save.gesture(&snap, library))
                        .expect("native save with original terminators");
                }
                save_seen = true;
                true
            }
            9 => {
                let bytes = fs::read(&saved_path).unwrap_or_default();
                if bytes == expected {
                    true
                } else if save_seen {
                    eprintln!(
                        "{} save changed the delimiters: got {} bytes and {} CRLFs, expected {} bytes and {} CRLFs",
                        case.path,
                        bytes.len(),
                        crlf_count(&bytes),
                        expected.len(),
                        crlf_count(expected)
                    );
                    page_ok = false;
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
        if advance {
            phase += 1;
            if phase > 9 {
                if page_ok {
                    println!("{}", case.label);
                } else {
                    failed = true;
                    page_ok = true;
                }
                page_index += 1;
                phase = 1;
                save_seen = false;
            } else if command_phase {
                snap = read_snap(&mut lines);
            }
            continue;
        }
        std::thread::sleep(Duration::from_millis(50));
        writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
        snap = read_snap(&mut lines);
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
    if failed {
        std::process::exit(1);
    }
}

/// The settings screen reported a complete lexical refresh with embeddings off and a file count.
fn settings_refreshed(shown: &Shown) -> bool {
    shown.settings.contains("Index refreshed.")
        && shown.settings.contains("Embeddings off.")
        && shown.settings.contains(" files.")
        && !shown.settings.contains(" 0 files.")
        && !shown.settings.contains("Refresh failed.")
}

/// Change a fixture, refresh from the settings screen, and require the new text to be searchable.
fn show_lexical_refresh() {
    let work = env::temp_dir().join(format!("omni-shell-settings-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("settings dir");
    let cache = work.join("cache");
    fs::create_dir(&cache).expect("cache");
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).expect("cache mode");
    unsafe {
        env::set_var("OMNI_CACHE_DIR", &cache);
    }
    let dir = work.join("library");
    omni_knowledge::KnowledgeBase::init(&dir, "Settings").expect("library");
    fs::write(dir.join("raw/hello.md"), "bridge raw hello\n").expect("hello");
    note(&dir, "raw/kept.md", "note", "servedtoken\n");
    let library = ui_bridge::open(&dir).expect("open");
    let indexed = ui_settings::refresh(&library, ui_settings::WALL_MILLIS).expect("seed index");
    assert!(indexed.complete && !indexed.embeddings && indexed.files > 0);
    note(&dir, "raw/added.md", "note", "settingsrefreshtoken\n");
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/reader.js"),
    )
    .expect("reader");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("css");
    let shown = drive_settings(&work, &library);
    if !settings_refreshed(&shown)
        || !shown.hits.contains("settingsrefreshtoken")
        || !shown.hits.contains("raw/added.md")
        || shown.reader.contains("Import file")
    {
        eprintln!("settings refresh did not make the changed fixture searchable\n{shown:?}");
        std::process::exit(1);
    }
    println!("chromium harness refreshed the changed fixture and found it with embeddings off");
    let _ = fs::remove_dir_all(&work);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsStage {
    List,
    Miss,
    Refresh,
    Hit,
}

/// Drive the settings screen: the new fixture misses, Refresh index publishes it, then search hits.
fn drive_settings(dir: &Path, library: &ui_bridge::Library) -> Shown {
    let page = omni_shell_page::document();
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    let page = page.replacen("<head>", stub, 1);
    let html = dir.join("settings.html");
    fs::write(&html, page).expect("html");
    let profile = dir.join("profile-settings");
    fs::create_dir_all(&profile).expect("profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--window-size=1280,800",
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("node");
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let mut searched = false;
    let mut stage = SettingsStage::List;
    let mut opening = Some(OpenPath::new("raw"));
    let deadline = Instant::now();
    loop {
        if deadline.elapsed() > Duration::from_secs(120) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("harness timed out before settings refresh finished\n{snap:?}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            if post.contains("\"op\":\"search\"") {
                searched = true;
            }
            if let Some(reply) = reply_for(library, &post) {
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        if let Some(open) = opening.as_mut() {
            match open.step(&mut input, &snap.shown.buttons) {
                OpenStep::Command => {
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Waiting => {
                    std::thread::sleep(Duration::from_millis(50));
                    writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                    snap = read_snap(&mut lines);
                    continue;
                }
                OpenStep::Done => opening = None,
            }
        }
        match stage {
            SettingsStage::List
                if snap.shown.buttons.iter().any(|button| button == "hello.md")
                    && snap.shown.buttons.iter().any(|button| button == "added.md") =>
            {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"search":{"text":"settingsrefreshtoken", "sources":true}})
                )
                .expect("search before refresh");
                snap = read_snap(&mut lines);
                stage = SettingsStage::Miss;
            }
            SettingsStage::Miss
                if searched
                    && snap.shown.hits.is_empty()
                    && snap.shown.reader.contains("No matches.")
                    && snap.shown.query == "settingsrefreshtoken" =>
            {
                writeln!(input, "{}", serde_json::json!({"press": "#omni-refresh"}))
                    .expect("refresh");
                snap = read_snap(&mut lines);
                stage = SettingsStage::Refresh;
            }
            SettingsStage::Refresh if settings_refreshed(&snap.shown) => {
                writeln!(input, "{}", serde_json::json!({"click": "Search pages"})).expect("again");
                snap = read_snap(&mut lines);
                stage = SettingsStage::Hit;
            }
            SettingsStage::Hit
                if snap.shown.hits.contains("settingsrefreshtoken")
                    && snap.shown.hits.contains("raw/added.md")
                    && settings_refreshed(&snap.shown) =>
            {
                break;
            }
            _ => {
                std::thread::sleep(Duration::from_millis(50));
                writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
                snap = read_snap(&mut lines);
            }
        }
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
    snap.shown
}

fn note(dir: &Path, rel: &str, tags: &str, body: &str) {
    fs::write(dir.join(rel), format!("---\ntags: [{tags}]\n---\n{body}")).expect("note");
}

fn chromium_bin() -> String {
    for name in ["chromium", "chromium-browser", "google-chrome"] {
        if Command::new(name).arg("--version").output().is_ok() {
            return name.to_owned();
        }
    }
    eprintln!("chromium is not installed");
    std::process::exit(2);
}

fn html_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// Render grep hits, then the same needle with tag intersection.
///
/// The first reply keeps files that contain the needle and drops a file that does not.
/// The second reply keeps a file with every tag and drops a file that misses one.
/// Governed snippets stay out of both replies. The lifecycle control stays hidden.
fn show_filter_hits() {
    let work = env::temp_dir().join(format!("omni-shell-filters-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).expect("filter dir");
    let cache = work.join("cache");
    fs::create_dir(&cache).expect("cache");
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).expect("cache mode");
    unsafe {
        env::set_var("OMNI_CACHE_DIR", &cache);
    }
    let dir = work.join("library");
    omni_knowledge::KnowledgeBase::init(&dir, "Filters").expect("library");
    fs::write(dir.join("raw/hello.md"), "bridge raw hello\n").expect("raw");
    fs::write(dir.join("pages/home.md"), "GOVERNED-BODY-B\n").expect("home");
    note(&dir, "raw/yes.md", "alpha, beta", "positive needle\n");
    note(&dir, "raw/missing-tag.md", "alpha", "positive needle\n");
    note(&dir, "raw/missing-needle.md", "alpha, beta", "quiet line\n");
    note(
        &dir,
        "pages/change.md",
        "alpha, beta",
        "positive needle GOVERNED-SNIPPET-B\n",
    );
    let kb = omni_knowledge::KnowledgeBase::open(&dir).expect("open fixture");
    omni_knowledge::mcp_native::index_cli(&kb, &omni_knowledge::IndexOptions::default())
        .expect("publish native fixture corpus");
    fs::write(
        work.join("reader.js"),
        include_str!("../../reader/dist/reader.js"),
    )
    .expect("reader.js");
    fs::write(
        work.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    )
    .expect("reader.css");
    let page = omni_shell_page::document();
    if page.contains("omni-lifecycle") || page.contains("openkit_status") {
        eprintln!("lifecycle field filter was shown without a query projection");
        std::process::exit(1);
    }
    let library = ui_bridge::open(&dir).expect("open");
    let stub = "<head><script>window.__posts=[];window.nsh={postMessage:function(data){window.__posts.push(String(data));}};</script>";
    let page = page.replacen("<head>", stub, 1);
    let html = work.join("filters.html");
    fs::write(&html, page).expect("html");
    let profile = work.join("profile-filters");
    fs::create_dir_all(&profile).expect("profile");
    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let user_data = format!("--user-data-dir={}", profile.display());
    let mut browser = Command::new(&chromium)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--no-sandbox",
            "--window-size=1280,800",
            "--remote-debugging-port=0",
            "--remote-allow-origins=*",
            user_data.as_str(),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let port_file = profile.join("DevToolsActivePort");
    let started = Instant::now();
    while !port_file.exists() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("chromium did not open a debugging port");
            std::process::exit(2);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let node = env::var("NODE").unwrap_or_else(|_| "node".into());
    let driver = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("drive.mjs");
    let mut drive = Command::new(node)
        .arg(driver)
        .arg(&port_file)
        .arg(html_url(&html))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap_or_else(|error| {
            eprintln!("node failed to start: {error}");
            std::process::exit(2);
        });
    let mut input = drive.stdin.take().expect("stdin");
    let output = drive.stdout.take().expect("stdout");
    let mut lines = BufReader::new(output).lines();
    let mut snap = read_snap(&mut lines);
    let mut seen = 0usize;
    let mut phase = 0u8;
    let mut unfiltered = None;
    let deadline = Instant::now();
    loop {
        if deadline.elapsed() > Duration::from_secs(45) {
            let _ = browser.kill();
            let _ = browser.wait();
            eprintln!("filter harness timed out at phase {phase}\n{snap:?}");
            std::process::exit(1);
        }
        while seen < snap.posts.len() {
            let post = snap.posts[seen].clone();
            seen += 1;
            if let Some(reply) = reply_for(&library, &post) {
                if phase == 2 && post_op(&post) == "search" {
                    unfiltered = Some(reply);
                    continue;
                }
                writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
                snap = read_snap(&mut lines);
            }
        }
        let advance = match phase {
            0 => {
                writeln!(input, "{}", serde_json::json!({"search": {"text":"positive needle", "grep":true, "sources":true}})).expect("grep");
                true
            }
            1 if grep_positive(&snap.shown) && grep_negative(&snap.shown) => {
                let search: serde_json::Value = serde_json::from_str(
                    snap.posts
                        .iter()
                        .rev()
                        .find(|p| post_op(p) == "search")
                        .expect("grep search"),
                )
                .unwrap();
                assert_eq!(search["methods"], serde_json::json!(["regex"]));
                // Ordinary libraries have no opt-in. They must not request a governed override.
                assert_eq!(search["include_sources"], false);
                assert_eq!(search["include_inactive"], false);
                println!("chromium harness showed the grep positive hit");
                println!("chromium harness showed the grep negative hit");
                writeln!(input, "{}", serde_json::json!({"click":"Search pages"})).expect("repeat");
                true
            }
            2 if unfiltered.is_some() => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"key": {"selector": "#omni-tags", "text": "alpha, beta", "enter": true}})
                )
                .expect("tags");
                true
            }
            3 if form_hits(&snap.shown) => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"deliver":unfiltered.take().unwrap()})
                )
                .expect("late unfiltered result");
                true
            }
            4 if form_hits(&snap.shown) => {
                assert_eq!(snap.shown.tags, "alpha, beta");
                assert!(!snap.shown.reader.contains("openkit_status"));
                println!("chromium harness showed the tag intersection positive hit");
                println!("chromium harness showed the tag intersection negative hit");
                println!("chromium harness kept the lifecycle field filter hidden");
                break;
            }
            _ => false,
        };
        if advance {
            phase += 1;
            snap = read_snap(&mut lines);
            continue;
        }
        std::thread::sleep(Duration::from_millis(50));
        writeln!(input, "{}", serde_json::json!({"snap": true})).expect("snap");
        snap = read_snap(&mut lines);
    }
    writeln!(input, "{}", serde_json::json!({"exit": true})).expect("exit");
    let _ = drive.wait();
    let _ = browser.kill();
    let _ = browser.wait();
    let _ = fs::remove_dir_all(&work);
}

/// Files that contain the grep text, before any tag is applied.
fn grep_positive(shown: &Shown) -> bool {
    let hits = shown.hits.as_str();
    hits.contains("raw/yes.md")
        && hits.contains("raw/missing-tag.md")
        && hits.contains("positive needle")
        && shown.reader.contains("Coverage")
        && shown.reader.contains("Limit")
}

/// A file that does not contain the grep text, and governed snippets, stay out of the reply.
fn grep_negative(shown: &Shown) -> bool {
    let hits = shown.hits.as_str();
    !hits.contains("missing-needle")
        && !hits.contains("GOVERNED-SNIPPET-B")
        && !hits.contains("GOVERNED-BODY-B")
        && !hits.contains("published")
}
