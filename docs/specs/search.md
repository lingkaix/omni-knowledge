# Retrieval Semantics

Status: Accepted full-version contract, 2026-11-04; not an implementation or benchmark report.
This document owns lexical/metadata/vector retrieval, file-level fusion, generation identity, partitioning, evidence, and coverage.
[Service](service.md) owns wire DTOs; [storage](storage.md) owns source freshness and exclusion-safe admitted access.
[Processing](processing.md) owns extraction, representations, model validation, and original coordinates.
[Packages](package.md) owns the archive container; this owner defines its searchable generation seam.
This supersedes legacy snapshot-only results, competing omni tokenization, and resident JSON-vector storage.

## One Reused Lexical Kernel

Use the public `retrieval-kernel` crate pinned to upstream revision `b67cd0f2c07fba11f189a8850b9f5e5cf0a703f1`.
The starting public dependency is `retrieval-kernel = { git = "https://github.com/lingkaix/openkit", rev = "b67cd0f2c07fba11f189a8850b9f5e5cf0a703f1" }`.
M0 must prove an actual downstream build/resolution; source availability or a Cargo declaration alone is not proof.
For the full build, vendor the exact pinned crate once because its filesystem-only private store/query machinery lacks the required mount/archive seam.
Retain upstream notices, dictionary supply/licenses, revision, upstream root-lock evidence, actual consuming workspace lock, and a narrow patch ledger.
Mark every seam patch as a future upstream change candidate; make no OpenKit source edit in this delivery.
Do not permanently build both a Git and a vendored kernel engine, or retain omni's old `search.rs` as competing production lexical authority.

Required generic upstreamable seams are admitted byte sources, read-only Directory/generation providers, caller budgets, and bounded inventory streaming/shard planning.
They must not import omni library types, service exposure, GUI state, or OpenKit governance.
An internal opaque partition key is an adapter detail, not an owner scope in the product data model.
Keep analyzers, scoring, matching, and coverage semantics unchanged except where a separately owned requirement justifies an amendment.
Use Tantivy 0.26.2 with Jieba and packaged Lindera/IPADIC identity; preserve per-document language selection and English/Chinese/Japanese golden cases.
The old omni character/bigram behavior needs independent characterization; intentional migration to accepted kernel semantics is a behavior-change ratchet, not a reason to delete still-required recall checks.

The unmodified kernel's fixed 10,000-document, 8 MiB inventory-frame, and 512 MiB temporary-generation limits cannot be solved by claiming unbounded large-library support.
Use caller-admitted budgets, streaming inventory, and deterministic bounded partitions, not an indiscriminate cap increase.
A loose-file downstream build does not prove archive/multi-mount functionality.

## Query Semantics

One request independently selects BM25, literal, regex, filename/description, exact tags, and semantic methods.
Browsing is listing, not an invalid empty search; live browsing includes unindexed files and empty directories.
Unsupported binaries remain discoverable by path/title/description/tags and typed extraction status.
Queries do not synchronously trigger whole-NAS hashing, extraction, or embeddings.
Separate lexical modes remain available with no model installed/running.
A requested semantic method with an unavailable/incompatible provider fails explicitly; hybrid cannot silently turn into lexical-only success.
Budget/cancellation-limited scans may return partial results with coverage, but a selected-method dependency failure fails the request.

BM25 uses the reused kernel analyzer/scoring behavior with declared title/path/content/metadata projection and title relevance.
BM25 union relevance is not byte-exact matching and scores are not truth probabilities.
Literal matching preserves kernel byte/case semantics.
The desktop's case-insensitive literal method uses escaped line regex and is labelled literal/case-insensitive, not byte-exact.
Regex preserves the kernel LF-line dialect, line boundaries, occurrence locations, and deterministic source/location ordering.
Trigram candidates are conservative accelerators only; short/ambiguous patterns, alternatives, and case transformations fall back to canonical scans where necessary.
Exact/regex scans read every admitted partition/representation, not just BM25 top candidates.
Retain filename/description fallback for legacy grep intent; literal/regex metadata evidence is labelled metadata observation, never proof of a source-body match.
A semantic candidate is neither proof of a literal match nor proof of absence in an unprocessed binary body.

Required-tag filters match every complete value before result limiting, case-insensitively by default.
The explicit case-sensitive option applies to tag comparison as well as text semantics where supported.
Original tag spelling remains authored data; retrieval normalization does not rewrite it or require a rebuild for a case option.
The desktop's tags method instead treats comma-separated keywords as alternative peer retrieval lists, not hidden mandatory filters.
ASCII/Chinese commas split input; trim, remove empties, and deduplicate case-insensitively.
Any keyword through any selected method can retrieve a file; nonempty input with no selected method fails actionably.
Preserve existing CLI/MCP single-mode aliases and all-required tag intent while mapping them to the shared request.
Legacy grep remains regex; desktop literal punctuation stays literal.

