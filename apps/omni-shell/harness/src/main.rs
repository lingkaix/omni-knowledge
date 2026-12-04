//! Chromium runs the shell page against one fixture library.
//!
//! The adapter supplies the reply. Chromium has no NSH and no WebKit.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let dir = env::temp_dir().join(format!("omni-shell-harness-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("raw")).expect("fixture");
    fs::create_dir_all(dir.join("pages")).expect("fixture");
    fs::write(
        dir.join("omni-knowledge.json"),
        r#"{"name":"Bridge","text_root":"pages"}"#,
    )
    .expect("marker");
    fs::write(dir.join("raw/hello.md"), "bridge raw hello\n").expect("raw");
    fs::write(dir.join("pages/home.md"), "GOVERNED-BODY-B\n").expect("home");
    note(&dir, "raw/yes.md", "alpha, beta", "positive needle\n");
    note(&dir, "raw/missing-tag.md", "alpha", "positive needle\n");
    note(&dir, "raw/missing-needle.md", "alpha, beta", "quiet line\n");
    note(&dir, "loose.md", "alpha, beta", "positive needle\n");

    let library = ui_bridge::open(&dir).expect("open");
    let reply =
        ui_bridge::answer(&library, r#"{"op":"read","path":"raw/hello.md"}"#).expect("reply");
    let filter = ui_filters::answer(
        &library,
        r#"{"op":"filter","grep":"positive needle","tags":["alpha","beta"]}"#,
    )
    .expect("filter");
    let quoted = serde_json::to_string(&reply).expect("quote");
    let quoted_filter = serde_json::to_string(&filter).expect("quote filter");
    let injection = format!(
        "<script>\nwindow.nsh = {{ postMessage: function (data) {{ document.documentElement.setAttribute('data-echo', data); }} }};\nwindow.dispatchEvent(new MessageEvent('message', {{ data: {quoted} }}));\nwindow.dispatchEvent(new MessageEvent('message', {{ data: {quoted_filter} }}));\n</script>\n</html>\n"
    );
    let page = omni_shell_page::document().replacen("</html>\n", &injection, 1);
    let html = dir.join("page.html");
    fs::write(&html, page).expect("html");

    let chromium = env::var("CHROMIUM").unwrap_or_else(|_| chromium_bin());
    let output = Command::new(&chromium)
        .args([
            "--headless",
            "--disable-gpu",
            "--no-sandbox",
            "--virtual-time-budget=2000",
            "--dump-dom",
        ])
        .arg(html_url(&html))
        .output()
        .unwrap_or_else(|error| {
            eprintln!("chromium failed to start: {error}");
            std::process::exit(2);
        });
    let dom = String::from_utf8_lossy(&output.stdout);
    let err = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        eprintln!("chromium exit {}\n{err}", output.status);
        std::process::exit(output.status.code().unwrap_or(1));
    }
    if !dom.contains("bridge raw hello")
        || dom.contains("GOVERNED-BODY-B")
        || dom.contains("published")
        || !dom.contains("ungoverned_source")
        || !dom.contains("omni-grep")
        || !dom.contains("omni-tags")
        || dom.contains("omni-lifecycle")
        || dom.contains("openkit_status")
        || !dom.contains("raw/yes.md")
        || !dom.contains("loose.md")
        || dom.contains("missing-tag")
        || dom.contains("missing-needle")
    {
        eprintln!("chromium dom did not show the raw original and the filter hits\n{dom}");
        std::process::exit(1);
    }
    println!("chromium harness showed the raw original");
    println!("chromium harness showed the positive filter hits");
    let _ = fs::remove_dir_all(&dir);
}

fn note(dir: &std::path::Path, rel: &str, tags: &str, body: &str) {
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
