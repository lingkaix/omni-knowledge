//! Scoped reads and exact native-approved notebook saves for one selected library.
//!
//! Read governed text only through accepted History. A native action supplies write authority.

mod access;
mod import;
mod publish;
use access::Dependencies;
pub use access::{Access, Delivery, check_access, check_selection, deliver, library_id, prepare};
pub use import::bind_import;
pub use publish::bind_curator;

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

macro_rules! owner_error {
    ($error:expr) => {{
        match omni_knowledge::native_service::access_class($error) {
            omni_knowledge::native_service::AccessClass::Offline => Error::Offline,
            omni_knowledge::native_service::AccessClass::Withheld => Error::NotLanded,
            omni_knowledge::native_service::AccessClass::Unclassified => unclassified($error),
        }
    }};
}

/// Maximum encoded length of an approved command, including its JSON envelope.
pub const MAX_MESSAGE_BYTES: usize = publish::MAX_MESSAGE_BYTES;

/// Largest browse page. Native browse uses the same ceiling.
pub const BROWSE_LIMIT_MAX: u32 = 1_000;
/// Largest read. Native `ReadRange` uses the same ceiling.
pub const READ_LIMIT_MAX: u64 = 524_288;

/// One opened library and the text root declared in its marker.
#[derive(Debug)]
pub struct Library {
    root: PathBuf,
    directory: std::sync::Arc<fs::File>,
    id: String,
    approval: Mutex<Option<omni_knowledge::publication::CuratorSave>>,
    import_approval: Mutex<Option<import::ImportApproval>>,
    /// `pages` or `wiki`.
    pub text_root: String,
}

/// One browsed node. `limit` is the limit the caller asked for.
#[derive(Debug, PartialEq, Eq)]
pub struct Node {
    pub path: String,
    pub kind: NodeKind,
    pub limit: u32,
}

/// What a path is inside the declared root.
#[derive(Debug, PartialEq, Eq)]
pub enum NodeKind {
    /// A file under `raw/`.
    Original,
    /// A `sources/<id>.md` pointer. Not a page.
    Pointer,
    /// A file under the declared text root. Its body is not read here.
    Governed,
    /// Reserved `index.md` or `log.md` under the text root.
    Reserved,
    /// Text outside the declared root.
    Ungoverned,
    /// A directory.
    Directory,
}

/// Text and its disclosure label from a verified original or accepted revision.
#[derive(Debug, PartialEq, Eq)]
pub struct Body {
    pub path: String,
    pub label: &'static str,
    pub text: String,
    pub truncated: bool,
    pub limit: u64,
    /// Accepted snapshot revision. Absent for a raw or ungoverned read.
    pub version: Option<String>,
    /// Logical page id. Absent for a raw or ungoverned read.
    pub page_id: Option<String>,
    /// Library that owns the accepted page. Absent for a raw or ungoverned read.
    pub library_id: Option<String>,
    /// Governed facts projected from the same accepted bytes. Absent for a raw or ungoverned read.
    pub facts: Option<serde_json::Value>,
}

/// A scoped read failed closed.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    UnsupportedCursor,
    BudgetExhausted {
        limit: u32,
    },
    NotLanded,
    NotAPage,
    Invalid,
    NotFound,
    /// A governed library has no openable accepted History.
    Offline,
    /// The native import owner found an existing destination.
    Exists,
    /// A disk-writing WebView operation has no exact native binding.
    OwnerRequired,
    /// Fixed refusal from the native notebook writer.
    Publish(omni_knowledge::publication::CuratorSaveError),
}

/// Open the selected library and read its declared text root.
pub fn open(root: &Path) -> Result<Library, Error> {
    let root = root.canonicalize().map_err(|_| Error::NotFound)?;
    let directory = std::sync::Arc::new(fs::File::open(&root).map_err(|_| Error::NotFound)?);
    let kb = omni_knowledge::KnowledgeBase::open(&root).map_err(|_| Error::Invalid)?;
    let text_root = access::text_root(&kb)?;
    let id = kb
        .config
        .library_id
        .filter(|id| !id.is_empty())
        .ok_or(Error::Invalid)?;
    let library = Library {
        root,
        directory,
        id,
        approval: Mutex::new(None),
        import_approval: Mutex::new(None),
        text_root,
    };
    check_selection(&library)?;
    Ok(library)
}

