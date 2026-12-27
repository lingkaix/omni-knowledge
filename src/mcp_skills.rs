//! Direct-stdio catalog of exact Skill bytes under the selected local scope.

use crate::mcp_native::NativeQueryHost;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use omni_service::{ErrorCode, Id, RelativePath, authority::Permit};
use rustix::fs::{self, Mode, OFlags};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt as _;
use std::sync::Arc;

const DIGEST_FORMAT: &str = "openkit-tree-v1";
const MAX_BYTES: usize = 256 * 1024;
const MAX_ENTRIES: usize = 128;
const MAX_DEPTH: usize = 16;
const KM: &[u8] = include_bytes!("../skills/km/SKILL.md");

/// A direct stdio Skill request names an exact catalog identity, tree digest, and file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct SkillRead {
    skill_id: String,
    digest: String,
    path: String,
}

/// The admitted exact bytes or directory marker of one Skill entry.
struct Entry {
    kind: u8,
    content: Vec<u8>,
}

/// An admitted bounded Skill tree. The map orders relative paths by UTF-8 bytes.
struct Skill {
    id: &'static str,
    entries: BTreeMap<String, Entry>,
}

impl Skill {
    /// Hashes the snapshot with OpenKit's big-endian tree digest framing.
    fn digest(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(DIGEST_FORMAT);
        hash.update([0]);
        hash.update((self.entries.len() as u32).to_be_bytes());
        for (path, entry) in &self.entries {
            hash.update((path.len() as u32).to_be_bytes());
            hash.update(path);
            hash.update([entry.kind]);
            hash.update((entry.content.len() as u64).to_be_bytes());
            hash.update(&entry.content);
        }
        format!("sha256:{:x}", hash.finalize())
    }
}

/// A selected root and its live read permit used for every discoverable file in the local tree.
struct Selected<'a> {
    root: File,
    id: Id,
    permit: &'a Permit,
}

/// One held object and the fixed name that qualifies its scope, when applicable.
struct Pin {
    file: File,
    stamp: FileStamp,
    named: Option<(File, &'static str)>,
}

/// A held scope file and its directory bindings, retained through MCP delivery.
struct Pins(Vec<Pin>);

impl Pins {
    /// Retains the current object identity and version for native delivery checks.
    fn hold(&mut self, file: &File, named: Option<(&File, &'static str)>) -> Result<(), ErrorCode> {
        let metadata = file.metadata().map_err(|_| ErrorCode::Changed)?;
        let named = named
            .map(|(parent, name)| parent.try_clone().map(|parent| (parent, name)))
            .transpose()
            .map_err(|_| ErrorCode::Changed)?;
        self.0.push(Pin {
            file: file.try_clone().map_err(|_| ErrorCode::Changed)?,
            stamp: file_stamp(&metadata),
            named,
        });
        Ok(())
    }

    /// Checks each held object and requalifies the scope's fixed named edges.
    fn current(&self) -> bool {
        self.0.iter().all(|pin| {
            pin.file.metadata().is_ok_and(|metadata| {
                file_stamp(&metadata) == pin.stamp
                    && (!metadata.is_dir() || no_child_marker(&pin.file))
            }) && pin.named.as_ref().is_none_or(|(parent, name)| {
                open_child(parent, name)
                    .and_then(|file| file.metadata())
                    .is_ok_and(|current| file_stamp(&current) == pin.stamp)
            })
        })
    }
}

impl Selected<'_> {
    /// Opens a fixed or enumerated entry beneath a held parent after checking its exact scope.
    fn open(&self, parent: &File, name: &str, path: &str) -> Result<File, ErrorCode> {
        let relative = RelativePath::new(path).map_err(|_| ErrorCode::InvalidRequest)?;
        self.permit.check_path(&self.id, &relative)?;
        let file = open_child(parent, name).map_err(|_| ErrorCode::NotFound)?;
        let metadata = file.metadata().map_err(|_| ErrorCode::Changed)?;
        if metadata.dev() != self.root.metadata().map_err(|_| ErrorCode::Changed)?.dev()
            || (metadata.is_dir() && !no_child_marker(&file))
        {
            return Err(ErrorCode::NotExposed);
        }
        Ok(file)
    }

    /// Reads one authored file within the given byte ceiling, refusing observed version changes.
    fn bytes(&self, file: &File, maximum: usize) -> Result<Vec<u8>, ErrorCode> {
        let first = file.metadata().map_err(|_| ErrorCode::Changed)?;
        if !first.is_file() || first.len() > maximum as u64 {
            return Err(ErrorCode::BudgetExhausted);
        }
        let mut content = Vec::with_capacity(first.len() as usize);
        file.take(maximum as u64 + 1)
            .read_to_end(&mut content)
            .map_err(|_| ErrorCode::Changed)?;
        let last = file.metadata().map_err(|_| ErrorCode::Changed)?;
        if content.len() as u64 != first.len() || file_stamp(&first) != file_stamp(&last) {
            return Err(ErrorCode::Changed);
        }
        self.permit.check()?;
        Ok(content)
    }

