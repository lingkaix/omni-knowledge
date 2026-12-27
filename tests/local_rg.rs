//! The real CLI preserves ripgrep output while selecting local library originals.

use omni_knowledge::KnowledgeBase;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::process::{Command, Output};

/// Run the CLI outside fixture libraries to exercise explicit root and path selection.
fn omni(cwd: &Path, root: Option<&Path>, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_omni"));
    child.current_dir(cwd).env_remove("RIPGREP_CONFIG_PATH");
    if let Some(root) = root {
        child.arg("--root").arg(root);
    }
    child.arg("rg").args(args).output().unwrap()
}

/// Filter stale, superseded and malformed pages before printing exact native output.
#[test]
fn rg_preserves_native_rows_and_counts_hidden_matches() {
    let temp = tempfile::tempdir().unwrap();
    let root = KnowledgeBase::init(&temp.path().join("library"), "Synthetic rg")
        .unwrap()
        .root;
    for (path, text) in [
        ("pages/active.md", "# Current\nneedle\n"),
        (
            "pages/old [1].md",
            "---\nstatus: superseded\n---\nneedle needle\n",
        ),
        ("pages/stale.md", "---\nfreshness: stale\n---\nneedle\n"),
        ("pages/malformed.md", "---\ntitle: [\n---\nneedle\n"),
        ("raw/source.md", "---\nstatus: superseded\n---\nneedle\n"),
    ] {
        fs::write(root.join(path), text).unwrap();
    }
    fs::write(root.join(".ignore"), "!/pages/stale.md\n").unwrap();
    let args = ["-nH", "-g", "*.md", "--sort", "path", "needle"];
    let result = omni(temp.path(), Some(&root), &args);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        format!(
            "{}:2:needle\n{}:4:needle\n",
            root.join("pages/active.md").display(),
            root.join("raw/source.md").display()
        )
    );
    assert_eq!(
        result.stderr,
        b"4 matches in non-current pages hidden; add --no-ignore to include them\n"
    );
    let result = omni(temp.path(), Some(&root), &["-nH", "--sort=path", "needle"]);
    assert!(result.status.success(), "{result:?}");
    assert!(
        !String::from_utf8(result.stdout)
            .unwrap()
            .contains("stale.md")
    );
    for flag in ["-u", "--no-ignore"] {
        let mut unrestricted = vec![flag];
        unrestricted.extend(args);
        let result = omni(temp.path(), Some(&root), &unrestricted);
        assert!(result.status.success(), "{result:?}");
        assert!(result.stderr.is_empty());
        assert_eq!(String::from_utf8(result.stdout).unwrap().lines().count(), 5);
    }

    let excluded = root.join("pages/old [1].md");
    let result = omni(
        temp.path(),
        Some(&root),
        &["needle", excluded.to_str().unwrap()],
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
    assert_eq!(
        result.stderr,
        b"2 matches in non-current pages hidden; add --no-ignore to include them\n"
    );
}

/// Keep each selected library's original openable paths, including in ripgrep JSON.
#[test]
fn rg_accepts_multiple_library_roots_and_native_json() {
    let temp = tempfile::tempdir().unwrap();
    let first = KnowledgeBase::init(&temp.path().join("first"), "First")
        .unwrap()
        .root;
    let second = KnowledgeBase::init(&first.join("second"), "Second")
        .unwrap()
        .root;
    let paths = [first.join("raw/open.md"), second.join("raw/open.md")];
    for path in &paths {
        fs::write(path, "needle\n").unwrap();
    }
    let result = omni(temp.path(), Some(&first), &["-nH", "needle"]);
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        String::from_utf8(result.stdout).unwrap(),
        format!("{}:1:needle\n", paths[0].display())
    );
    let result = omni(
        temp.path(),
        None,
        &[
            "--json",
            "-e",
            "needle",
            first.to_str().unwrap(),
            second.to_str().unwrap(),
        ],
    );
    assert!(result.status.success(), "{result:?}");
    let mut matches: Vec<_> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|line| line["type"] == "match")
        .map(|line| line["data"]["path"]["text"].as_str().unwrap().to_owned())
        .collect();
    matches.sort();
    assert_eq!(matches, paths.map(|path| path.to_str().unwrap().to_owned()));
    for path in matches {
        assert_eq!(fs::read_to_string(path).unwrap(), "needle\n");
    }
}

