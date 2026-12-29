//! Syntax and bundle-local checks for provenance and Markdown links.

use super::{Convention, Report, Value, add_diagnostic, mapping_list, string};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use pulldown_cmark::{Event, Options, Parser, Tag};
use std::collections::{BTreeMap, BTreeSet};
use uuid::{Uuid, Variant};

const URI_ESCAPES: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');
const MAX_LINK_CHECKS: usize = 1024;

/// Checks the exact typed OpenKit entity ID shape, including canonical UUID spelling.
pub(super) fn entity(value: &str, kind: &str, versions: &[usize]) -> bool {
    value.split_once('_').is_some_and(|(prefix, id)| {
        prefix == kind
            && Uuid::parse_str(id).is_ok_and(|uuid| {
                uuid.hyphenated().to_string() == id
                    && uuid.get_variant() == Variant::RFC4122
                    && versions.contains(&uuid.get_version_num())
            })
    })
}

/// Check the canonical hexadecimal spelling shared by pointer digests and reference pins.
pub(super) fn digest_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// Parse one reference and retain a valid optional SHA-256 pin without its algorithm prefix.
pub(super) fn split_pin(value: &str) -> Option<(&str, Option<&str>)> {
    let Some((target, pin)) = value.split_once('@') else {
        return Some((value, None));
    };
    let hex = pin.strip_prefix("sha256:").filter(|hex| digest_hex(hex))?;
    Some((target, Some(hex)))
}

/// Resolve a reference's syntactic Source identity and optional exact digest constraint.
/// The caller must verify the current pointer and native access before accepting the evidence.
pub fn registered_source_reference(value: &str) -> Option<(&str, Option<&str>)> {
    let (target, pin) = split_pin(value.strip_prefix("source:")?)?;
    entity(target, "ks", &[7]).then_some((target, pin))
}

/// Checks supported provenance-reference syntax while leaving resolution to the owning runtime.
pub(super) fn source_reference(value: &str) -> bool {
    if value.starts_with("source:") {
        registered_source_reference(value).is_some()
    } else if value.starts_with("openkit:") {
        openkit_reference(value, true)
    } else {
        url::Url::parse(value).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
    }
}

/// Checks a canonical scope-qualified OpenKit reference and any attached digest.
pub(super) fn openkit_reference(value: &str, page_only: bool) -> bool {
    let Some(rest) = value.strip_prefix("openkit:") else {
        return false;
    };
    let Some((path, pin)) = split_pin(rest) else {
        return false;
    };
    let mut parts = path.split('/');
    let (Some(family), Some(owner)) = (parts.next(), parts.next()) else {
        return false;
    };
    if page_only && family != "page" {
        return false;
    }
    let workspace = |value| entity(value, "ws", &[5, 7]);
    let kb = |value| entity(value, "kb", &[7]);
    let thread = |value| entity(value, "th", &[5, 7]);
    let scope_valid = match (family, owner) {
        ("page" | "raw", "server") => parts.next().is_some_and(kb),
        ("page" | "raw", "user") => {
            parts.next().is_some_and(|id| entity(id, "usr", &[7])) && parts.next().is_some_and(kb)
        }
        ("page" | "raw", "workspace") => {
            parts.next().is_some_and(workspace) && parts.next().is_some_and(kb)
        }
        ("skill", "server") => true,
        ("skill" | "artifact" | "material", "workspace") => parts.next().is_some_and(workspace),
        ("input" | "retrieval-trace", "turn") => {
            parts.next().is_some_and(workspace)
                && parts.next().is_some_and(thread)
                && parts.next().is_some_and(|id| entity(id, "tu", &[5, 7]))
        }
        ("retrieval-trace", "thread") => {
            parts.next().is_some_and(workspace) && parts.next().is_some_and(thread)
        }
        _ => false,
    };
    scope_valid
        && match family {
            "artifact" => one_object(parts, |id| entity(id, "ar", &[5, 7])),
            "material" => one_object(parts, |id| entity(id, "mat", &[5, 7])),
            "retrieval-trace" => one_object(parts, |id| entity(id, "krt", &[5, 7])),
            "input" => one_object(parts, |id| {
                id.parse::<u64>()
                    .is_ok_and(|index| index <= 9_007_199_254_740_991 && index.to_string() == id)
            }),
            "skill" => {
                pin.is_some()
                    && one_object(parts, |id| {
                        id.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                            && id.split('-').all(|part| {
                                !part.is_empty()
                                    && part
                                        .bytes()
                                        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit())
                            })
                    })
            }
            _ => {
                parts.clone().next().is_some()
                    && parts.all(|encoded| {
                        percent_decode_str(encoded)
                            .decode_utf8()
                            .is_ok_and(|decoded| {
                                safe_segment(&decoded)
                                    && utf8_percent_encode(&decoded, URI_ESCAPES).to_string()
                                        == encoded
                            })
                    })
            }
        }
}

