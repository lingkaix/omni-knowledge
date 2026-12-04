//! Reader grep and tag intersection.
//!
//! Scans raw originals and other ungoverned text through the scoped read.
//! Governed, reserved, and pointer paths are not opened.
//!
//! [`lifecycle_projection`] is where U2 supplies lifecycle fields.
//! Until that projection exists, [`field_filter`] does not call the query owner
//! and the reader shows no lifecycle field filter.

use ui_bridge::{Library, NodeKind};

/// Most matching lines one filter returns.
pub const HIT_LIMIT: u32 = 100;

/// One matching line.
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub line: u32,
    pub text: String,
}

/// A reader filter failed closed.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    NotLanded,
    BudgetExhausted { limit: u32 },
    NotFound,
}

/// The KB query owner. U2's query is that owner once its projection exists.
pub trait QueryOwner {
    fn query_field(&self, field: &str, value: &str) -> Result<Vec<Hit>, Error>;
}

/// U2 plugs the lifecycle field list in here. `None` hides the field filter.
pub fn lifecycle_projection() -> Option<&'static [&'static str]> {
    None
}

/// Call `owner` only when `projection` lists `field`.
pub fn field_filter(
    projection: Option<&[&str]>,
    field: &str,
    value: &str,
    owner: &dyn QueryOwner,
) -> Result<Vec<Hit>, Error> {
    let Some(fields) = projection else {
        return Err(Error::NotLanded);
    };
    if value.is_empty() || !fields.iter().any(|name| *name == field) {
        return Err(Error::Invalid);
    }
    owner.query_field(field, value)
}

/// Markup for the lifecycle control. Empty while the projection is absent.
pub fn field_filter_markup(projection: Option<&[&str]>) -> String {
    let Some(fields) = projection else {
        return String::new();
    };
    let mut options = String::new();
    for field in fields {
        if !field_name(field) {
            continue;
        }
        options.push_str("<option>");
        options.push_str(field);
        options.push_str("</option>");
    }
    if options.is_empty() {
        return String::new();
    }
    format!("<label id=\"omni-lifecycle\">Lifecycle <select>{options}</select></label>\n")
}

/// Literal grep, then keep a file only when it has every tag.
pub fn search(library: &Library, needle: &str, tags: &[String]) -> Result<Vec<Hit>, Error> {
    if needle.is_empty() || tags.iter().any(|tag| tag.is_empty()) {
        return Err(Error::Invalid);
    }
    let nodes = ui_bridge::browse(library, "", None, ui_bridge::BROWSE_LIMIT_MAX).map_err(lift)?;
    let mut hits = Vec::new();
    for node in nodes {
        if !matches!(node.kind, NodeKind::Original | NodeKind::Ungoverned) {
            continue;
        }
        let body =
            ui_bridge::read(library, &node.path, 0, ui_bridge::READ_LIMIT_MAX).map_err(lift)?;
        if body.truncated {
            return Err(Error::BudgetExhausted {
                limit: u32::try_from(body.limit).unwrap_or(u32::MAX),
            });
        }
        let file_tags = front_tags(&body.text);
        if !tags
            .iter()
            .all(|tag| file_tags.iter().any(|stored| stored == tag))
        {
            continue;
        }
        for (index, line) in body.text.lines().enumerate() {
            if line.contains(needle) {
                hits.push(Hit {
                    path: node.path.clone(),
                    line: u32::try_from(index + 1).map_err(|_| Error::Invalid)?,
                    text: line.to_owned(),
                });
            }
        }
    }
    hits.sort_by(|left, right| left.path.cmp(&right.path).then(left.line.cmp(&right.line)));
    if hits.len() > HIT_LIMIT as usize {
        return Err(Error::BudgetExhausted { limit: HIT_LIMIT });
    }
    Ok(hits)
}

