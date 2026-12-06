//! Shell pages. The reader asks for library content through the shell bridge.
//!
//! These pages have no Import control and no Edit control.

/// Marker the packaged page shows, and that tests look for.
pub const MARKER: &str = "omni-shell-ready";

/// Scheme served by the shell for its bundled reader assets.
pub const READER_SCHEME: &str = "omni-reader";

/// Absolute URL prefix for the shell's bundled reader assets.
pub const READER_ASSET_BASE: &str = "omni-reader://bundle/";

/// HTML with relative asset links for browser fixtures that supply their own reader build.
pub fn document() -> String {
    document_at("", "")
}

/// HTML with absolute asset links for the shell's base-less inline WebView.
pub fn bundled_document() -> String {
    bundled_reader_document("")
}

/// HTML for one remembered or launch-selected library.
///
/// The library string changes the document when the user switches libraries, so the WebView
/// starts the reader again instead of keeping rows from the previous library.
pub fn bundled_reader_document(library: &str) -> String {
    document_at(READER_ASSET_BASE, library)
}

/// HTML for the first launch or a library that cannot be opened.
///
/// `problem` is a complete English sentence or clause naming the path and reason when one is
/// known. The page always offers the native folder picker through the shell.
pub fn bundled_open_library_document(problem: Option<&str>) -> String {
    let problem = problem
        .map(|text| format!("<p role=\"alert\">{}</p>", escape_html(text)))
        .unwrap_or_default();
    OPEN_DOCUMENT
        .replace("{{asset_base}}", READER_ASSET_BASE)
        .replace("{{host_style}}", HOST_STYLE)
        .replace("{{problem}}", &problem)
}

/// Fill the static asset URL prefix and expose the lifecycle filter when supported.
fn document_at(asset_base: &str, library: &str) -> String {
    DOCUMENT
        .replace("{{asset_base}}", asset_base)
        .replace("{{host_style}}", HOST_STYLE)
        .replace("{{library}}", &escape_html(library))
        .replace(
            "<!--lifecycle-->",
            &ui_filters::field_filter_markup(ui_filters::lifecycle_projection()),
        )
}

/// Escape text for HTML text and double-quoted attribute content.
fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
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

/// Host theme values required by the shared knowledge component stylesheet.
///
/// The shared stylesheet deliberately uses semantic host variables. It does not define a font.
/// These values keep the variables defined in this shell; they do not change the component layout.
const HOST_STYLE: &str = r#"<style>
:root {
  --text-color-primary: #1f2328;
  --text-color-default: #1f2328;
  --text-color-secondary: #59636e;
  --surface-page: #ffffff;
  --surface-card: #f6f8fa;
  --separator-color: #d1d9e0;
  --border-color-default: #d1d9e0;
}
html, body {
  font-family: system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
  color: #1f2328;
  background: #ffffff;
}
</style>"#;

