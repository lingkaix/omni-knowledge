//! Body-only presentation of admitted lexical evidence.

use anyhow::Result;
use omni_service::EvidenceKind;
use std::ops::Range;

/// Maximum bytes retrieved beyond the bounded Markdown header for an excerpt.
pub(super) const WINDOW: u64 = 16 * 1024;

/// Find the body boundary using the Markdown front-matter delimiters.
/// `None` means the available bytes end inside a header.
pub(super) fn body_offset(text: &str) -> Option<usize> {
    let source = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = source.split_inclusive('\n');
    let Some(opening) = lines.next().filter(|line| line.trim() == "---") else {
        return Some(0);
    };
    let mut offset = text.len() - source.len() + opening.len();
    for line in lines {
        offset += line.len();
        if matches!(line.trim(), "---" | "...") {
            return Some(offset);
        }
    }
    None
}

/// Present a literal or regex occurrence at its original representation byte offset.
/// The kernel preview contains only matched bytes, possibly a bounded prefix.
/// Withhold it if the match starts in front matter or the body boundary is not proved.
pub(super) fn scan_excerpt(
    start: u64,
    body: Option<usize>,
    matched: &str,
) -> (String, EvidenceKind) {
    if body.is_some_and(|offset| start >= offset as u64) {
        (
            matched.chars().take(500).collect(),
            EvidenceKind::VerifiedMatch,
        )
    } else {
        (String::new(), EvidenceKind::MetadataObservation)
    }
}

/// Remove a final partial line from a preview that ended before the original EOF.
pub(super) fn complete_lines(text: &str) -> &str {
    text.rfind('\n').map_or("", |end| &text[..=end])
}

/// Select a short body segment that contains a term from the same lexical analyzer.
pub(super) fn passage(
    text: &str,
    wanted: &[String],
    language: &str,
) -> Result<Option<Range<usize>>> {
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let mut rest = line.trim_end_matches(['\r', '\n']);
        let mut start = offset;
        while !rest.is_empty() {
            let window = rest
                .char_indices()
                .nth(500)
                .map_or(rest.len(), |(index, _)| index);
            let limit = if window == rest.len() {
                window
            } else {
                rest[..window]
                    .rfind(|ch: char| !ch.is_alphanumeric())
                    .unwrap_or(0)
            };
            if limit > 0
                && knowledge_retrieval::lexical_terms(language, &rest[..limit])?
                    .iter()
                    .any(|term| wanted.binary_search(term).is_ok())
            {
                return Ok(Some(start..start + limit));
            }
            if window == rest.len() {
                break;
            }
            let overlap = rest
                .char_indices()
                .nth(400)
                .expect("500-character window")
                .0;
            let Some((boundary, separator)) = rest[overlap..]
                .char_indices()
                .find(|(_, ch)| !ch.is_alphanumeric())
            else {
                break;
            };
            let advance = overlap + boundary + separator.len_utf8();
            start += advance;
            rest = &rest[advance..];
        }
        offset += line.len();
    }
    Ok(None)
}
