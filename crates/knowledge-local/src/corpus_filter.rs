//! Root-relative corpus rules applied before inventory lookup, traversal, or byte reads.

use globset::GlobBuilder;
use knowledge_core::manifest::TextRoot;
use regex::bytes::{RegexSet, RegexSetBuilder};
use regex_automata::{
    Anchored, Input,
    dfa::{Automaton, StartKind, dense},
    nfa::thompson,
    util::syntax,
};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fmt, path::Path, sync::Arc};

const MAX_RULES: usize = 64;
const MAX_PATTERN_BYTES: usize = 256;
const MAX_DFA_BYTES: usize = 256 * 1024;
const MAX_OVERLAP_STATES: usize = 8_192;

/// Bounded positive glob rules whose matches remove entire entries from a library corpus.
/// These rules do not authorize any source access or interpret Git settings.
#[derive(Clone, Default)]
pub struct CorpusFilter(Option<Arc<Compiled>>);

/// Shared compiled matcher and the generation identity of its actual rules.
struct Compiled {
    matcher: RegexSet,
    fingerprint: String,
    text_root: TextRoot,
}

/// A corpus rule set that cannot safely be used for indexing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CorpusFilterError {
    /// Syntax, length, count or matcher construction exceeds the supported limits.
    Invalid,
    /// A valid rule can match a path reserved by the on-disk library layout.
    ReservedPath {
        /// The authored glob that matched the protected set.
        rule: String,
    },
}

impl fmt::Display for CorpusFilterError {
    /// Names a reserved-path match using the escaped authored rule.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid => f.write_str("invalid index_exclude glob list"),
            Self::ReservedPath { rule } => {
                write!(
                    f,
                    "index_exclude rule {rule:?} matches a reserved library path"
                )
            }
        }
    }
}

impl std::error::Error for CorpusFilterError {}

/// Returns the manifest spelling used for path comparisons and generation identity.
fn text_directory(root: TextRoot) -> &'static str {
    match root {
        TextRoot::Pages => "pages",
        TextRoot::Wiki => "wiki",
    }
}

/// Builds an anchored byte automaton with the same matching semantics as the walker.
fn byte_dfa(pattern: &str) -> Result<dense::DFA<Vec<u32>>, CorpusFilterError> {
    dense::Builder::new()
        .configure(
            dense::Config::new()
                .start_kind(StartKind::Anchored)
                .dfa_size_limit(Some(MAX_DFA_BYTES))
                .determinize_size_limit(Some(2 * MAX_DFA_BYTES)),
        )
        .syntax(syntax::Config::new().utf8(false).dot_matches_new_line(true))
        .thompson(
            thompson::Config::new()
                .utf8(false)
                .nfa_size_limit(Some(MAX_DFA_BYTES)),
        )
        .build(pattern)
        .map_err(|_| CorpusFilterError::Invalid)
}

/// Searches the reachable state pairs for an exact shared path, including end-of-input.
fn overlaps(left: &impl Automaton, right: &impl Automaton) -> Result<bool, CorpusFilterError> {
    let input = Input::new(b"").anchored(Anchored::Yes);
    let start = (
        left.start_state_forward(&input)
            .map_err(|_| CorpusFilterError::Invalid)?,
        right
            .start_state_forward(&input)
            .map_err(|_| CorpusFilterError::Invalid)?,
    );
    let mut visited = HashSet::from([start]);
    let mut pending = vec![start];
    while let Some((a, b)) = pending.pop() {
        if left.is_match_state(left.next_eoi_state(a))
            && right.is_match_state(right.next_eoi_state(b))
        {
            return Ok(true);
        }
        for byte in 1..=u8::MAX {
            let a = left.next_state(a, byte);
            let b = right.next_state(b, byte);
            if !left.is_dead_state(a) && !right.is_dead_state(b) && visited.insert((a, b)) {
                if visited.len() > MAX_OVERLAP_STATES {
                    return Err(CorpusFilterError::Invalid);
                }
                pending.push((a, b));
            }
        }
    }
    Ok(false)
}

