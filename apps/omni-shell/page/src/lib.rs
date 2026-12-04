//! Placeholder document and the shell's string-channel answer.
//!
//! The knowledge bridge is a later unit. This page has no Import control and no Edit control.

/// Marker the packaged page shows, and that tests look for.
pub const MARKER: &str = "omni-shell-ready";

/// HTML loaded in the shell WebView.
pub fn document() -> &'static str {
    DOCUMENT
}

/// Answer a page message. `None` means the shell posts nothing.
pub fn reply(message: &str) -> Option<&'static str> {
    let value: serde_json::Value = serde_json::from_str(message).ok()?;
    if value.get("op").and_then(|op| op.as_str()) == Some("ping") {
        Some(r#"{"op":"pong"}"#)
    } else {
        None
    }
}

const DOCUMENT: &str = "<!DOCTYPE html>\n\
<html lang=\"en\">\n\
<head><meta charset=\"utf-8\"><title>Omni Knowledge</title></head>\n\
<body><p id=\"omni-shell-ready\">Omni Knowledge</p></body>\n\
</html>\n";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_shows_the_marker_and_hides_import_and_edit() {
        let html = document();
        assert!(html.contains(MARKER));
        assert!(!html.contains("Import"));
        assert!(!html.contains("Edit"));
    }

    #[test]
    fn ping_answers_pong_and_other_messages_stay_quiet() {
        assert_eq!(reply(r#"{"op":"ping"}"#), Some(r#"{"op":"pong"}"#));
        assert_eq!(reply(r#"{"op":"saveText"}"#), None);
        assert_eq!(reply("not json"), None);
    }
}
