//! Reader lexical refresh.
//!
//! [`refresh`] calls the native refresh owner for the selected library.
//! Embeddings stay off. The reader does not index.
//!
//! A native wall-time refusal is incomplete. Search keeps serving the previous generation.

/// Native kernel wall. Debug refresh can exhaust it. The owner enforces the budget.
pub const WALL_MILLIS: u64 = 60_000;

/// Result of one native lexical refresh.
#[derive(Debug, PartialEq, Eq)]
pub struct Status {
    /// True when this call published a generation.
    pub complete: bool,
    /// Always false. A native report that enables embeddings is [`Error::Native`].
    pub embeddings: bool,
    /// Admitted files in the generation this call published. Zero when `complete` is false.
    pub files: usize,
}

/// A reader refresh failed closed.
#[derive(Debug)]
pub enum Error {
    Native(String),
}

/// Refresh through the native owner. `max_millis` is that owner's budget, not a UI timer.
pub fn refresh(library: &ui_bridge::Library, max_millis: u64) -> Result<Status, Error> {
    let report = omni_knowledge::native_service::reader_settings::refresh_lexical(
        ui_bridge::root(library),
        max_millis,
    )
    .map_err(|error| Error::Native(format!("{error:#}")))?;
    if report.embeddings {
        return Err(Error::Native(
            "native refresh enabled embeddings".to_owned(),
        ));
    }
    Ok(Status {
        complete: report.complete,
        embeddings: false,
        files: report.files,
    })
}

/// Answer `{"op":"refresh"}`. Any other op stays quiet.
pub fn answer(library: &ui_bridge::Library, message: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    if value.get("op").and_then(|op| op.as_str()) != Some("refresh") {
        return None;
    }
    let max_millis = value
        .get("max_millis")
        .and_then(|item| item.as_u64())
        .unwrap_or(WALL_MILLIS);
    Some(match refresh(library, max_millis) {
        Ok(status) => serde_json::json!({
            "op": "refresh",
            "complete": status.complete,
            "embeddings": status.embeddings,
            "files": status.files,
        })
        .to_string(),
        Err(error) => serde_json::json!({
            "op": "refresh",
            "error": match error {
                Error::Native(text) => text,
            },
        })
        .to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A changed fixture stays unsearchable until refresh, and a refused refresh publishes nothing.
    #[test]
    fn fixture_refresh_is_searchable_and_a_budget_refusal_keeps_the_previous_generation() {
        let dir = tempfile_dir();
        omni_knowledge::KnowledgeBase::init(&dir, "Settings").unwrap();
        std::fs::write(
            dir.join("raw/kept.md"),
            "---\ntags: [note]\n---\nservedtoken\n",
        )
        .unwrap();
        let library = ui_bridge::open(&dir).unwrap();
        let indexed = refresh(&library, WALL_MILLIS).unwrap();
        assert!(indexed.complete);
        assert!(!indexed.embeddings);
        assert!(indexed.files > 0);
        assert!(hit(&dir, "raw/kept.md", "servedtoken", "grep"));

        std::fs::write(
            dir.join("raw/added.md"),
            "---\ntags: [note]\n---\nunservedtoken\n",
        )
        .unwrap();
        let incomplete = refresh(&library, 0).unwrap();
        assert!(!incomplete.complete);
        assert!(!incomplete.embeddings);
        assert_eq!(incomplete.files, 0);
        assert!(
            hit(&dir, "raw/kept.md", "servedtoken", "grep"),
            "previous generation still serves the indexed file"
        );
        assert!(
            !hit(&dir, "raw/added.md", "unservedtoken", "grep"),
            "the refused refresh did not publish the new file"
        );

        let done = refresh(&library, WALL_MILLIS).unwrap();
        assert!(done.complete);
        assert!(!done.embeddings);
        assert!(
            done.files > indexed.files,
            "published files did not grow: {} then {}",
            indexed.files,
            done.files
        );
        assert!(hit(&dir, "raw/added.md", "unservedtoken", "grep"));
        assert!(hit(&dir, "raw/added.md", "unservedtoken", "bm25"));

        let reply = answer(&library, r#"{"op":"refresh","max_millis":0}"#).unwrap();
        assert!(reply.contains("\"complete\":false"), "{reply}");
        assert!(reply.contains("\"embeddings\":false"), "{reply}");
        assert!(reply.contains("\"files\":0"), "{reply}");
        assert!(!reply.contains("published"), "{reply}");
        assert!(answer(&library, r#"{"op":"read"}"#).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn hit(root: &std::path::Path, path: &str, needle: &str, mode: &str) -> bool {
        let reply = omni_knowledge::native_service::reader_filters::query(root, needle, mode, &[])
            .unwrap_or_else(|error| panic!("{mode} {needle}: {error:#}"));
        reply
            .hits
            .iter()
            .any(|item| item.path.contains(path) && item.text.contains(needle))
    }

    fn tempfile_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ui-settings-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