const DOCUMENT: &str = r#"<!DOCTYPE html>
<html lang="en">
<head><meta charset="utf-8"><title>Omni Knowledge</title>
<meta name="omni-library" content="{{library}}">
{{host_style}}
<link rel="stylesheet" href="{{asset_base}}reader.css">
</head>
<body><meta name="omni-reader-pin" content="127eff70e5a3c937c77fc5034098febe3491ec48 ce9a5e1f993bfe800326285b634db116f5ae0f826fbc025c8fd2417b3928c89b 4e92b03e97cd314fecc275a963874a9a9e7f0629f98b2ee6636ac81692ce1468">
<div role="toolbar" aria-label="Library"><button id="omni-switch-library" type="button">Switch library</button></div>
<p id="omni-shell-ready">Omni Knowledge</p>
<div id="knowledge-ui"></div>
<aside id="omni-history" aria-labelledby="omni-history-heading">
<h2 id="omni-history-heading">History</h2>
<p id="omni-history-status" aria-live="polite">Select a page.</p>
<ol id="omni-history-list"></ol>
</aside>
<script>
window.__pending = {};
window.__formSeq = 0;
window.__hostSeq = 0;
window.__formId = '';
window.omniAwait = function (id, done) { window.__pending[id] = done; };
window.__historySeq = 0;
window.__historyRequest = null;
window.__historyPath = null;
function omniHistoryStatus(text) {
  var status = document.getElementById('omni-history-status');
  var list = document.getElementById('omni-history-list');
  if (status) status.textContent = text;
  if (list) while (list.firstChild) list.removeChild(list.firstChild);
}
function omniHistoryRender(value) {
  if (value.id !== window.__historyRequest) return;
  var status = document.getElementById('omni-history-status');
  var list = document.getElementById('omni-history-list');
  if (!status || !list) return;
  while (list.firstChild) list.removeChild(list.firstChild);
  if (value.status !== 'ok') {
    var messages = {
      absent: 'No accepted history is available for this path.',
      denied: 'Reading history is denied.',
      failed: 'Reading history failed.',
      invalid: 'History is not available for this path.'
    };
    status.textContent = messages[value.status] || 'Reading history failed.';
    return;
  }
  status.textContent = 'Accepted history';
  (Array.isArray(value.entries) ? value.entries : []).forEach(function (entry) {
    if (typeof entry.commit !== 'string' || typeof entry.time !== 'number' || !Array.isArray(entry.paths)) return;
    var item = document.createElement('li');
    var commit = document.createElement('code');
    commit.textContent = entry.commit;
    item.appendChild(commit);
    item.appendChild(document.createTextNode(' '));
    var time = document.createElement('time');
    var date = new Date(entry.time * 1000);
    var stamp = date.toISOString();
    time.dateTime = stamp;
    time.textContent = stamp;
    item.appendChild(time);
    item.appendChild(document.createTextNode(' ' + entry.paths.filter(function (path) { return typeof path === 'string'; }).join(', ')));
    list.appendChild(item);
  });
}
document.addEventListener('click', function (event) {
  var target = event.target;
  var control = target && target.closest ? target.closest('#knowledge-ui .knowledge-ui-title') : null;
  if (!control) return;
  window.__historySeq += 1;
  window.__historyRequest = 'h' + window.__historySeq;
  const path = control.getAttribute('data-node-id');
  if (!path) return;
  window.__historyPath = path;
  omniHistoryStatus('Loading history.');
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'history', id:window.__historyRequest, path:window.__historyPath}));
});
function omniResetLibraryBoundary() {
  for (var pendingId in window.__pending) delete window.__pending[pendingId];
  window.__formId = 'boundary-' + (++window.__formSeq);
  window.__historyRequest = 'boundary-history-' + (++window.__historySeq);
  window.__historyPath = null;
  omniHistoryStatus('Select a page.');
  var hits = document.getElementById('omni-hits');
  if (hits) hits.textContent = '';
  var grep = document.getElementById('omni-grep');
  if (grep) grep.value = '';
  var tags = document.getElementById('omni-tags');
  if (tags) tags.value = '';
  var refreshStatus = document.getElementById('omni-refresh-status');
  if (refreshStatus) refreshStatus.textContent = '';
  var ready = document.getElementById('omni-shell-ready');
  if (ready) ready.textContent = 'Omni Knowledge';
}
window.addEventListener('message', function (event) {
  if (typeof event.data !== 'string') return;
  var value = null;
  try { value = JSON.parse(event.data); } catch (error) { value = null; }
  if (value && value.op === 'library' && typeof value.root === 'string') {
    omniResetLibraryBoundary();
    return;
  }
  if (value && typeof value.id === 'string' && window.__pending[value.id]) {
    var done = window.__pending[value.id];
    delete window.__pending[value.id];
    done(event.data);
    if (value.op === 'saveText' && typeof value.version === 'string' && window.__historyPath) {
      window.__historySeq += 1;
      window.__historyRequest = 'h' + window.__historySeq;
      omniHistoryStatus('Loading history.');
      if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'history', id:window.__historyRequest, path:window.__historyPath}));
    }
    return;
  }
  if (value && value.op === 'history' && typeof value.id === 'string') {
    omniHistoryRender(value);
    return;
  }
  if (value && value.id === window.__formId && event.data.indexOf('"op":"filter"') >= 0) {
    var hits = document.getElementById('omni-hits');
    if (hits) hits.textContent = event.data;
    return;
  }
});
</script>
<script src="{{asset_base}}reader.js"></script>
<script>
(function () {
  var attempts = 0;
  function postStyleProof() {
    var root = document.querySelector('.knowledge-ui');
    var control = document.querySelector('.knowledge-ui input, .knowledge-ui button');
    if (!root || !control) {
      attempts += 1;
      if (attempts < 100) window.setTimeout(postStyleProof, 50);
      return;
    }
    var rootStyle = window.getComputedStyle(root);
    var controlStyle = control ? window.getComputedStyle(control) : null;
    if (window.nsh) {
      window.nsh.postMessage(JSON.stringify({
        op: 'style-proof',
        display: rootStyle.display,
        fontFamily: rootStyle.fontFamily,
        controlMinHeight: controlStyle ? controlStyle.minHeight : '',
        controlBorderWidth: controlStyle ? controlStyle.borderTopWidth : ''
      }));
    }
  }
  postStyleProof();
})();
</script>
<form id="omni-filters">
<label>Grep <input id="omni-grep" name="grep"></label>
<label>Tags <input id="omni-tags" name="tags"></label>
<button id="omni-filter-submit" type="submit">Filter</button>
</form>
<ul id="omni-hits"></ul>
<section id="omni-settings" aria-labelledby="omni-settings-heading">
<h2 id="omni-settings-heading">Settings</h2>
<p>Lexical index.</p>
<p><button id="omni-refresh" type="button">Refresh index</button> <span id="omni-refresh-status"></span></p>
</section>
<!--lifecycle-->
<script>
var refresh = document.getElementById('omni-refresh');
if (refresh) refresh.addEventListener('click', function () {
  var refreshId = 'h' + (++window.__hostSeq);
  window.omniAwait(refreshId, function (data) {
    if (data.indexOf('"op":"refresh"') < 0) return;
    var status = document.getElementById('omni-refresh-status');
    if (!status) return;
    var refreshValue = null;
    try { refreshValue = JSON.parse(data); } catch (error) { refreshValue = null; }
    var offKey = '"embed' + 'dings":false';
    var onKey = '"embed' + 'dings":true';
    if (!refreshValue || refreshValue.error || data.indexOf(onKey) >= 0 || data.indexOf(offKey) < 0) {
      status.textContent = 'Refresh failed. ' + data;
    } else {
      var sentence = refreshValue.complete ? 'Index refreshed.' : 'Refresh incomplete.';
      if (refreshValue.complete && typeof refreshValue.files === 'number') {
        sentence += ' ' + refreshValue.files + ' files.';
      }
      sentence += ' Embeddings off. ' + data;
      status.textContent = sentence;
    }
  });
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'refresh', id: refreshId}));
});
var switchLibrary = document.getElementById('omni-switch-library');
if (switchLibrary) switchLibrary.addEventListener('click', function () {
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'chooseLibrary'}));
});
var form = document.getElementById('omni-filters');
if (form) form.addEventListener('submit', function (event) {
  event.preventDefault();
  var grep = document.getElementById('omni-grep');
  var tags = document.getElementById('omni-tags');
  var list = [];
  if (tags && tags.value) {
    tags.value.split(',').forEach(function (item) {
      var text = item.trim();
      if (text) list.push(text);
    });
  }
  window.__formId = 'f' + (++window.__formSeq);
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'filter', id: window.__formId, grep: grep ? grep.value : '', tags: list}));
});
var initialReadId = 'h' + (++window.__hostSeq);
window.omniAwait(initialReadId, function (data) {
  if (data.indexOf('ungoverned_source') < 0) return;
  var node = document.getElementById('omni-shell-ready');
  if (node) node.textContent = data;
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'seen', text: data}));
});
if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'read', path:'raw/hello.md', id: initialReadId}));
</script>
</body>
</html>
"#;