/// The selected library root. Callers pass it to the native search owner.
pub fn root(library: &Library) -> &Path {
    &library.root
}

/// Stable in-session root key sent to the page so it can fence traffic at a library switch.
fn root_key(library: &Library) -> String {
    library.root.to_string_lossy().into_owned()
}

/// U2 and U3 plug in here. Part 1 returns [`Error::NotLanded`] and does not open `relative_path`.
pub fn governed_body(relative_path: &str) -> Result<Body, Error> {
    let _ = relative_path;
    Err(Error::NotLanded)
}

/// List files under the selected library. A cursor is unsupported. Over the limit is explicit.
pub fn browse(
    library: &Library,
    path: &str,
    cursor: Option<&str>,
    limit: u32,
) -> Result<Vec<Node>, Error> {
    browse_at(library, path, cursor, limit, &mut Dependencies::default())
}

/// Collect the working and accepted dependencies of one direct listing.
fn browse_at(
    library: &Library,
    path: &str,
    cursor: Option<&str>,
    limit: u32,
    dependencies: &mut Dependencies,
) -> Result<Vec<Node>, Error> {
    if cursor.is_some() {
        return Err(Error::UnsupportedCursor);
    }
    if limit == 0 || limit > BROWSE_LIMIT_MAX {
        return Err(Error::Invalid);
    }
    if internal_path(path) {
        return Err(Error::NotFound);
    }
    let _ = relative(path)?;
    let kb = governed_library(library)?;
    let mut entries = Vec::new();
    if kb.is_none() || !text_root_path(path, &library.text_root) {
        let (found, access) = omni_knowledge::native_service::scoped_read::checked_browse(
            root(library),
            path,
            None,
            BROWSE_LIMIT_MAX,
        )
        .map_err(|error| native_error(error, limit))?;
        dependencies.working = Some(access);
        entries = working_nodes(library, found, limit);
    }
    if let Some(kb) = kb {
        entries.retain(|node| !text_root_path(&node.path, &library.text_root));
        entries.extend(history_entries(
            kb,
            path,
            limit,
            &library.text_root,
            dependencies,
        )?);
    }
    bounded(direct_nodes(path, entries), limit)
}

fn working_nodes(
    library: &Library,
    found: Vec<omni_knowledge::native_service::scoped_read::Entry>,
    limit: u32,
) -> Vec<Node> {
    found
        .into_iter()
        .map(|entry| Node {
            kind: if entry.directory {
                NodeKind::Directory
            } else {
                classify(&library.text_root, &entry.path)
            },
            path: entry.path,
            limit,
        })
        .collect()
}

fn history_entries(
    kb: omni_knowledge::KnowledgeBase,
    path: &str,
    limit: u32,
    text_root: &str,
    dependencies: &mut Dependencies,
) -> Result<Vec<Node>, Error> {
    let mut entries = Vec::new();
    for page in admitted_pages(kb, text_root, dependencies)? {
        entries.push(Node {
            path: page,
            kind: NodeKind::Governed,
            limit,
        });
    }
    Ok(direct_nodes(path, entries))
}

/// Project recursive owner rows to the direct children of the folder being shown.
fn direct_nodes(path: &str, entries: Vec<Node>) -> Vec<Node> {
    let mut direct = Vec::<Node>::new();
    for entry in entries {
        if internal_path(&entry.path) {
            continue;
        }
        let Some(remainder) = relative_remainder(path, &entry.path) else {
            continue;
        };
        let mut parts = remainder.split('/');
        let Some(first) = parts.next() else {
            continue;
        };
        if first.is_empty() {
            continue;
        }
        let child = if path.is_empty() {
            first.to_owned()
        } else {
            format!("{path}/{first}")
        };
        let kind = if parts.next().is_some() {
            NodeKind::Directory
        } else {
            entry.kind
        };
        if !direct.iter().any(|node| node.path == child) {
            direct.push(Node {
                path: child,
                kind,
                limit: entry.limit,
            });
        }
    }
    direct.sort_by(|left, right| left.path.cmp(&right.path));
    direct
}

