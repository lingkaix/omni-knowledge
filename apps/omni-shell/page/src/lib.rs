//! Shell page. It asks for one raw original and echoes the ungoverned reply.
//!
//! This page has no Import control and no Edit control.

/// Marker the packaged page shows, and that tests look for.
pub const MARKER: &str = "omni-shell-ready";

/// Scheme served by the shell for its bundled reader assets.
pub const READER_SCHEME: &str = "omni-reader";

/// Absolute URL prefix for the shell's bundled reader assets.
pub const READER_ASSET_BASE: &str = "omni-reader://bundle/";

/// HTML with relative asset links for browser fixtures that supply their own reader build.
pub fn document() -> String {
    document_at("")
}

/// HTML with absolute asset links for the shell's base-less inline WebView.
pub fn bundled_document() -> String {
    document_at(READER_ASSET_BASE)
}

/// Fill the static asset URL prefix and expose the lifecycle filter when supported.
fn document_at(asset_base: &str) -> String {
    DOCUMENT.replace("{{asset_base}}", asset_base).replace(
        "<!--lifecycle-->",
        &ui_filters::field_filter_markup(ui_filters::lifecycle_projection()),
    )
}

/// Copy the request `id` onto a JSON object reply so the reader can match it.
pub fn with_request_id(request: &str, reply: String) -> String {
    let Ok(request) = serde_json::from_str::<serde_json::Value>(request) else {
        return reply;
    };
    let Some(id) = request.get("id").cloned() else {
        return reply;
    };
    let Ok(mut reply_value) = serde_json::from_str::<serde_json::Value>(&reply) else {
        return reply;
    };
    let Some(object) = reply_value.as_object_mut() else {
        return reply;
    };
    object.insert("id".to_owned(), id);
    reply_value.to_string()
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
<body><meta name=\"omni-reader-pin\" content=\"127eff70e5a3c937c77fc5034098febe3491ec48 ce9a5e1f993bfe800326285b634db116f5ae0f826fbc025c8fd2417b3928c89b 6519125adbfaebed1271dbb9cd5a91874f07826900b6c6632e371a5ba1ab3ee5\">\n\
<p id=\"omni-shell-ready\">Omni Knowledge</p>\n\
<div id=\"knowledge-ui\"></div>\n\
<link rel=\"stylesheet\" href=\"{{asset_base}}reader.css\">\n\
<script>\n\
window.__pending = {};\n\
window.__formSeq = 0;\n\
window.omniAwait = function (id, done) { window.__pending[id] = done; };\n\
window.addEventListener('message', function (event) {\n\
  if (typeof event.data !== 'string') return;\n\
  var value = null;\n\
  try { value = JSON.parse(event.data); } catch (error) { value = null; }\n\
  if (value && typeof value.id === 'string' && window.__pending[value.id]) {\n\
    var done = window.__pending[value.id];\n\
    delete window.__pending[value.id];\n\
    done(event.data);\n\
    return;\n\
  }\n\
  if (value && value.id === window.__formId && event.data.indexOf('\"op\":\"filter\"') >= 0) {\n\
    var hits = document.getElementById('omni-hits');\n\
    if (hits) hits.textContent = event.data;\n\
    return;\n\
  }\n\
  if (!value || !value.id) {\n\
    if (event.data.indexOf('ungoverned_source') >= 0) {\n\
      var node = document.getElementById('omni-shell-ready');\n\
      if (node) node.textContent = event.data;\n\
      if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'seen', text: event.data}));\n\
      return;\n\
    }\n\
    if (event.data.indexOf('\"op\":\"refresh\"') >= 0) {\n\
      var status = document.getElementById('omni-refresh-status');\n\
      if (status) status.textContent = event.data;\n\
    }\n\
  }\n\
});\n\
</script>\n\
<script src=\"{{asset_base}}reader.js\"></script>\n\
<form id=\"omni-filters\">\n\
<label>Grep <input id=\"omni-grep\" name=\"grep\"></label>\n\
<label>Tags <input id=\"omni-tags\" name=\"tags\"></label>\n\
<button id=\"omni-filter-submit\" type=\"submit\">Filter</button>\n\
</form>\n\
<ul id=\"omni-hits\"></ul>\n\
<p><button id=\"omni-refresh\" type=\"button\">Refresh</button> <span id=\"omni-refresh-status\"></span></p>\n\
<!--lifecycle-->\n\
<script>\n\
var refresh = document.getElementById('omni-refresh');\n\
if (refresh) refresh.addEventListener('click', function () {\n\
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'refresh'}));\n\
});\n\
var form = document.getElementById('omni-filters');\n\
if (form) form.addEventListener('submit', function (event) {\n\
  event.preventDefault();\n\
  var grep = document.getElementById('omni-grep');\n\
  var tags = document.getElementById('omni-tags');\n\
  var list = [];\n\
  if (tags && tags.value) {\n\
    tags.value.split(',').forEach(function (item) {\n\
      var text = item.trim();\n\
      if (text) list.push(text);\n\
    });\n\
  }\n\
  window.__formId = 'f' + (++window.__formSeq);\n\
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'filter', id: window.__formId, grep: grep ? grep.value : '', tags: list}));\n\
});\n\
if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'read', path:'raw/hello.md'}));\n\
</script>\n\
</body>\n\
</html>\n";

#[cfg(test)]
mod tests {
    use super::*;

    /// The native page selects the bundle while the browser fixture keeps its relative assets.
    #[test]
    fn bundled_page_uses_absolute_reader_asset_links() {
        let html = bundled_document();
        assert!(html.contains("href=\"omni-reader://bundle/reader.css\""));
        assert!(html.contains("src=\"omni-reader://bundle/reader.js\""));
        assert!(document().contains("href=\"reader.css\""));
        assert!(document().contains("src=\"reader.js\""));
    }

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
        assert!(html.contains("omni-filter-submit"));
        assert!(html.contains("type=\"submit\""));
        assert!(html.contains("omni-refresh"));
        assert!(html.contains("knowledge-ui"));
        assert!(html.contains("reader.js"));
        assert!(html.contains("127eff70e5a3c937c77fc5034098febe3491ec48"));
        assert!(html.contains("op:'filter'"));
        assert!(html.contains("omniAwait"));
        assert!(html.contains("__formId"));
        assert_eq!(html.matches("addEventListener('message'").count(), 1);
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
        let stamped = with_request_id(
            r#"{"op":"read","id":"r1"}"#,
            r#"{"op":"read","text":"body"}"#.to_owned(),
        );
        assert!(stamped.contains("\"id\":\"r1\""), "{stamped}");
        assert_eq!(
            with_request_id(r#"{"op":"read"}"#, r#"{"op":"read"}"#.to_owned()),
            r#"{"op":"read"}"#
        );
    }
}
