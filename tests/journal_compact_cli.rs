//! End-to-end CLI tests for delta journal growth, `omni journal-compact`, 64 MiB cap refusal in
//! `omni add`/`omni index`, and `a868203` rollback source-ID preservation.
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

fn omni_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_omni"))
}

fn parser_worker_bin() -> PathBuf {
    if let Some(path) = std::env::var_os("KNOWLEDGE_PROCESSING_PARSER_WORKER") {
        return PathBuf::from(path);
    }
    let bin = omni_bin();
    let direct = bin.parent().unwrap().join("parser-worker");
    if direct.is_file() {
        return direct;
    }
    // Cargo target/<profile>/parser-worker fallback for nested test binary dirs.
    let mut dir = bin.parent();
    while let Some(cur) = dir {
        let candidate = cur.join("parser-worker");
        if candidate.is_file() {
            return candidate;
        }
        dir = cur.parent();
    }
    direct
}

fn run_omni(bin: &Path, env_root: &Path, root: &Path, args: &[&str]) -> std::process::Output {
    let home = env_root.join("home");
    let xdg_cache = env_root.join("os-cache");
    let tmpdir = env_root.join("temporary");
    let omni_cache = env_root.join("native-cache");
    for dir in [&home, &xdg_cache, &tmpdir, &omni_cache] {
        fs::create_dir_all(dir).unwrap();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&omni_cache, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut cmd = Command::new(bin);
    cmd.env("HOME", &home)
        .env("XDG_CACHE_HOME", &xdg_cache)
        .env("TMPDIR", &tmpdir)
        .env("OMNI_CACHE_DIR", &omni_cache)
        .arg("--root")
        .arg(root)
        .arg("--json")
        .args(args);
    let worker = parser_worker_bin();
    if worker.is_file() {
        cmd.env("KNOWLEDGE_PROCESSING_PARSER_WORKER", worker);
    }
    cmd.output().expect("run omni")
}

fn run_ok(bin: &Path, env_root: &Path, root: &Path, args: &[&str]) -> serde_json::Value {
    let out = run_omni(bin, env_root, root, args);
    assert!(
        out.status.success(),
        "omni {:?} failed:\nstdout: {}\nstderr: {}",
        args,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("json stdout")
}

fn folded_live_source_ids(journal_path: &Path) -> BTreeMap<String, String> {
    let text = fs::read_to_string(journal_path).unwrap();
    let mut by_source: BTreeMap<String, (String, bool)> = BTreeMap::new();
    let mut by_path: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let rec: serde_json::Value = serde_json::from_str(line).unwrap();
        let Some(obs) = rec.get("observation").filter(|v| !v.is_null()) else {
            continue;
        };
        let sid = obs["source_id"].as_str().unwrap().to_owned();
        let path = obs["stat"]["path"].as_str().unwrap().to_owned();
        let deleted = obs["change"].as_str() == Some("deleted");
        if let Some((old_path, _)) = by_source.get(&sid)
            && old_path != &path
            && by_path.get(old_path).map(String::as_str) == Some(sid.as_str())
        {
            by_path.remove(old_path);
        }
        if deleted {
            let live_other = by_path
                .get(&path)
                .is_some_and(|o| o != &sid && by_source.get(o).is_some_and(|(_, d)| !d));
            if !live_other {
                if let Some(prev) = by_path.insert(path.clone(), sid.clone())
                    && prev != sid
                {
                    by_source.remove(&prev);
                }
                by_source.insert(sid, (path, true));
            }
        } else {
            if let Some(prev) = by_path.insert(path.clone(), sid.clone())
                && prev != sid
            {
                by_source.remove(&prev);
            }
            by_source.insert(sid, (path, false));
        }
    }
    by_source
        .into_iter()
        .filter_map(|(sid, (path, deleted))| (!deleted).then_some((path, sid)))
        .collect()
}

#[test]
fn cli_index_add_compact_undo_and_64_mib_refusal() {
    let tmp = tempfile::tempdir().unwrap();
    let env_root = tmp.path();
    let root = tmp.path().join("lib");
    let bin = omni_bin();

    run_ok(&bin, env_root, &root, &["init", "--name", "Journal Test"]);
    fs::write(root.join("pages/alpha.md"), "# Alpha\nalpha-token-111\n").unwrap();
    fs::write(root.join("pages/beta.md"), "# Beta\nbeta-token-222\n").unwrap();

    run_ok(&bin, env_root, &root, &["index"]);
    let journal = root.join("journal/native.jsonl");
    let bytes_after_first = fs::metadata(&journal).unwrap().len();

    // Second unchanged `omni index` appends 0 bytes to native.jsonl.
    run_ok(&bin, env_root, &root, &["index"]);
    assert_eq!(fs::metadata(&journal).unwrap().len(), bytes_after_first);

    // `omni add` uses stat_first + single-file verify and creates a verified source pointer.
    let ext = tmp.path().join("external.md");
    fs::write(&ext, "# External\nimported-token-333\n").unwrap();
    run_ok(
        &bin,
        env_root,
        &root,
        &["add", ext.to_str().unwrap(), "--tag", "imported"],
    );
    let ids_after_add = folded_live_source_ids(&journal);
    let imported_sid = ids_after_add
        .get("raw/external.md")
        .expect("imported source_id");
    assert!(root.join(format!("sources/{imported_sid}.md")).is_file());

    // Edit alpha, rename beta -> gamma, reindex, and verify folded NativeInventory search & list.
    fs::write(root.join("pages/alpha.md"), "# Alpha\nalpha-updated-444\n").unwrap();
    fs::rename(root.join("pages/beta.md"), root.join("pages/gamma.md")).unwrap();
    run_ok(&bin, env_root, &root, &["index"]);

    let search = run_ok(
        &bin,
        env_root,
        &root,
        &["search", "alpha-updated-444", "--include-sources"],
    );
    let search_str = search.to_string();
    assert!(search_str.contains("pages/alpha.md"), "{search_str}");
    let search_gamma = run_ok(
        &bin,
        env_root,
        &root,
        &["search", "beta-token-222", "--include-sources"],
    );
    let gamma_str = search_gamma.to_string();
    assert!(gamma_str.contains("pages/gamma.md"), "{gamma_str}");
    assert!(!gamma_str.contains("pages/beta.md"), "{gamma_str}");

    // Preview, apply, verify search, then undo.
    let before_compact_bytes = fs::read(&journal).unwrap();
    let preview = run_ok(&bin, env_root, &root, &["journal-compact"]);
    assert_eq!(preview["applied"], false);
    assert_eq!(
        preview["bytes_before"].as_u64().unwrap(),
        before_compact_bytes.len() as u64
    );
    assert_eq!(fs::read(&journal).unwrap(), before_compact_bytes);

    let applied = run_ok(&bin, env_root, &root, &["journal-compact", "--apply"]);
    assert_eq!(applied["applied"], true);
    let backup_rel = applied["backup_name"].as_str().unwrap();
    assert!(root.join(backup_rel).is_file());
    assert_eq!(
        fs::read(root.join(backup_rel)).unwrap(),
        before_compact_bytes
    );

    // Search and index work cleanly after compaction with all source IDs preserved.
    let ids_before = folded_live_source_ids(&root.join(backup_rel));
    let ids_after = folded_live_source_ids(&journal);
    assert_eq!(ids_after, ids_before);
    run_ok(&bin, env_root, &root, &["index"]);
    let search_after = run_ok(
        &bin,
        env_root,
        &root,
        &["search", "imported-token-333", "--include-sources"],
    );
    assert!(search_after.to_string().contains("raw/external.md"));

    // Undo restores exact pre-compaction bytes.
    let undo = run_ok(&bin, env_root, &root, &["journal-compact", "--undo"]);
    assert_eq!(undo["restored_from"].as_str().unwrap(), backup_rel);
    assert_eq!(fs::read(&journal).unwrap(), before_compact_bytes);
    assert!(!root.join(backup_rel).exists());

    // Grow native.jsonl above 64 MiB and confirm BOTH `omni add` and `omni index` refuse with
    // exact byte size, 64 MiB limit, and compaction instructions (`omni add` does not copy to raw/).
    let existing_lines: Vec<String> = fs::read_to_string(&journal)
        .unwrap()
        .lines()
        .map(str::to_owned)
        .collect();
    let last_obs_str = existing_lines
        .iter()
        .rev()
        .find(|l| l.contains("\"outcome\":\"observed\""))
        .unwrap();
    let last_cp_str = existing_lines
        .iter()
        .rev()
        .find(|l| l.contains("\"outcome\":\"reconcile_complete\""))
        .unwrap();
    let mut obs_val: serde_json::Value = serde_json::from_str(last_obs_str).unwrap();
    let mut cp_val: serde_json::Value = serde_json::from_str(last_cp_str).unwrap();
    let mut seq = existing_lines.len() as u64;
    let mut written = fs::metadata(&journal).unwrap().len();
    let mut f = fs::OpenOptions::new().append(true).open(&journal).unwrap();
    let mut chunk = Vec::with_capacity(256 * 1024);
    while written <= knowledge_storage::MAX_JOURNAL_REPLAY_BYTES + 512 * 1024 {
        seq += 1;
        obs_val["sequence"] = serde_json::Value::String(seq.to_string());
        let l1 = serde_json::to_vec(&obs_val).unwrap();
        chunk.extend_from_slice(&l1);
        chunk.push(b'\n');
        written += (l1.len() + 1) as u64;
        seq += 1;
        cp_val["sequence"] = serde_json::Value::String(seq.to_string());
        let l2 = serde_json::to_vec(&cp_val).unwrap();
        chunk.extend_from_slice(&l2);
        chunk.push(b'\n');
        written += (l2.len() + 1) as u64;
        if chunk.len() >= 256 * 1024 {
            f.write_all(&chunk).unwrap();
            chunk.clear();
        }
    }
    if !chunk.is_empty() {
        f.write_all(&chunk).unwrap();
    }
    f.sync_all().unwrap();
    drop(f);
    let big_bytes = fs::metadata(&journal).unwrap().len();
    let total_jsonl_bytes: u64 = fs::read_dir(root.join("journal"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.ends_with(".jsonl"))
        })
        .map(|e| e.metadata().unwrap().len())
        .sum();

    let blocked_src = tmp.path().join("blocked.md");
    fs::write(&blocked_src, "should not be copied\n").unwrap();
    let add_out = run_omni(
        &bin,
        env_root,
        &root,
        &["add", blocked_src.to_str().unwrap()],
    );
    assert!(!add_out.status.success());
    let add_err = String::from_utf8_lossy(&add_out.stderr);
    assert!(
        add_err.contains(&total_jsonl_bytes.to_string()),
        "{add_err}"
    );
    assert!(add_err.contains("64 MiB"), "{add_err}");
    assert!(add_err.contains("omni journal-compact"), "{add_err}");
    assert!(
        add_err.contains("omni journal-compact --apply"),
        "{add_err}"
    );
    assert!(
        !root.join("raw/blocked.md").exists(),
        "refused `omni add` must not copy into raw/"
    );

    let index_out = run_omni(&bin, env_root, &root, &["index"]);
    assert!(!index_out.status.success());
    let index_err = String::from_utf8_lossy(&index_out.stderr);
    assert!(
        index_err.contains(&total_jsonl_bytes.to_string()),
        "{index_err}"
    );
    assert!(index_err.contains("64 MiB"), "{index_err}");
    assert!(index_err.contains("omni journal-compact"), "{index_err}");
    assert!(
        index_err.contains("omni journal-compact --apply"),
        "{index_err}"
    );

    // Compacting the >64 MiB journal unblocks both `omni index` and `omni add`.
    let big_compact = run_ok(&bin, env_root, &root, &["journal-compact", "--apply"]);
    assert_eq!(big_compact["bytes_before"].as_u64().unwrap(), big_bytes);
    assert!(
        big_compact["bytes_after"].as_u64().unwrap() < 64 * 1024,
        "{big_compact}"
    );
    run_ok(&bin, env_root, &root, &["index"]);
    run_ok(
        &bin,
        env_root,
        &root,
        &["add", blocked_src.to_str().unwrap()],
    );
    assert!(root.join("raw/blocked.md").is_file());
}

