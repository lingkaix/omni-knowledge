//! Execute one bounded, selected-library reader query through the native query host.

use std::path::Path;

use omni_service::{Locator, SearchMethod};
use serde::Deserialize;

/// A ranked file and all the evidence retained by Query.
#[derive(Debug, PartialEq)]
pub struct NativeHit {
    /// Path relative to the selected library.
    pub path: String,
    /// Display facts from the same checked source, without an extra read.
    pub title: String,
    /// Current source availability reported by Query.
    pub availability: omni_service::Availability,
    /// Distinct mapped locations, independent of the retained excerpt count.
    pub locations: u64,
    /// First matching line for single-passage consumers.
    pub line: Option<u64>,
    /// First excerpt for single-passage consumers.
    pub text: String,
    /// Whether Query identified an ungoverned source.
    pub ungoverned: bool,
    /// Published revision if the result is a governed page.
    pub revision: Option<String>,
    /// Ordered, verified excerpts and their coordinates.
    pub evidence: Vec<omni_service::Evidence>,
}

/// Results, generation and coverage from the same Query delivery.
#[derive(Debug)]
pub struct NativeReply {
    /// Ranked files, in native order.
    pub hits: Vec<NativeHit>,
    /// Applied distinct-file limit.
    pub limit: u64,
    /// Visible coverage of each library group.
    pub coverage: serde_json::Value,
    /// Selected generation if reported.
    pub generation: Option<String>,
    /// Whether the owner stopped at the distinct-file limit.
    pub limit_reached: bool,
}

/// Search controls. The native host supplies library identity and budgets.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Selection {
    /// Alternative search terms.
    pub keywords: Vec<String>,
    /// Independently selected methods.
    pub methods: Vec<SearchMethod>,
    /// All required tags, applied before limiting.
    pub tags: Vec<String>,
    /// Also admit authorized original sources.
    pub include_sources: bool,
    /// Inspect readable inactive pages.
    pub include_inactive: bool,
}

/// The native default distinct-file limit.
const SEARCH_LIMIT: usize = 30;

/// Grep one library through the native query host.
pub fn grep(root: &Path, needle: &str, tags: &[String]) -> anyhow::Result<NativeReply> {
    query(root, needle, "grep", tags)
}

/// Search with one method and all required tags, without source or inactive expansion.
pub fn query(
    root: &Path,
    needle: &str,
    mode: &str,
    tags: &[String],
) -> anyhow::Result<NativeReply> {
    let method = match mode {
        "grep" | "regex" => SearchMethod::Regex,
        other => serde_json::from_value(serde_json::Value::String(other.to_owned()))?,
    };
    search(
        root,
        Selection {
            keywords: vec![needle.to_owned()],
            methods: vec![method],
            tags: tags.to_vec(),
            include_sources: false,
            include_inactive: false,
        },
    )
}

/// Execute one lexical selection. Reject unsupported methods and invalid requests before work.
/// The delivery retains the native foreground claim while it checks and writes the result.
pub fn search(root: &Path, selection: Selection) -> anyhow::Result<NativeReply> {
    anyhow::ensure!(
        !selection.keywords.is_empty()
            && !selection.methods.is_empty()
            && !selection.methods.contains(&SearchMethod::Semantic),
        "select keywords and lexical methods"
    );
    let library = crate::KnowledgeBase::open(root)?;
    let host = crate::mcp_native::NativeQueryHost::open(vec![library], true)?;
    let mut request = crate::mcp_native::legacy_request(
        &host,
        &selection.keywords[0],
        "bm25",
        &selection.tags,
        SEARCH_LIMIT,
        false,
        false,
    )?;
    let omni_service::Command::Query { query } = &mut request.command else {
        anyhow::bail!("query required")
    };
    query.keywords = selection.keywords;
    query.methods = selection.methods;
    query.include_sources = selection.include_sources;
    query.include_inactive = selection.include_inactive;
    let request = omni_service::decode_request(&serde_json::to_vec(&request)?)?;
    host.with_query(&request, |reply| {
        if let Some(cause) = reply.error_cause() {
            anyhow::bail!("native query refused: {cause:#}");
        }
        let mut bytes = Vec::new();
        reply.write_search(&mut bytes)?;
        let result: omni_service::SearchResult = serde_json::from_slice(&bytes)?;
        let [group] = result.groups.as_slice() else {
            anyhow::bail!("expected the selected library")
        };
        let generation = group
            .generation_id
            .as_ref()
            .map(|id| id.as_str().to_owned());
        let coverage = serde_json::to_value([&group.coverage])?;
        let limit_reached = group.limit_reached;
        let hits = result
            .groups
            .into_iter()
            .flat_map(|group| group.files)
            .map(|file| {
                let first = file.evidence.first();
                NativeHit {
                    path: file.source.path.as_str().to_owned(),
                    title: file.source.title,
                    availability: file.source.availability,
                    locations: file.useful_location_count.get(),
                    revision: file.notebook_revision.map(|id| id.as_str().to_owned()),
                    line: first.and_then(|item| line_of(&item.locator)),
                    text: first.map(|item| item.snippet.clone()).unwrap_or_default(),
                    ungoverned: file.governance
                        == Some(omni_service::HitGovernance::UngovernedSource),
                    evidence: file.evidence,
                }
            })
            .collect();
        Ok(NativeReply {
            hits,
            limit: result.applied.limit.get(),
            coverage,
            generation,
            limit_reached,
        })
    })
}

/// Return only coordinates that Query mapped to a line.
fn line_of(locator: &Locator) -> Option<u64> {
    match locator {
        Locator::OriginalLines { start_line, .. }
        | Locator::RepresentationLines { start_line, .. } => Some(start_line.get()),
        Locator::Page { start_line, .. } => start_line.map(|line| line.get()),
        _ => None,
    }
}