/// Answer `{"op":"filter"}`. Any other op stays quiet.
pub fn answer(library: &Library, message: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    if value.get("op").and_then(|op| op.as_str()) != Some("filter") {
        return None;
    }
    let needle = value
        .get("grep")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    let tags = match value.get("tags") {
        None => Vec::new(),
        Some(item) => {
            let list = item.as_array()?;
            let mut tags = Vec::new();
            for tag in list {
                tags.push(tag.as_str()?.to_owned());
            }
            tags
        }
    };
    Some(match search(library, needle, &tags) {
        Ok(hits) => serde_json::json!({
            "op": "filter",
            "limit": HIT_LIMIT,
            "hits": hits.iter().map(|hit| serde_json::json!({
                "path": hit.path,
                "line": hit.line,
                "text": hit.text,
            })).collect::<Vec<_>>(),
        })
        .to_string(),
        Err(error) => error_json(&error),
    })
}

fn field_name(field: &str) -> bool {
    !field.is_empty() && field.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

fn front_tags(text: &str) -> Vec<String> {
    let Some(rest) = text.strip_prefix("---\n") else {
        return Vec::new();
    };
    let Some(end) = rest.find("\n---\n") else {
        return Vec::new();
    };
    for line in rest[..end].lines() {
        let Some(raw) = line.trim().strip_prefix("tags:") else {
            continue;
        };
        return raw
            .split(',')
            .map(|part| {
                part.trim()
                    .trim_matches(|c: char| matches!(c, '[' | ']' | '"' | '\''))
                    .to_owned()
            })
            .filter(|part| !part.is_empty())
            .collect();
    }
    Vec::new()
}

fn lift(error: ui_bridge::Error) -> Error {
    match error {
        ui_bridge::Error::BudgetExhausted { limit } => Error::BudgetExhausted { limit },
        ui_bridge::Error::NotLanded => Error::NotLanded,
        ui_bridge::Error::NotFound => Error::NotFound,
        ui_bridge::Error::Invalid
        | ui_bridge::Error::UnsupportedCursor
        | ui_bridge::Error::NotAPage => Error::Invalid,
    }
}

fn error_json(error: &Error) -> String {
    match error {
        Error::Invalid => serde_json::json!({"op":"error","code":"invalid"}).to_string(),
        Error::NotLanded => serde_json::json!({"op":"error","code":"not_landed"}).to_string(),
        Error::NotFound => serde_json::json!({"op":"error","code":"not_found"}).to_string(),
        Error::BudgetExhausted { limit } => {
            serde_json::json!({"op":"error","code":"budget_exhausted","limit":limit}).to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn grep_and_tag_intersection_keep_positive_hits_and_drop_negative_hits() {
        let dir = tempfile_dir();
        std::fs::create_dir_all(dir.join("raw")).unwrap();
        std::fs::create_dir_all(dir.join("pages")).unwrap();
        std::fs::create_dir_all(dir.join("sources")).unwrap();
        std::fs::write(
            dir.join("omni-knowledge.json"),
            r#"{"name":"Filters","text_root":"pages"}"#,
        )
        .unwrap();
        write_note(
            &dir.join("raw/yes.md"),
            &["alpha", "beta"],
            "positive needle\n",
        );
        write_note(
            &dir.join("raw/missing-tag.md"),
            &["alpha"],
            "positive needle\n",
        );
        write_note(
            &dir.join("raw/missing-needle.md"),
            &["alpha", "beta"],
            "quiet line\n",
        );
        write_note(
            &dir.join("loose.md"),
            &["alpha", "beta"],
            "positive needle\n",
        );
        write_note(
            &dir.join("pages/home.md"),
            &["alpha", "beta"],
            "positive needle\nGOVERNED-BODY-B\n",
        );
        write_note(
            &dir.join("sources/ks_1.md"),
            &["alpha", "beta"],
            "positive needle\n",
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut blocked = std::fs::metadata(dir.join("pages/home.md"))
                .unwrap()
                .permissions();
            blocked.set_mode(0o000);
            std::fs::set_permissions(dir.join("pages/home.md"), blocked).unwrap();
        }

        let library = ui_bridge::open(&dir).unwrap();
        let hits = search(
            &library,
            "positive needle",
            &["alpha".into(), "beta".into()],
        )
        .unwrap();
        let paths: Vec<&str> = hits.iter().map(|hit| hit.path.as_str()).collect();
        assert!(paths.contains(&"raw/yes.md"));
        assert!(paths.contains(&"loose.md"));
        assert!(!paths.contains(&"raw/missing-tag.md"));
        assert!(!paths.contains(&"raw/missing-needle.md"));
        assert!(!paths.iter().any(|path| path.starts_with("pages/")));
        assert!(!paths.iter().any(|path| path.starts_with("sources/")));
        assert!(hits.iter().all(|hit| !hit.text.contains("GOVERNED-BODY-B")));
        assert_eq!(hits[0].line, 4);

        let grep_only = search(&library, "positive needle", &[]).unwrap();
        let grep_paths: Vec<&str> = grep_only.iter().map(|hit| hit.path.as_str()).collect();
        assert!(grep_paths.contains(&"raw/missing-tag.md"));
        assert!(!grep_paths.contains(&"raw/missing-needle.md"));

        let reply = answer(
            &library,
            r#"{"op":"filter","grep":"positive needle","tags":["alpha","beta"]}"#,
        )
        .unwrap();
        assert!(reply.contains("raw/yes.md"));
        assert!(reply.contains("loose.md"));
        assert!(!reply.contains("missing-tag"));
        assert!(!reply.contains("GOVERNED-BODY-B"));
        assert!(!reply.contains("published"));
        assert!(reply.contains("\"limit\":100"));

        let mut bulk = String::from("---\ntags: [bulk]\n---\n");
        for _ in 0..101 {
            bulk.push_str("bulk line\n");
        }
        std::fs::write(dir.join("raw/many.md"), bulk).unwrap();
        assert!(matches!(
            search(&library, "bulk line", &["bulk".into()]),
            Err(Error::BudgetExhausted { limit: 100 })
        ));

        let owner = CountingOwner {
            calls: Cell::new(0),
        };
        assert!(lifecycle_projection().is_none());
        assert!(matches!(
            field_filter(lifecycle_projection(), "openkit_status", "active", &owner),
            Err(Error::NotLanded)
        ));
        assert_eq!(owner.calls.get(), 0);
        assert!(field_filter_markup(lifecycle_projection()).is_empty());

        let shown = field_filter(
            Some(&["openkit_status"]),
            "openkit_status",
            "active",
            &owner,
        )
        .unwrap();
        assert_eq!(owner.calls.get(), 1);
        assert_eq!(shown[0].text, "from owner");
        assert!(matches!(
            field_filter(Some(&["openkit_status"]), "stale_after", "later", &owner),
            Err(Error::Invalid)
        ));
        assert_eq!(owner.calls.get(), 1);
        let markup = field_filter_markup(Some(&["openkit_status"]));
        assert!(markup.contains("omni-lifecycle"));
        assert!(markup.contains("openkit_status"));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut open_mode = std::fs::metadata(dir.join("pages/home.md"))
                .unwrap()
                .permissions();
            open_mode.set_mode(0o644);
            std::fs::set_permissions(dir.join("pages/home.md"), open_mode).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct CountingOwner {
        calls: Cell<u32>,
    }

    impl QueryOwner for CountingOwner {
        fn query_field(&self, field: &str, value: &str) -> Result<Vec<Hit>, Error> {
            self.calls.set(self.calls.get() + 1);
            assert_eq!(field, "openkit_status");
            assert_eq!(value, "active");
            Ok(vec![Hit {
                path: "pages/kept.md".into(),
                line: 1,
                text: "from owner".into(),
            }])
        }
    }

    fn write_note(path: &std::path::Path, tags: &[&str], body: &str) {
        let tags = tags.join(", ");
        std::fs::write(path, format!("---\ntags: [{tags}]\n---\n{body}")).unwrap();
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ui-filters-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