/// Verifies `a868203` rollback compatibility:
/// 1) Right after `omni journal-compact --apply`, all live rows share `scan = S_compact` and
///    decimal `volume_id` on the same mount.
/// 2) After a delta run writing only `k` changed rows under `S_delta`, when `OMNI_PARENT_A868203_BIN`
///    is provided, the compiled `a868203` binary runs `list`/`search` right after compaction and
///    runs `index` after the delta run, preserving 100% of `source_id`s across all files.
#[test]
fn rollback_to_parent_a868203_after_compaction_delta_run_and_parent_index_preserves_all_source_ids()
{
    let tmp = tempfile::tempdir().unwrap();
    let env_root = tmp.path();
    let root = tmp.path().join("rollback-lib");
    let new_bin = omni_bin();

    run_ok(
        &new_bin,
        env_root,
        &root,
        &["init", "--name", "Rollback Check"],
    );
    fs::write(root.join("pages/one.md"), "# One\nrollback-one-token\n").unwrap();
    fs::write(root.join("pages/two.md"), "# Two\nrollback-two-token\n").unwrap();
    fs::write(
        root.join("pages/three.md"),
        "# Three\nrollback-three-token\n",
    )
    .unwrap();
    run_ok(&new_bin, env_root, &root, &["index"]);

    // Edit one.md so there is superseded history to compact.
    fs::write(root.join("pages/one.md"), "# One\nrollback-one-v2\n").unwrap();
    run_ok(&new_bin, env_root, &root, &["index"]);

    let journal = root.join("journal/native.jsonl");
    let ids_before = folded_live_source_ids(&journal);
    assert!(ids_before.contains_key("pages/one.md"));
    assert!(ids_before.contains_key("pages/two.md"));
    assert!(ids_before.contains_key("pages/three.md"));

    // Step 1: Compact with new binary -> verify single compact scan and decimal volume_id.
    run_ok(&new_bin, env_root, &root, &["journal-compact", "--apply"]);
    let ids_post_compact = folded_live_source_ids(&journal);
    assert_eq!(ids_post_compact, ids_before);

    let text = fs::read_to_string(&journal).unwrap();
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let cp_scan = lines
        .iter()
        .filter_map(|v| {
            v.get("checkpoint")
                .and_then(|c| c.get("scan"))
                .and_then(|s| s.as_str())
        })
        .next_back()
        .expect("checkpoint scan");
    for v in &lines {
        if let Some(obs) = v.get("observation").filter(|o| !o.is_null()) {
            assert_eq!(obs["scan"].as_str(), Some(cp_scan));
            if let Some(vol) = obs["stat"]["file_id"]["volume_id"].as_str() {
                assert!(
                    vol.bytes().all(|b| b.is_ascii_digit()),
                    "decimal volume_id: {vol}"
                );
            }
        }
    }

    let parent_bin = std::env::var_os("OMNI_PARENT_A868203_BIN").map(PathBuf::from);
    if let Some(ref parent) = parent_bin {
        assert!(parent.is_file(), "OMNI_PARENT_A868203_BIN missing");
        // Right after compaction, parent a868203 lists and searches all files cleanly.
        run_ok(parent, env_root, &root, &["index"]);
        let listed = run_ok(parent, env_root, &root, &["list"]);
        let list_str = listed.to_string();
        assert!(list_str.contains("pages/one.md"), "{list_str}");
        assert!(list_str.contains("pages/two.md"), "{list_str}");
        assert!(list_str.contains("pages/three.md"), "{list_str}");
        let searched = run_ok(
            parent,
            env_root,
            &root,
            &["search", "rollback-two-token", "--include-sources"],
        );
        assert!(searched.to_string().contains("pages/two.md"), "{searched}");
        assert_eq!(folded_live_source_ids(&journal), ids_before);
    }

    // Step 2: Delta run with new binary editing only pages/two.md (k = 1).
    fs::write(root.join("pages/two.md"), "# Two\nrollback-two-v2\n").unwrap();
    run_ok(&new_bin, env_root, &root, &["index"]);
    assert_eq!(folded_live_source_ids(&journal), ids_before);

    // Step 3: Roll back to parent a868203 and run parent `omni index` -> 100% source_ids preserved.
    if let Some(ref parent) = parent_bin {
        run_ok(parent, env_root, &root, &["index"]);
        assert_eq!(folded_live_source_ids(&journal), ids_before);
        let listed = run_ok(parent, env_root, &root, &["list"]);
        let list_str = listed.to_string();
        assert!(list_str.contains("pages/one.md"), "{list_str}");
        assert!(list_str.contains("pages/two.md"), "{list_str}");
        assert!(list_str.contains("pages/three.md"), "{list_str}");
        let searched = run_ok(
            parent,
            env_root,
            &root,
            &["search", "rollback-two-v2", "--include-sources"],
        );
        assert!(searched.to_string().contains("pages/two.md"), "{searched}");
    }
}
