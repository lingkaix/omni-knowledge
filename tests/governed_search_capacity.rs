//! Governed Search issue 7 through the public CLI and MCP on a disposable library.
#![cfg(target_os = "linux")]

use std::process::Command;

/// The shared curator journey uses the Linux script(1) PTY to bind and publish real History.
#[test]
fn partial_source_search_keeps_admitted_hits_and_reports_incomplete_misses() {
    let result = Command::new("python3")
        .args([
            "-B",
            "tests/product_acceptance/governed_search_capacity.py",
            env!("CARGO_BIN_EXE_omni"),
        ])
        .status()
        .expect("run the governed Search journey with Python 3");
    assert!(result.success(), "governed Search journey: {result}");
}