/// Checks the shape of an object that occupies one URI path segment.
fn one_object(mut parts: std::str::Split<'_, char>, valid: impl FnOnce(&str) -> bool) -> bool {
    parts.next().is_some_and(valid) && parts.next().is_none()
}

/// Checks a page ID as a nonempty safe logical path, without adding a file extension.
pub(super) fn page_id(id: &str) -> bool {
    id.split('/').all(safe_segment)
}

/// Checks internal path data without native path normalization.
fn safe_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && !segment.contains(['/', '\\'])
        && !segment.chars().any(char::is_control)
}

/// Validates source attribution and finds Markdown links without treating code examples as links.
/// Check local targets through the caller's bundle and report validation failures in `report`.
/// Return normalized links and resources, not targets seen only in succession metadata.
pub(super) fn links(
    convention: Convention,
    path: &str,
    body: &str,
    sources: Option<&Value>,
    superseded_by: Option<&str>,
    target_exists: &mut impl FnMut(&str) -> bool,
    report: &mut Report,
) -> BTreeSet<String> {
    let mut checker = Links {
        path,
        target_exists,
        report,
        checked: BTreeMap::new(),
    };
    let labels = match convention {
        Convention::V0_2 => checker.sources_v1(sources),
        Convention::V0_3 => checker.sources_v2(sources),
    };
    if let Some(target) = superseded_by {
        checker.target(target, LinkOrigin::Successor);
    }
    for event in Parser::new_ext(body, Options::ENABLE_OLD_FOOTNOTES) {
        match event {
            Event::FootnoteReference(label) if !labels.contains(label.as_ref()) => {
                checker.report.error("okf.unknown_source_id", "sources");
            }
            Event::Start(Tag::Link { dest_url, .. }) => checker.target(&dest_url, LinkOrigin::Body),
            _ => {}
        }
    }
    checker
        .checked
        .into_iter()
        .filter_map(|(path, linked)| linked.then_some(path))
        .collect()
}

/// The part of the document that supplied a target determines its validation and link meaning.
enum LinkOrigin {
    /// Markdown link in the page body.
    Body,
    /// Local OKF 0.2 source resource.
    Resource,
    /// OKF 0.3 successor, checked but not itself a backlink.
    Successor,
}

/// One document's link observations and shared bound on filesystem probes.
struct Links<'a, F> {
    path: &'a str,
    target_exists: &'a mut F,
    report: &'a mut Report,
    /// Each normalized target spends one slot. True means a link or resource named it.
    checked: BTreeMap<String, bool>,
}

