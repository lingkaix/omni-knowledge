# Application Source

Read [product requirements](../docs/specs/product.md) before changing behavior.
The library provides knowledge-base lifecycle and shared search for the CLI and GPUI application.
`storage.rs` owns buffered manifest loading, validated resident search snapshots, and per-query publication leases.
`lib.rs::admitted` routes real lexical/grep publication and search through `knowledge-retrieval` and the one Core account. Bounded deterministic legacy-snapshot shards use file-deduplicated rank fusion, not raw cross-shard BM25 scores. The retained `search.rs` module supplies metadata/vector compatibility only; its lexical and trigram builders are no longer called.
`okf.rs` binds the read-only `validate` command to selected library files and the [storage validator](../crates/knowledge-storage/README.md).
`local_rg.rs` runs pinned ripgrep over selected local originals, with temporary ignores derived from the storage validator and a native count of hidden matches.
Extraction, EPUB packaging, embedding requests, and media segmentation each have a separate module.
`mcp.rs` routes version-2 legacy MCP reads through `mcp_native.rs` and the same native Query annotation owner used by search.
Direct stdio uses the daemon's catalog projection for names and argument schemas.
`mcp_native.rs` binds retrieval, notebook reads and scoped rules to the selected native owners. `mcp.rs` checks the final encoded frame size before delivery under those owners.
`mcp_skills.rs` reads versioned Skill bytes under the selected library, and `mcp_capture.rs` binds a terminal-confirmed summary to the existing Storage and M1 owners.
A private exact-path predicate selects preview metadata before top-K retention without adding a wire option or read authority.
The preview borrows Query's typed Source and an admitted extraction from the confined native descriptor through checked output; unknown parser errors retain the exact input in the existing foreground collection owner.
Version-1 reads remain inspection-only; new libraries use version 2 and old pre-release libraries require fresh init and re-import.

`runtime.rs` owns tool discovery and allowlisted Homebrew installation; document preview cannot invoke these operations.
`status.rs` owns nonmutating folder, freshness, and local-service checks.
`file_actions.rs` owns contained desktop transfers, native file clipboard actions, Finder navigation, and recoverable Trash operations.
`file_info.rs` reads live selected-file dates, attributes, and the authored record's location and values independently of derived search state.
`gui.rs` groups enabled retrieval methods, contextual file details, library setup, and index actions by their user task.
It preserves ranked files with type-appropriate line and time locations, distinct-file pagination, and exact text-line preview selection.
The public inline `extract`, `epub`, and `media` modules bind mature `knowledge-processing` IO to the actual Core account. Root index outputs are handed into the retained snapshot lifetime by admitted deep copy: new buffers are reserved before copying; old buffers die before their original holdings finish. The snapshot's allocation guard is its last field, so records/vectors die first. Raw extraction/EPUB/preview compatibility returns without an owning scope prepay a deep copy before destroying the original M3 buffers and finishing their larger output envelope; only the copied-buffer credit remains until process exit.
Production owners must use the lifetime-bearing funded APIs instead of treating that compatibility limit as a native job owner.
`gui_assets.rs` serves the embedded native-icon inventory without runtime filesystem or network access.

`native_service::NativeProcessing::{extract,export_epub,segment_video}` owns the selected descriptor/current-policy carrier, actual Claim, complete paid value and staging namespace through last-reader destruction and controlled shutdown.
These methods use the committed M3 funded descriptor/held-FD APIs and return the SAME source owner for delivery; see the [native consumer guide](native_service/README.md).
Held EPUB members retain actual current-version pins in that final delivery scope, including members admitted through separate native scopes.
Root unresolved processing errors now own their actual leases in a Box, not a leaked global; controlled drop retries bounded native collection and never treats unknown generated-write deltas as zero.
The [repair record](../docs/changes/2026-11-05-foreground-native-extraction.md) tracks remaining generated-write reconciliation and caller ports.

`lib.rs::native_service::NativeLibraryService` composes the real selected-root browse/version/range/query/exposure host with `omni_service::runtime`. Owner and selection capabilities are separate from transport facts and decoded requests. Other owners attach typed `DomainHost` implementations; absent mount/history/mutation/package adapters refuse honestly. See [native runtime](../crates/omni-service/NATIVE.md).

`publication.rs` binds the local CLI to the configured private History repository and the selected Storage root.
For OKF 0.3 proposals, it checks exact restores through History before stamping a new edit.
It validates the retained text on retry and leaves private preparation, operation identity and ref publication to History.
Query and page readers can use `LocalHistory::open` and `accepted_snapshot` after their native read admission and under their existing claim.
`LocalHistory::accepted_commits` is the redacted commit-id/time/path projection for reader shells; author and committer strings remain inside the History owner.
The governed Query host ranks a private lexical view of the admitted published revision through the existing kernel.
It checks current path access through delivery and labels explicitly included local source evidence.

Build `parser-worker` from `knowledge-processing` before running opaque extraction. Installed binaries require that real helper beside the executable; tests with a private target set `KNOWLEDGE_PROCESSING_PARSER_WORKER` to its exact built path. Run the headless suites with `--test-threads=1`: otherwise unrelated opaque-fixture tests can legitimately compete for M3's full-available-memory child promise and return typed waiting-memory. Dedicated concurrency tests still run their real concurrent work. Preserve those contention receipts, do not treat them as successful jobs.

Run `cargo build --features gui --bin omni-knowledge-gui` for the optional macOS interface; GUI activation and final native platform acceptance remain separate.