    /// Collects the opted-in BWM tree and pins its manifest and scope schema through delivery.
    fn bwm(&self) -> Result<Skill, ErrorCode> {
        let mut pins = Pins(Vec::new());
        let convention = self.convention(&mut pins)?;
        let schema_dir = self.open(&self.root, "schema", "schema")?;
        pins.hold(&schema_dir, Some((&self.root, "schema")))?;
        let schema = self.open(
            &schema_dir,
            "scope-schema.yaml",
            knowledge_storage::okf::SCHEMA_PATH,
        )?;
        pins.hold(&schema, Some((&schema_dir, "scope-schema.yaml")))?;
        let bytes = self.bytes(&schema, knowledge_storage::okf::MAX_YAML_BYTES)?;
        if !std::str::from_utf8(&bytes).is_ok_and(|text| {
            knowledge_storage::okf::schema_allows_bwm_with_convention(convention, text)
        }) {
            return Err(ErrorCode::NotFound);
        }
        let skills = self.open(&self.root, "skills", "skills")?;
        pins.hold(&skills, Some((&self.root, "skills")))?;
        let directory = self.open(&skills, "bwm", "skills/bwm")?;
        pins.hold(&directory, Some((&skills, "bwm")))?;
        let mut entries = BTreeMap::new();
        let mut remaining = MAX_BYTES;
        self.walk(&directory, "", 0, &mut entries, &mut remaining, &mut pins)?;
        if !entries
            .get("SKILL.md")
            .is_some_and(|file| file.kind != 0 && std::str::from_utf8(&file.content).is_ok())
        {
            return Err(ErrorCode::NotFound);
        }
        if !pins.current() {
            return Err(ErrorCode::Changed);
        }
        self.permit.retain_check(Arc::new(move || pins.current()))?;
        Ok(Skill { id: "bwm", entries })
    }

    /// Reads and pins the held library manifest to determine its admitted OKF convention.
    fn convention(&self, pins: &mut Pins) -> Result<knowledge_storage::okf::Convention, ErrorCode> {
        const MARKER: &str = "omni-knowledge.json";
        let marker = open_child(&self.root, MARKER).map_err(|_| ErrorCode::NotFound)?;
        let metadata = marker.metadata().map_err(|_| ErrorCode::Changed)?;
        if metadata.dev() != self.root.metadata().map_err(|_| ErrorCode::Changed)?.dev() {
            return Err(ErrorCode::NotExposed);
        }
        pins.hold(&marker, Some((&self.root, MARKER)))?;
        let bytes = self.bytes(&marker, omni_service::MAX_CONTROL_FRAME_BYTES)?;
        let document = knowledge_core::manifest::ManifestDocument::decode(
            &bytes,
            knowledge_core::manifest::ManifestLimits {
                max_bytes: omni_service::MAX_CONTROL_FRAME_BYTES,
            },
        )
        .map_err(|_| ErrorCode::Unsupported)?;
        crate::storage::manifest_convention(&document).ok_or(ErrorCode::Unsupported)
    }

    /// Collects a bounded tree using no-follow child opens and checks each relative path.
    fn walk(
        &self,
        directory: &File,
        relative: &str,
        depth: usize,
        entries: &mut BTreeMap<String, Entry>,
        remaining: &mut usize,
        pins: &mut Pins,
    ) -> Result<(), ErrorCode> {
        if depth >= MAX_DEPTH {
            return Err(ErrorCode::BudgetExhausted);
        }
        pins.hold(directory, None)?;
        let before = directory.metadata().map_err(|_| ErrorCode::Changed)?;
        for item in fs::Dir::read_from(directory).map_err(|_| ErrorCode::NotFound)? {
            let item = item.map_err(|_| ErrorCode::Changed)?;
            let name = item
                .file_name()
                .to_str()
                .map_err(|_| ErrorCode::InvalidRequest)?;
            if matches!(name, "." | ".." | ".git") {
                continue;
            }
            if entries.len() >= MAX_ENTRIES {
                return Err(ErrorCode::BudgetExhausted);
            }
            let path = if relative.is_empty() {
                name.to_owned()
            } else {
                format!("{relative}/{name}")
            };
            if path.len() > 4096 || name.contains('\\') || !unicode_normalization::is_nfc(name) {
                return Err(ErrorCode::InvalidRequest);
            }
            let file = self.open(directory, name, &format!("skills/bwm/{path}"))?;
            let meta = file.metadata().map_err(|_| ErrorCode::Changed)?;
            if meta.is_dir() {
                entries.insert(
                    path.clone(),
                    Entry {
                        kind: 0,
                        content: Vec::new(),
                    },
                );
                self.walk(&file, &path, depth + 1, entries, remaining, pins)?;
            } else {
                let content = self.bytes(&file, *remaining)?;
                let after = file.metadata().map_err(|_| ErrorCode::Changed)?;
                if file_stamp(&meta) != file_stamp(&after) {
                    return Err(ErrorCode::Changed);
                }
                *remaining -= content.len();
                entries.insert(
                    path,
                    Entry {
                        kind: if meta.mode() & 0o111 == 0 { 1 } else { 2 },
                        content,
                    },
                );
            }
        }
        let after = directory.metadata().map_err(|_| ErrorCode::Changed)?;
        if file_stamp(&before) != file_stamp(&after) {
            return Err(ErrorCode::Changed);
        }
        self.permit.check()
    }
}

/// Opens a single component beneath a held parent without following symlinks.
fn open_child(parent: &File, name: &str) -> std::io::Result<File> {
    fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    )
    .map(File::from)
    .map_err(Into::into)
}

