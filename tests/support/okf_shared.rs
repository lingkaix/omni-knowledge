//! The same authored bytes are inputs to OpenKit's Workspace validator and Omni.
use std::{fs, path::Path};
use uuid::Uuid;

// The native Workspace mapping in the Storage contract fixes the scope of these bytes.
pub const LIBRARY: Uuid = Uuid::from_u128(0x018fd2fb_90e5_7000_8000_000000000321);
pub const WORKSPACE: &str = "ws_d953712d-d6e7-56e6-ac64-f3b17f59f442";
pub const SCHEMA: &str = "schema/scope-schema.yaml";
pub const RULE: &str = "rules/calibration.md";

/// Read an authored fixture relative to the selected bundle, never a live library.
pub fn fixture(name: &str) -> String {
    fs::read_to_string(Path::new("tests/fixtures/okf-shared").join(name)).unwrap()
}
