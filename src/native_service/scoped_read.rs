//! Selected-library browse and range read.
//!
//! Browse, verify, and read go through `NativeLibraryService`. This module does not
//! walk directories or read file bytes itself.

use std::{fs::File, path::Path};

use base64::Engine;
use omni_service::{
    self as wire,
    authority::{LocalPolicy, Owner, Selection, Session, TransportFacts},
};

use super::NativeLibraryService;

/// One entry the native browse owner returned.
#[derive(Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub directory: bool,
}

/// Bytes from `VerifySource` and `ReadRange`.
#[derive(Debug, PartialEq, Eq)]
pub struct Range {
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

/// The native owner refused the browse or the read.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    UnsupportedCursor,
    BudgetExhausted,
    NotFound,
    Invalid,
}

/// List `path` and the directories the owner returns under it.
/// A nested library is absent because browse omits that directory.
pub fn browse(
    root: &Path,
    path: &str,
    cursor: Option<&str>,
    limit: u32,
) -> Result<Vec<Entry>, Error> {
    browse_outside(root, path, cursor, limit, None)
}

/// List `path`, omitting one directory prefix and everything under it.
/// The omitted prefix is not a visibility decision. The caller names a tree it will list elsewhere.
pub fn browse_outside(
    root: &Path,
    path: &str,
    cursor: Option<&str>,
    limit: u32,
    skip: Option<&str>,
) -> Result<Vec<Entry>, Error> {
    if cursor.is_some() {
        return Err(Error::UnsupportedCursor);
    }
    if limit == 0 {
        return Err(Error::Invalid);
    }
    let opened = open(root)?;
    let mut found = Vec::new();
    collect(
        &opened.service,
        &opened.session,
        path,
        limit,
        skip,
        &mut found,
    )?;
    found.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(found)
}

/// Native version and policy pins for a working read or direct listing.
pub struct WorkingAccess {
    delivery: wire::runtime::Delivery,
    library: String,
    directories: Vec<String>,
}

impl WorkingAccess {
    /// Recheck the pins and each disclosed directory under the selected home.
    /// A new marker inside a child does not change its parent's directory version.
    pub fn check(&self, root: &File, library: &str) -> Result<(), Error> {
        if self.library != library {
            return Err(Error::Invalid);
        }
        self.delivery.check().map_err(|_| Error::NotFound)?;
        for path in &self.directories {
            let directory =
                super::LibraryHost::open_root(root, path).map_err(|_| Error::NotFound)?;
            if !matches!(
                rustix::fs::statat(
                    &directory,
                    crate::CONFIG_FILE,
                    rustix::fs::AtFlags::SYMLINK_NOFOLLOW
                ),
                Err(rustix::io::Errno::NOENT)
            ) {
                return Err(Error::NotFound);
            }
        }
        Ok(())
    }
}

/// List only the direct children of `path` through the same native browse owner.
pub fn browse_direct(
    root: &Path,
    path: &str,
    cursor: Option<&str>,
    limit: u32,
) -> Result<Vec<Entry>, Error> {
    checked_browse(root, path, cursor, limit).map(|(entries, _)| entries)
}

/// List direct children and keep the exact native delivery for a later permission check.
pub fn checked_browse(
    root: &Path,
    path: &str,
    cursor: Option<&str>,
    limit: u32,
) -> Result<(Vec<Entry>, WorkingAccess), Error> {
    if cursor.is_some() {
        return Err(Error::UnsupportedCursor);
    }
    if limit == 0 {
        return Err(Error::Invalid);
    }
    let opened = open(root)?;
    let (page, delivery) = call(
        &opened.service,
        &opened.session,
        serde_json::json!({
            "op": "browse",
            "library_id": opened.service.library_id().as_str(),
            "mount_id": null,
            "path": path,
            "cursor": null,
            "limit": limit
        }),
    )?;
    let entries = page
        .get("entries")
        .and_then(|item| item.as_array())
        .ok_or(Error::Invalid)?;
    let mut found = Vec::new();
    for entry in entries {
        let child = entry
            .get("path")
            .and_then(|item| item.as_str())
            .ok_or(Error::Invalid)?;
        found.push(Entry {
            path: child.to_owned(),
            directory: entry.get("kind").and_then(|item| item.as_str()) == Some("directory"),
        });
    }
    found.sort_by(|left, right| left.path.cmp(&right.path));
    let directories = found
        .iter()
        .filter(|entry| entry.directory)
        .map(|entry| entry.path.clone())
        .chain((!path.is_empty()).then(|| path.to_owned()))
        .collect();
    Ok((
        found,
        WorkingAccess {
            delivery,
            library: opened.service.library_id().as_str().to_owned(),
            directories,
        },
    ))
}

