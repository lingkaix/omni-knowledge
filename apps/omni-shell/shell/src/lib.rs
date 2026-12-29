//! One NSH window. The WebView loads the shell page and answers scoped reads.
//!
//! `nsh.json` `"root"` names [`Shell`]. Only the editor package can stage native actions.
//! `--root` selects one library for that launch. Without it and `OMNI_LIBRARY`, the shell
//! reopens the library last chosen in the native picker, or asks for one. Picker choices are
//! remembered in the platform application-support configuration.
//! `OMNI_BRIDGE_DISCONNECT` posts nothing. `OMNI_BRIDGE_PROOF` receives the page echo, then
//! the process exits. `OMNI_STYLE_PROOF` receives the computed stylesheet proof the same way.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use nsh_core::desktop::WindowAttributes;
use nsh_core::element::desktop::{self, MenuItem, window as app_window};
use nsh_core::file_dialog::OpenDialog;
use nsh_core::prelude::*;
use nsh_core::web_resource::{WebResource, WebResourceRequest};
use serde_json::{Value, json};

/// Components packaged with the shell.
#[native_module("omni-shell/native")]
fn native(registry: &mut Registry) {
    registry.register::<Shell>();
}

/// The editor is a different build. Runtime messages cannot select it.
fn editor() -> bool {
    option_env!("OMNI_SHELL_EDITION") == Some("editor")
}

/// One window owns selection, native actions and all outstanding delivery boundaries.
#[derive(Clone, Copy)]
struct Session {
    library: Signal<LibraryState>,
    generation: Stored<u64>,
    picking: Stored<bool>,
    web: Stored<Option<ElementRef>>,
    read: Stored<Option<Value>>,
    draft: Signal<Option<Value>>,
    composing: Stored<bool>,
    dirty: Stored<bool>,
    busy: Signal<bool>,
    closing: Signal<bool>,
}

