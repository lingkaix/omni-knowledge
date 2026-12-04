//! Scoped reads for one selected library.
//!
//! [`governed_body`] is where U2 eligibility and the U3 revision-bound read plug in.
//! It does not open the home file, and this crate never labels a body published.

use std::fs;
use std::path::{Component, Path, PathBuf};

/// Largest browse page. Native browse uses the same ceiling.
pub const BROWSE_LIMIT_MAX: u32 = 1_000;
/// Largest read. Native `ReadRange` uses the same ceiling.
pub const READ_LIMIT_MAX: u64 = 524_288;

/// One opened library and the text root declared in its marker.
#[derive(Debug)]
pub struct Library {
    root: PathBuf,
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

/// Bytes from a raw original or other ungoverned text.
#[derive(Debug, PartialEq, Eq)]
pub struct Body {
    pub path: String,
    pub label: &'static str,
    pub text: String,
    pub truncated: bool,
    pub limit: u64,
}

/// A scoped read failed closed.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    UnsupportedCursor,
    BudgetExhausted { limit: u32 },
    NotLanded,
    NotAPage,
    Invalid,
    NotFound,
}

/// Open the selected library and read its declared text root.
pub fn open(root: &Path) -> Result<Library, Error> {
    let root = root.canonicalize().map_err(|_| Error::NotFound)?;
    let marker = fs::read(root.join("omni-knowledge.json")).map_err(|_| Error::NotFound)?;
    let value: serde_json::Value = serde_json::from_slice(&marker).map_err(|_| Error::Invalid)?;
    let text_root = value
        .get("text_root")
        .and_then(|item| item.as_str())
        .unwrap_or("wiki");
    if !matches!(text_root, "pages" | "wiki") {
        return Err(Error::Invalid);
    }
    Ok(Library {
        root,
        text_root: text_root.to_owned(),
    })
}

/// The selected library root. Callers pass it to the native search owner.
pub fn root(library: &Library) -> &Path {
    &library.root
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
    if cursor.is_some() {
        return Err(Error::UnsupportedCursor);
    }
    if limit == 0 || limit > BROWSE_LIMIT_MAX {
        return Err(Error::Invalid);
    }
    let start = relative(path)?;
    let mut found = Vec::new();
    walk(library, &start, &mut found, limit)?;
    found.sort_by(|left, right| left.path.cmp(&right.path));
    if found.len() > limit as usize {
        return Err(Error::BudgetExhausted { limit });
    }
    Ok(found)
}

/// Read one raw original or ungoverned text file. Governed and reserved paths stop at [`governed_body`].
pub fn read(library: &Library, path: &str, offset: u64, length: u64) -> Result<Body, Error> {
    if length == 0 || length > READ_LIMIT_MAX {
        return Err(Error::Invalid);
    }
    let relative_path = relative(path)?;
    let kind = classify(&library.text_root, path);
    match kind {
        NodeKind::Governed | NodeKind::Reserved => governed_body(path),
        NodeKind::Pointer => Err(Error::NotAPage),
        NodeKind::Directory => Err(Error::Invalid),
        NodeKind::Original | NodeKind::Ungoverned => {
            let full = library.root.join(&relative_path);
            let meta = fs::symlink_metadata(&full).map_err(|_| Error::NotFound)?;
            if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                return Err(Error::Invalid);
            }
            let bytes = fs::read(&full).map_err(|_| Error::NotFound)?;
            let start = usize::try_from(offset).map_err(|_| Error::Invalid)?;
            if start > bytes.len() {
                return Err(Error::Invalid);
            }
            let end = start.saturating_add(usize::try_from(length).map_err(|_| Error::Invalid)?);
            let truncated = end < bytes.len();
            let slice = if truncated {
                &bytes[start..end]
            } else {
                &bytes[start..]
            };
            let text = String::from_utf8_lossy(slice).into_owned();
            Ok(Body {
                path: path.to_owned(),
                label: "ungoverned_source",
                text,
                truncated,
                limit: length,
            })
        }
    }
}

