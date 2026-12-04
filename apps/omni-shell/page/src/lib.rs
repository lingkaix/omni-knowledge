//! Shell page. It asks for one raw original and echoes the ungoverned reply.
//!
//! This page has no Import control and no Edit control.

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
<body><p id=\"omni-shell-ready\">Omni Knowledge</p>\n\
<script>\n\
window.addEventListener('message', function (event) {\n\
  if (typeof event.data !== 'string' || event.data.indexOf('ungoverned_source') < 0) return;\n\
  var node = document.getElementById('omni-shell-ready');\n\
  if (node) node.textContent = event.data;\n\
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'seen', text: event.data}));\n\
});\n\
if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'read', path:'raw/hello.md'}));\n\
</script>\n\
</body>\n\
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
    fn page_asks_for_the_raw_original_and_echoes_it() {
        let html = document();
        assert!(html.contains("raw/hello.md"));
        assert!(html.contains("ungoverned_source"));
        assert!(!html.contains("published"));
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
