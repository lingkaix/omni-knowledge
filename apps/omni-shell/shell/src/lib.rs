//! One NSH window. The WebView loads the shell page and answers scoped reads.
//!
//! `nsh.json` `"root"` names [`Shell`]. Import and Edit stay out of this crate.
//! `OMNI_LIBRARY` selects the one root. `OMNI_BRIDGE_DISCONNECT` posts nothing.
//! `OMNI_BRIDGE_PROOF` receives the page echo, then the process exits.

use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;

/// Components packaged with the shell.
#[native_module("omni-shell/native")]
fn native(registry: &mut Registry) {
    registry.register::<Shell>();
}

/// The desktop root. It declares one window, which is what NSH 0.8 shows.
#[component]
pub fn Shell() -> impl IntoElement {
    app_window().id("main").content(|| window_content())
}

fn window_content() -> impl IntoElement {
    let web = element_ref();
    view().flex_1().child(
        web_view_html(omni_shell_page::document(), None)
            .element_ref(&web)
            .flex_1()
            .on_message(move |data: &str| {
                if std::env::var_os("OMNI_BRIDGE_DISCONNECT").is_some() {
                    return;
                }
                if let Some(reply) = settings_reply(data)
                    .or_else(|| filter_reply(data))
                    .or_else(|| bridge_reply(data))
                {
                    web.post_message(reply);
                } else if let Some(reply) = omni_shell_page::reply(data) {
                    web.post_message(reply);
                }
                if let Ok(path) = std::env::var("OMNI_BRIDGE_PROOF")
                    && data.contains("\"op\":\"seen\"")
                    && data.contains("ungoverned_source")
                {
                    let _ = std::fs::write(path, data);
                    std::process::exit(0);
                }
            }),
    )
}

fn settings_reply(data: &str) -> Option<String> {
    let root = std::env::var_os("OMNI_LIBRARY")?;
    let library = ui_bridge::open(std::path::Path::new(&root)).ok()?;
    ui_settings::answer(&library, data)
}

fn filter_reply(data: &str) -> Option<String> {
    let root = std::env::var_os("OMNI_LIBRARY")?;
    let library = ui_bridge::open(std::path::Path::new(&root)).ok()?;
    ui_filters::answer(&library, data)
}

fn bridge_reply(data: &str) -> Option<String> {
    let root = std::env::var_os("OMNI_LIBRARY")?;
    let library = ui_bridge::open(std::path::Path::new(&root)).ok()?;
    ui_bridge::answer(&library, data)
}
