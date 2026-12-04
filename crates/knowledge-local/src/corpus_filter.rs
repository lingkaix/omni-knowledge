//! Root-relative corpus rules applied before inventory lookup, traversal, or byte reads.

use globset::GlobBuilder;
use regex::bytes::{RegexSet, RegexSetBuilder};
use sha2::{Digest, Sha256};
use std::{fmt, path::Path, sync::Arc};

const MAX_RULES: usize = 64;
const MAX_PATTERN_BYTES: usize = 256;

/// Bounded positive glob rules whose matches remove entire entries from a library corpus.
/// These rules do not authorize any source access or interpret Git settings.
#[derive(Clone, Default)]
pub struct CorpusFilter(Option<Arc<Compiled>>);

/// Shared compiled matcher and the generation identity of its actual rules.
struct Compiled {
    matcher: RegexSet,
    fingerprint: String,
}

/// An invalid or unbuildable corpus rule set. The error never echoes library data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CorpusFilterError;

impl fmt::Display for CorpusFilterError {
    /// Returns a stable policy diagnostic without reflecting a submitted pattern.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid index_exclude glob list")
    }
}

impl std::error::Error for CorpusFilterError {}

impl CorpusFilter {
    /// Memory quote for bounded local glob compilation and matching under the caller's owner.
    pub const MEMORY_BYTES: u64 = 4 * 1024 * 1024;

    /// Compiles normalized library-relative globs using literal separators and globstar.
    /// Only positive entries are supported. An empty list preserves the normal corpus.
    pub fn compile(patterns: &[String]) -> Result<Self, CorpusFilterError> {
        if patterns.is_empty() {
            return Ok(Self::default());
        }
        if patterns.len() > MAX_RULES {
            return Err(CorpusFilterError);
        }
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
                return Err(CorpusFilterError);
            }
            let glob = GlobBuilder::new(pattern)
                .literal_separator(true)
                .backslash_escape(false)
                .build()
                .map_err(|_| CorpusFilterError)?;
            regexes.push(glob.regex().to_owned());
        }
        // Keep both the compiled program and its acceleration cache below the owner quote.
        let matcher = RegexSetBuilder::new(regexes)
            .dot_matches_new_line(true)
            .size_limit(256 * 1024)
            .dfa_size_limit(256 * 1024)
            .build()
            .map_err(|_| CorpusFilterError)?;
        Ok(Self(Some(Arc::new(Compiled {
            matcher,
            fingerprint: Self::fingerprint_for(patterns).expect("nonempty rules"),
        }))))
    }

    /// Identifies the authored rule list without compiling a matcher or vending authority.
    pub fn fingerprint_for(patterns: &[String]) -> Option<String> {
        if patterns.is_empty() {
            return None;
        }
        let mut hash = Sha256::new();
        hash.update(b"omni-index-exclude-v1\0");
        for pattern in patterns {
            hash.update((pattern.len() as u64).to_le_bytes());
            hash.update(pattern);
        }
        Some(format!("{:x}", hash.finalize()))
    }

    /// Tests the named entry and its ancestors. A matching directory prunes the whole subtree.
    pub fn excludes(&self, path: &str) -> bool {
        self.0.as_ref().is_some_and(|rules| {
            Path::new(path)
                .ancestors()
                .take_while(|entry| !entry.as_os_str().is_empty())
                .any(|entry| rules.matcher.is_match(entry.as_os_str().as_encoded_bytes()))
        })
    }

    /// Returns the rules' corpus identity, or no identity for the historical default.
    pub fn fingerprint(&self) -> Option<&str> {
        self.0.as_ref().map(|rules| rules.fingerprint.as_str())
    }
}
