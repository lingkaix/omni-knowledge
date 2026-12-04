//! Chromium runs the shell page and drives it the way a person would.
//!
//! Replies are computed after the page posts. The harness reads rendered nodes,
//! not the script that delivered them.

use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let mut args = env::args().skip(1);
    if args.next().as_deref() == Some("--init-fixture") {
        let dir = PathBuf::from(args.next().expect("fixture path"));
        omni_knowledge::KnowledgeBase::init(&dir, "Bridge").expect("init");
        return;
    }
    let work = env::temp_dir().join(format!("omni-shell-harness-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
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
    let shown = drive(&work, &library, false);
    assert_shown(&shown);
    let hidden = drive(&work, &library, true);
    if hidden.ready.contains("bridge raw hello") || hidden.hits.contains("raw/yes.md") {
        eprintln!("disconnected rendering still showed the replies\n{hidden:?}");
        std::process::exit(1);
    }
    println!("chromium harness showed the raw original");
    println!("chromium harness showed the positive filter hits");
    println!("chromium harness showed the ungoverned pages");
    println!("chromium harness showed the search hit");
    let _ = fs::remove_dir_all(&work);
}

#[derive(Debug)]
struct Shown {
    ready: String,
    hits: String,
    reader: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    List,
    Body,
    Hits,
    Search,
}

fn drive(dir: &Path, library: &ui_bridge::Library, disconnect: bool) -> Shown {
    let mut page = omni_shell_page::document();
    if disconnect {
        page = page.replace(
            "window.addEventListener('message'",
            "window.addEventListener('message-disconnected'",
        );
    }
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
        if started.elapsed() > Duration::from_secs(10) {
            let _ = browser.kill();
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
    let mut stage = Stage::List;
    let deadline = Instant::now();
    loop {
        if deadline.elapsed() > Duration::from_secs(40) {
            let _ = browser.kill();
            eprintln!("harness timed out before the reader finished\n{snap:?}");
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
        if disconnect
            && seen >= snap.posts.len()
            && snap
                .posts
                .iter()
                .any(|post| post.contains("\"op\":\"read\""))
            && !snap.shown.ready.contains("bridge raw hello")
            && !snap.shown.hits.contains("raw/yes.md")
        {
            break;
        }
        match stage {
            Stage::List if listed(&snap.shown) => {
                writeln!(input, "{}", serde_json::json!({"click": "raw/hello.md"})).expect("click");
                snap = read_snap(&mut lines);
                stage = Stage::Body;
            }
            Stage::Body if snap.shown.reader.contains("bridge raw hello") => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"key": {"selector": "#omni-grep", "text": "positive needle", "enter": false}})
                )
                .expect("grep");
                let _ = read_snap(&mut lines);
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"key": {"selector": "#omni-tags", "text": "alpha, beta", "enter": true}})
                )
                .expect("tags");
                snap = read_snap(&mut lines);
                stage = Stage::Hits;
            }
            Stage::Hits if form_hits(&snap.shown) => {
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({"key": {"selector": "#knowledge-ui input", "text": "positive needle", "enter": true}})
                )
                .expect("search");
                snap = read_snap(&mut lines);
                stage = Stage::Search;
            }
            Stage::Search if search_hit(&snap.shown) && form_hits(&snap.shown) => break,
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
    snap.shown
}

fn assert_shown(shown: &Shown) {
    if !shown.ready.contains("bridge raw hello")
        || !shown.ready.contains("ungoverned_source")
        || shown.ready.contains("GOVERNED-BODY-B")
        || shown.ready.contains("published")
        || !shown.reader.contains("Search pages")
        || !shown.reader.contains("raw/yes.md")
        || !shown.reader.contains("positive needle")
        || !shown.reader.contains("missing-tag")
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
}

fn read_snap(lines: &mut impl Iterator<Item = std::io::Result<String>>) -> Snap {
    let line = lines.next().transpose().expect("line").expect("snapshot");
    let value: serde_json::Value = serde_json::from_str(&line).unwrap_or(serde_json::Value::Null);
    Snap {
        posts: posts_of(&line),
        shown: Shown {
            ready: text_at(&value, "/nodes/ready"),
            hits: text_at(&value, "/nodes/hits"),
            reader: text_at(&value, "/nodes/reader"),
        },
    }
}

fn text_at(value: &serde_json::Value, pointer: &str) -> String {
    value
        .pointer(pointer)
        .and_then(|item| item.as_str())
        .unwrap_or("")
        .to_owned()
}

fn reply_for(library: &ui_bridge::Library, post: &str) -> Option<String> {
    let reply = ui_filters::answer(library, post).or_else(|| ui_bridge::answer(library, post))?;
    Some(omni_shell_page::with_request_id(post, reply))
}

fn listed(shown: &Shown) -> bool {
    shown.reader.contains("raw/hello.md")
        && shown.reader.contains("raw/yes.md")
        && !shown.reader.contains("GOVERNED-BODY-B")
        && !shown.reader.contains("pages/home.md")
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

fn search_hit(shown: &Shown) -> bool {
    shown.reader.contains("raw/yes.md")
        && shown.reader.contains("missing-tag")
        && shown.reader.contains("positive needle")
        && shown.reader.contains("Search pages")
        && !shown.reader.contains("GOVERNED-SNIPPET-B")
        && !shown.reader.contains("Import file")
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

fn html_url(path: &PathBuf) -> String {
    format!("file://{}", path.display())
}
