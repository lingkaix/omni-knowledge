//! One NSH window. The WebView loads the shell page and answers scoped reads.
//!
//! `nsh.json` `"root"` names [`Shell`]. Import and Edit stay out of this crate.
//! `--root` selects one library for that launch. Without it and `OMNI_LIBRARY`, the shell
//! reopens the library last chosen in the native picker, or asks for one. Picker choices are
//! remembered in the platform application-support configuration.
//! `OMNI_BRIDGE_DISCONNECT` posts nothing. `OMNI_BRIDGE_PROOF` receives the page echo, then
//! the process exits. `OMNI_STYLE_PROOF` receives the computed stylesheet proof the same way.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use nsh_core::desktop::MenuRole;
use nsh_core::element::desktop::{self, MenuItem, window as app_window};
use nsh_core::file_dialog::OpenDialog;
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
    let library = signal(initial_library_state());
    let picking = stored(false);
    let web_target = stored(None::<ElementRef>);
    desktop::set_application_menu(vec![MenuItem::submenu(
        "File",
        [
            MenuItem::new("Open Library...")
                .shortcut("mod+o")
                .on_select(move || request_library_pick(library, picking, web_target)),
            MenuItem::separator(),
            MenuItem::role(MenuRole::Quit),
        ],
    )]);
    app_window()
        .id("main")
        .content(move || window_content(library, picking, web_target))
}

/// The shell's library state. `Choose` is also the fail-closed state for a bad stored or
/// launch-selected path.
#[derive(Clone, Debug, PartialEq)]
enum LibraryState {
    Ready(PathBuf),
    Choose { problem: Option<LibraryProblem> },
}

impl LibraryState {
    fn root(&self) -> Option<&PathBuf> {
        match self {
            LibraryState::Ready(root) => Some(root),
            LibraryState::Choose { .. } => None,
        }
    }
}

/// Why a library or its remembered selection cannot be used.
#[derive(Clone, Debug, PartialEq)]
struct LibraryProblem {
    path: Option<PathBuf>,
    reason: String,
}

impl LibraryProblem {
    fn at(path: impl Into<PathBuf>, reason: impl Into<String>) -> Self {
        LibraryProblem {
            path: Some(path.into()),
            reason: reason.into(),
        }
    }

    fn picker(reason: impl Into<String>) -> Self {
        LibraryProblem {
            path: None,
            reason: reason.into(),
        }
    }
}

