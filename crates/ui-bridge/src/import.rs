//! Native-bound browser file import through the existing knowledge import owner.

use super::{Error, Library, error_json};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;

/// One exact native import action bound by the host before a WebView message can execute.
#[derive(Debug, PartialEq, Eq)]
pub struct ImportApproval {
    name: String,
    bytes: Vec<u8>,
}

/// Bind one exact browser file selection to the already selected library.
/// The host must call this from native code after its file-choice action; decoded WebView JSON cannot bind itself.
pub fn bind_import(library: &mut Library, message: &str) -> Result<(), Error> {
    let approval = library
        .import_approval
        .get_mut()
        .map_err(|_| Error::Invalid)?;
    *approval = None;
    let value: Value = serde_json::from_str(message).map_err(|_| Error::Invalid)?;
    let (name, encoded) = parse(&value).ok_or(Error::Invalid)?;
    if !valid_name(name) {
        return Err(Error::Invalid);
    }
    let bytes = decode_hex(encoded).ok_or(Error::Invalid)?;
    *approval = Some(ImportApproval {
        name: name.to_owned(),
        bytes,
    });
    Ok(())
}

/// Execute only the exactly matching native-bound import through `KnowledgeBase::import`.
pub(super) fn import(library: &Library, value: &Value) -> String {
    let Some((name, encoded)) = parse(value) else {
        return error_json(&Error::Invalid, "");
    };
    if !valid_name(name) {
        return error_json(&Error::Invalid, name);
    }
    let Some(bytes) = decode_hex(encoded) else {
        return error_json(&Error::Invalid, name);
    };
    let approved = (|| {
        let mut slot = library.import_approval.lock().ok()?;
        let current = slot.as_ref()?;
        if current.name == name && current.bytes == bytes {
            slot.take()
        } else {
            None
        }
    })();
    let Some(approved) = approved else {
        return error_json(&Error::OwnerRequired, name);
    };
    if excluded(&library.root, &format!("raw/{name}")) {
        return error_json(&Error::NotFound, name);
    }
    let result = (|| -> Result<String, Error> {
        let directory = tempfile::tempdir().map_err(|_| Error::Invalid)?;
        let source = directory.path().join(name);
        let mut file = std::fs::File::create_new(&source).map_err(|_| Error::Invalid)?;
        file.write_all(&approved.bytes)
            .map_err(|_| Error::Invalid)?;
        file.sync_all().map_err(|_| Error::Invalid)?;
        drop(file);
        let kb = omni_knowledge::KnowledgeBase::open(&library.root).map_err(|_| Error::Invalid)?;
        kb.import(&source, &[])
            .map_err(|error| import_error(&format!("{error:#}")))
    })();
    match result {
        Ok(path) => json!({"op":"import","path":path,"bytes":approved.bytes.len()}).to_string(),
        Err(error) => error_json(&error, name),
    }
}

/// Parse the exact import envelope, allowing only the transport request id as an extra field.
fn parse(value: &Value) -> Option<(&str, &str)> {
    let fields = value.as_object()?;
    if fields.get("op")?.as_str()? != "import" {
        return None;
    }
    let mut keys: Vec<&str> = fields.keys().map(String::as_str).collect();
    keys.retain(|key| *key != "id");
    keys.sort_unstable();
    if keys != ["bytes_hex", "name", "op"] {
        return None;
    }
    if let Some(id) = fields.get("id") {
        id.as_str()?;
    }
    Some((
        fields.get("name")?.as_str()?,
        fields.get("bytes_hex")?.as_str()?,
    ))
}

/// The browser supplies exactly one UTF-8 file name, never a path, control text, or reserved library name.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | ".." | ".omni" | ".git" | "omni-knowledge.json")
        && !name.contains('\\')
        && !name.chars().any(char::is_control)
        && Path::new(name).file_name().and_then(|item| item.to_str()) == Some(name)
}

/// Decode the bridge's lowercase hexadecimal byte representation.
fn decode_hex(encoded: &str) -> Option<Vec<u8>> {
    if !encoded.len().is_multiple_of(2) {
        return None;
    }
    let mut output = Vec::with_capacity(encoded.len() / 2);
    for pair in encoded.as_bytes().as_chunks::<2>().0 {
        let text = std::str::from_utf8(pair).ok()?;
        output.push(u8::from_str_radix(text, 16).ok()?);
    }
    Some(output)
}

/// Apply the same exact-or-descendant exclusion rule as the native exposure owner.
fn excluded(root: &Path, target: &str) -> bool {
    let Ok(kb) = omni_knowledge::KnowledgeBase::open(root) else {
        return true;
    };
    let Ok(paths) = omni_knowledge::publication::LocalHistory::exclusions(&kb) else {
        return true;
    };
    paths.iter().any(|path| {
        target == path.as_str()
            || target
                .strip_prefix(path.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

/// Preserve the native owner's collision refusal as a typed bridge error.
fn import_error(text: &str) -> Error {
    if text.contains("File exists") || text.contains("destination already exists") {
        Error::Exists
    } else {
        Error::Invalid
    }
}