/// The writer journal is internal state, not a document root exposed to the browser.
fn internal_path(path: &str) -> bool {
    path == "journal" || path.starts_with("journal/")
}

/// Return `entry` relative to a shown folder, or `None` when it is outside that folder.
fn relative_remainder<'a>(path: &str, entry: &'a str) -> Option<&'a str> {
    if path.is_empty() {
        return Some(entry);
    }
    entry
        .strip_prefix(path)
        .and_then(|rest| rest.strip_prefix('/'))
}

fn bounded(entries: Vec<Node>, limit: u32) -> Result<Vec<Node>, Error> {
    if entries.len() > limit as usize {
        return Err(Error::BudgetExhausted { limit });
    }
    Ok(entries)
}

fn text_root_path(path: &str, text_root: &str) -> bool {
    path == text_root || path.starts_with(&format!("{text_root}/"))
}

/// Read the current accepted page or a scoped range of an original source.
pub fn read(library: &Library, path: &str, offset: u64, length: u64) -> Result<Body, Error> {
    read_at(
        library,
        path,
        offset,
        length,
        None,
        &mut Dependencies::default(),
    )
}

/// Historical reads must use accepted History and remain subject to current disclosure.
fn read_at(
    library: &Library,
    path: &str,
    offset: u64,
    length: u64,
    revision: Option<&str>,
    dependencies: &mut Dependencies,
) -> Result<Body, Error> {
    if length == 0 || length > READ_LIMIT_MAX {
        return Err(Error::Invalid);
    }
    let relative_path = relative(path)?;
    let kind = classify(&library.text_root, path);
    match kind {
        NodeKind::Governed | NodeKind::Reserved => {
            if let Some(kb) = governed_library(library)? {
                accepted_body(kb, &library.text_root, path, length, revision, dependencies)
            } else {
                governed_body(path)
            }
        }
        NodeKind::Pointer => Err(Error::NotAPage),
        NodeKind::Directory => Err(Error::Invalid),
        NodeKind::Original | NodeKind::Ungoverned if revision.is_some() => Err(Error::NotAPage),
        NodeKind::Original | NodeKind::Ungoverned => {
            check_selection(library)?;
            let (range, access) = omni_knowledge::native_service::scoped_read::checked_read(
                root(library),
                relative_path.to_str().ok_or(Error::Invalid)?,
                offset,
                length,
            )
            .map_err(|error| native_error(error, 0))?;
            dependencies.working = Some(access);
            Ok(Body {
                path: path.to_owned(),
                label: "ungoverned_source",
                text: String::from_utf8_lossy(&range.bytes).into_owned(),
                truncated: range.truncated,
                limit: length,
                version: None,
                page_id: None,
                library_id: None,
                facts: None,
            })
        }
    }
}

/// Answer one page message. `None` leaves the shell's other replies alone.
pub fn answer(library: &Library, message: &str) -> Option<String> {
    if message.len() > publish::MAX_MESSAGE_BYTES {
        return Some(error_json(
            &Error::Publish(omni_knowledge::publication::CuratorSaveError::BudgetExhausted),
            "",
        ));
    }
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    let op = value.get("op").and_then(|item| item.as_str())?;
    match op {
        "saveText" => Some(publish::save(library, &value)),
        "import" => Some(import::import(library, &value)),
        "read" | "browse" => {
            let path = value["path"].as_str().unwrap_or("");
            let mut reply = None;
            match access::prepare_value(library, &value).and_then(|delivery| {
                deliver(library, delivery, |value| reply = Some(value.to_string()))
            }) {
                Ok(_) => reply,
                Err(error) => Some(error_json(&error, path)),
            }
        }
        "history" => {
            let path = value
                .get("path")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            Some(history_json(library, path))
        }
        "search" => {
            let query = value
                .get("query")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            Some(match search(library, query) {
                Ok(hits) => serde_json::json!({
                    "op": "search",
                    "root": root_key(library),
                    "hits": hits.iter().map(|hit| serde_json::json!({
                        "path": hit.path,
                        "text": hit.text,
                    })).collect::<Vec<_>>(),
                })
                .to_string(),
                Err(error) => error_json(&error, ""),
            })
        }
        _ => None,
    }
}

