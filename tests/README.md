# Acceptance And Regression Tests

Read [product requirements](../docs/specs/product.md) and [verification](../docs/verification.md) before adding checks.
Tests exercise public library behavior and the real CLI/protocol boundary.

- `knowledge_base.rs` covers preservation, path ownership, arbitrary binary metadata, Chinese search, reconciliation, transcripts, and safe generation retirement.
- `search_cache.rs` covers warm-generation reuse, invalidation, corruption and containment rejection, reader leases, relocation, and fresh semantic-provider checks.
- `okf.rs` covers CLI bundle seeds, validation and authoring reports, path admission, byte preservation, indexing with malformed pages, and portable Workspace identity after relocation.
- `unified_search.rs` covers comma-separated keyword alternatives, literal text, peer tag methods, case-insensitive old indexes, retained coordinates, single-method order, and explicit failures.
- `extraction.rs` covers native PDF and Office text, inert previews, EPUB ordering, contained export, numbered source/derived lines, stale evidence, and explicit size limits.
- `embedding.rs` covers loopback provider identities, requests, vector validation, timeouts, real ffmpeg boundaries, and local ASR integration.
- `mcp.rs` exercises the actual stdio binary and prevents malformed metadata input from changing tags.
- `okf_history_cli.rs` exercises exact OKF 0.3 restores and fresh edits after 4,100 changes, then verifies interruption and duplicate delivery with a competing proposal lock.
- `publication_cli.rs` exercises local History binding, proposal validation and inspection, interactive curator approval, Git and journal proof, retry and stale refusal, and receipt-bound snapshot reads.
- `library_content_identity.rs` exercises content-based library/History pairing across real cross-filesystem moves and copies, version-1 bindings without conversion, power-cut refusal requiring repeated confirmation without read-side writes, earlier-operation retry after head advancement, mid-approval state drift, one-sided rollbacks (`older` vs `different`), foreign History open/storage refusals and bounded reverse journal scans, missing-recovery refusals, repeated interrupted installs, and truthful `offline`/`not_found`/`denied` refusals.
- `local_rg.rs` checks native ripgrep output, front-matter ignores and match counts, multiple roots, and path and option refusals.
The interactive test uses Python 3's standard-library PTY support to supply a real controlling terminal on Unix.
- `governed_query.rs` publishes disposable notebooks through native History and Storage, then checks accepted-snapshot retrieval, disclosure, pinned evidence, conflict holds, and typed failures through the CLI and canonical stdio.
  Set `OMNI_GOVERNED_QUERY_TEST_BIN` at compile time only when qualifying an explicit baseline binary.
- `python3 -B tests/product_acceptance/governed_rules.py /absolute/path/to/omni` exercises rule push, health, and index rebuild against a real disposable publication on Linux with Git and util-linux `script`.
- [`product_boundaries/`](product_boundaries/README.md) retains the committed independent B1/B2 process/allocation fixture, including its unchanged limits and current B2 failure.
- `runtime.rs` exercises discovery and installer outcomes with isolated executables; it does not install Homebrew packages.
- `status.rs` covers folder classification, bounded freshness checks, derived-state faults, and local service identity without sending source contents.
- `file_actions.rs` covers source containment, no-clobber transfers, metadata preservation, and mocked recoverable file operations.
- `file_info.rs` covers live selected-file facts without index reads, source parsing, or writer waits, including malformed metadata and ownership failures.
- `src/gui.rs` covers scoped preview resources, media ranges, timed evidence, coalesced read intents, bounded independent local and model search lanes, independent method state, type-appropriate locations, ranked file pagination, exact preview line dispatch, metadata save/publication separation, and authored draft revisions.

Run `cargo test --features gui` with ffmpeg, ffprobe, macOS textutil, and local loopback listener permission.
Real model and native-window observations belong in the change record; simulated responses cannot prove model ranking or native rendering.
