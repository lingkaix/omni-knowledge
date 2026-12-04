//! One NSH window. The WebView loads the shell page and answers scoped reads.
//!
//! `nsh.json` `"root"` names [`Shell`]. Import and Edit stay out of this crate.
//! `--root` selects the one library. `OMNI_BRIDGE_DISCONNECT` posts nothing.
//! `OMNI_BRIDGE_PROOF` receives the page echo, then the process exits.

use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;
use nsh_core::web_resource::{WebResource, WebResourceRequest};

/// Components packaged with the shell.
#[native_module("omni-shell/native")]
fn native(registry: &mut Registry) {
    registry.register::<Shell>();
}

/// The desktop root. It declares one window, which is what NSH 0.8 shows.
#[component]
pub fn Shell() -> impl IntoElement {
    app_window().id("main").content(window_content)
}

/// Mount the reader and route messages between the page and the selected library.
fn window_content() -> impl IntoElement {
    let web = element_ref();
    view().flex_1().child(
        web_view_html(omni_shell_page::bundled_document(), None)
            .url_scheme(omni_shell_page::READER_SCHEME, serve_reader_asset)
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

/// Respond to GET requests for the two compiled reader assets using their exact bytes.
fn serve_reader_asset(request: WebResourceRequest) {
    if request.method() != "GET" {
        request.fail();
        return;
    }
    let (mime, bytes): (&str, &[u8]) = match request
        .url()
        .strip_prefix(omni_shell_page::READER_ASSET_BASE)
    {
        Some("reader.js") => (
            "text/javascript",
            include_bytes!("../../reader/dist/reader.js"),
        ),
        Some("reader.css") => ("text/css", include_bytes!("../../reader/dist/reader.css")),
        _ => {
            request.fail();
            return;
        }
    };
    request.respond(WebResource::new(mime, bytes));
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
        if let Some(path) = arg.strip_prefix("--root=")
            && !path.is_empty()
        {
            return Some(std::path::PathBuf::from(path));
        }
        if arg == "--root" {
            return rest.next().map(std::path::PathBuf::from);
        }
    }
    env_root.map(std::path::PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::{WebResourceRequest, library_root_from, serve_reader_asset};

    /// The NSH handler returns exact build assets with their media types and refuses other requests.
    #[test]
    fn reader_scheme_serves_only_the_bundled_assets() {
        let request = |method, url| {
            let (reply, received) = std::sync::mpsc::channel();
            let (request, _cancel) = WebResourceRequest::new(url, method, move |resource| {
                reply.send(resource).unwrap();
            });
            serve_reader_asset(request);
            received.try_recv().expect("synchronous scheme response")
        };
        let script = request("GET", "omni-reader://bundle/reader.js").unwrap();
        assert_eq!(&*script.mime_type, "text/javascript");
        assert_eq!(
            &*script.bytes,
            include_bytes!("../../reader/dist/reader.js")
        );
        let css = request("GET", "omni-reader://bundle/reader.css").unwrap();
        assert_eq!(&*css.mime_type, "text/css");
        assert_eq!(&*css.bytes, include_bytes!("../../reader/dist/reader.css"));
        assert!(request("GET", "omni-reader://bundle/editor.js").is_none());
        assert!(request("GET", "omni-reader://other/reader.js").is_none());
        assert!(request("POST", "omni-reader://bundle/reader.js").is_none());
    }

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