/// Mount the reader and route messages between the page and the selected library.
fn window_content(
    library: Signal<LibraryState>,
    picking: Stored<bool>,
    web_target: Stored<Option<ElementRef>>,
) -> impl IntoElement {
    let web = element_ref();
    web_target.replace(Some(web));
    view().flex_1().child(
        web_view_html(move || page_for_state(&library.get()), None)
            .url_scheme(omni_shell_page::READER_SCHEME, serve_reader_asset)
            .element_ref(&web)
            .flex_1()
            .on_message(move |data: &str| {
                if op_is(data, "chooseLibrary") {
                    request_library_pick(library, picking, web_target);
                    return;
                }
                if op_is(data, "style-proof")
                    && let Ok(path) = std::env::var("OMNI_STYLE_PROOF")
                {
                    let _ = std::fs::write(path, data);
                    std::process::exit(0);
                }
                if std::env::var_os("OMNI_BRIDGE_DISCONNECT").is_some() {
                    return;
                }
                let Some(root) = library.with_untracked(|state| state.root().cloned()) else {
                    return;
                };
                if let Some(reply) = settings_reply(&root, data)
                    .or_else(|| filter_reply(&root, data))
                    .or_else(|| bridge_reply(&root, data))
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

/// Render the state as a document. Ready roots deliberately share one document: a switch is
/// announced in-band so the page can reset its browser state without depending on navigation.
fn page_for_state(state: &LibraryState) -> String {
    match state {
        LibraryState::Ready(_) => omni_shell_page::bundled_reader_document(""),
        LibraryState::Choose { problem } => {
            let problem = problem.as_ref().map(problem_text);
            omni_shell_page::bundled_open_library_document(problem.as_deref())
        }
    }
}

/// Format a failure for the Open library screen.
fn problem_text(problem: &LibraryProblem) -> String {
    match &problem.path {
        Some(path) => format!("Could not open {}: {}.", path.display(), problem.reason),
        None => format!("Could not open the folder picker: {}.", problem.reason),
    }
}

/// Whether the message is a JSON object with operation `op`.
fn op_is(data: &str, op: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(data)
        .ok()
        .and_then(|value| {
            value
                .get("op")
                .and_then(|item| item.as_str())
                .map(str::to_owned)
        })
        .as_deref()
        == Some(op)
}

/// Ask for a library folder once, validate it, remember a valid choice, and show failures.
fn request_library_pick(
    library: Signal<LibraryState>,
    picking: Stored<bool>,
    web_target: Stored<Option<ElementRef>>,
) {
    let already_picking = picking.with(|active| {
        if *active {
            true
        } else {
            *active = true;
            false
        }
    });
    if already_picking {
        return;
    }
    let picked = pick_paths(
        OpenDialog::folders()
            .title("Open Omni library")
            .button_label("Open"),
    );
    spawn(async move {
        let next = match picked.await {
            Ok(Some(paths)) => paths
                .into_iter()
                .next()
                .map(|path| match validate_library(&path) {
                    Ok(root) => match remember_library(&root) {
                        Ok(()) => LibraryState::Ready(root),
                        Err(reason) => LibraryState::Choose {
                            problem: Some(LibraryProblem::at(root, reason)),
                        },
                    },
                    Err(problem) => LibraryState::Choose {
                        problem: Some(problem),
                    },
                }),
            Ok(None) => None,
            Err(error) => Some(LibraryState::Choose {
                problem: Some(LibraryProblem::picker(error)),
            }),
        };
        if let Some(next) = next {
            let changed_root = match (&next, library.with_untracked(|state| state.root().cloned()))
            {
                (LibraryState::Ready(next), Some(current)) if next == &current => None,
                (LibraryState::Ready(next), _) => Some(next.clone()),
                _ => None,
            };
            library.set(next);
            if let Some(root) = changed_root {
                let message = serde_json::json!({
                    "op": "library",
                    "root": root.to_string_lossy(),
                })
                .to_string();
                web_target.with(|target| {
                    if let Some(web) = target {
                        web.post_message(message);
                    }
                });
            }
        }
        picking.with(|active| *active = false);
    });
}

/// Resolve the launch root, remembered root, or first-run picker state.
fn initial_library_state() -> LibraryState {
    if let Some(path) = library_root() {
        return state_for_library(path);
    }
    match remembered_library() {
        Ok(Some(path)) => state_for_library(path),
        Ok(None) => LibraryState::Choose { problem: None },
        Err(problem) => LibraryState::Choose {
            problem: Some(problem),
        },
    }
}

/// Validate one candidate into shell state without remembering it.
fn state_for_library(path: PathBuf) -> LibraryState {
    match validate_library(&path) {
        Ok(root) => LibraryState::Ready(root),
        Err(problem) => LibraryState::Choose {
            problem: Some(problem),
        },
    }
}

/// Validate that `path` is a readable Omni library and return its canonical root.
fn validate_library(path: &Path) -> Result<PathBuf, LibraryProblem> {
    let root = path.canonicalize().map_err(|error| {
        let reason = match error.kind() {
            ErrorKind::NotFound => "missing",
            ErrorKind::PermissionDenied => "no permission",
            _ => "the folder could not be read",
        };
        LibraryProblem::at(path, reason)
    })?;
    if !root.is_dir() {
        return Err(LibraryProblem::at(path, "not an Omni library"));
    }
    if let Err(error) = std::fs::read(root.join("omni-knowledge.json")) {
        let reason = match error.kind() {
            ErrorKind::NotFound => "not an Omni library",
            ErrorKind::PermissionDenied => "no permission",
            _ => "the library marker could not be read",
        };
        return Err(LibraryProblem::at(path, reason));
    }
    ui_bridge::open(&root)
        .map(|_| root)
        .map_err(|_| LibraryProblem::at(path, "not an Omni library"))
}

/// The file holding the last library chosen in the picker.
///
/// `OMNI_SHELL_CONFIG` is an explicit file override for tests and packaged harnesses. Normal
/// Linux configuration is under XDG configuration; macOS uses Library/Application Support.
fn config_file() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("OMNI_SHELL_CONFIG") {
        return Some(PathBuf::from(path));
    }
    platform_config_file()
}

#[cfg(target_os = "macos")]
fn platform_config_file() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home).join("Library/Application Support/dev.omniknowledge.shell/library.json")
    })
}

#[cfg(target_os = "linux")]
fn platform_config_file() -> Option<PathBuf> {
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(config).join("dev.omniknowledge.shell/library.json"));
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".config/dev.omniknowledge.shell/library.json"))
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn platform_config_file() -> Option<PathBuf> {
    None
}

/// Read the picker-selected library, treating an absent configuration as first run.
fn remembered_library() -> Result<Option<PathBuf>, LibraryProblem> {
    let Some(file) = config_file() else {
        return Ok(None);
    };
    remembered_library_from(&file)
}

/// Read one configuration file. Malformed durable state is explicit rather than ignored.
fn remembered_library_from(file: &Path) -> Result<Option<PathBuf>, LibraryProblem> {
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            return Err(LibraryProblem::at(file, "no permission"));
        }
        Err(_) => {
            return Err(LibraryProblem::at(
                file,
                "the remembered-library configuration could not be read",
            ));
        }
    };
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|_| LibraryProblem::at(file, "the remembered-library configuration is invalid"))?;
    let Some(path) = value.get("library").and_then(|item| item.as_str()) else {
        return Err(LibraryProblem::at(
            file,
            "the remembered-library configuration is invalid",
        ));
    };
    if path.is_empty() {
        return Err(LibraryProblem::at(
            file,
            "the remembered-library configuration is invalid",
        ));
    }
    Ok(Some(PathBuf::from(path)))
}

