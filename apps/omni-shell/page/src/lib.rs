//! Shell page. It asks for one raw original and echoes the ungoverned reply.
//!
//! This page has no Import control and no Edit control.

/// Marker the packaged page shows, and that tests look for.
pub const MARKER: &str = "omni-shell-ready";

/// HTML loaded in the shell WebView.
///
/// The lifecycle field filter is inserted only when U2's projection exists.
pub fn document() -> String {
    DOCUMENT.replace(
        "<!--lifecycle-->",
        &ui_filters::field_filter_markup(ui_filters::lifecycle_projection()),
    )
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
<form id=\"omni-filters\">\n\
<label>Grep <input id=\"omni-grep\" name=\"grep\"></label>\n\
<label>Tags <input id=\"omni-tags\" name=\"tags\"></label>\n\
</form>\n\
<ul id=\"omni-hits\"></ul>\n\
<p><button id=\"omni-refresh\" type=\"button\">Refresh</button> <span id=\"omni-refresh-status\"></span></p>\n\
<!--lifecycle-->\n\
<script>\n\
window.addEventListener('message', function (event) {\n\
  if (typeof event.data !== 'string') return;\n\
  if (event.data.indexOf('ungoverned_source') >= 0) {\n\
    var node = document.getElementById('omni-shell-ready');\n\
    if (node) node.textContent = event.data;\n\
    if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'seen', text: event.data}));\n\
    return;\n\
  }\n\
  if (event.data.indexOf('\"op\":\"refresh\"') >= 0) {\n\
    var status = document.getElementById('omni-refresh-status');\n\
    if (status) status.textContent = event.data;\n\
    return;\n\
  }\n\
  if (event.data.indexOf('\"op\":\"filter\"') < 0) return;\n\
  var hits = document.getElementById('omni-hits');\n\
  if (hits) hits.textContent = event.data;\n\
});\n\
var refresh = document.getElementById('omni-refresh');\n\
if (refresh) refresh.addEventListener('click', function () {\n\
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'refresh'}));\n\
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
        assert!(html.contains("omni-grep"));
        assert!(html.contains("omni-tags"));
        assert!(html.contains("omni-refresh"));
        assert!(!html.contains("embedding"));
        assert!(!html.contains("omni-lifecycle"));
        assert!(!html.contains("openkit_status"));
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
