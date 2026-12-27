//! Run the pinned ripgrep against a read-only view of local library originals.

use crate::{KnowledgeBase, MAX_TEXT_BYTES, admitted};
use anyhow::{Context, Result, bail, ensure};
use knowledge_core::manifest::TextRoot;
use knowledge_storage::okf;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use time::OffsetDateTime;

const RG_VERSION: &str = "15.2.0";
const PRIVATE_GLOBS: [&str; 4] = ["--glob", "!**/.git", "--glob", "!**/.omni"];

/// Run ripgrep with its native stdout, stderr, and status.
/// A local scope or unsupported argument fails before search output.
pub fn run(anchor: &Path, args: &[OsString]) -> Result<ExitCode> {
    let args = Arguments::parse(args)?;
    let rg = executable()?;
    if args.informational {
        return status_code(command(&rg).args(&args.forwarded).status()?);
    }
    let view = View::select(anchor, &args.paths)?;
    let mut files = command(&rg);
    files
        .args(["--files", "--null"])
        .args(&args.selection)
        .args(PRIVATE_GLOBS);
    for root in view.roots.keys() {
        exclude(&mut files, &root.join("journal"))?;
    }
    let candidates = collect_paths(files, &view.targets)?;
    let (nested, hidden) = view.exclusions(candidates, args.include_inactive)?;

    let scratch = tempfile::tempdir()?;
    let ignore_path = scratch.path().join("non-current");
    let mut ignore = File::create(&ignore_path)?;
    let mut search = command(&rg);
    search.args(&args.forwarded).args(PRIVATE_GLOBS);
    for root in view.roots.keys() {
        exclude(&mut search, &root.join("journal"))?;
    }
    for path in &nested {
        exclude(&mut search, path)?;
    }
    for path in &hidden {
        let pattern = ignore_pattern(path)?;
        writeln!(ignore, "{pattern}")?;
        // Native whitelists and user globs can take precedence over an ignore file.
        search.arg("--glob").arg(format!("!{pattern}"));
    }
    drop(ignore);
    if !hidden.is_empty() {
        search.arg("--ignore-file").arg(&ignore_path);
    }
    let targets: Vec<_> = view
        .targets
        .iter()
        .filter(|path| !hidden.contains(*path))
        .collect();
    let empty = scratch.path().join("empty");
    search.arg("--").args(&args.pattern);
    if targets.is_empty() {
        fs::create_dir(&empty)?;
        search.arg(&empty);
    } else {
        search.args(targets);
    }
    let status = search.status().context("run ripgrep")?;
    if matches!(status.code(), Some(0 | 1)) && !args.files && !hidden.is_empty() {
        let hidden_matches = count_hidden(&rg, &args, &hidden)?;
        if hidden_matches > 0 {
            eprintln!(
                "{hidden_matches} matches in non-current pages hidden; add --no-ignore to include them"
            );
        }
    }
    status_code(status)
}

/// Find the requested runtime among absolute executable search directories.
fn executable() -> Result<PathBuf> {
    let path = std::env::var_os("PATH").context("PATH is unavailable")?;
    for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
        let candidate = dir.join("rg");
        if !candidate.is_file() {
            continue;
        }
        let output = Command::new(&candidate)
            .args(["--no-config", "--version"])
            .output();
        if output.is_ok_and(|output| {
            output.status.success()
                && std::str::from_utf8(&output.stdout).is_ok_and(|text| {
                    let mut fields = text.split_ascii_whitespace();
                    fields.next() == Some("ripgrep") && fields.next() == Some(RG_VERSION)
                })
        }) {
            return Ok(candidate);
        }
    }
    bail!("omni rg requires ripgrep {RG_VERSION} on PATH")
}

/// Use a common origin for exact ignore patterns across absolute library paths.
fn command(rg: &Path) -> Command {
    let mut command = Command::new(rg);
    command
        .current_dir("/")
        .arg("--no-config")
        .stdin(Stdio::null());
    command
}

