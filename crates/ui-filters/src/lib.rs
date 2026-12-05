//! Reader grep and tag intersection.
//!
//! [`search`] calls native grep for the selected library and maps each file to [`Hit`].
//! It does not scan bodies or parse tags.
//!
//! [`lifecycle_projection`] is where U2 supplies lifecycle fields.
//! Until that projection exists, [`field_filter`] does not call the query owner
//! and the reader shows no lifecycle field filter.

/// One native file hit.
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub line: Option<u32>,
    pub text: String,
}

/// Native grep mapped for the reader, with the applied limit and coverage.
#[derive(Debug)]
pub struct Reply {
    pub hits: Vec<Hit>,
    pub limit: u64,
    pub coverage: serde_json::Value,
}

/// A reader filter failed closed.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    NotLanded,
    NotFound,
    Native(String),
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

/// Native grep plus the requested tags. The library scope, limit, and coverage stay native.
pub fn search(library: &ui_bridge::Library, needle: &str, tags: &[String]) -> Result<Reply, Error> {
    if needle.is_empty() || tags.iter().any(|tag| tag.is_empty()) {
        return Err(Error::Invalid);
    }
    let native = omni_knowledge::native_service::reader_filters::grep(
        ui_bridge::root(library),
        needle,
        tags,
    )
    .map_err(|error| Error::Native(format!("{error:#}")))?;
    let text_root = library.text_root.as_str();
    let hits = native
        .hits
        .into_iter()
        .map(|hit| Hit {
            path: hit.path.clone(),
            line: hit.line.and_then(|line| u32::try_from(line).ok()),
            text: if governed_path(text_root, &hit.path) {
                String::new()
            } else {
                hit.text
            },
        })
        .collect();
    Ok(Reply {
        hits,
        limit: native.limit,
        coverage: native.coverage,
    })
}

/// Answer `{"op":"filter"}`. Any other op stays quiet.
pub fn answer(library: &ui_bridge::Library, message: &str) -> Option<String> {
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
        Ok(reply) => serde_json::json!({
            "op": "filter",
            "limit": reply.limit,
            "coverage": reply.coverage,
            "hits": reply.hits.iter().map(|hit| serde_json::json!({
                "path": hit.path,
                "line": hit.line,
                "text": hit.text,
            })).collect::<Vec<_>>(),
        })
        .to_string(),
        Err(error) => error_json(&error),
    })
}

fn governed_path(text_root: &str, path: &str) -> bool {
    path == text_root || path.starts_with(&format!("{text_root}/"))
}

fn field_name(field: &str) -> bool {
    !field.is_empty() && field.chars().all(|c| c.is_ascii_lowercase() || c == '_')
}

fn error_json(error: &Error) -> String {
    match error {
        Error::Invalid => serde_json::json!({"op":"error","code":"invalid"}).to_string(),
        Error::NotLanded => serde_json::json!({"op":"error","code":"not_landed"}).to_string(),
        Error::NotFound => serde_json::json!({"op":"error","code":"not_found"}).to_string(),
        Error::Native(_) => serde_json::json!({"op":"error","code":"native"}).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn grep_and_tag_intersection_keep_positive_hits_and_drop_negative_hits() {
        let dir = tempfile_dir();
        omni_knowledge::KnowledgeBase::init(&dir, "Filters").unwrap();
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
            &dir.join("pages/home.md"),
            &["alpha", "beta"],
            "positive needle\nGOVERNED-BODY-B\n",
        );
        write_note(
            &dir.join("pages/change.md"),
            &["alpha", "beta"],
            "positive needle GOVERNED-SNIPPET-B\n",
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let home = dir.join("pages/home.md");
            let mut blocked = std::fs::metadata(&home).unwrap().permissions();
            blocked.set_mode(0o000);
            std::fs::set_permissions(&home, blocked).unwrap();
        }

        let kb = omni_knowledge::KnowledgeBase::open(&dir).unwrap();
        omni_knowledge::mcp_native::index_cli(&kb, &omni_knowledge::IndexOptions::default())
            .unwrap();
        let library = ui_bridge::open(&dir).unwrap();
        let reply = search(
            &library,
            "positive needle",
            &["alpha".into(), "beta".into()],
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
        let paths: Vec<&str> = reply.hits.iter().map(|hit| hit.path.as_str()).collect();
        assert!(paths.contains(&"raw/yes.md"), "{paths:?}");
        assert!(!paths.contains(&"raw/missing-tag.md"), "{paths:?}");
        assert!(!paths.contains(&"raw/missing-needle.md"), "{paths:?}");
        assert!(
            reply
                .hits
                .iter()
                .all(|hit| !hit.text.contains("GOVERNED-BODY-B"))
        );
        assert!(
            reply
                .hits
                .iter()
                .all(|hit| !hit.text.contains("GOVERNED-SNIPPET-B")),
            "a governed page snippet is withheld: {:?}",
            reply.hits
        );
        assert!(
            reply
                .hits
                .iter()
                .any(|hit| hit.path == "raw/yes.md" && hit.text.contains("positive needle"))
        );
        assert!(reply.limit > 0);
        assert!(!reply.coverage.is_null());

        let grep_only =
            search(&library, "positive needle", &[]).unwrap_or_else(|error| panic!("{error:?}"));
        let grep_paths: Vec<&str> = grep_only.hits.iter().map(|hit| hit.path.as_str()).collect();
        assert!(grep_paths.contains(&"raw/missing-tag.md"), "{grep_paths:?}");
        assert!(
            !grep_paths.contains(&"raw/missing-needle.md"),
            "{grep_paths:?}"
        );

        let json = answer(
            &library,
            r#"{"op":"filter","grep":"positive needle","tags":["alpha","beta"]}"#,
        )
        .unwrap();
        assert!(json.contains("raw/yes.md"), "{json}");
        assert!(!json.contains("missing-tag"), "{json}");
        assert!(!json.contains("GOVERNED-BODY-B"), "{json}");
        assert!(!json.contains("GOVERNED-SNIPPET-B"), "{json}");
        assert!(!json.contains("published"), "{json}");
        assert!(json.contains("\"coverage\""), "{json}");
        assert!(
            json.contains(&format!("\"limit\":{}", reply.limit)),
            "{json}"
        );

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
            let home = dir.join("pages/home.md");
            let mut open_mode = std::fs::metadata(&home).unwrap().permissions();
            open_mode.set_mode(0o644);
            std::fs::set_permissions(&home, open_mode).unwrap();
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
                line: Some(1),
                text: "from owner".into(),
            }])
        }
    }

    fn write_note(path: &std::path::Path, tags: &[&str], body: &str) {
        let tags = tags.join(", ");
        std::fs::write(path, format!("---\ntags: [{tags}]\n---\n{body}")).unwrap();
    }

    fn tempfile_dir() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        for _ in 0..100 {
            let dir = std::env::temp_dir().join(format!(
                "ui-filters-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&dir) {
                Ok(()) => return dir,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create test directory: {error}"),
            }
        }
        panic!("cannot allocate a unique test directory")
    }
}
