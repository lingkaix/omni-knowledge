//! One NSH window. The WebView loads the shell page and answers scoped reads.
//!
//! `nsh.json` `"root"` names [`Shell`]. Import and Edit stay out of this crate.
//! `--root` selects the one library. `OMNI_BRIDGE_DISCONNECT` posts nothing.
//! `OMNI_BRIDGE_PROOF` receives the page echo, then the process exits.

use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;

/// Components packaged with the shell.
#[native_module("omni-shell/native")]
fn native(registry: &mut Registry) {
    registry.register::<Shell>();
}

/// The desktop root. It declares one window, which is what NSH 0.8 shows.
#[component]
pub fn Shell() -> impl IntoElement {
    app_window().id("main").content(|| window_content())
}

fn window_content() -> impl IntoElement {
    let web = element_ref();
    view().flex_1().child(
        web_view_html(omni_shell_page::document(), Some(&reader_base()))
            .element_ref(&web)
            .flex_1()
            .on_message(move |data: &str| {
                if std::env::var_os("OMNI_BRIDGE_DISCONNECT").is_some() {
                    return;
                }
                if let Some(reply) = settings_reply(data)
                    .or_else(|| filter_reply(data))
                    .or_else(|| bridge_reply(data))
                {
                    web.post_message(reply);
                } else if let Some(reply) = omni_shell_page::reply(data) {
                    web.post_message(reply);
                }
                if let Ok(path) = std::env::var("OMNI_BRIDGE_PROOF")
                    && data.contains("\"op\":\"seen\"")
                    && data.contains("ungoverned_source")
                {
                    let _ = std::fs::write(path, data);
                    std::process::exit(0);
                }
            }),
    )
}

fn reader_base() -> String {
    let dir = std::env::temp_dir().join("omni-shell-reader");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(
        dir.join("reader.js"),
        include_str!("../../reader/dist/reader.js"),
    );
    let _ = std::fs::write(
        dir.join("reader.css"),
        include_str!("../../reader/dist/reader.css"),
    );
    format!("file://{}/", dir.display())
}

fn settings_reply(data: &str) -> Option<String> {
    let root = library_root()?;
    let library = ui_bridge::open(&root).ok()?;
    let reply = ui_settings::answer(&library, data)?;
    Some(omni_shell_page::with_request_id(data, reply))
}

fn filter_reply(data: &str) -> Option<String> {
    let root = library_root()?;
    let library = ui_bridge::open(&root).ok()?;
    let reply = ui_filters::answer(&library, data)?;
    Some(omni_shell_page::with_request_id(data, reply))
}

fn bridge_reply(data: &str) -> Option<String> {
    let root = library_root()?;
    let library = ui_bridge::open(&root).ok()?;
    let reply = ui_bridge::answer(&library, data)?;
    Some(omni_shell_page::with_request_id(data, reply))
}

/// `--root` from the launch line wins. `OMNI_LIBRARY` is only the fallback.
pub fn library_root() -> Option<std::path::PathBuf> {
    library_root_from(
        &std::env::args().collect::<Vec<_>>(),
        std::env::var_os("OMNI_LIBRARY").as_deref(),
    )
}

pub fn library_root_from(
    args: &[String],
    env_root: Option<&std::ffi::OsStr>,
) -> Option<std::path::PathBuf> {
    let mut rest = args.iter().skip(1);
    while let Some(arg) = rest.next() {
        if let Some(path) = arg.strip_prefix("--root=") {
            if !path.is_empty() {
                return Some(std::path::PathBuf::from(path));
            }
        }
        if arg == "--root" {
            return rest.next().map(std::path::PathBuf::from);
        }
    }
    env_root.map(std::path::PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::library_root_from;

    #[test]
    fn launch_line_reads_the_named_fixture_not_the_environment() {
        let dir = std::env::temp_dir().join(format!(
            "omni-launch-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        omni_knowledge::KnowledgeBase::init(&dir, "Launch").unwrap();
        std::fs::write(dir.join("raw/hello.md"), "launch fixture hello\n").unwrap();
        let line = format!("OmniKnowledge --root {}", dir.display());
        let mut args = vec!["OmniKnowledge".to_owned(), "--root".to_owned()];
        args.push(dir.display().to_string());
        assert_eq!(line, args.join(" "));
        let root = library_root_from(&args, Some(std::ffi::OsStr::new("/library/other"))).unwrap();
        assert_eq!(root, dir);
        let library = ui_bridge::open(&root).unwrap();
        let reply = ui_bridge::answer(&library, r#"{"op":"read","path":"raw/hello.md"}"#).unwrap();
        assert!(reply.contains("launch fixture hello"), "{reply}");
        assert!(reply.contains("ungoverned_source"), "{reply}");
        assert!(!reply.contains("published"), "{reply}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