/// Project the worker response once and retain its native proof separately from JSON.
fn project(
    library: &Library,
    value: &serde_json::Value,
    dependencies: &mut Dependencies,
) -> Result<serde_json::Value, Error> {
    match value["op"].as_str().ok_or(Error::Invalid)? {
        "read" => {
            let path = value
                .get("path")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let length = value
                .get("length")
                .and_then(|item| item.as_u64())
                .unwrap_or(READ_LIMIT_MAX);
            let revision = match value.get("revision") {
                Some(serde_json::Value::String(id)) => Some(id.as_str()),
                None => None,
                _ => return Err(Error::Invalid),
            };
            let body = read_at(library, path, 0, length, revision, dependencies)?;
            let mut reply = serde_json::json!({
                "op": "read",
                "root": root_key(library),
                "label": body.label,
                "path": body.path,
                "text": body.text,
                "truncated": body.truncated,
                "limit": body.limit,
                "text_root": library.text_root,
            });
            // Only the editor package can use this readiness signal. It grants no approval.
            reply["editable"] = serde_json::json!(
                revision.is_none()
                    && body.label == "accepted"
                    && !body.truncated
                    && library.text_root == "pages"
                    && classify(&library.text_root, path) == NodeKind::Governed
                    && body
                        .facts
                        .as_ref()
                        .is_some_and(|facts| facts["eligible"] == true)
                    && body
                        .library_id
                        .as_deref()
                        .zip(body.page_id.as_deref())
                        .is_some_and(|(id, page)| {
                            omni_knowledge::publication::CuratorSave::can_bind(
                                root(library),
                                id,
                                page,
                            )
                        })
            );
            if let Some(version) = body.version {
                reply["version"] = serde_json::Value::String(version);
            }
            if let Some(page_id) = body.page_id {
                reply["page_id"] = serde_json::Value::String(page_id);
            }
            if body.library_id.as_ref().is_some_and(|id| id != &library.id) {
                return Err(Error::Invalid);
            }
            if let Some(facts) = body.facts {
                reply["facts"] = facts;
            }
            Ok(reply)
        }
        "browse" => {
            let path = value
                .get("path")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let limit = value
                .get("limit")
                .and_then(|item| item.as_u64())
                .unwrap_or(50);
            let cursor = value.get("cursor").and_then(|item| item.as_str());
            let limit = u32::try_from(limit).unwrap_or(0);
            let entries = browse_at(library, path, cursor, limit, dependencies)?;
            Ok(serde_json::json!({
                "op": "browse",
                "root": root_key(library),
                "text_root": library.text_root,
                "history": dependencies.notebook.is_some(),
                "limit": limit,
                "entries": entries.iter().map(|node| serde_json::json!({
                    "path": node.path,
                    "kind": kind_name(node.kind_ref()),
                })).collect::<Vec<_>>(),
            }))
        }
        _ => Err(Error::Invalid),
    }
}

impl Node {
    fn kind_ref(&self) -> &NodeKind {
        &self.kind
    }
}

fn kind_name(kind: &NodeKind) -> &'static str {
    match kind {
        NodeKind::Original => "original",
        NodeKind::Pointer => "pointer",
        NodeKind::Governed => "governed",
        NodeKind::Reserved => "reserved",
        NodeKind::Ungoverned => "ungoverned",
        NodeKind::Directory => "directory",
    }
}