/// The native controls and menu share the same actions.
#[component]
pub fn Shell() -> impl IntoElement {
    let session = Session {
        library: signal(initial_library_state()),
        generation: stored(0),
        picking: stored(false),
        web: stored(None),
        read: stored(None),
        draft: signal(None),
        composing: stored(false),
        dirty: stored(false),
        busy: signal(false),
        closing: signal(false),
    };
    let mut items = vec![
        MenuItem::new("Open Library...")
            .shortcut("mod+o")
            .on_select(move || request_library_pick(session)),
    ];
    if editor() {
        items.push(
            MenuItem::new("Save")
                .shortcut("mod+s")
                .on_select(move || session.save()),
        );
    }
    items.extend([
        MenuItem::separator(),
        MenuItem::new("Quit")
            .shortcut("mod+q")
            .on_select(move || session.close()),
    ]);
    desktop::set_application_menu(vec![MenuItem::submenu("File", items)]);
    let mut attributes = WindowAttributes::default();
    attributes.close_on_press = Some(false);
    app_window()
        .id("main")
        .attributes(attributes)
        .on_close_press(move |_| session.close())
        .content(move || window_content(session))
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

/// A keyboard-focusable native action outside the WebView.
fn action(label: &'static str, accent: bool, run: impl Fn() + 'static) -> impl IntoElement {
    let (fill, ink) = if accent {
        (
            AdaptiveColor::rgb(0x265b38, 0xffc233),
            AdaptiveColor::rgb(0xffffff, 0x1e1b14),
        )
    } else {
        (
            AdaptiveColor::rgb(0x1e1b14, 0xf3f7ef),
            AdaptiveColor::rgb(0xf3f7ef, 0x1e1b14),
        )
    };
    view()
        .role(AccessibilityRole::Button)
        .focusable(true)
        .rounded_full()
        .px_4()
        .py_2()
        .bg(fill)
        .child(text(label).text_color(ink))
        .on_press(run)
}

/// Mount the WebView once. Keep native Save separate from decoded page messages.
fn window_content(session: Session) -> impl IntoElement {
    let web = element_ref();
    session.web.replace(Some(web));
    view()
        .flex_1()
        .child(
            web_view_html(move || page_for_state(&session.library.get()), None)
                .url_scheme(omni_shell_page::READER_SCHEME, serve_reader_asset)
                .element_ref(&web)
                .flex_1()
                .on_message(move |data: &str| session.receive(data)),
        )
        .child(when(
            move || session.closing.get(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .p_2()
                    .child(text("Closing discards all unsaved drafts."))
                    .child(action("Keep editing", false, move || {
                        session.closing.set(false)
                    }))
                    .child(action("Discard and close", false, desktop::quit))
            },
        ))
        .child(when(
            move || session.draft.get().is_some() && !session.busy.get() && !session.closing.get(),
            move || {
                view()
                    .flex_row()
                    .items_center()
                    .p_2()
                    .child(action("Review changes", false, move || {
                        session.send(json!({"op":"compare"}))
                    }))
                    .child(action("Save", true, move || session.save()))
            },
        ))
}

impl Session {
    /// Send one response to this window without reloading the document.
    fn send(self, value: Value) {
        if let Some(web) = self.web.get() {
            web.post_message(value.to_string());
        }
    }

    /// Refuse to lose an active write or a draft from any open root.
    fn close(self) {
        if self.busy.get_untracked() || self.composing.get() {
            return;
        }
        if self.dirty.get() {
            self.closing.set(true);
        } else {
            desktop::quit();
        }
    }

    /// Return the current root, or none while no library is open.
    fn root(self) -> Option<PathBuf> {
        self.library.with_untracked(|state| state.root().cloned())
    }

    /// Route picker requests, draft updates and allowlisted reads. A page cannot bind a write.
    fn receive(self, data: &str) {
        let Ok(message) = serde_json::from_str::<Value>(data) else {
            return;
        };
        let Some(op) = message["op"].as_str() else {
            return;
        };
        if op == "chooseLibrary" {
            return request_library_pick(self);
        }
        if op == "style-proof"
            && let Ok(path) = std::env::var("OMNI_STYLE_PROOF")
        {
            let _ = std::fs::write(path, data);
            std::process::exit(0);
        }
        if std::env::var_os("OMNI_BRIDGE_DISCONNECT").is_some() {
            return;
        }
        let Some(root) = self.root() else { return };
        match op {
            "seen"
                if let Ok(path) = std::env::var("OMNI_BRIDGE_PROOF")
                    && data.contains("ungoverned_source") =>
            {
                let _ = std::fs::write(path, data);
                std::process::exit(0);
            }
            "appearance" => match message["mode"].as_str() {
                Some("light") => set_color_scheme(Appearance::Light),
                Some("dark") => set_color_scheme(Appearance::Dark),
                Some("system") => set_color_scheme(Appearance::System),
                _ => {}
            },
            "composition" => {
                self.composing.replace(message["active"] == true);
                self.draft.set(None);
            }
            "draft" if editor() => {
                self.dirty.replace(message["dirty"] == true);
                self.draft.set(None);
                if !self.composing.get()
                    && !self.busy.get_untracked()
                    && let Some(read) = self.read.get()
                    && staged(&message, &read)
                {
                    self.draft.set(Some(message));
                }
            }
            "chooseImport" if editor() => self.import(root, message["id"].clone()),
            "external"
                if let Some(url) = message["url"].as_str()
                    && (url.starts_with("https://") || url.starts_with("http://"))
                    && !url.chars().any(char::is_control) =>
            {
                drop(open_url(url));
            }
            "read" | "browse" | "history" | "search" | "refresh" => {
                let id = message["id"].clone();
                let selecting = op == "read";
                if selecting {
                    self.read.replace(Some(json!({"id":id})));
                    self.draft.set(None);
                }
                let generation = self.generation.get();
                let request = data.to_owned();
                spawn(async move {
                    let mut answer = blocking(move || respond(&root, &request))
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| json!({"op":"error","code":"offline"}));
                    if generation != self.generation.get() {
                        return;
                    }
                    answer["id"] = id.clone();
                    if selecting
                        && self
                            .read
                            .with(|current| current.as_ref().is_some_and(|r| r["id"] == id))
                    {
                        // Keep only identity and capability, never another copy of the page body.
                        self.read.replace(Some(json!({
                            "id":id, "path":answer["path"], "root":answer["root"],
                            "library_id":answer["library_id"], "page_id":answer["page_id"],
                            "version":answer["version"], "editable":answer["editable"]
                        })));
                    }
                    self.send(answer);
                });
            }
            _ => {}
        }
    }

    /// Only a native press or menu action consumes an exact staged command.
    fn save(self) {
        if self.busy.get_untracked()
            || self.picking.get()
            || self.closing.get_untracked()
            || self.composing.get()
        {
            return;
        }
        let (Some(root), Some(draft), Some(read)) =
            (self.root(), self.draft.get_untracked(), self.read.get())
        else {
            return;
        };
        self.draft.set(None);
        if !editor() || !staged(&draft, &read) {
            return;
        }
        let id = draft["id"].clone();
        self.send(json!({"op":"saving","id":id}));
        let command = draft["command"].to_string();
        self.submit(id, move || {
            let Ok(mut library) = ui_bridge::open(&root) else {
                return Some(json!({"op":"error","code":"unavailable"}));
            };
            if let Err(error) = ui_bridge::bind_curator(&mut library, &command) {
                let code = match error {
                    ui_bridge::Error::Publish(cause) => cause.code(),
                    _ => "invalid",
                };
                return Some(json!({"op":"error","code":code}));
            }
            serde_json::from_str(&ui_bridge::answer(&library, &command)?).ok()
        });
    }

    /// Pick one original. The native picker supplies both the name and bytes.
    fn import(self, root: PathBuf, id: Value) {
        if self.busy.get_untracked() || self.composing.get() || self.picking.replace(true) {
            self.send(json!({"op":"error","code":"busy","id":id}));
            return;
        }
        self.send(json!({"op":"choosing","id":id}));
        let picked = pick_paths(
            OpenDialog::files()
                .title("Import into raw/")
                .button_label("Copy into raw/"),
        );
        spawn(async move {
            let choice = picked.await;
            self.picking.replace(false);
            match choice {
                Ok(Some(paths)) if paths.len() == 1 && self.root().as_ref() == Some(&root) => {
                    self.send(json!({"op":"importing","id":id}));
                    self.submit(id, move || import_original(&root, &paths[0]));
                }
                Ok(None) => self.send(json!({"op":"error","code":"cancelled","id":id})),
                _ => self.send(json!({"op":"error","code":"picker","id":id})),
            }
        });
    }

    /// Report the exact operation ID even on uncertain settlement. Never retry a write.
    fn submit(self, id: Value, run: impl FnOnce() -> Option<Value> + Send + 'static) {
        self.busy.set(true);
        let generation = self.generation.get();
        spawn(async move {
            let mut reply = blocking(run)
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| json!({"op":"error","code":"indeterminate"}));
            self.busy.set(false);
            if generation == self.generation.get() {
                reply["id"] = id;
                self.send(reply);
            }
        });
    }
}

