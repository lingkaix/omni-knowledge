//! Browser-message import proof through the public bridge interface.

use std::os::unix::fs::PermissionsExt;

/// Exact bytes reach `raw/`; a same-name import is refused without replacing them.
#[test]
fn import_copies_exact_bytes_and_a_collision_preserves_the_original() {
    let work = std::env::temp_dir().join(format!("ui-bridge-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let cache = work.join("cache");
    let dir = work.join("library");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe {
        std::env::set_var("OMNI_CACHE_DIR", &cache);
    }
    omni_knowledge::KnowledgeBase::init(&dir, "Bridge").unwrap();
    let library = ui_bridge::open(&dir).unwrap();
    let first = [0_u8, 159, 65, 10, 255];
    let reply = ui_bridge::answer(
        &library,
        &serde_json::json!({
            "op":"import",
            "name":"alpha-import.bin",
            "bytes_hex":hex::encode(first),
        })
        .to_string(),
    )
    .unwrap();
    let value: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(
        value.get("op").and_then(|item| item.as_str()),
        Some("import"),
        "{reply}"
    );
    assert_eq!(
        value.get("path").and_then(|item| item.as_str()),
        Some("raw/alpha-import.bin"),
        "{reply}"
    );
    assert_eq!(
        std::fs::read(dir.join("raw/alpha-import.bin")).unwrap(),
        first,
        "the imported original is byte-identical"
    );

    let collision = ui_bridge::answer(
        &library,
        &serde_json::json!({
            "op":"import",
            "name":"alpha-import.bin",
            "bytes_hex":hex::encode(b"replacement must not win"),
        })
        .to_string(),
    )
    .unwrap();
    assert!(collision.contains(r#""code":"exists"#), "{collision}");
    assert_eq!(
        std::fs::read(dir.join("raw/alpha-import.bin")).unwrap(),
        first,
        "the collision left the first original untouched"
    );
    let traversal = ui_bridge::answer(
        &library,
        &serde_json::json!({
            "op":"import",
            "name":"../escape.bin",
            "bytes_hex":"00",
        })
        .to_string(),
    )
    .unwrap();
    assert!(traversal.contains(r#""code":"invalid"#), "{traversal}");
    assert!(!dir.join("escape.bin").exists());
    let _ = std::fs::remove_dir_all(&work);
}