/// Refuse command-executing flags, paths outside the view and symlink escapes.
#[test]
fn rg_refuses_unsafe_flags_and_paths() {
    let temp = tempfile::tempdir().unwrap();
    let root = KnowledgeBase::init(&temp.path().join("library"), "Scope")
        .unwrap()
        .root;
    let external = temp.path().join("outside.md");
    fs::write(&external, "needle\n").unwrap();
    let alias = root.join("raw/alias.md");
    symlink(&external, &alias).unwrap();
    let recovery = root.join("journal/recovery");
    fs::create_dir_all(&recovery).unwrap();
    let recovered = recovery.join("page.md");
    fs::write(&recovered, "needle\n").unwrap();
    for (args, expected) in [
        (
            vec!["--pre=unused", "needle"],
            "unsupported or unsafe ripgrep option --pre",
        ),
        (
            vec!["-L", "needle"],
            "unsupported or unsafe ripgrep option -L",
        ),
        (
            vec!["needle", external.to_str().unwrap()],
            "path outside the library view",
        ),
        (
            vec!["needle", alias.to_str().unwrap()],
            "requires a regular file or directory",
        ),
        (
            vec!["needle", recovered.to_str().unwrap()],
            "path outside the library view",
        ),
    ] {
        let result = omni(temp.path(), Some(&root), &args);
        assert_eq!(result.status.code(), Some(2), "{result:?}");
        assert!(result.stdout.is_empty());
        assert!(String::from_utf8(result.stderr).unwrap().contains(expected));
    }
    let result = omni(temp.path(), Some(&root), &["-uuu", "needle"]);
    assert_eq!(result.status.code(), Some(1));
    assert!(result.stdout.is_empty());
}

/// Filter deprecated and stale OKF 0.3 pages according to the library's `convention_version: "0.3"`.
#[test]
fn rg_filters_okf_03_non_current_pages() {
    let fixture_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/okf-shared");
    let temp = tempfile::tempdir().unwrap();
    let root = KnowledgeBase::init(&temp.path().join("library"), "OKF 0.3 rg")
        .unwrap()
        .root;
    let marker_path = root.join("omni-knowledge.json");
    let mut marker: serde_json::Value =
        serde_json::from_slice(&fs::read(&marker_path).unwrap()).unwrap();
    marker["library_id"] = serde_json::json!("018fd2fb-90e5-7000-8000-000000000321");
    marker["convention_version"] = serde_json::json!("0.3");
    fs::write(&marker_path, serde_json::to_vec(&marker).unwrap()).unwrap();

    fs::create_dir_all(root.join("schema")).unwrap();
    fs::create_dir_all(root.join("pages/rules")).unwrap();
    fs::write(
        root.join("schema/scope-schema.yaml"),
        fs::read_to_string(fixture_root.join("schema/scope-schema.yaml")).unwrap(),
    )
    .unwrap();
    for (rel, body_extra) in [
        ("pages/index.md", ""),
        ("pages/log.md", ""),
        ("pages/basis.md", "\nneedle-v2\n"),
        ("pages/rules/calibration.md", "\nneedle-v2\n"),
        ("pages/retired.md", "\nneedle-v2\n"),
        ("pages/stale.md", "\nneedle-v2\n"),
    ] {
        let mut text = fs::read_to_string(fixture_root.join(rel)).unwrap();
        text.push_str(body_extra);
        fs::write(root.join(rel), text).unwrap();
    }

    let result = omni(
        temp.path(),
        Some(&root),
        &["-nH", "--sort=path", "needle-v2"],
    );
    assert!(result.status.success(), "{result:?}");
    let stdout = String::from_utf8(result.stdout).unwrap();
    assert!(stdout.contains("basis.md"), "{stdout}");
    assert!(stdout.contains("rules/calibration.md"), "{stdout}");
    assert!(!stdout.contains("retired.md"), "{stdout}");
    assert!(!stdout.contains("stale.md"), "{stdout}");
    assert_eq!(
        String::from_utf8(result.stderr).unwrap(),
        "2 matches in non-current pages hidden; add --no-ignore to include them\n"
    );

    let all = omni(
        temp.path(),
        Some(&root),
        &["--no-ignore", "-nH", "--sort=path", "needle-v2"],
    );
    assert!(all.status.success(), "{all:?}");
    assert!(all.stderr.is_empty());
    assert_eq!(String::from_utf8(all.stdout).unwrap().lines().count(), 4);
}
