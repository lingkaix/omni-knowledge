//! Browser-message import proof through the public bridge interface.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FIXTURE_ENV: &str = "OMNI_UI_IMPORT_FIXTURE";

/// Run each case in its own process because Core owns one process-wide account and cache binding.
fn isolated(test: &str, exercise: impl FnOnce()) {
    if std::env::var_os(FIXTURE_ENV).is_some() {
        exercise();
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    for name in ["cache", "history", "process-home", "scratch"] {
        std::fs::create_dir(root.join(name)).unwrap();
        std::fs::set_permissions(root.join(name), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let result = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(FIXTURE_ENV, &root)
        .env("HOME", root.join("process-home"))
        .env("XDG_DATA_HOME", root.join("process-home"))
        .env("OMNI_CACHE_DIR", root.join("cache"))
        .env("OMNI_HISTORY_ROOT", root.join("history"))
        .env("TMPDIR", root.join("scratch"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{test} failed ({})
{}
{}",
        result.status,
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

fn fixture(tag: &str) -> (PathBuf, ui_bridge::Library) {
    let root = PathBuf::from(std::env::var_os(FIXTURE_ENV).expect("isolated fixture root"));
    let dir = root.join("library");
    omni_knowledge::KnowledgeBase::init(&dir, "Bridge").unwrap();
    (root, ui_bridge::open(&dir).unwrap())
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
    isolated(
        concat!(
            module_path!(),
            "::",
            stringify!(import_copies_exact_bytes_and_a_collision_preserves_the_original)
        ),
        import_copies_exact_bytes_and_a_collision_preserves_the_original_body,
    );
}

fn import_copies_exact_bytes_and_a_collision_preserves_the_original_body() {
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
}

/// A marker exclusion hides the target from browse and refuses an import there.
#[test]
fn import_and_browse_honor_current_exposure_exclusions() {
    isolated(
        concat!(
            module_path!(),
            "::",
            stringify!(import_and_browse_honor_current_exposure_exclusions)
        ),
        import_and_browse_honor_current_exposure_exclusions_body,
    );
}

fn import_and_browse_honor_current_exposure_exclusions_body() {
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
}

/// A preexisting symlinked staging path is unused and cannot redirect bytes or chmod an outside directory.
#[test]
fn symlinked_staging_path_cannot_redirect_write_or_chmod() {
    isolated(
        concat!(
            module_path!(),
            "::",
            stringify!(symlinked_staging_path_cannot_redirect_write_or_chmod)
        ),
        symlinked_staging_path_cannot_redirect_write_or_chmod_body,
    );
}

fn symlinked_staging_path_cannot_redirect_write_or_chmod_body() {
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
}

/// The packaged reader's unbound open-and-answer path always refuses import.
#[test]
fn reader_shell_open_and_answer_refuses_unbound_import() {
    isolated(
        concat!(
            module_path!(),
            "::",
            stringify!(reader_shell_open_and_answer_refuses_unbound_import)
        ),
        reader_shell_open_and_answer_refuses_unbound_import_body,
    );
}

fn reader_shell_open_and_answer_refuses_unbound_import_body() {
    let (work, library) = fixture("reader");
    let reply = answer(&library, &message("reader.bin", b"reader"));
    assert!(reply.contains(r#""code":"owner_required"#), "{reply}");
    assert!(!Path::new(&work.join("library/raw/reader.bin")).exists());
}