/// Remember a valid picker choice before opening it as the current library.
fn remember_library(root: &Path) -> Result<(), String> {
    let Some(file) = config_file() else {
        return Err("the application-support configuration is unavailable".to_owned());
    };
    remember_library_to(&file, root)
}

/// Write one configuration file through a sibling temporary file and rename it into place.
fn remember_library_to(file: &Path, root: &Path) -> Result<(), String> {
    let Some(parent) = file.parent() else {
        return Err("the application-support configuration has no directory".to_owned());
    };
    std::fs::create_dir_all(parent).map_err(|error| {
        format!(
            "the last-library configuration directory could not be written ({})",
            error.kind()
        )
    })?;
    let bytes = serde_json::json!({
        "version": 1,
        "library": root,
    })
    .to_string();
    let temporary = file.with_extension("json.tmp");
    std::fs::write(&temporary, bytes).map_err(|error| {
        format!(
            "the last-library configuration could not be written ({})",
            error.kind()
        )
    })?;
    std::fs::rename(&temporary, file).map_err(|error| {
        let _ = std::fs::remove_file(&temporary);
        format!(
            "the last-library configuration could not be installed ({})",
            error.kind()
        )
    })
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

fn settings_reply(root: &Path, data: &str) -> Option<String> {
    let library = ui_bridge::open(root).ok()?;
    let reply = ui_settings::answer(&library, data)?;
    Some(omni_shell_page::with_request_id(data, reply))
}

fn filter_reply(root: &Path, data: &str) -> Option<String> {
    let library = ui_bridge::open(root).ok()?;
    let reply = ui_filters::answer(&library, data)?;
    Some(omni_shell_page::with_request_id(data, reply))
}

fn bridge_reply(root: &Path, data: &str) -> Option<String> {
    let library = ui_bridge::open(root).ok()?;
    let reply = ui_bridge::answer(&library, data)?;
    Some(omni_shell_page::with_request_id(data, reply))
}

/// `--root` from the launch line wins. `OMNI_LIBRARY` is only the fallback.
pub fn library_root() -> Option<PathBuf> {
    library_root_from(
        &std::env::args().collect::<Vec<_>>(),
        std::env::var_os("OMNI_LIBRARY").as_deref(),
    )
}

pub fn library_root_from(args: &[String], env_root: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let mut rest = args.iter().skip(1);
    while let Some(arg) = rest.next() {
        if let Some(path) = arg.strip_prefix("--root=")
            && !path.is_empty()
        {
            return Some(PathBuf::from(path));
        }
        if arg == "--root" {
            return rest.next().map(PathBuf::from);
        }
    }
    env_root.map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::{
        LibraryState, WebResourceRequest, library_root_from, page_for_state, remember_library_to,
        remembered_library_from, serve_reader_asset, validate_library,
    };
    use std::path::PathBuf;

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

    /// Ready roots share one document so a switch reaches the in-memory root boundary instead of reloading it.
    #[test]
    fn ready_reader_documents_do_not_depend_on_the_root() {
        let alpha = page_for_state(&LibraryState::Ready(PathBuf::from("/alpha")));
        let beta = page_for_state(&LibraryState::Ready(PathBuf::from("/beta")));
        assert_eq!(alpha, beta);
    }

    #[test]
    fn launch_line_reads_the_named_fixture_not_the_environment() {
        let dir = unique_temp("launch");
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

    #[test]
    fn library_validation_distinguishes_missing_plain_and_valid_folders() {
        let base = unique_temp("validate");
        let missing = base.join("missing");
        let missing_error = validate_library(&missing).unwrap_err();
        assert_eq!(missing_error.path.as_deref(), Some(missing.as_path()));
        assert_eq!(missing_error.reason, "missing");

        let plain = base.join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        let plain_error = validate_library(&plain).unwrap_err();
        assert_eq!(plain_error.reason, "not an Omni library");

        let library = base.join("library");
        omni_knowledge::KnowledgeBase::init(&library, "Validate").unwrap();
        let opened = validate_library(&library).unwrap();
        assert_eq!(opened, library.canonicalize().unwrap());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn remembered_library_round_trips_and_malformed_state_is_explicit() {
        let base = unique_temp("config");
        let file = base.join("config/library.json");
        let library = base.join("library");
        omni_knowledge::KnowledgeBase::init(&library, "Remember").unwrap();
        let root = library.canonicalize().unwrap();
        remember_library_to(&file, &root).unwrap();
        assert_eq!(remembered_library_from(&file).unwrap(), Some(root));

        std::fs::write(&file, "not json").unwrap();
        let error = remembered_library_from(&file).unwrap_err();
        assert_eq!(error.path.as_deref(), Some(file.as_path()));
        assert_eq!(
            error.reason,
            "the remembered-library configuration is invalid"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    fn unique_temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "omni-shell-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
}