/// Answer a read-only history request with a fixed typed outcome.
/// The projection contains commit identity, Unix time, and affected paths only. Author and
/// committer name/email strings never enter this bridge payload.
fn history_json(library: &Library, path: &str) -> String {
    let base = |status: &str, entries: Vec<serde_json::Value>| {
        serde_json::json!({
            "op": "history",
            "path": path,
            "status": status,
            "entries": entries,
        })
        .to_string()
    };
    if relative(path).is_err() {
        return base("invalid", Vec::new());
    }
    let Some(kb) = (match governed_library(library) {
        Ok(found) => found,
        Err(_) => return base("failed", Vec::new()),
    }) else {
        return base("absent", Vec::new());
    };
    if classify(&library.text_root, path) != NodeKind::Governed {
        return base("absent", Vec::new());
    }
    match omni_knowledge::mcp_native::NativeQueryHost::read_accepted_history(kb, path) {
        Ok(page) if !page.entries.is_empty() => base(
            "ok",
            page.entries
                .iter()
                .map(|entry| {
                    serde_json::json!({
                        "commit": entry.commit_id,
                        "time": entry.committed_at_seconds,
                        "paths": entry.affected_paths,
                    })
                })
                .collect(),
        ),
        Ok(_) => base("absent", Vec::new()),
        Err(omni_knowledge::publication::AcceptedHistoryError::Absent) => {
            base("absent", Vec::new())
        }
        Err(omni_knowledge::publication::AcceptedHistoryError::Denied) => {
            base("denied", Vec::new())
        }
        Err(omni_knowledge::publication::AcceptedHistoryError::Failed) => {
            base("failed", Vec::new())
        }
        Err(omni_knowledge::publication::AcceptedHistoryError::Invalid) => {
            base("invalid", Vec::new())
        }
    }
}

fn error_json(error: &Error, path: &str) -> String {
    match error {
        Error::UnsupportedCursor => {
            serde_json::json!({"op":"error","code":"unsupported_cursor"}).to_string()
        }
        Error::BudgetExhausted { limit } => {
            serde_json::json!({"op":"error","code":"budget_exhausted","limit":limit}).to_string()
        }
        Error::NotLanded => {
            serde_json::json!({"op":"error","code":"not_landed","path":path}).to_string()
        }
        Error::NotAPage => {
            serde_json::json!({"op":"error","code":"not_a_page","path":path}).to_string()
        }
        Error::Invalid => {
            serde_json::json!({"op":"error","code":"invalid","path":path}).to_string()
        }
        Error::NotFound => {
            serde_json::json!({"op":"error","code":"not_found","path":path}).to_string()
        }
        Error::Offline => {
            serde_json::json!({"op":"error","code":"offline","path":path}).to_string()
        }
        Error::Exists => serde_json::json!({"op":"error","code":"exists","path":path}).to_string(),
        Error::OwnerRequired => {
            serde_json::json!({"op":"error","code":"owner_required","path":path}).to_string()
        }
        Error::Publish(error) => serde_json::json!({"op":"error","code":error.code()}).to_string(),
    }
}

fn classify(text_root: &str, path: &str) -> NodeKind {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.first() == Some(&"sources") {
        return NodeKind::Pointer;
    }
    if let Some(name) = parts.last()
        && parts.first() == Some(&text_root)
        && matches!(*name, "index.md" | "log.md")
    {
        return NodeKind::Reserved;
    }
    if parts.first() == Some(&text_root) {
        return NodeKind::Governed;
    }
    if parts.first() == Some(&"raw") {
        return NodeKind::Original;
    }
    NodeKind::Ungoverned
}

fn relative(path: &str) -> Result<PathBuf, Error> {
    if path.is_empty() {
        return Ok(PathBuf::new());
    }
    let parsed = Path::new(path);
    if parsed.is_absolute() {
        return Err(Error::Invalid);
    }
    for component in parsed.components() {
        match component {
            Component::Normal(name)
                if name != ".omni" && name != ".git" && name != "omni-knowledge.json" => {}
            _ => return Err(Error::Invalid),
        }
    }
    Ok(parsed.to_path_buf())
}

struct SearchHit {
    path: String,
    text: String,
}

/// Governed libraries are the ones the history owner already recognizes.
fn governed_library(library: &Library) -> Result<Option<omni_knowledge::KnowledgeBase>, Error> {
    let kb = access::selected(library)?;
    match omni_knowledge::publication::LocalHistory::governs(&kb) {
        Ok(true) => Ok(Some(kb)),
        Ok(false) => Ok(None),
        Err(_) => Err(Error::Offline),
    }
}

