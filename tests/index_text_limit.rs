//! Public lexical indexing proofs for original-size-independent working memory and text limits.

use knowledge_core::admission::{Account, Scheduling};
use omni_knowledge::{CONFIG_FILE, IndexOptions, KnowledgeBase};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const MIB: u64 = 1024 * 1024;

/// Runs the real CLI with an isolated generated directory and returns structured output.
fn cli(directory: &Path, args: &[&str]) -> Value {
    cli_output(directory, args).0
}

/// Keep the diagnostic separate from the machine-readable answer.
fn cli_output(directory: &Path, args: &[&str]) -> (Value, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_omni"))
        .args(["--json", "--root"])
        .arg(directory.join("library"))
        .args(args)
        .env("OMNI_CACHE_DIR", directory.join("cache"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    (
        serde_json::from_slice(&output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

/// Reads both legacy MCP metadata tools from the CLI fixture's published index.
fn mcp_metadata(directory: &Path) -> Vec<Value> {
    let mut process = Command::new(env!("CARGO_BIN_EXE_omni"))
        .arg("--root")
        .arg(directory.join("library"))
        .arg("serve-mcp")
        .env("OMNI_CACHE_DIR", directory.join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = process.stdin.take().unwrap();
    for (id, name) in [(1, "list"), (2, "status")] {
        let request = json!({
            "jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": {}}
        });
        writeln!(input, "{request}").unwrap();
    }
    drop(input);
    let output = process.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| {
            let reply: Value = serde_json::from_str(line).unwrap();
            assert_eq!(reply["result"]["isError"], false, "{reply}");
            serde_json::from_str(reply["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
        })
        .collect()
}

/// Check the exact omitted extent independently of whether the path was a hit.
fn finds(directory: &Path, mode: &str, query: &str, path: &str, omitted: usize) -> bool {
    let (answer, notice) = cli_output(
        directory,
        &[
            "search",
            query,
            "--mode",
            mode,
            "--canonical",
            "--limit",
            "5",
        ],
    );
    assert_eq!(answer["applied"]["budget"]["max_bytes"], "2147483648");
    if omitted == 0 {
        assert!(!notice.contains(path), "{notice}");
    } else {
        assert_eq!(notice.matches(path).count(), 1, "{notice}");
        assert!(
            notice
                .split(|c: char| !c.is_ascii_digit())
                .any(|s| s.parse::<usize>() == Ok(omitted)),
            "{notice}"
        );
    }
    answer["groups"][0]["files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["source"]["path"] == path)
}

/// Checks that both content modes see the valid prefix, and that a marker-only policy change replaces it.
#[test]
fn capped_text_remains_listed_and_searchable_by_path() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("library");
    cli(directory.path(), &["init", root.to_str().unwrap()]);
    let relative = "raw/dumpcapprobe.JSON";
    let prefix = format!(
        "prefixcapprobe\n{}",
        "x".repeat(16_383 - "prefixcapprobe\n".len())
    );
    let original = format!("{prefix}é\ntailcapprobe\n");
    fs::write(root.join(relative), &original).unwrap();

    let index = cli(directory.path(), &["index"]);
    assert!(
        index[0]["report"]["generation"]
            .as_str()
            .unwrap()
            .starts_with("native-corpus-")
    );
    let listed = cli(directory.path(), &["list"]);
    let row = listed
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["path"] == relative)
        .unwrap();
    assert_eq!(row["size"], original.len());
    assert_eq!(row["extracted_bytes"], prefix.len());
    assert_eq!(row["status"], "partial");
    let status = cli(directory.path(), &["status"]);
    assert_eq!(status["files"], index[0]["report"]["files"]);
    assert_eq!(mcp_metadata(directory.path()), [listed, status]);
    let omitted = original.len() - prefix.len();
    let search = |mode, query, gap| finds(directory.path(), mode, query, relative, gap);
    for mode in ["bm25", "grep"] {
        assert!(search(mode, "prefixcapprobe", omitted));
        assert!(!search(mode, "tailcapprobe", omitted));
    }
    assert!(search("files", "dumpcapprobe", 0));

    let marker = root.join(CONFIG_FILE);
    let mut config: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    config["index_text_limit"] = json!({"max_bytes": 32768, "extensions": ["json"]});
    fs::write(marker, serde_json::to_vec(&config).unwrap()).unwrap();
    // The explicit writer must rebuild even when all original file versions are unchanged.
    cli(directory.path(), &["index"]);
    assert!(search("bm25", "tailcapprobe", 0));
    assert_eq!(fs::read_to_string(root.join(relative)).unwrap(), original);
}

/// Builds the same uncapped Markdown corpus under an account that refuses its resident build quote.
#[test]
fn foreground_lexical_index_fits_a_fixed_account() {
    const CHILD: &str = "OMNI_INDEX_TEXT_LIMIT_TEST_CHILD";
    let Some(directory) = std::env::var_os(CHILD) else {
        let directory = tempfile::tempdir().unwrap();
        let cache = directory.path().join("cache");
        fs::create_dir(&cache).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&cache, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "foreground_lexical_index_fits_a_fixed_account",
                "--nocapture",
            ])
            .env(CHILD, directory.path())
            .env("OMNI_CACHE_DIR", &cache)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}
{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let directory = Path::new(&directory);
    Account::start(
        File::open(directory.join("cache")).unwrap(),
        knowledge_core::admission::Configuration {
            memory_bytes: Some(896 * MIB),
            storage_bytes: None,
        },
        Scheduling {
            max_pending: 1024,
            max_records: 8192,
            max_descriptor_bytes: 8 * MIB as usize,
            per_mount: 2,
        },
    )
    .unwrap();
    let library =
        KnowledgeBase::init(&directory.join("library"), "Bounded lexical corpus").unwrap();
    let original = "# lexicalstreamprobe\n".to_owned() + &" ".repeat(2 * MIB as usize);
    for i in 0..20 {
        fs::write(
            library.root.join(format!("raw/volume-{i:02}.md")),
            &original,
        )
        .unwrap();
    }
    let options = IndexOptions::default();
    let compatibility = library.index(&options).unwrap_err();
    assert!(
        format!("{compatibility:#}")
            .to_lowercase()
            .contains("memory"),
        "{compatibility:#}"
    );
    let report = omni_knowledge::mcp_native::index_cli(&library, &options).unwrap();
    assert!(
        report.generation.starts_with("native-corpus-"),
        "{report:?}"
    );
    assert_eq!(report.files, 31);
    assert_eq!(report.extracted, report.files);
}