/// Compare a staged draft with the last complete writer-supported read in this generation.
fn staged(draft: &Value, read: &Value) -> bool {
    let command = &draft["command"];
    read["editable"] == true
        && draft["id"].is_string()
        && draft["readId"] == read["id"]
        && draft["root"] == read["root"]
        && draft["path"] == read["path"]
        && command["op"] == "saveText"
        && command["body"].is_string()
        && command["library_id"] == read["library_id"]
        && command["page_id"] == read["page_id"]
        && command["expected_version"] == read["version"]
}

/// Run a scoped request on a worker. The package exposes no editor capability in the reader.
fn respond(root: &Path, request: &str) -> Option<Value> {
    let library = ui_bridge::open(root).ok()?;
    let result =
        ui_settings::answer(&library, request).or_else(|| ui_bridge::answer(&library, request))?;
    let mut reply: Value = serde_json::from_str(&result).ok()?;
    if reply["op"] == "read" {
        // DESIGN §9.6 requires byte-preserving attribution before native Save can be enabled.
        reply["editable"] = json!(false);
    }
    Some(reply)
}

/// Read only the selected regular file. Detect a path substitution or concurrent edit before binding.
fn original(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, Read};
    use std::os::unix::fs::MetadataExt;
    let identity = |m: &std::fs::Metadata| {
        (
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    };
    let selected = path.symlink_metadata()?;
    if !selected.is_file() {
        return Err(Error::other("Select a regular file"));
    }
    let mut file = std::fs::File::open(path)?;
    if identity(&file.metadata()?) != identity(&selected) {
        return Err(Error::other("Selection changed"));
    }
    let mut bytes = Vec::new();
    file.by_ref()
        .take((ui_bridge::MAX_MESSAGE_BYTES / 2) as u64)
        .read_to_end(&mut bytes)?;
    if identity(&file.metadata()?) != identity(&selected)
        || identity(&path.symlink_metadata()?) != identity(&selected)
    {
        return Err(Error::other("Selection changed during read"));
    }
    Ok(bytes)
}