/// Eligible page paths from the notebook listing. Missing History is offline, not an empty list.
fn admitted_pages(
    kb: omni_knowledge::KnowledgeBase,
    text_root: &str,
    dependencies: &mut Dependencies,
) -> Result<Vec<String>, Error> {
    let mut output = Vec::new();
    let access = omni_knowledge::mcp_native::NativeQueryHost::write_notebook_checked(
        kb,
        omni_knowledge::mcp_native::NotebookCommand::List {
            include_inactive: true,
        },
        true,
        &mut output,
    )
    .map_err(|error| owner_error!(&error))?;
    dependencies.notebook = Some(access);
    let output = String::from_utf8(output).map_err(|_| Error::Invalid)?;
    let value: serde_json::Value =
        serde_json::from_str(output.trim()).map_err(|_| Error::Invalid)?;
    let pages = value
        .get("pages")
        .and_then(|item| item.as_array())
        .ok_or(Error::Invalid)?;
    let mut paths = Vec::new();
    for page in pages {
        let id = page
            .get("page_id")
            .and_then(|item| item.as_str())
            .ok_or(Error::Invalid)?;
        paths.push(format!("{text_root}/{id}.md"));
    }
    Ok(paths)
}

/// Accepted bytes for one page. This reads the pinned revision, not the working file.
fn accepted_body(
    kb: omni_knowledge::KnowledgeBase,
    text_root: &str,
    path: &str,
    length: u64,
    revision: Option<&str>,
    dependencies: &mut Dependencies,
) -> Result<Body, Error> {
    let id = path
        .strip_prefix(text_root)
        .and_then(|relative| relative.strip_prefix('/'))
        .and_then(|page| page.strip_suffix(".md"))
        .ok_or(Error::NotAPage)?;
    let mut output = Vec::new();
    let access = omni_knowledge::mcp_native::NativeQueryHost::write_notebook_checked(
        kb,
        omni_knowledge::mcp_native::NotebookCommand::Read {
            page_id: id,
            revision,
            include_inactive: true,
        },
        true,
        &mut output,
    )
    .map_err(|error| owner_error!(&error))?;
    dependencies.notebook = Some(access);
    let output = String::from_utf8(output).map_err(|_| Error::Invalid)?;
    let value: serde_json::Value =
        serde_json::from_str(output.trim()).map_err(|_| Error::Invalid)?;
    let mut text = value
        .get("content")
        .and_then(|item| item.as_str())
        .ok_or(Error::Invalid)?
        .to_owned();
    let version = value
        .get("notebook_revision")
        .and_then(|item| item.as_str())
        .ok_or(Error::Invalid)?
        .to_owned();
    let page_id = value
        .get("page_id")
        .and_then(|item| item.as_str())
        .ok_or(Error::Invalid)?
        .to_owned();
    let library_id = value
        .get("library_id")
        .and_then(|item| item.as_str())
        .ok_or(Error::Invalid)?
        .to_owned();
    let facts = value.get("facts").cloned().ok_or(Error::Invalid)?;
    let truncated = text.len() as u64 > length;
    if truncated {
        let mut end = length as usize;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    Ok(Body {
        path: path.to_owned(),
        label: "accepted",
        text,
        truncated,
        limit: length,
        version: Some(version),
        page_id: Some(page_id),
        library_id: Some(library_id),
        facts: Some(facts),
    })
}

/// Governed hits come from the history query. Raw hits are the owner's ungoverned rows.
fn search(library: &Library, query: &str) -> Result<Vec<SearchHit>, Error> {
    if query.is_empty() {
        return Err(Error::Invalid);
    }
    let governed = governed_library(library)?.is_some();
    let native = if governed {
        omni_knowledge::native_service::reader_filters::query(root(library), query, "bm25", &[])
    } else {
        omni_knowledge::native_service::reader_filters::grep(root(library), query, &[])
    }
    .map_err(|error| owner_error!(&error))?;
    let mut hits = Vec::new();
    if governed {
        match omni_knowledge::native_service::reader_filters::query_including_sources(
            root(library),
            query,
            "bm25",
            &[],
        ) {
            Ok(raw) => {
                for hit in raw.hits {
                    if !hit.ungoverned {
                        continue;
                    }
                    hits.push(SearchHit {
                        path: hit.path,
                        text: hit.text,
                    });
                }
            }
            Err(error) => {
                let classified = owner_error!(&error);
                if !matches!(classified, Error::Invalid) {
                    return Err(classified);
                }
            }
        }
    }
    for hit in native.hits {
        if !governed && governed_path(&library.text_root, &hit.path) {
            hits.push(SearchHit {
                path: hit.path,
                text: String::new(),
            });
            continue;
        }
        hits.push(SearchHit {
            path: hit.path,
            text: hit.text,
        });
    }
    Ok(hits)
}

fn governed_path(text_root: &str, path: &str) -> bool {
    path == text_root || path.starts_with(&format!("{text_root}/"))
}

fn unclassified(error: &impl std::fmt::Display) -> Error {
    let text = error.to_string();
    if text.contains("Offline") || text.contains("NotFound") {
        Error::Offline
    } else if text.contains("NotExposed") {
        Error::NotLanded
    } else {
        Error::Invalid
    }
}

fn native_error(error: omni_knowledge::native_service::scoped_read::Error, limit: u32) -> Error {
    match error {
        omni_knowledge::native_service::scoped_read::Error::UnsupportedCursor => {
            Error::UnsupportedCursor
        }
        omni_knowledge::native_service::scoped_read::Error::BudgetExhausted => {
            Error::BudgetExhausted { limit }
        }
        omni_knowledge::native_service::scoped_read::Error::NotFound => Error::NotFound,
        omni_knowledge::native_service::scoped_read::Error::Invalid => Error::Invalid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_original_is_readable_and_home_bytes_are_not() {
        let dir = tempfile_dir();
        omni_knowledge::KnowledgeBase::init(&dir, "Bridge").unwrap();
        std::fs::write(dir.join("raw/hello.md"), "bridge raw hello\n").unwrap();
        std::fs::write(dir.join("pages/home.md"), "GOVERNED-BODY-B\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut blocked = std::fs::metadata(dir.join("pages/home.md"))
                .unwrap()
                .permissions();
            blocked.set_mode(0o000);
            std::fs::set_permissions(dir.join("pages/home.md"), blocked).unwrap();
        }
        std::fs::write(dir.join("sources/ks_1.md"), "pointer body\n").unwrap();
        std::fs::write(dir.join("loose.md"), "loose ungoverned\n").unwrap();
        std::fs::create_dir_all(dir.join("nested")).unwrap();
        std::fs::write(dir.join("nested/omni-knowledge.json"), "{}\n").unwrap();
        std::fs::write(dir.join("nested/secret.md"), "NESTED-SECRET\n").unwrap();

        let library = open(&dir).unwrap();
        assert_eq!(library.text_root, "pages");
        let raw = read(&library, "raw/hello.md", 0, 524_288).unwrap();
        assert_eq!(raw.label, "ungoverned_source");
        assert_eq!(raw.text, "bridge raw hello\n");
        assert!(!raw.truncated);
        assert_eq!(raw.limit, 524_288);

        let home_read = read(&library, "pages/home.md", 0, 524_288);
        assert!(matches!(home_read, Err(Error::NotLanded)));
        let pointer = read(&library, "sources/ks_1.md", 0, 524_288);
        assert!(matches!(pointer, Err(Error::NotAPage)));
        let loose = read(&library, "loose.md", 0, 524_288).unwrap();
        assert_eq!(loose.text, "loose ungoverned\n");
        assert_eq!(loose.label, "ungoverned_source");

        let reply = answer(&library, r#"{"op":"read","path":"raw/hello.md"}"#).unwrap();
        assert!(reply.contains("bridge raw hello"));
        assert!(!reply.contains("GOVERNED-BODY-B"));
        assert!(!reply.contains("published"));
        let hidden = answer(&library, r#"{"op":"read","path":"pages/home.md"}"#).unwrap();
        assert!(hidden.contains("not_landed"));
        assert!(!hidden.contains("GOVERNED-BODY-B"));
        assert!(!hidden.contains("published"));

        assert!(matches!(
            browse(&library, "", Some("cursor"), 50),
            Err(Error::UnsupportedCursor)
        ));
        let limited = browse(&library, "", None, 1);
        assert!(
            matches!(limited, Err(Error::BudgetExhausted { limit: 1 })),
            "limited browse: {limited:?}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let home = dir.join("pages/home.md");
            let mut open_mode = std::fs::metadata(&home).unwrap().permissions();
            open_mode.set_mode(0o644);
            std::fs::set_permissions(&home, open_mode).unwrap();
        }
        let listed = browse(&library, "", None, 50).unwrap();
        assert!(
            listed
                .iter()
                .any(|node| { node.path == "raw" && node.kind == NodeKind::Directory }),
            "root shows raw as a folder: {listed:?}"
        );
        assert!(
            listed
                .iter()
                .any(|node| { node.path == "sources" && node.kind == NodeKind::Directory }),
            "root shows sources as a folder: {listed:?}"
        );
        assert!(
            listed
                .iter()
                .any(|node| { node.path == "pages" && node.kind == NodeKind::Directory }),
            "root shows pages as a folder: {listed:?}"
        );
        assert!(
            listed
                .iter()
                .all(|node| { node.path != "raw/hello.md" && node.path != "pages/home.md" }),
            "root does not flatten folder children: {listed:?}"
        );
        let raw_entries = browse(&library, "raw", None, 50).unwrap();
        assert!(
            raw_entries
                .iter()
                .any(|node| { node.path == "raw/hello.md" && node.kind == NodeKind::Original }),
            "raw folder shows its file: {raw_entries:?}"
        );
        let page_entries = browse(&library, "pages", None, 50).unwrap();
        assert!(
            page_entries
                .iter()
                .any(|node| { node.path == "pages/home.md" && node.kind == NodeKind::Governed }),
            "pages folder shows its page: {page_entries:?}"
        );
        assert_eq!(listed[0].limit, 50);
        assert_eq!(governed_body("pages/home.md"), Err(Error::NotLanded));
        assert!(
            listed.iter().all(|node| !node.path.contains("nested/")),
            "native browse omits a nested library: {listed:?}"
        );
        let nested = read(&library, "nested/secret.md", 0, 64);
        assert!(
            !matches!(nested, Ok(ref body) if body.text.contains("NESTED-SECRET")),
            "a nested library file is not a raw read: {nested:?}"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut open_mode = std::fs::metadata(dir.join("pages/home.md"))
                .unwrap()
                .permissions();
            open_mode.set_mode(0o644);
            std::fs::set_permissions(dir.join("pages/home.md"), open_mode).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn native_initializer_reads_raw_and_a_hand_written_marker_does_not() {
        let handwritten = tempfile_dir();
        std::fs::create_dir_all(handwritten.join("raw")).unwrap();
        std::fs::write(
            handwritten.join("omni-knowledge.json"),
            "{\"version\":2,\"name\":\"Bridge\",\"text_root\":\"pages\"}\n",
        )
        .unwrap();
        std::fs::write(handwritten.join("raw/hello.md"), "bridge raw hello\n").unwrap();
        assert!(matches!(open(&handwritten), Err(Error::Invalid)));

        let dir = tempfile_dir();
        omni_knowledge::KnowledgeBase::init(&dir, "Bridge").unwrap();
        std::fs::write(dir.join("raw/hello.md"), "bridge raw hello\n").unwrap();
        let library = open(&dir).unwrap();
        let reply = answer(&library, r#"{"op":"read","path":"raw/hello.md"}"#).unwrap();
        assert!(reply.contains("bridge raw hello"), "{reply}");
        assert!(reply.contains("ungoverned_source"), "{reply}");
        assert!(!reply.contains("published"), "{reply}");
        let _ = std::fs::remove_dir_all(&handwritten);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tempfile_dir() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..100 {
            let dir = std::env::temp_dir().join(format!(
                "ui-bridge-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&dir) {
                Ok(()) => return dir,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create test directory: {error}"),
            }
        }
        panic!("cannot allocate a unique test directory")
    }
}