/// Read one range of a file the owner lists. Governed paths are refused by the caller first.
pub fn read_range(root: &Path, path: &str, offset: u64, length: u64) -> Result<Range, Error> {
    checked_read(root, path, offset, length).map(|(range, _)| range)
}

/// Keep the exact source verification behind the requested range, without caching its body.
pub fn checked_read(
    root: &Path,
    path: &str,
    offset: u64,
    length: u64,
) -> Result<(Range, WorkingAccess), Error> {
    if length == 0 || path.is_empty() {
        return Err(Error::Invalid);
    }
    let opened = open(root)?;
    let source = listed_file(&opened.service, &opened.session, path)?;
    let library_id = opened.service.library_id().as_str();
    let source_id = source
        .get("source_id")
        .and_then(|item| item.as_str())
        .ok_or(Error::Invalid)?;
    let size = json_u64(source.get("size_bytes")).ok_or(Error::Invalid)?;
    let source_ref = serde_json::json!({"library_id": library_id, "source_id": source_id});
    let (verified, delivery) = call(
        &opened.service,
        &opened.session,
        serde_json::json!({
            "op": "verify_source",
            "source": source_ref,
            "budget": {
                "max_files": 1,
                "max_bytes": size.max(1).to_string(),
                "max_millis": 30000,
                "max_memory_bytes": "1048576"
            }
        }),
    )?;
    let version = verified
        .get("source")
        .and_then(|item| item.get("version"))
        .cloned()
        .ok_or(Error::Invalid)?;
    let (content, _) = call(
        &opened.service,
        &opened.session,
        serde_json::json!({
            "op": "read_range",
            "source": {"library_id": library_id, "source_id": source_id},
            "expected": version,
            "offset": offset.to_string(),
            "length": length
        }),
    )?;
    let encoded = content
        .get("bytes_base64")
        .and_then(|item| item.as_str())
        .ok_or(Error::Invalid)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .map_err(|_| Error::Invalid)?;
    let truncated = content
        .get("truncated")
        .and_then(|item| item.as_bool())
        .unwrap_or(false);
    Ok((
        Range { bytes, truncated },
        WorkingAccess {
            delivery,
            library: library_id.to_owned(),
            directories: Vec::new(),
        },
    ))
}

struct Opened {
    service: NativeLibraryService,
    session: Session,
    _owner: Owner,
    _selection: Selection,
}

fn open(root: &Path) -> Result<Opened, Error> {
    let library = crate::KnowledgeBase::open(root).map_err(|_| Error::NotFound)?;
    if library.root != root.canonicalize().map_err(|_| Error::NotFound)? {
        return Err(Error::NotFound);
    }
    let mut policy = LocalPolicy {
        mode: wire::ExposureMode::ReadOnly,
        sensitive: false,
        excluded_paths: vec![],
        transports: vec![wire::Transport::OwnerStdio],
        http_hosts: vec![],
        http_origins: vec![],
    };
    policy.excluded_paths =
        crate::publication::LocalHistory::exclusions(&library).map_err(|_| Error::Invalid)?;
    let (service, owner, selection) =
        NativeLibraryService::ordinary_local(library, policy).map_err(|_| Error::Invalid)?;
    let session = service
        .connect(TransportFacts::OwnerStdio)
        .map_err(|_| Error::Invalid)?;
    Ok(Opened {
        service,
        session,
        _owner: owner,
        _selection: selection,
    })
}