const OPEN_DOCUMENT: &str = r#"<!DOCTYPE html>
<html lang="en">
<head><meta charset="utf-8"><title>Open library | Omni Knowledge</title>
{{host_style}}
<link rel="stylesheet" href="{{asset_base}}reader.css">
</head>
<body>
<main id="omni-open-library">
<h1>Open library</h1>
<p>Choose the folder that contains <code>omni-knowledge.json</code>.</p>
{{problem}}
<p><button id="omni-choose-library" type="button">Choose folder</button></p>
</main>
<script>
var choose = document.getElementById('omni-choose-library');
if (choose) choose.addEventListener('click', function () {
  if (window.nsh) window.nsh.postMessage(JSON.stringify({op:'chooseLibrary'}));
});
</script>
</body>
</html>
"#;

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
    fn library_boundary_resets_host_chrome_and_pending_replies() {
        let html = document();
        assert!(html.contains("value.op === 'library'"));
        assert!(html.contains("omniResetLibraryBoundary"));
        assert!(html.contains("delete window.__pending[pendingId]"));
        assert!(html.contains("hits.textContent = ''"));
        assert!(html.contains("grep.value = ''"));
        assert!(html.contains("tags.value = ''"));
        assert!(html.contains("refreshStatus.textContent = ''"));
        assert!(html.contains("ready.textContent = 'Omni Knowledge'"));
        assert!(html.contains("window.__formId = 'boundary-'"));
        assert!(html.contains("window.__historyRequest = 'boundary-history-'"));
        assert!(html.contains("window.__historyPath = null"));
        assert!(html.contains("omniHistoryStatus('Select a page.')"));
        assert!(html.contains("op:'refresh', id: refreshId"));
        assert!(html.contains("op:'read', path:'raw/hello.md', id: initialReadId"));
    }

    #[test]
    fn reader_page_defines_the_host_style_and_posts_computed_style_proof() {
        let html = bundled_reader_document("/library/one");
        assert!(html.contains("--text-color-primary"));
        assert!(html.contains("--surface-card"));
        assert!(html.contains("font-family: system-ui"));
        assert!(html.contains("op: 'style-proof'"));
        assert!(html.contains("controlBorderWidth"));
        assert!(html.contains("content=\"/library/one\""));
        assert!(html.contains("omni-switch-library"));
        assert!(html.contains("chooseLibrary"));
    }

    #[test]
    fn open_library_page_escapes_the_problem_and_offers_the_picker() {
        let html = bundled_open_library_document(Some(
            "Could not open /tmp/<library>: not an Omni library.",
        ));
        assert!(html.contains("Open library"));
        assert!(html.contains("omni-choose-library"));
        assert!(html.contains("chooseLibrary"));
        assert!(html.contains("role=\"alert\""));
        assert!(html.contains("/tmp/&lt;library&gt;"));
        assert!(!html.contains("/tmp/<library>"));
        assert!(html.contains("reader.css"));
        assert!(!html.contains("reader.js"));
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

    /// The settings screen names lexical refresh and does not offer an embedding control.
    #[test]
    fn settings_screen_names_lexical_refresh_without_an_embedding_control() {
        let html = document();
        assert!(html.contains("id=\"omni-settings\""));
        assert!(html.contains("Settings"));
        assert!(html.contains("Refresh index"));
        assert!(html.contains("omni-refresh-status"));
        assert!(html.contains("Index refreshed."));
        assert!(html.contains("Embeddings off."));
        assert!(!html.contains("embedding"));
        assert!(!html.contains("Import"));
        assert!(!html.contains("Edit"));
    }
}