/// Refuses nested library markers and unknown directory status.
fn no_child_marker(directory: &File) -> bool {
    matches!(
        fs::statat(
            directory,
            "omni-knowledge.json",
            fs::AtFlags::SYMLINK_NOFOLLOW
        ),
        Err(rustix::io::Errno::NOENT)
    )
}

/// Native identity and change evidence for a previously opened file or directory.
#[derive(PartialEq, Eq)]
struct FileStamp {
    identity: (u64, u64),
    length: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

/// Observes changes that could invalidate the collected file or directory bytes.
fn file_stamp(metadata: &std::fs::Metadata) -> FileStamp {
    FileStamp {
        identity: (metadata.dev(), metadata.ino()),
        length: metadata.len(),
        mode: metadata.mode(),
        modified: (metadata.mtime(), metadata.mtime_nsec()),
        changed: (metadata.ctime(), metadata.ctime_nsec()),
    }
}

/// Lists only the bundled KM skill and any installed, opted-in BWM skill in this library.
pub(crate) fn list(host: &NativeQueryHost) -> Result<(Value, Permit), ErrorCode> {
    with_selected(host, |selected| {
        let mut skills = vec![descriptor(&km())];
        if let Ok(skill) = selected.bwm() {
            skills.push(descriptor(&skill));
        }
        Ok(json!({ "skills": skills }))
    })
}

/// Returns the exact requested file only when the current admitted tree has the requested digest.
pub(crate) fn read(host: &NativeQueryHost, input: SkillRead) -> Result<(Value, Permit), ErrorCode> {
    with_selected(host, |selected| {
        let skill = match input.skill_id.as_str() {
            "km" => km(),
            "bwm" => selected.bwm()?,
            _ => return Err(ErrorCode::NotFound),
        };
        let digest = skill.digest();
        if input.digest != digest {
            return Err(ErrorCode::NotFound);
        }
        let file = skill
            .entries
            .get(&input.path)
            .filter(|entry| entry.kind != 0)
            .ok_or(ErrorCode::NotFound)?;
        Ok(json!({
            "entryId": skill.id, "digest": digest, "path": input.path,
            "contentBase64": STANDARD.encode(&file.content),
        }))
    })
}

/// Runs a catalog operation within the primary library's current selected scope.
fn with_selected(
    host: &NativeQueryHost,
    effect: impl FnOnce(&Selected<'_>) -> Result<Value, ErrorCode>,
) -> Result<(Value, Permit), ErrorCode> {
    let (_, permit) = host.stdio_scope(None)?;
    let id = host
        .library_ids()
        .into_iter()
        .next()
        .ok_or(ErrorCode::NotExposed)?;
    let root = permit.with_root(&id, |file| {
        file.try_clone().map_err(|_| ErrorCode::NotExposed)
    })?;
    let result = effect(&Selected {
        root,
        id,
        permit: &permit,
    })?;
    permit.check()?;
    Ok((result, permit))
}

/// Supplies the bundled KM Skill as one ordinary Markdown file.
fn km() -> Skill {
    Skill {
        id: "km",
        entries: BTreeMap::from([(
            "SKILL.md".to_owned(),
            Entry {
                kind: 1,
                content: KM.to_vec(),
            },
        )]),
    }
}

/// Describes the catalog entry without returning unrequested files.
fn descriptor(skill: &Skill) -> Value {
    json!({ "skillId": skill.id, "digest": skill.digest(), "digestFormat": DIGEST_FORMAT })
}