## File Fusion And Display Evidence

RRF is `sum(1/(60+rank))`, with 1-based distinct file ranks per method/keyword list.
A file contributes at most once per list, irrespective of fragment/clip count.
A single keyword and method retain that method's ordering.
Retain distinct text/page/time evidence under the file without multiplying its fusion vote.
Exact/regex occurrence enumeration uses deterministic source/location ordering; ranked methods keep their ranked file order.
For tied fused scores, use stable source logical path and source ID order.
Do not compare raw BM25 scores across independent partitions/libraries; fuse declared rank lists with file deduplication.
Independent libraries remain labelled groups rather than pretending they share one statistical corpus.
After file selection, native Query delivery lists each library's retained BM25 hits in descending displayed-score order and keeps the selection order for ties.
When a Markdown hit includes front matter, BM25 cites a matching body passage from the scored window or the bounded body preview.
If those ranges have no matching body passage, the hit carries an unlocated metadata observation.

Results carry source/library identity, path/title/tags, bounded snippets, method evidence, model/processor identities, and available original/representation locators.
Direct Markdown lines include frontmatter; extracted lines never masquerade as original binary byte offsets.
Media ranges refer to the original recording, not reset clips.
Scores are finite and semantic candidates have no calibrated match threshold.
Distinct returned-file counts are separate from retained fragments and useful navigable locations.
An image is one file row; text expands for distinct lines and recordings for distinct time ranges.
Unlocated duplicate metadata is not another navigable occurrence.
The desktop initially reveals 50 files and can reveal more from the same result without requerying or directory regrouping.
A failed query leaves prior results and their applied conditions intact.
Clicked line evidence reveals numbered/highlighted text separately from formatted reading.
If a requested location is no longer present, report stale evidence instead of highlighting a substitute.

## Freshness, Eligibility, And Completeness

A library is governed only when `journal/history.jsonl` exists or a History repository is bound to its library identity, so a scope schema alone leaves it ungoverned.
For a governed library, select the accepted History revision proven by Storage before reading candidates.
An unavailable History or missing proof of acceptance returns an error before ranking.
Read page bytes and the scope schema from that same revision, applying the library manifest's admitted `convention_version` (`0.2` or `0.3`) across governed search, rule push, health, notebook listing and reading, local ripgrep filtering, and BWM skill opt-in.
When reading an earlier pinned accepted revision, parse its page bytes, scope schema, and conflict holds under the `convention_version` recorded in `omni-knowledge.json` at that pinned revision while enforcing current read access and current page visibility; refuse a pinned revision whose manifest or `convention_version` is missing or unknown as `unsupported` instead of guessing.
Apply current access, existing-page conformance, sensitivity, review state, lifecycle, unresolved conflicts, freshness, clock expiry and fired events before statistics or top-k selection.
A parsed draft or active unresolved Observation holds its subjects even when the directive falls outside the visible page set.
A pinned subject holds only the exact matching published SHA-256 bytes.
The owner projects those holds without disclosing hidden paths or text.
Page evidence references resolve to currently readable, conforming pages in the selected snapshot.
An optional page pin must match the accepted target bytes.
A registered source reference resolves through its local pointer and requires current read access to the raw original.
An optional registered source pin must match the pointer digest.
Reserved navigation and history pages are outside governed retrieval.
Use the existing-page rules when optional authoring fields are absent.
Explicit inactive inspection keeps current access, sensitivity, review, validation and conflict checks, preserves OKF 0.3 `superseded_by` successor page IDs for readable successors without disclosing restricted or excluded targets, and keeps freshness and lifecycle facts distinct.
Explicit source inclusion admits readable raw originals and source pointers, labelled `ungoverned_source`.
When optional source inclusion exhausts the governed 1,000-object, 8 MiB input, 4 MiB lexical projection, or claim-memory ceiling (or any tighter request ceiling), the accepted notebook remains searchable over the eligible pages and verified sources admitted within those limits for both OKF 0.2 and OKF 0.3 libraries.
Canonical CLI and MCP mark that group `enumeration: partial` with `stopped_reason: "budget_exhausted"` (even when zero hits match), reserving `"bounded_search"` for requested or planned limits and keeping `limit_reached` and `result_extent` distinct from scan completeness.
Non-canonical CLI `search --include-sources --json` preserves the legacy JSON result array on stdout and writes an explicit incomplete notice to stderr.
Missing or damaged accepted snapshots, access loss, revocation, drift, cancellation, and non-budget search failures still stop delivery without falling back to a wider live tree.
Immediately before the first output byte, the governed search owner checks that the accepted head is the revision it ranked. If it moved, return `changed` and ask the caller to query again. Do not replay the caller or emit a notice for an undelivered result.
After a positive write, a later publication does not invalidate the stated revision. Continue to check access and evidence through delivery. This rule does not change historical notebook reads.