impl CorpusFilter {
    /// Memory quote for bounded local glob compilation and matching under the caller's owner.
    pub const MEMORY_BYTES: u64 = 4 * 1024 * 1024;

    /// Compiles normalized library-relative globs using literal separators and globstar.
    /// Refuses any rule overlapping a required path for the given manifest text root.
    pub fn compile(patterns: &[String], text_root: TextRoot) -> Result<Self, CorpusFilterError> {
        if patterns.is_empty() {
            return Ok(Self::default());
        }
        if patterns.len() > MAX_RULES {
            return Err(CorpusFilterError::Invalid);
        }
        let root = text_directory(text_root);
        let reserved = byte_dfa(&format!(
            r"(?-u)^(?:omni-knowledge\.json|\.omni|\.git|schema(?:/scope-schema\.yaml)?|(?:journal|sources)(?:/[^/\x00]+)*|{root}|{root}(?:/[^/\x00]+)*/[^/\x00]*\.md)$"
        ))?;
        let mut regexes = Vec::with_capacity(patterns.len());
        for pattern in patterns {
            if pattern.len() > MAX_PATTERN_BYTES
                || pattern.starts_with('!')
                || pattern.contains(['\\', '[', ']', '{', '}'])
                || pattern.chars().any(char::is_control)
                || pattern
                    .split('/')
                    .any(|part| matches!(part, "" | "." | ".."))
            {
                return Err(CorpusFilterError::Invalid);
            }
            let glob = GlobBuilder::new(pattern)
                .literal_separator(true)
                .backslash_escape(false)
                .build()
                .map_err(|_| CorpusFilterError::Invalid)?;
            if overlaps(&byte_dfa(glob.regex())?, &reserved)? {
                return Err(CorpusFilterError::ReservedPath {
                    rule: pattern.clone(),
                });
            }
            regexes.push(glob.regex().to_owned());
        }
        // Keep both the compiled program and its acceleration cache below the owner quote.
        let matcher = RegexSetBuilder::new(regexes)
            .dot_matches_new_line(true)
            .size_limit(MAX_DFA_BYTES)
            .dfa_size_limit(MAX_DFA_BYTES)
            .build()
            .map_err(|_| CorpusFilterError::Invalid)?;
        Ok(Self(Some(Arc::new(Compiled {
            matcher,
            fingerprint: Self::fingerprint_for(patterns, text_root).expect("nonempty rules"),
            text_root,
        }))))
    }

    /// Identifies the authored rule list without compiling a matcher or vending authority.
    pub fn fingerprint_for(patterns: &[String], text_root: TextRoot) -> Option<String> {
        if patterns.is_empty() {
            return None;
        }
        let mut hash = Sha256::new();
        hash.update(b"omni-index-exclude-v2\0");
        hash.update(text_directory(text_root));
        hash.update(b"\0");
        for pattern in patterns {
            hash.update((pattern.len() as u64).to_le_bytes());
            hash.update(pattern);
        }
        Some(format!("{:x}", hash.finalize()))
    }

    /// Tests an entry. Outside the text tree a matching ancestor prunes the whole subtree.
    pub fn excludes(&self, path: &str) -> bool {
        self.0.as_ref().is_some_and(|rules| {
            if self.protects_descendants(path) {
                return rules.matcher.is_match(path.as_bytes());
            }
            Path::new(path)
                .ancestors()
                .take_while(|entry| !entry.as_os_str().is_empty())
                .any(|entry| rules.matcher.is_match(entry.as_os_str().as_encoded_bytes()))
        })
    }

    /// Indicates that a matching directory must still be walked for required Markdown pages.
    pub fn protects_descendants(&self, path: &str) -> bool {
        self.0
            .as_ref()
            .is_some_and(|rules| Path::new(path).starts_with(text_directory(rules.text_root)))
    }

    /// Returns the rules' corpus identity, or no identity for the historical default.
    pub fn fingerprint(&self) -> Option<&str> {
        self.0.as_ref().map(|rules| rules.fingerprint.as_str())
    }
}

#[cfg(test)]
#[path = "corpus_filter_tests.rs"]
mod tests;