fn collect(
    service: &NativeLibraryService,
    session: &Session,
    path: &str,
    limit: u32,
    skip: Option<&str>,
    found: &mut Vec<Entry>,
) -> Result<(), Error> {
    let (page, _) = call(
        service,
        session,
        serde_json::json!({
            "op": "browse",
            "library_id": service.library_id().as_str(),
            "mount_id": null,
            "path": path,
            "cursor": null,
            "limit": limit
        }),
    )?;
    let entries = page
        .get("entries")
        .and_then(|item| item.as_array())
        .ok_or(Error::Invalid)?;
    for entry in entries {
        let child = entry
            .get("path")
            .and_then(|item| item.as_str())
            .ok_or(Error::Invalid)?;
        let directory = entry.get("kind").and_then(|item| item.as_str()) == Some("directory");
        found.push(Entry {
            path: child.to_owned(),
            directory,
        });
        if found.len() > limit as usize {
            return Err(Error::BudgetExhausted);
        }
        if directory && !skipped(child, skip) {
            collect(service, session, child, limit, skip, found)?;
        }
    }
    Ok(())
}

/// True when `path` is the directory the caller asked this walk not to enter.
fn skipped(path: &str, skip: Option<&str>) -> bool {
    let Some(skip) = skip.filter(|prefix| !prefix.is_empty()) else {
        return false;
    };
    path == skip || path.starts_with(&format!("{skip}/"))
}

fn listed_file(
    service: &NativeLibraryService,
    session: &Session,
    path: &str,
) -> Result<serde_json::Value, Error> {
    let mut directory = String::new();
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    if parts.is_empty() {
        return Err(Error::Invalid);
    }
    for (index, part) in parts.iter().enumerate() {
        let (page, _) = call(
            service,
            session,
            serde_json::json!({
                "op": "browse",
                "library_id": service.library_id().as_str(),
                "mount_id": null,
                "path": directory,
                "cursor": null,
                "limit": 1000
            }),
        )?;
        let entries = page
            .get("entries")
            .and_then(|item| item.as_array())
            .ok_or(Error::Invalid)?;
        let entry = entries
            .iter()
            .find(|item| item.get("name").and_then(|name| name.as_str()) == Some(*part))
            .ok_or(Error::NotFound)?;
        let child = entry
            .get("path")
            .and_then(|item| item.as_str())
            .ok_or(Error::Invalid)?;
        let directory_entry = entry.get("kind").and_then(|item| item.as_str()) == Some("directory");
        if index + 1 == parts.len() {
            if directory_entry {
                return Err(Error::Invalid);
            }
            return entry.get("source").cloned().ok_or(Error::Invalid);
        }
        if !directory_entry {
            return Err(Error::Invalid);
        }
        directory = child.to_owned();
    }
    Err(Error::NotFound)
}

/// Decode the native response and return its live checks with the result.
fn call(
    service: &NativeLibraryService,
    session: &Session,
    command: serde_json::Value,
) -> Result<(serde_json::Value, wire::runtime::Delivery), Error> {
    let frame = serde_json::to_vec(&serde_json::json!({
        "wire_version": 1,
        "request_id": "scoped-read",
        "command": command
    }))
    .map_err(|_| Error::Invalid)?;
    let delivery = service
        .dispatch(&frame, session)
        .map_err(|_| Error::Invalid)?;
    let bytes = delivery.encode().map_err(|_| Error::Invalid)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    let result = value.get("result").cloned().ok_or(Error::Invalid)?;
    if result.get("type").and_then(|item| item.as_str()) == Some("error") {
        return Err(
            match result
                .pointer("/error/code")
                .and_then(|item| item.as_str())
                .unwrap_or("")
            {
                "unsupported" => Error::UnsupportedCursor,
                "budget_exhausted" => Error::BudgetExhausted,
                "not_exposed" | "not_found" => Error::NotFound,
                _ => Error::Invalid,
            },
        );
    }
    Ok((result, delivery))
}

fn json_u64(value: Option<&serde_json::Value>) -> Option<u64> {
    let value = value?;
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
}