Every query pins an immutable complete generation tuple and current admitted library/source mappings.
Process-local caches recheck library ownership, configuration/exposure, selected generation, and manifest identity under a fresh reader lease.
Idle cached state cannot prevent publication/retirement, and cannot return another library's or an obsolete generation's facts.
Before delivering hits/bytes, apply storage verify-on-read and service exposure/exclusions, including during long-running queries.
Rehash changed/uncertain candidates and withhold stale hits until reconciled; recheck after reads for detectable concurrent drift.
Do not promise an atomic view of arbitrary external filesystem writers or detection of stat-preserved unobserved edits without full verification.

When source hashing is pending, cheap path/tag/title discovery may use the rebuildable inventory.
Label it metadata observation with an unverified digest, not a fabricated kernel original digest or verified body match.
Unavailable originals, stale observations, pending hashes/extraction/embeddings, unsupported processors, failures, and stopped work remain explicit.
A successful complete scan can remove deleted sources from current retrieval while retaining annotations/journal tombstones.
Offline/incomplete scans cannot manufacture deletion or silently certify current original content from cache.
An explicit local lexical index spends one wall budget across inventory and native corpus activation, with embeddings disabled.
It streams one inventory page, one extraction, and bounded lexical shards with a 512 MiB working-memory ceiling.
Foreground Query admits up to 2 GiB of read work, including metadata, index components, and representations.
An explicit smaller Query ceiling still applies.
A data refusal distinguishes the byte ceiling, object examination ceiling, and original wall-clock deadline with named diagnostics.
If that budget stops the work before selection, report an incomplete refresh and leave the previously selected generation in place.
An expiry during retirement of prior generated data leaves an already durable publication complete.
A refused foreground refresh collects its draft and retires its volatile job and receipts before returning, so a later call in the same process can retry.
The local warm check observes directory change time as well as modification time, so timestamp-preserving copies can invalidate a corpus through changed membership.
Exclusions apply before corpus statistics, candidate enumeration, and vector distance eligibility, not only final result filtering.
No names, counts, snippets, or history of excluded sources leak through a public result.
The [library corpus rules](storage.md#library-corpus-exclusions) also determine which home entries are indexed.
Their identity belongs to the generation. A generation built with other rules cannot answer a current query.

### Unindexed Text Notice

If the [library text limit](storage.md#library-index-text-limit) shortened an eligible direct-text source, ordinary local BM25, literal and regex searches report a notice even without a hit.
For each example, give the library ID, relative path and original byte count minus the actual retained UTF-8 byte count.
A zero limit omits all bytes of a nonempty direct-text source.
The notice covers limits of zero or at least four bytes, but a 1–3 byte limit that splits the first UTF-8 character can go unreported.
Do not infer a byte gap from the decoded length of a parsed document.
The notice does not indicate a match or change ranking, coverage counters or enumeration status.

Apply current access, exclusions, source version and required tags before selecting examples or indicating overflow.
Do not include sensitive libraries in diagnostics.
Report each source once across methods and keywords, with at most four examples and 4 KiB of escaped notice text across all selected libraries.
If more examples are eligible than fit, indicate the omission without a count or a partial name.
Recheck access and source versions through the final write and flush, including for named sources outside the results.

### Result Limits

Distinguish bounded top-k from complete occurrence enumeration and distinguish both from corpus processing coverage.
Scan all admitted partitions for an exact/regex completeness claim; report partial if any budget/partition/source is incomplete.
Partitioning identity belongs in the generation/result so rebuilding/sharding does not silently change rank interpretation.
A multi-TB mount never implies all clips are embedded or a 200 ms whole-corpus exact scan.
Service results cap distinct files at 10,000 and snippets at 500 Unicode characters; larger corpora use pagination/selection or truthful top-k coverage.
The old result-record bound must not be confused with a complete corpus count or a maximum inventory size.

## Notebook Backlinks

A notebook page read reports the readable pages that link to the target in the selected accepted revision.
Count local Markdown page links, local OKF 0.2 `sources` page resources and resolved page citations in the same library.
Do not count succession alone, external links or references to raw originals.
Return each source once in library-relative path order, including an authored self-link.

Apply the read's active or authorized inactive selection to both endpoints.
A withheld target fails the read.
Omit withheld sources without names, counts or placeholders.
For a pinned read, use the links, titles and eligibility from that revision, but require both pages to remain readable now.
A later publication can remove a link without revoking access to the earlier link.
Recheck current access to the returned pages and their evidence through delivery.

## Governed Rule Push and Health

`omni rules --applies-to SUBJECT... --budget-bytes 4096 --json` assembles whole active, eligible Rule pages from one accepted publication.
Subject identifiers match exactly.
Multiple subjects form a union, and each Rule appears once in canonical page-ID order.
Each rule contains its library-relative `id` and the exact published UTF-8 page in `content`.
The compact JSON `rules` array, including delimiters, spends the byte budget.
An empty array is always permitted because it carries no Rule.
The report envelope and omitted IDs do not spend the rule budget.
If the next whole entry would exceed the budget, the command returns the fitting prefix with `complete: false` and reports every remaining matching ID in `omitted_rule_ids`.
Brief assembly requires a successful command and `complete: true`.
A missing accepted publication or a corpus read failure returns an error.

`omni health --json` reports counts from the same published corpus and current access.
`unbacked_active_rules` counts eligible Rules that explicitly declare `enforced_by: [none]`.
`overdue_reviews` counts eligible pages at or past their `review_by` timestamp.
`pending_proposals` counts readable proposal candidates outside accepted ancestry, and `max_pending_proposal_age_seconds` gives the oldest Git committer age or null when no candidate is visible.
`unresolved_conflicts` counts readable conflict records that otherwise pass the active lifecycle checks.
`broken_links` counts distinct eligible source-page and missing local page-target pairs, including missing supersession targets.
Excluded targets do not contribute to the count.
The governed corpus refresh derives subject, reverse supersession, and links from published bytes each time, including when running `omni index`.

## Scoped Guidance

`omni --root LIBRARY rules view --path src/a/new.rs --role builder --type repair --phase derive --json` and direct `knowledge_rules` use one accepted notebook revision and the same subject index as exact Rule push.
Require at least one normalized relative target, a nonblank role and work type, and an explicit `derive` or `apply` phase. Repeat `--path` for multiple targets, including both ends of a move.
A target need not exist. It selects labels only and grants no access to the cited repository.

Take the case-sensitive union of `global`, `role:builder`, `type:repair` and `path:` labels for the requested values and targets. A path matches itself or a descendant starting at a component boundary. `path:src/a` does not match `src/ab`.
Use only eligible, reviewed Rules and Lessons admitted by the publication's schema. OKF 0.2 uses `applies_to` and OKF 0.3 uses `x-openkit-applies-to`.
A Lesson with the exact tag `exemplar` is an example. In `derive`, exclude that entire row before producing the inventory, pointers or budget, even for a global match. In `apply`, include matching examples.

Every successful result names `library_id` and `notebook_revision` and lists all admitted matches once in `items`, in published path order. Failure to enumerate or deliver the result is an error, not an empty success.
Each entry gives its logical `page_id`, `kind` (`rule`, `lesson` or `exemplar`), sorted unique `matched` labels and `content_digest` of the full published bytes.
`--budget-bytes` defaults to 4096 and counts only raw UTF-8 page bodies. Include whole `content` values in order until the next body does not fit. Keep pointers for that entry and all subsequent entries. `complete` is true exactly when no bodies were omitted.
Read missing content with `omni read PAGE --revision OID --json` or `knowledge_notebook-read` in the same library and verify its digest. The pin does not establish currency after publication advances. Ask again for current guidance.
A page can cite a repository, path and commit as authored text. The view neither reads a checkout nor certifies that the cited commit is current.

## Disk-Backed Vectors And Generations

`VectorStore` exposes immutable-generation build, open, query, pin, and retire operations.
Rows bind source ID/digest, representation/processor identity, locator, modality, and complete model-space identity.
The baseline is exact cosine over disk-backed little-endian IEEE float32 segments with bounded mapping/scanning windows.
Never load a full JSON-vector corpus into RAM; metadata/control manifests do not embed corpus vectors.
Segment manifests bind dimensions, row order/counts, segment hashes, model/package/space/preprocessing, and source/dependency identities.
Reject nonfinite, zero-norm, wrong-length, missing-identity, or incompatible-space vectors even when dimensions match.
Use exact source/tag eligibility before distance work, not post-limit filtering.

One generation binds lexical index, vectors, row metadata, source/representation digests, processors, tokenizer/dictionary supply, budgets/partitioning identity, and model identity.
Build all required tuple members completely before atomically switching the current pointer.
Do not read independent latest lexical/vector state.
Readers/jobs pin the tuple and objects; retirement cannot delete pinned generations.
A failed preflight, provider response, invalid vector, interrupted job, or incomplete tuple preserves the previous complete pointer.
Optional extraction/media failures may publish explicit partial coverage with searchable metadata, never fabricated content coverage.
Lexical reconciliation invalidates changed-source vectors until the requested compatible embedding work completes.
Unknown retained files or generations without a trustworthy ownership inventory remain with warnings rather than broad recursive deletion.
Cache eviction changes coverage and can require rebuilding; it never deletes originals or annotation authority.

## Searchable Frozen Generations

A read-only generation/Directory provider must open compatible STORED Tantivy components directly from held archive ranges.
An unmodified filesystem-only kernel cannot search a ZIP just because its entries are STORED.
Exact float32 segments are also STORED and directly range-readable without whole-archive extraction.
Deflated text is streamed on demand under bounds, optionally into external cache; it is not random mmap-searchable.
Hold the archive/generation identity for the query and reject/reopen after container replacement.
Verify every used index entry digest before first query, caching verification only for unchanged container identity.
Mmap aligns down to OS granularity and slices bounded entry bytes; ZIP-extra padding is an optimization, not correctness authority.
No Lance zero-extraction archive claim is permitted without an actually proven version-specific archive IO adapter.
An incompatible optional index is omitted/rebuilt externally with a reason, not misread or extracted into the authored home.
The required actual writer-to-archive-reader-to-kernel composition must search STORED indexes with extraction disabled.

## Time-Boxed LanceDB Experiment

The experiment is vectors beside Tantivy/canonical scanning, behind the same VectorStore boundary, inside M4.
It never blocks full-version delivery and never changes authored package authority; retain exact segments if it loses.
Start with released pinned LanceDB 0.41.0/Lance 14.0.2, locked minimal downstream features and declared licenses/build dependencies.
Measure exact storage before ANN; no custom HNSW, DB server, embedding SDK replacing the provider boundary, or backend registry.
Native Lance FTS has BM25/CJK/regex capabilities, but replacing the lexical kernel is not this delivery's requirement.
Lance row-RRF, column analyzers, and table MVCC do not alone establish file fusion, per-document language, canonical locators, or whole-tuple publication.

Predeclare target hardware and binary/build/disk/cache/RSS budgets before the run.
Compare identical precomputed vectors at 10k/100k/1M fragments with English/Chinese/Japanese/code and modality slices, exact and sparse filters, cold/warm latency, RSS/disk/build costs, recall, failure, pins, and retirement.
Keep embedding time separate from retrieval time and report unique content counts.
Exact numerical/evidence parity and no eligibility/publication/retirement regression are mandatory.
ANN candidate gates are recall@20 at least 0.98 overall and 0.95 per declared slice, no required CJK golden loss, and no greater than 2% relative per-language nDCG@10 regression.
A performance win needs at least 2x vector p95 improvement at comparable RSS or at least 50% RSS reduction at comparable p95.
A proposed 200 ms warm p95 excludes embedding and is an experiment target, not an accepted corpus-independent SLA.
Configure bounded DB caches explicitly; vendor defaults and payload arithmetic are not measured RSS evidence.
Do not acknowledge controlled-state removal while old recognized generations, versions, previews, or reader caches still retain the item.
Ordinary non-retrievability is not forensic SSD erasure or deletion of original/history/backup bytes.

## Acceptance

Independent public-seam regressions preserve CJK/Japanese recall, canonical byte/case/line regex behavior, short-pattern fallback, tag-before-limit, and file-vote invariants.
Compose real processing output with retrieval to prove coordinates/dependency invalidation and real generations to prove no mixed tuple on faults.
Exercise changed/offline sources, exposure changes during delivery, all-partition completeness, reader pins, budget/cancellation, and generation retirement.
Observe bounded disk-vector reads rather than infer memory behavior from type names.
Characterize required old behavior before deleting the old lexical engine; independent replacement checks pass OLD and NEW for still-required behavior.
Intentional tokenizer/layout/freshness changes instead use owner-derived fail-OLD/pass-NEW checks.
Deterministic Linux providers prove protocol/numeric/failure handling, never WeMM semantic quality.
