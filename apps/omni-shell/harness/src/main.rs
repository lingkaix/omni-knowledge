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
    let _ = fs::remove_dir_all(&work);
}

#[derive(Debug)]
struct Shown {
    ready: String,
    hits: String,
    reader: String,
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
    let first = lines.next().transpose().expect("line").expect("posts");
    let posts = posts_of(&first);
    let read = posts
        .iter()
        .find(|post| post.contains("\"op\":\"read\""))
        .cloned()
        .unwrap_or_default();
    if let Some(reply) = ui_bridge::answer(library, &read) {
        writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver");
    }
    writeln!(
        input,
        "{}",
        serde_json::json!({"filter": {"grep": "positive needle", "tags": "alpha, beta"}})
    )
    .expect("filter");
    let second = lines
        .next()
        .transpose()
        .expect("line")
        .expect("filter posts");
    let filter_posts = posts_of(&second);
    let filter = filter_posts
        .iter()
        .find(|post| post.contains("\"op\":\"filter\""))
        .cloned()
        .unwrap_or_default();
    if let Some(reply) = ui_filters::answer(library, &filter) {
        writeln!(input, "{}", serde_json::json!({"deliver": reply})).expect("deliver hits");
    }
    writeln!(input, "{}", serde_json::json!({"nodes": true})).expect("nodes");
    let third = lines.next().transpose().expect("line").expect("nodes");
    let _ = drive.wait();
    let _ = browser.kill();
    let value: serde_json::Value = serde_json::from_str(&third).unwrap_or(serde_json::Value::Null);
    Shown {
        ready: value
            .pointer("/nodes/ready")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_owned(),
        hits: value
            .pointer("/nodes/hits")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_owned(),
        reader: value
            .pointer("/nodes/reader")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_owned(),
    }
}

fn assert_shown(shown: &Shown) {
    if !shown.ready.contains("bridge raw hello")
        || !shown.ready.contains("ungoverned_source")
        || shown.ready.contains("GOVERNED-BODY-B")
        || shown.ready.contains("published")
        || !shown.hits.contains("raw/yes.md")
        || shown.hits.contains("missing-tag")
        || shown.hits.contains("missing-needle")
        || shown.hits.contains("GOVERNED-BODY-B")
        || shown.hits.contains("GOVERNED-SNIPPET-B")
        || shown.hits.contains("published")
        || !shown.reader.contains("Search pages")
        || shown.reader.contains("Import file")
    {
        eprintln!("rendered nodes did not show the reader\n{shown:?}");
        std::process::exit(1);
    }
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