/// Answer one page message. `None` leaves the shell's other replies alone.
pub fn answer(library: &Library, message: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    let op = value.get("op").and_then(|item| item.as_str())?;
    match op {
        "read" => {
            let path = value
                .get("path")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let length = value
                .get("length")
                .and_then(|item| item.as_u64())
                .unwrap_or(READ_LIMIT_MAX);
            Some(match read(library, path, 0, length) {
                Ok(body) => serde_json::json!({
                    "op": "read",
                    "label": body.label,
                    "path": body.path,
                    "text": body.text,
                    "truncated": body.truncated,
                    "limit": body.limit,
                    "text_root": library.text_root,
                })
                .to_string(),
                Err(error) => error_json(&error, path),
            })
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
            Some(match browse(library, path, cursor, limit) {
                Ok(entries) => serde_json::json!({
                    "op": "browse",
                    "text_root": library.text_root,
                    "limit": limit,
                    "entries": entries.iter().map(|node| serde_json::json!({
                        "path": node.path,
                        "kind": kind_name(node.kind_ref()),
                    })).collect::<Vec<_>>(),
                })
                .to_string(),
                Err(error) => error_json(&error, path),
            })
        }
        _ => None,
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
    }
}

fn classify(text_root: &str, path: &str) -> NodeKind {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.iter().any(|part| *part == "sources") {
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

fn walk(library: &Library, start: &Path, found: &mut Vec<Node>, limit: u32) -> Result<(), Error> {
    let directory = library.root.join(start);
    let meta = fs::symlink_metadata(&directory).map_err(|_| Error::NotFound)?;
    if meta.file_type().is_symlink() {
        return Err(Error::Invalid);
    }
    if meta.file_type().is_file() {
        let path = start.to_string_lossy().replace('\\', "/");
        push_file(library, &path, found, limit)?;
        return Ok(());
    }
    if !meta.is_dir() {
        return Err(Error::Invalid);
    }
    let entries = fs::read_dir(&directory).map_err(|_| Error::NotFound)?;
    for entry in entries {
        let entry = entry.map_err(|_| Error::NotFound)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or(Error::Invalid)?;
        if matches!(name, "." | ".." | ".omni" | ".git" | "omni-knowledge.json") {
            continue;
        }
        let child = start.join(name);
        let file_type = entry.file_type().map_err(|_| Error::NotFound)?;
        if file_type.is_symlink() {
            continue;
        }
        let path = child.to_string_lossy().replace('\\', "/");
        if file_type.is_dir() {
            found.push(Node {
                path,
                kind: NodeKind::Directory,
                limit,
            });
            if found.len() > limit as usize {
                return Err(Error::BudgetExhausted { limit });
            }
            walk(library, &child, found, limit)?;
        } else if file_type.is_file() {
            push_file(library, &path, found, limit)?;
        }
    }
    Ok(())
}

fn push_file(
    library: &Library,
    path: &str,
    found: &mut Vec<Node>,
    limit: u32,
) -> Result<(), Error> {
    found.push(Node {
        path: path.to_owned(),
        kind: classify(&library.text_root, path),
        limit,
    });
    if found.len() > limit as usize {
        return Err(Error::BudgetExhausted { limit });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_original_is_readable_and_home_bytes_are_not() {
        let dir = tempfile_dir();
        std::fs::create_dir_all(dir.join("raw")).unwrap();
        std::fs::create_dir_all(dir.join("pages")).unwrap();
        std::fs::create_dir_all(dir.join("sources")).unwrap();
        std::fs::write(
            dir.join("omni-knowledge.json"),
            r#"{"name":"Bridge","text_root":"pages"}"#,
        )
        .unwrap();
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
        assert!(matches!(
            browse(&library, "", None, 1),
            Err(Error::BudgetExhausted { limit: 1 })
        ));
        let listed = browse(&library, "", None, 50).unwrap();
        assert!(
            listed
                .iter()
                .any(|node| { node.path == "raw/hello.md" && node.kind == NodeKind::Original })
        );
        assert!(
            listed
                .iter()
                .any(|node| { node.path == "sources/ks_1.md" && node.kind == NodeKind::Pointer })
        );
        assert!(
            listed
                .iter()
                .any(|node| { node.path == "pages/home.md" && node.kind == NodeKind::Governed })
        );
        assert_eq!(listed[0].limit, 50);
        assert_eq!(governed_body("pages/home.md"), Err(Error::NotLanded));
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

    fn tempfile_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ui-bridge-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