/// Give an exact path exclusion priority over caller-supplied inclusions.
fn exclude(command: &mut Command, path: &Path) -> Result<()> {
    command
        .arg("--glob")
        .arg(format!("!{}", ignore_pattern(path)?));
    Ok(())
}

/// Translate the native process status without turning an empty result into an Omni error.
fn status_code(status: ExitStatus) -> Result<ExitCode> {
    let code = status.code().context("ripgrep stopped before completion")?;
    Ok(ExitCode::from(u8::try_from(code)?))
}

/// Read the files ripgrep itself would consider with the user's traversal options.
fn collect_paths(mut command: Command, paths: &[PathBuf]) -> Result<BTreeSet<PathBuf>> {
    let output = command.arg("--").args(paths).output()?;
    ensure!(
        matches!(output.status.code(), Some(0 | 1)),
        "ripgrep could not enumerate the selected view: {}",
        String::from_utf8_lossy(&output.stderr).trim_end()
    );
    Ok(output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(OsString::from_vec(path.to_vec())))
        .collect())
}

/// Count suppressed occurrences with the same matching options over the files the walk admitted.
fn count_hidden(rg: &Path, args: &Arguments, hidden: &BTreeSet<PathBuf>) -> Result<u64> {
    let mut count = 0u64;
    let paths: Vec<_> = hidden.iter().collect();
    for batch in paths.chunks(128) {
        let output = command(rg)
            .args([
                "--count-matches",
                "--with-filename",
                "--null",
                "--color=never",
            ])
            .args(&args.matching)
            .arg("--")
            .args(&args.pattern)
            .args(batch)
            .output()?;
        ensure!(
            matches!(output.status.code(), Some(0 | 1)),
            "ripgrep could not count hidden matches: {}",
            String::from_utf8_lossy(&output.stderr).trim_end()
        );
        for line in output
            .stdout
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let separator = line
                .iter()
                .position(|byte| *byte == 0)
                .context("ripgrep did not return a filename and match count")?;
            count = count
                .checked_add(std::str::from_utf8(&line[separator + 1..])?.parse::<u64>()?)
                .context("hidden match count overflow")?;
        }
    }
    Ok(count)
}

