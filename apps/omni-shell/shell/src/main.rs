//! `cargo run` for this crate. `nsh package` builds its own runner and mounts [`omni_shell::Shell`].

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(all(target_os = "linux", feature = "webview"))]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;

#[cfg(any(all(target_os = "linux", feature = "webview"), target_os = "macos"))]
fn main() -> impl std::process::Termination {
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<omni_shell::Shell>()),
        platform::AppOptions {
            title: "Omni Knowledge".to_owned(),
            #[cfg(target_os = "linux")]
            app_id: "dev.omniknowledge.shell".to_owned(),
            size: (1100, 720),
            ..Default::default()
        },
    )
}

#[cfg(not(any(all(target_os = "linux", feature = "webview"), target_os = "macos")))]
fn main() {
    eprintln!("omni-shell runs on Linux with --features webview, and on macOS");
    std::process::exit(1);
}
