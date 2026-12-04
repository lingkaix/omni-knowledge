//! One NSH window. The WebView loads a placeholder page.
//!
//! `nsh.json` `"root"` names [`Shell`]. Edit, import, and the knowledge bridge stay out of this crate.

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
                if let Some(reply) = omni_shell_page::reply(data) {
                    web.post_message(reply);
                }
            }),
    )
}