/// Quote an absolute path as a literal pattern anchored at the ripgrep working directory.
fn ignore_pattern(path: &Path) -> Result<String> {
    let path = path.to_str().context("cannot filter a non-UTF-8 path")?;
    ensure!(
        !path.contains(['\n', '\r']),
        "cannot filter a path containing a newline"
    );
    let mut pattern = String::new();
    for ch in path.chars() {
        if matches!(ch, '\\' | ' ' | '*' | '?' | '[' | ']' | '{' | '}') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    Ok(pattern)
}

/// Actual original paths and the library roots explicitly admitted for them.
struct View {
    roots: BTreeMap<PathBuf, KnowledgeBase>,
    targets: Vec<PathBuf>,
}

impl View {
    /// Use the selected anchor and allow extra libraries only when passed as explicit roots.
    fn select(anchor: &Path, paths: &[OsString]) -> Result<Self> {
        let mut roots = BTreeMap::new();
        let mut targets = Vec::new();
        if paths.is_empty() || anchor != Path::new(".") {
            let kb = KnowledgeBase::open(anchor)?;
            if paths.is_empty() {
                targets.push(kb.root.clone());
            }
            roots.insert(kb.root.clone(), kb);
        } else if let Ok(kb) = KnowledgeBase::open(anchor) {
            roots.insert(kb.root.clone(), kb);
        }
        let mut owners = Vec::new();
        for path in paths {
            let path = Path::new(path);
            ensure!(
                path != Path::new("-"),
                "ripgrep stdin is outside the library view"
            );
            let metadata = fs::symlink_metadata(path)
                .with_context(|| format!("ripgrep path does not exist: {}", path.display()))?;
            ensure!(
                metadata.is_file() || metadata.is_dir(),
                "ripgrep requires a regular file or directory inside the library view: {}",
                path.display()
            );
            let target = path.canonicalize()?;
            let kb = KnowledgeBase::open(&target)
                .with_context(|| format!("path outside the library view: {}", path.display()))?;
            owners.push(kb.root.clone());
            if target == kb.root {
                roots.insert(kb.root.clone(), kb);
            }
            targets.push(target);
        }
        for (target, root) in targets.iter().zip(&owners) {
            ensure!(
                roots.contains_key(root) && !private_path(target.strip_prefix(root)?),
                "path outside the library view: {}",
                target.display()
            );
        }
        Ok(Self { roots, targets })
    }

    /// Find unselected nested libraries and front-matter exclusions in the real rg walk.
    fn exclusions(
        &self,
        candidates: BTreeSet<PathBuf>,
        include_inactive: bool,
    ) -> Result<(BTreeSet<PathBuf>, BTreeSet<PathBuf>)> {
        let mut nested: BTreeSet<_> = self
            .roots
            .keys()
            .filter(|root| {
                self.roots
                    .keys()
                    .any(|parent| *root != parent && root.starts_with(parent))
            })
            .cloned()
            .collect();
        let mut hidden = BTreeSet::new();
        let mut directories = BTreeMap::new();
        let mut schemas = BTreeMap::new();
        let mut conventions = BTreeMap::new();
        let now = OffsetDateTime::now_utc();
        'candidate: for path in candidates {
            let Some((root, kb)) = self
                .roots
                .iter()
                .rev()
                .find(|(root, _)| path.starts_with(root))
            else {
                continue;
            };
            let relative = path.strip_prefix(root)?;
            if private_path(relative) {
                continue;
            }
            for dir in path.ancestors().skip(1).take_while(|dir| *dir != root) {
                let boundary = match directories.entry(dir.to_path_buf()) {
                    std::collections::btree_map::Entry::Occupied(slot) => *slot.get(),
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        *slot.insert(crate::storage::has_marker(dir)?)
                    }
                };
                if boundary {
                    nested.insert(dir.to_owned());
                    continue 'candidate;
                }
            }
            if include_inactive || relative.extension() != Some(OsStr::new("md")) {
                continue;
            }
            let tree = match kb.config.text_root {
                Some(TextRoot::Wiki) => "wiki",
                _ => "pages",
            };
            let Ok(page_path) = relative.strip_prefix(tree) else {
                continue;
            };
            let convention = match conventions.entry(root) {
                std::collections::btree_map::Entry::Occupied(slot) => *slot.get(),
                std::collections::btree_map::Entry::Vacant(slot) => {
                    let (config, convention) = crate::storage::read_config_with_convention(root)?;
                    ensure!(
                        config.version == kb.config.version
                            && config.library_id == kb.config.library_id
                            && config.text_root == kb.config.text_root,
                        "library manifest identity or layout changed after opening handle"
                    );
                    *slot.insert(convention)
                }
            };
            let schema = match schemas.entry(root) {
                std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                std::collections::btree_map::Entry::Vacant(slot) => slot.insert(scope_schema(kb)?),
            };
            if !page_current(kb, convention, tree, page_path, schema.as_deref(), now)? {
                hidden.insert(path);
            }
        }
        Ok((nested, hidden))
    }
}

/// Keep application and Git state outside both the search and explicit file selection.
fn private_path(path: &Path) -> bool {
    path.starts_with("journal")
        || path
            .components()
            .any(|part| matches!(part.as_os_str().to_str(), Some(".git" | ".omni")))
}

