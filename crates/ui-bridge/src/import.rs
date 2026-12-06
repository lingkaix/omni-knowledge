//! Browser-selected file import through the existing native import owner.

use std::fs;
use std::io::Write;
use std::path::Path;

use serde_json::{Value, json};

use super::{Error, Library, error_json};

/// Copy one hex-encoded browser file into `raw/` without overwriting an existing original.
pub(super) fn import(library: &Library, value: &Value) -> String {
    let Some(name) = value.get("name").and_then(|item| item.as_str()) else {
        return error_json(&Error::Invalid, "");
    };
    let Some(encoded) = value.get("bytes_hex").and_then(|item| item.as_str()) else {
        return error_json(&Error::Invalid, name);
    };
    if !valid_name(name) {
        return error_json(&Error::Invalid, name);
    }
    let bytes = match decode_hex(encoded) {
        Some(bytes) => bytes,
        None => return error_json(&Error::Invalid, name),
    };
    let journal = library.root.join("journal");
    let staging = journal.join("import-staging");
    if !private_dir(&journal) || !private_dir(&staging) {
        return error_json(&Error::Invalid, name);
    }
    let result = (|| -> Result<String, Error> {
        let directory = tempfile::tempdir_in(&staging).map_err(|_| Error::Invalid)?;
        let source = directory.path().join(name);
        let mut file = fs::File::create_new(&source).map_err(|_| Error::Invalid)?;
        file.write_all(&bytes).map_err(|_| Error::Invalid)?;
        file.sync_all().map_err(|_| Error::Invalid)?;
        drop(file);
        let kb = omni_knowledge::KnowledgeBase::open(&library.root).map_err(|_| Error::Invalid)?;
        kb.import(&source, &[])
            .map_err(|error| import_error(&format!("{error:#}")))
    })();
    match result {
        Ok(path) => json!({"op":"import","path":path}).to_string(),
        Err(error) => error_json(&error, name),
    }
}

/// Create or validate one private staging directory without accepting a symlinked replacement.
#[cfg(unix)]
fn private_dir(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => return false,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if fs::create_dir(path).is_err() && fs::symlink_metadata(path).is_err() {
                return false;
            }
        }
        Err(_) => return false,
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).is_ok()
}

/// The browser supplies exactly one UTF-8 file name, never a path.
fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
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

/// Preserve the native owner's collision refusal as a typed bridge error.
fn import_error(text: &str) -> Error {
    if text.contains("File exists") || text.contains("destination already exists") {
        Error::Exists
    } else {
        Error::Invalid
    }
}
