//! Browser-message import proof through the public bridge interface.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

fn fixture(tag: &str) -> (PathBuf, ui_bridge::Library) {
    let work = std::env::temp_dir().join(format!("ui-bridge-import-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    let cache = work.join("cache");
    let dir = work.join("library");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::set_permissions(&cache, std::fs::Permissions::from_mode(0o700)).unwrap();
    unsafe {
        std::env::set_var("OMNI_CACHE_DIR", &cache);
    }
    omni_knowledge::KnowledgeBase::init(&dir, "Bridge").unwrap();
    (work, ui_bridge::open(&dir).unwrap())
}

fn message(name: &str, bytes: &[u8]) -> String {
    serde_json::json!({"op":"import","name":name,"bytes_hex":hex::encode(bytes)}).to_string()
}

fn answer(library: &ui_bridge::Library, message: &str) -> String {
    ui_bridge::answer(library, message).unwrap()
}

/// Exact bytes reach `raw/`; refusal cases never write, and exclusions apply to import and browse.
#[test]
fn import_copies_exact_bytes_and_a_collision_preserves_the_original() {
    let (work, mut library) = fixture("owner");
    let dir = work.join("library");
    let first = [0_u8, 159, 65, 10, 255];
    let first_message = message("alpha-import.bin", &first);
    let unbound = answer(&library, &first_message);
    assert!(unbound.contains(r#""code":"owner_required"#), "{unbound}");
    assert!(!dir.join("raw/alpha-import.bin").exists());
    ui_bridge::bind_import(&mut library, &first_message).unwrap();
    let reply = answer(&library, &first_message);
    let value: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(
        value.get("path").and_then(|item| item.as_str()),
        Some("raw/alpha-import.bin"),
        "{reply}"
    );
    assert_eq!(
        std::fs::read(dir.join("raw/alpha-import.bin")).unwrap(),
        first
    );

    let collision_message = message("alpha-import.bin", b"replacement must not win");
    ui_bridge::bind_import(&mut library, &collision_message).unwrap();
    let collision = answer(&library, &collision_message);
    assert!(collision.contains(r#""code":"exists"#), "{collision}");
    assert_eq!(
        std::fs::read(dir.join("raw/alpha-import.bin")).unwrap(),
        first
    );

    for (index, name) in [
        ".omni",
        ".git",
        "omni-knowledge.json",
        "bad\nname",
        "bad\\name",
    ]
    .iter()
    .enumerate()
    {
        let refused = message(name, b"refused");
        assert!(
            ui_bridge::bind_import(&mut library, &refused).is_err(),
            "{name}"
        );
        let reply = answer(&library, &refused);
        assert!(reply.contains(r#""code":"#), "{reply}");
        assert!(!dir.join("raw").join(name).exists(), "{name}");
        assert!(!dir.join("raw").join(index.to_string()).exists());
    }
    let traversal = message("../escape.bin", &[0]);
    assert!(ui_bridge::bind_import(&mut library, &traversal).is_err());
    assert!(!dir.join("escape.bin").exists());
    let _ = std::fs::remove_dir_all(&work);
}

/// A marker exclusion hides the target from browse and refuses an import there.
#[test]
fn import_and_browse_honor_current_exposure_exclusions() {
    let (work, mut library) = fixture("excluded");
    let dir = work.join("library");
    std::fs::write(dir.join("raw/secret.bin"), b"old").unwrap();
    let marker = dir.join("omni-knowledge.json");
    let mut config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&marker).unwrap()).unwrap();
    config["exposure"]["excluded_paths"] = serde_json::json!(["raw/secret.bin"]);
    std::fs::write(
        &marker,
        serde_json::to_string_pretty(&config).unwrap() + "\n",
    )
    .unwrap();
    let request = message("secret.bin", b"new");
    ui_bridge::bind_import(&mut library, &request).unwrap();
    let reply = answer(&library, &request);
    assert!(reply.contains(r#""code":"not_found"#), "{reply}");
    assert_eq!(std::fs::read(dir.join("raw/secret.bin")).unwrap(), b"old");
    let browse = answer(
        &library,
        &serde_json::json!({"op":"browse","path":"raw","limit":100}).to_string(),
    );
    assert!(!browse.contains("secret.bin"), "{browse}");
    let _ = std::fs::remove_dir_all(&work);
}

/// A preexisting symlinked staging path is unused and cannot redirect bytes or chmod an outside directory.
#[test]
fn symlinked_staging_path_cannot_redirect_write_or_chmod() {
    let (work, mut library) = fixture("symlink");
    let dir = work.join("library");
    let outside = work.join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir(dir.join("journal")).unwrap();
    std::fs::set_permissions(dir.join("journal"), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("journal/import-staging")).unwrap();
    let bytes = b"private staging bytes";
    let request = message("staged.bin", bytes);
    ui_bridge::bind_import(&mut library, &request).unwrap();
    let reply = answer(&library, &request);
    assert!(reply.contains("raw/staged.bin"), "{reply}");
    assert_eq!(std::fs::read(dir.join("raw/staged.bin")).unwrap(), bytes);
    assert!(!outside.join("staged.bin").exists());
    assert_eq!(
        std::fs::metadata(&outside).unwrap().permissions().mode() & 0o777,
        0o755
    );
    let _ = std::fs::remove_dir_all(&work);
}

/// The packaged reader's unbound open-and-answer path always refuses import.
#[test]
fn reader_shell_open_and_answer_refuses_unbound_import() {
    let (work, library) = fixture("reader");
    let reply = answer(&library, &message("reader.bin", b"reader"));
    assert!(reply.contains(r#""code":"owner_required"#), "{reply}");
    assert!(!Path::new(&work.join("library/raw/reader.bin")).exists());
    let _ = std::fs::remove_dir_all(&work);
}