impl<F: FnMut(&str) -> bool> Links<'_, F> {
    /// Checks retained OKF 0.2 source entries and collects unique optional labels for footnotes.
    fn sources_v1<'a>(&mut self, sources: Option<&'a Value>) -> BTreeSet<&'a str> {
        let mut labels = BTreeSet::new();
        let Some(sources) = sources else {
            return labels;
        };
        let Some(entries) = sources.as_sequence() else {
            self.report.error("okf.invalid_sources", "sources");
            return labels;
        };
        for entry in entries {
            let Some(fields) = entry.as_mapping() else {
                self.report.error("okf.invalid_source", "sources");
                continue;
            };
            if let Some(resource) = string(fields.get("resource")) {
                if resource.starts_with(['/', '.']) {
                    self.target(resource, LinkOrigin::Resource);
                }
            } else {
                self.report.error("okf.invalid_source_resource", "sources");
            }
            if let Some(value) = fields.get("id") {
                match string(Some(value)) {
                    Some(label) if labels.insert(label) => {}
                    Some(_) => self.report.error("okf.duplicate_source_id", "sources"),
                    None => self.report.error("okf.invalid_source_id", "sources"),
                }
            }
        }
        labels
    }

    /// Collects unique optional OKF 0.3 source labels (bare mapping or list) for footnote checks.
    /// Resource syntax is already validated by profile v2 without probing local filesystem paths.
    fn sources_v2<'a>(&mut self, sources: Option<&'a Value>) -> BTreeSet<&'a str> {
        let mut labels = BTreeSet::new();
        let Some(entries) = sources.and_then(mapping_list) else {
            return labels;
        };
        for fields in entries {
            if let Some(value) = fields.get("id") {
                match string(Some(value)) {
                    Some(label) if labels.insert(label) => {}
                    Some(_) => self.report.error("okf.duplicate_source_id", "sources"),
                    None => self.report.error("okf.invalid_source_id", "sources"),
                }
            }
        }
        labels
    }

    /// Check a local destination once and retain its link provenance across repeated origins.
    /// Record invalid paths and limit violations as errors, and missing targets as warnings.
    fn target(&mut self, destination: &str, origin: LinkOrigin) {
        let local = destination.split(['#', '?']).next().unwrap_or_default();
        if local.is_empty() || local.starts_with("//") || url::Url::parse(destination).is_ok() {
            return;
        }
        if matches!(origin, LinkOrigin::Body)
            && !percent_decode_str(local)
                .decode_utf8()
                .is_ok_and(|decoded| decoded.ends_with(".md"))
        {
            return;
        }
        let (field, linked) = match origin {
            LinkOrigin::Body => ("body", true),
            LinkOrigin::Resource => ("sources", true),
            LinkOrigin::Successor => ("superseded_by", false),
        };
        let Some(target) = bundle_path(self.path, local) else {
            self.report.error("okf.link_outside_bundle", field);
            return;
        };
        if let Some(previous) = self.checked.get_mut(&target) {
            *previous |= linked;
            return;
        }
        if self.checked.len() >= MAX_LINK_CHECKS {
            self.report.error("okf.link_limit", field);
            return;
        }
        if target != self.path && !(self.target_exists)(&target) {
            add_diagnostic(
                &mut self.report.warnings,
                "okf.unresolved_link",
                Some(field),
            );
        }
        self.checked.insert(target, linked);
    }
}

/// Resolves a bundle-relative or root-relative Markdown link (such as OKF 0.3 `superseded_by`)
/// to its canonical bundle-relative `.md` path without escaping the bundle or admitting URLs.
pub fn resolve_bundle_page_path(page: &str, link: &str) -> Option<String> {
    let local = link.split(['#', '?']).next().unwrap_or_default();
    if local.is_empty() || local.starts_with("//") || url::Url::parse(link).is_ok() {
        return None;
    }
    let resolved = bundle_path(page, local)?;
    resolved.ends_with(".md").then_some(resolved)
}

/// Resolves one local Markdown destination lexically, without escaping the OKF bundle.
fn bundle_path(page: &str, link: &str) -> Option<String> {
    let mut parts = Vec::new();
    let relative = if let Some(absolute) = link.strip_prefix('/') {
        absolute
    } else {
        if let Some((parent, _)) = page.rsplit_once('/') {
            parts.extend(parent.split('/').map(str::to_owned));
        }
        link
    };
    for segment in relative.split('/') {
        let decoded = percent_decode_str(segment).decode_utf8().ok()?;
        match decoded.as_ref() {
            "." => {}
            ".." => {
                parts.pop()?;
            }
            ".git" | ".omni" => return None,
            name if safe_segment(name) => parts.push(name.to_owned()),
            _ => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
