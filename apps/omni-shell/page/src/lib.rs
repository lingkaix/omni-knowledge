//! Shell pages. The reader asks for library content through the shell bridge.
//!
//! The package selects the reader or editor capability at build time.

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
/// The desktop supplies an empty key and sends each root change in the same document.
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
        .replace("{{problem}}", &problem)
}

/// Insert the escaped root and asset prefix into the common reader page.
fn document_at(asset_base: &str, library: &str) -> String {
    DOCUMENT
        .replace("{{asset_base}}", asset_base)
        .replace("{{library}}", &escape_html(library))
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

const DOCUMENT: &str = r#"<!DOCTYPE html>
<html lang="en">
<head><meta charset="utf-8"><meta name="color-scheme" content="light dark"><title>Omni Knowledge</title>
<meta name="omni-library" content="{{library}}">
<link rel="stylesheet" href="{{asset_base}}reader.css">
</head>
<body><meta name="omni-reader-pin" content="127eff70e5a3c937c77fc5034098febe3491ec48 ce9a5e1f993bfe800326285b634db116f5ae0f826fbc025c8fd2417b3928c89b 4e92b03e97cd314fecc275a963874a9a9e7f0629f98b2ee6636ac81692ce1468">
<div id="knowledge-ui"></div>
<script src="{{asset_base}}reader.js"></script>
<script>
(function () {
  var attempts = 0;
  function postStyleProof() {
    var root = document.querySelector('.knowledge-ui');
    var control = document.querySelector('#omni-query');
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
</body>
</html>
"#;

const OPEN_DOCUMENT: &str = r#"<!DOCTYPE html>
<html lang="en">
<head><meta charset="utf-8"><meta name="color-scheme" content="light dark"><title>Open library | Omni Knowledge</title>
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

    /// The reader host does not grant mutation controls before mounting the bundle.
    #[test]
    fn reader_host_has_no_import_or_edit_controls() {
        let html = document();
        assert!(!html.contains("Import"));
        assert!(!html.contains("Edit"));
    }

    /// The reader mounts the pinned application without model or lifecycle controls.
    #[test]
    fn reader_mounts_the_pinned_bundle() {
        let html = document();
        assert!(html.contains("knowledge-ui"));
        assert!(html.contains("reader.js"));
        assert!(html.contains("127eff70e5a3c937c77fc5034098febe3491ec48"));
        assert!(!html.contains("embedding"));
        assert!(!html.contains("omni-lifecycle"));
    }

    /// The packaged shell identifies the selected library and requests rendered style proof.
    #[test]
    fn selected_library_page_requests_computed_style_proof() {
        let html = bundled_reader_document("/library/one");
        assert!(html.contains("op: 'style-proof'"));
        assert!(html.contains("controlBorderWidth"));
        assert!(html.contains("content=\"/library/one\""));
        // The mounted switch and its chooser request are exercised by drive_library_switch.
    }

    /// A failed selection renders as text and still offers the native picker.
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

    /// Correlate replies only when the reader supplied a request ID.
    #[test]
    fn reply_preserves_the_optional_request_id() {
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