/// Import the selected bytes only if they fit the existing hexadecimal bridge envelope.
fn import_original(root: &Path, path: &Path) -> Option<Value> {
    use std::fmt::Write;
    let (Some(name), Ok(bytes)) = (
        path.file_name().and_then(|name| name.to_str()),
        original(path),
    ) else {
        return Some(json!({"op":"error","code":"source_unavailable"}));
    };
    let mut encoded = String::with_capacity(bytes.len() * 2);
    for byte in &bytes {
        write!(encoded, "{byte:02x}").ok()?;
    }
    let command = json!({"op":"import","name":name,"bytes_hex":encoded}).to_string();
    if command.len() > ui_bridge::MAX_MESSAGE_BYTES {
        return Some(json!({"op":"error","code":"budget_exhausted"}));
    }
    let Ok(mut library) = ui_bridge::open(root) else {
        return Some(json!({"op":"error","code":"offline"}));
    };
    if ui_bridge::bind_import(&mut library, &command).is_err() {
        return Some(json!({"op":"error","code":"refused"}));
    }
    let mut result: Value = serde_json::from_str(&ui_bridge::answer(&library, &command)?).ok()?;
    result["bytes"] = json!(bytes.len());
    Some(result)
}

/// Render the state as a document. Ready roots deliberately share one document: a switch is
/// announced in-band so the page can reset its browser state without depending on navigation.
fn page_for_state(state: &LibraryState) -> String {
    match state {
        LibraryState::Ready(_) => {
            let page = omni_shell_page::bundled_reader_document("");
            if std::env::var_os("OMNI_BRIDGE_PROOF").is_some() {
                page.replace("id=\"knowledge-ui\"", "id=\"knowledge-ui\" data-proof")
            } else {
                page
            }
        }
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

/// Ask for a library folder once, validate it, remember a valid choice, and show failures.
fn request_library_pick(session: Session) {
    if session.composing.get()
        || session.busy.get_untracked()
        || session.closing.get_untracked()
        || session.picking.replace(true)
    {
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
        session.picking.replace(false);
        if let Some(next) = next {
            let current = session.root();
            match &next {
                LibraryState::Choose {
                    problem: Some(problem),
                } if current.is_some() => {
                    session.send(json!({"op":"picker","problem":problem_text(problem)}));
                }
                LibraryState::Ready(root) if current.as_ref() != Some(root) => {
                    session.generation.with(|value| *value += 1);
                    session.draft.set(None);
                    session.read.replace(None);
                    session.library.set(next.clone());
                    session.send(json!({"op":"library","root":root.to_string_lossy()}));
                }
                _ => session.library.set(next),
            }
        }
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
            if editor() {
                include_bytes!("../../reader/dist/editor.js")
            } else {
                include_bytes!("../../reader/dist/reader.js")
            },
        ),
        Some("reader.css") => ("text/css", include_bytes!("../../reader/dist/reader.css")),
        _ => {
            request.fail();
            return;
        }
    };
    request.respond(WebResource::new(mime, bytes));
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
        let expected: &[u8] = if option_env!("OMNI_SHELL_EDITION") == Some("editor") {
            include_bytes!("../../reader/dist/editor.js")
        } else {
            include_bytes!("../../reader/dist/reader.js")
        };
        assert_eq!(&*script.bytes, expected);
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