/// Read the optional local scope schema through the original namespace.
fn scope_schema(kb: &KnowledgeBase) -> Result<Option<String>> {
    match fs::symlink_metadata(kb.root.join(okf::SCHEMA_PATH)) {
        Ok(_) => {
            let file = admitted::source_file(kb, okf::SCHEMA_PATH)?;
            let schema = read_text(file, okf::MAX_YAML_BYTES)?
                .context("scope schema is too large or is not UTF-8")?;
            Ok(Some(schema))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// Inspect one bounded original page and check links within the same original namespace.
fn page_current(
    kb: &KnowledgeBase,
    convention: okf::Convention,
    tree: &str,
    path: &Path,
    schema: Option<&str>,
    now: OffsetDateTime,
) -> Result<bool> {
    let path = path.to_str().context("page path is not UTF-8")?;
    let mut file = BufReader::new(admitted::source_file(kb, &format!("{tree}/{path}"))?);
    let prefix = file.fill_buf()?;
    if !prefix.starts_with(b"---\n") {
        return Ok(!prefix.starts_with(b"---\r\n"));
    }
    let Some(content) = read_text(file, MAX_TEXT_BYTES)? else {
        return Ok(false);
    };
    let id = kb
        .config
        .library_id
        .as_deref()
        .map(uuid::Uuid::parse_str)
        .transpose()?;
    Ok(okf::local_rg_page_current_with_convention(
        convention,
        id.unwrap_or_default(),
        path,
        &content,
        schema,
        now,
        |target| admitted::source_file(kb, &format!("{tree}/{target}")).is_ok(),
    ))
}

/// Decode a bounded UTF-8 original. Over-limit or malformed bytes have no valid text.
fn read_text(file: impl Read, limit: usize) -> Result<Option<String>> {
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    Ok(if bytes.len() <= limit {
        String::from_utf8(bytes).ok()
    } else {
        None
    })
}

/// Keep native options intact and identify the subsets needed by the two auxiliary rg calls.
#[derive(Default)]
struct Arguments {
    forwarded: Vec<OsString>,
    selection: Vec<OsString>,
    matching: Vec<OsString>,
    pattern: Option<OsString>,
    paths: Vec<OsString>,
    has_pattern_option: bool,
    include_inactive: bool,
    files: bool,
    informational: bool,
}

/// Each supported native option belongs to matching, file selection, or presentation.
#[derive(Clone, Copy)]
enum Role {
    Match,
    Select,
    Display,
}

impl Arguments {
    /// Interpret only the argument structure. Ripgrep owns option values and search semantics.
    fn parse(raw: &[OsString]) -> Result<Self> {
        let mut args = Self::default();
        let mut remaining = raw.iter();
        let mut positionals = Vec::new();
        while let Some(arg) = remaining.next() {
            if arg == "--" {
                positionals.extend(remaining.cloned());
                break;
            }
            if arg == "-" || !arg.as_bytes().starts_with(b"-") {
                positionals.push(arg.clone());
                continue;
            }
            let text = arg.to_str().context("ripgrep option is not UTF-8")?;
            args.forwarded.push(arg.clone());
            if let Some(long) = text.strip_prefix("--") {
                let name = long.split('=').next().expect("long option");
                let (role, takes_value) = long_option(name)
                    .with_context(|| format!("unsupported or unsafe ripgrep option --{name}"))?;
                let attached = name != long;
                ensure!(
                    !attached || takes_value,
                    "ripgrep option --{name} takes no value"
                );
                let value = args.option_value(takes_value && !attached, &mut remaining, text)?;
                args.record(role, arg.clone(), value);
                match name {
                    "regexp" => args.has_pattern_option = true,
                    "no-ignore" | "unrestricted" => args.include_inactive = true,
                    "ignore" => args.include_inactive = false,
                    "files" => args.files = true,
                    "help" | "version" | "pcre2-version" | "type-list" => args.informational = true,
                    _ => {}
                }
            } else {
                let short = &text[1..];
                for (index, name) in short.char_indices() {
                    let (role, takes_value) = short_option(name)
                        .with_context(|| format!("unsupported or unsafe ripgrep option -{name}"))?;
                    let tail = &short[index + name.len_utf8()..];
                    let value =
                        args.option_value(takes_value && tail.is_empty(), &mut remaining, text)?;
                    let option = if takes_value {
                        format!("-{name}{tail}")
                    } else {
                        format!("-{name}")
                    };
                    args.record(role, option.into(), value);
                    match name {
                        'e' => args.has_pattern_option = true,
                        'u' => args.include_inactive = true,
                        'h' | 'V' => args.informational = true,
                        _ => {}
                    }
                    if takes_value {
                        break;
                    }
                }
            }
        }
        let mut positionals = positionals.into_iter();
        if !args.has_pattern_option && !args.files && !args.informational {
            args.pattern = Some(
                positionals
                    .next()
                    .context("ripgrep needs a pattern or --files")?,
            );
        }
        args.paths.extend(positionals);
        if args.informational {
            args.forwarded.push("--".into());
            args.forwarded.append(&mut args.paths);
        }
        Ok(args)
    }

    /// Retain one required separate value without interpreting it as another argument.
    fn option_value(
        &mut self,
        needed: bool,
        remaining: &mut std::slice::Iter<'_, OsString>,
        name: &str,
    ) -> Result<Option<OsString>> {
        if !needed {
            return Ok(None);
        }
        let value = remaining
            .next()
            .with_context(|| format!("missing value for ripgrep option {name}"))?;
        self.forwarded.push(value.clone());
        Ok(Some(value.clone()))
    }

    /// Reconstruct only the relevant native options for enumeration and hidden match counting.
    fn record(&mut self, role: Role, option: OsString, value: Option<OsString>) {
        let subset = match role {
            Role::Match => &mut self.matching,
            Role::Select => &mut self.selection,
            Role::Display => return,
        };
        subset.push(option);
        subset.extend(value);
    }
}

/// Admit native long options which cannot execute commands or open an unselected input file.
fn long_option(name: &str) -> Option<(Role, bool)> {
    use Role::{Display, Match, Select};
    Some(match name {
        "regexp" | "engine" | "encoding" | "max-count" | "dfa-size-limit" | "regex-size-limit" => {
            (Match, true)
        }
        "binary" | "case-sensitive" | "crlf" | "fixed-strings" | "ignore-case" | "invert-match"
        | "line-regexp" | "multiline" | "multiline-dotall" | "no-unicode" | "null-data"
        | "pcre2" | "smart-case" | "text" | "unicode" | "word-regexp" => (Match, false),
        "glob" | "iglob" | "max-depth" | "max-filesize" | "sort" | "sortr" | "threads" | "type"
        | "type-not" => (Select, true),
        "hidden" | "ignore" | "no-hidden" | "no-ignore" | "no-ignore-dot" | "no-ignore-exclude"
        | "no-ignore-global" | "no-ignore-parent" | "no-ignore-vcs" | "no-require-git"
        | "one-file-system" | "require-git" | "unrestricted" => (Select, false),
        "after-context"
        | "before-context"
        | "color"
        | "colors"
        | "context"
        | "context-separator"
        | "field-context-separator"
        | "field-match-separator"
        | "max-columns"
        | "replace" => (Display, true),
        "block-buffered"
        | "byte-offset"
        | "column"
        | "count"
        | "count-matches"
        | "files"
        | "files-with-matches"
        | "files-without-match"
        | "heading"
        | "help"
        | "json"
        | "line-buffered"
        | "line-number"
        | "max-columns-preview"
        | "no-config"
        | "no-filename"
        | "no-heading"
        | "no-line-number"
        | "no-messages"
        | "null"
        | "only-matching"
        | "pcre2-version"
        | "pretty"
        | "quiet"
        | "stats"
        | "trim"
        | "type-list"
        | "version"
        | "vimgrep"
        | "with-filename" => (Display, false),
        _ => return None,
    })
}

/// Admit the short forms of the supported native options, including clustered switches.
fn short_option(name: char) -> Option<(Role, bool)> {
    use Role::{Display, Match, Select};
    Some(match name {
        'e' | 'E' | 'm' => (Match, true),
        'a' | 'F' | 'i' | 'P' | 'S' | 's' | 'U' | 'v' | 'w' | 'x' => (Match, false),
        'd' | 'g' | 'j' | 't' | 'T' => (Select, true),
        '.' | 'u' => (Select, false),
        'A' | 'B' | 'C' | 'M' | 'r' => (Display, true),
        '0' | 'b' | 'c' | 'H' | 'h' | 'I' | 'l' | 'N' | 'n' | 'o' | 'p' | 'q' | 'V' => {
            (Display, false)
        }
        _ => return None,
    })
}
