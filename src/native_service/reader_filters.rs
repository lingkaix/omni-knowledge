//! Native grep for the reader.
//!
//! This is `omni search --mode grep --tag`: one selected library, the grep method,
//! exact tag filters, and the native limit. The UI maps the result. It does not scan.

use std::path::Path;

use omni_service::Locator;

/// One file the native query returned.
#[derive(Debug, PartialEq, Eq)]
pub struct NativeHit {
    pub path: String,
    pub line: Option<u64>,
    pub text: String,
    /// Set when the query owner classified the row as an ungoverned source.
    pub ungoverned: bool,
}

/// Native grep reply, including the applied limit and coverage.
#[derive(Debug)]
pub struct NativeReply {
    pub hits: Vec<NativeHit>,
    pub limit: u64,
    pub coverage: serde_json::Value,
}

/// The `omni search` default distinct-file limit.
const SEARCH_LIMIT: usize = 30;

/// Grep one library through the native query host.
pub fn grep(root: &Path, needle: &str, tags: &[String]) -> anyhow::Result<NativeReply> {
    query(root, needle, "grep", tags)
}

/// Same native query host as [`grep`], with the caller's method (`grep` or `bm25`).
pub fn query(
    root: &Path,
    needle: &str,
    mode: &str,
    tags: &[String],
) -> anyhow::Result<NativeReply> {
    query_in(root, needle, mode, tags, false)
}

/// Same owner as [`query`], admitting raw originals and source pointers with the notebook.
pub fn query_including_sources(
    root: &Path,
    needle: &str,
    mode: &str,
    tags: &[String],
) -> anyhow::Result<NativeReply> {
    query_in(root, needle, mode, tags, true)
}

fn query_in(
    root: &Path,
    needle: &str,
    mode: &str,
    tags: &[String],
    include_sources: bool,
) -> anyhow::Result<NativeReply> {
    let library = crate::KnowledgeBase::open(root)?;
    let host = crate::mcp_native::NativeQueryHost::open(vec![library], true)?;
    let mut request =
        crate::mcp_native::legacy_request(&host, needle, mode, tags, SEARCH_LIMIT, false, false)?;
    if let omni_service::Command::Query { query } = &mut request.command {
        query.include_sources = include_sources;
    }
    host.with_query(&request, |reply| {
        if let Some(cause) = reply.error_cause() {
            anyhow::bail!("native query refused: {cause:#}");
        }
        let mut bytes = Vec::new();
        reply.write_search(&mut bytes)?;
        let result: omni_service::SearchResult = serde_json::from_slice(&bytes)?;
        let mut hits = Vec::new();
        for group in &result.groups {
            for file in &group.files {
                let evidence = file.evidence.first();
                hits.push(NativeHit {
                    path: file.source.path.as_str().to_owned(),
                    line: evidence.and_then(|item| line_of(&item.locator)),
                    text: evidence
                        .map(|item| item.snippet.clone())
                        .unwrap_or_default(),
                    ungoverned: file.governance
                        == Some(omni_service::HitGovernance::UngovernedSource),
                });
            }
        }
        let coverage = serde_json::to_value(
            result
                .groups
                .iter()
                .map(|group| &group.coverage)
                .collect::<Vec<_>>(),
        )?;
        Ok(NativeReply {
            hits,
            limit: result.applied.limit.get(),
            coverage,
        })
    })
}

fn line_of(locator: &Locator) -> Option<u64> {
    match locator {
        Locator::OriginalLines { start_line, .. }
        | Locator::RepresentationLines { start_line, .. } => Some(start_line.get()),
        Locator::Page { start_line, .. } => start_line.map(|line| line.get()),
        _ => None,
    }
}
