//! Real foreground query delivery to an instrumented output consumer.

use omni_knowledge::{
    KnowledgeBase,
    mcp_native::{NativeQueryHost, legacy_request},
};
use serde_json::Value;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

const CHILD_ROOT: &str = "OMNI_QUERY_DELIVERY_FIXTURE_ROOT";
const TEST_NAME: &str = "legacy_json_batches_delivery_without_changing_cli_bytes";
const QUERY: &str = "deliverychunkneedle";
const HIT_COUNT: usize = 36;
const CHUNK_LIMIT: usize = 16 * 1024;

/// Accepts every offered byte and records the public writer boundaries.
#[derive(Default)]
struct Delivery {
    bytes: Vec<u8>,
    chunks: Vec<usize>,
    flushes: usize,
}

impl Write for Delivery {
    /// Records one actual write without further buffering or splitting it.
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.chunks.push(bytes.len());
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    /// Records each successful flush requested by the native delivery path.
    fn flush(&mut self) -> io::Result<()> {
        self.flushes += 1;
        Ok(())
    }
}

/// Executes the only process that initializes the native accounting state for this test.
fn exercise(root: &Path) {
    let kb = KnowledgeBase::init(root, "Synthetic delivery fixture").unwrap();
    for number in 0..HIT_COUNT {
        let title = format!(
            "Delivery {number}: café \"quoted\" {}",
            "fragment ".repeat(30)
        );
        let file = format!("page-{number:02}-{}.md", "delivery-fixture-".repeat(7));
        let contents = format!(
            "---\ntitle: {}\n---\n{QUERY} {title}\n",
            serde_json::to_string(&title).unwrap()
        );
        fs::write(root.join("pages").join(file), contents).unwrap();
    }

    let index = Command::new(env!("CARGO_BIN_EXE_omni"))
        .arg("--root")
        .arg(root)
        .args(["index", "--json"])
        .output()
        .unwrap();
    assert!(
        index.status.success(),
        "explicit native index: {}",
        String::from_utf8_lossy(&index.stderr)
    );

    let host = NativeQueryHost::open(vec![kb], true).unwrap();
    let request = legacy_request(&host, QUERY, "bm25", &[], HIT_COUNT, false, false).unwrap();
    let mut delivery = Delivery::default();
    host.with_query(&request, |reply| {
        assert!(!reply.is_error(), "fixture must produce actual hits");
        reply.write_legacy(&mut delivery)
    })
    .unwrap();

    // Compare against the real legacy CLI formatter for the same warmed selection and request.
    let cli = Command::new(env!("CARGO_BIN_EXE_omni"))
        .arg("--root")
        .arg(root)
        .args(["search", QUERY, "--mode", "bm25", "--limit"])
        .arg(HIT_COUNT.to_string())
        .arg("--json")
        .output()
        .unwrap();
    assert!(
        cli.status.success(),
        "actual CLI comparison failed: {}",
        String::from_utf8_lossy(&cli.stderr)
    );
    assert_eq!(
        delivery.bytes,
        cli.stdout.strip_suffix(b"\n").unwrap(),
        "buffering changed the legacy JSON projection"
    );
    let hits: Vec<Value> = serde_json::from_slice(&delivery.bytes).unwrap();
    assert_eq!(hits.len(), HIT_COUNT);
    assert!(hits.iter().all(|hit| {
        hit["mode"] == "bm25" && hit["title"].as_str().unwrap().contains("café \"quoted\"")
    }));

    // Exercise multiple chunk boundaries and rule out serializer-sized fragments without timing.
    assert!(delivery.bytes.len() > CHUNK_LIMIT);
    assert_eq!(delivery.flushes, 1);
    assert!(
        delivery
            .chunks
            .iter()
            .all(|&size| size != 0 && size <= CHUNK_LIMIT)
    );
    let maximum_writes = delivery.bytes.len().div_ceil(CHUNK_LIMIT / 2) + 1;
    assert!(
        delivery.chunks.len() <= maximum_writes,
        "delivered {} serializer fragments for {} bytes; expected at most {maximum_writes} writes",
        delivery.chunks.len(),
        delivery.bytes.len()
    );
}

/// Tests exact legacy bytes and bounded delivery writes without a noisy latency threshold.
#[test]
fn legacy_json_batches_delivery_without_changing_cli_bytes() {
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        exercise(Path::new(&root));
        return;
    }

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("library");
    let temp = directory.path().join("tmp");
    fs::create_dir(&temp).unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST_NAME, "--nocapture"])
        .env(CHILD_ROOT, &root)
        .env("OMNI_CACHE_DIR", directory.path().join("cache"))
        .env("TMPDIR", temp)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "isolated delivery check failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
