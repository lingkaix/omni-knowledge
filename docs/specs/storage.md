# Library Storage And Recovery

Status: Accepted full-version contract, 2026-11-04; implementation status is separate.
This document owns mutable layout, mount/asset identity, observations, tracking, safe writes, and external cache lifecycle.
[Product](product.md) owns scope; [service](service.md) owns wire DTOs and exposure.
[History](history.md) owns text Git and remote effects; [packages](package.md) owns frozen interchange.
This replaces the legacy version-1 required-marker, hidden-sidecar, in-home-index, manual-only tracking contract.

## Visible Authority And Layout

Original files, authored text, manifest data, annotations, and corrected transcripts are authoritative.
Derived extraction, generated ASR, embeddings, previews, and indexes are rebuildable and never own annotations.
Opening an ordinary unmarked folder is permitted without creating files; persistence actions create the manifest with normal defaults.
A read-only folder can be a reference mount under a different writable home.
No account, OpenKit scope/schema/Policy, or hand-written configuration is required.

```text
home/
  omni-knowledge.json
  pages/                    # or the selected existing wiki/, never two authored trees
    index.md
    log.md                  # authored knowledge log, not runtime progress
  sources/<source-id>.md
  AGENTS.md
  schema.yaml
  journal/<writer-id>.jsonl
```

New libraries choose `pages/`; an existing `wiki/` can remain the mapped text root.
Unknown files remain visible; ambiguous roots or colliding destinations require a user choice.
Root `AGENTS.md` and `schema.yaml` are inert editing/content conventions, not executable instructions or service grants.
Keep foundational original snapshots, reference concepts, and provenance without claiming third-party content is relicensed.
`raw/<mount-name>/<relative-path>` is a logical address, not a required physical raw tree or symlink forest.
An optional app-managed source directory may be `raw/managed/`; external mount directory structure stays unchanged.
Attaching even a multi-TB mount never implies copying, flattening, or symlinking its originals into the home.
A readable mount name is unique within the library; renaming it records an alias map and does not change source IDs.
Home-relative files, including legacy raw assets, use a null mount ID and retain their home-relative logical path.
Mounted originals use their stable non-null mount ID and logical `raw/<mount-name>/<relative-path>` address.

The mutable manifest has `version: 2`, `library_id`, `name`, `text_root`, `mounts`, `exposure`, and `convention_version`.
`text_root` is `pages` or `wiki`; library/source/mount IDs are stable data identities, not permissions.
Each mount declaration contains `mount_id`, `name`, `backend`, `location`, and the intended read/write and reconciliation settings.
Manifest exposure describes intended mode, sensitivity, exclusions, and allowed transports; local service approval remains the upper bound.
Provider settings, model weights, credentials, tokens, signing keys, backend authorization, and OpenKit owner scopes do not belong in this data manifest.
Unknown optional authored extension fields survive round trips; unknown required versions/semantics refuse mutation.
A moved library retains its ID and can reuse compatible external cache facts after explicit root validation; identical names never prove identity.
A copied library with the same lineage cannot bypass local root selection or exposure approval.

### Library Corpus Exclusions

A library can set the optional `index_exclude` array in its `omni-knowledge.json`.
The array contains positive, library-relative glob patterns.
Use slash-separated names without a leading or trailing slash.
`*` and `?` match within a path component. `**` can span directories.
Each pattern is rooted at the selected library, and matching is case-sensitive.
A matched directory outside the declared text root prunes its entire subtree before walking its contents.
Inside the declared text root, the walker still descends through matching directories to find authored pages. Matching files remain excluded.
For example, `["logs", "tools", "wiki/**/*.json"]` keeps those entries out of the corpus.
The files remain in their authored locations and can stay tracked by Git.

An omitted or empty array uses the default corpus.
The setting permits up to 64 patterns of at most 256 UTF-8 bytes each.
Negation, bracket classes, braces, and backslash escapes are unsupported.
Invalid rules refuse corpus construction.
Any glob that can match a reserved path refuses corpus construction and identifies the authored rule.
Reserved paths include `omni-knowledge.json`, `.omni`, `.git`, `journal` and its descendants, `sources` and its descendants, `schema/scope-schema.yaml` and its parent, the manifest text root, and its Markdown pages at every depth.
The protected Markdown pages include `index.md` and `log.md` in the declared root.
This setting determines corpus membership. Direct file operations still follow the existing exposure and ownership policy.
Changing the rules or the text root of a filtered corpus gives it a new identity.
Foreground search uses the published native generation as its point-in-time corpus; source changes require reconciliation before they are searchable.
`omni index` explicitly reconciles current files and rebuilds the native lexical generation.
`omni init`, `omni add`, `omni index --embeddings`, and the legacy `serve-mcp` index tool build or rebuild the compatibility index.
The local index report counts pruned entry roots in `excluded`. Each pruned directory counts once.
Public query results do not disclose this count.

### Library Index Text Limit

The optional `index_text_limit` object in `omni-knowledge.json` sets a per-file cap on indexed direct UTF-8 text.
The default is `{"max_bytes": 16384, "extensions": ["json", "jsonl", "ndjson"]}`.
The object supplies both fields when present.
Set `max_bytes` from 0 through 8,388,608 and supply up to 64 lowercase extensions without leading dots.
Each extension contains 1 to 16 ASCII letters or digits.
Matching ignores the case of the file's extension.
An empty extension list restores the normal extraction limits for every file.

For a matched direct-text source, Omni indexes the prefix up to the last complete UTF-8 character within `max_bytes`.
Zero retains only metadata.
The original remains in the inventory with its path, size, and full verified digest.
Tantivy BM25 and grep search the retained representation, and a shortened representation reports partial coverage.
Query counts capped representations with partial text in `pending_extraction`.
The same policy retains the same prefix on a subsequent index run.
Opaque formats detected by the parser keep their independent input and decoded-text limits.
This policy controls local originals and leaves the accepted governed publication's page semantics intact.
Changing the policy invalidates the native search generation even when the original files are unchanged.

## Pages And Source Pointers

`pages/` is the Open Knowledge Format (OKF) 0.2 bundle root.
New libraries put the version declaration in `pages/index.md` and the bundle update history in `pages/log.md`.
At any depth the names `index.md` and `log.md` are reserved for navigation and history.
The bundle root index must declare `okf_version: "0.2"` as its only frontmatter field.
Library-root navigation and history remain outside the bundle.

### Local OKF validation

The local `omni validate pages/<path>.md` command checks authored bytes against `openkit-knowledge-profile-v1` and the selected scope schema.
It reports `scope-schema-valid` for a conforming concept, `reserved` for valid navigation or history, and `invalid` with typed errors for failed checks.
A failed check produces a nonzero command status.
Validation preserves authored bytes and existing index eligibility.
It makes no changes to page retrieval, publishing, or ownership.

The OpenKit parser recognizes a frontmatter opener only as `---\n` at the start of the document.
It then searches the remaining bytes for the closing pattern `\n---\n`.
Reserved headings and log entries are recognized in source text using the OpenKit line patterns.
An index needs a nonempty ATX heading with one through six hash characters.
A log needs a nonempty one-hash heading and at least one two-hash date group.
Each group needs a plain `YYYY-MM-DD` date and a nonempty asterisk entry.
Groups must appear in nonincreasing date order.
OpenKit permits version frontmatter when the index concept ID is `index`, including when it derives that ID by stripping through the first `/pages/` in the bundle-relative path.

The profile requires `type`, `title`, `schema_version`, `openkit_status`, `scope`, `required_features`, `source_refs`, `review_state`, `sensitivity`, `freshness`, `created_at`, and `updated_at`.
The schema version is `openkit-scope-knowledge-schema-v1`.
The two required features are `openkit.knowledge-owner-scope.v1` and `openkit.knowledge-git-notebook.v1`.
Unknown required features fail validation.
`openkit_status` owns lifecycle and determines the optional OKF `status` projection.
`scope` uses the form `{kind: workspace, workspaceId: "ws_…"}`.
The portable Workspace ID is `ws_` followed by the UUIDv5 of `omni:library:<native UUID>` in namespace `41710f31-94f8-5e51-9589-1744ce75680d`.
The name uses the lowercase hyphenated native UUID.
Moving or copying a library with the same native ID preserves this mapping.
The mapping conveys identity only.

The default schema admits Entity, Rule, Decision, Observation, SourceSummary, Claim, Effect, Objective, Topic, KnowledgePage, Lesson, Proposal, Index, and Log.
The selected library can supply `schema/scope-schema.yaml` with the same version and its `allowed_types`, `allowed_statuses`, `allowed_review_states`, `allowed_sensitivities`, and `allowed_freshness` lists.
Procedure and Playbook belong outside `pages/`.
Rule, Effect, and Objective require nonempty `applies_to` lists.
Effect also requires descriptive `basis` and an offset timestamp in `last_checked_at`.
Claim requires a finite `confidence` from zero through one.
An Observation with a conflict assessment requires canonical OpenKit references in `subject_refs`.
When present on a Claim or Observation, `conflict_status` is `unresolved` or `resolved`.
`supersedes` carries authored page IDs such as `topic/older-rule`.
Omni resolves these IDs to Markdown files under the selected manifest text root.

The four Omni-local fields are optional for existing pages.
`decision_level` is `L0`, `L1`, or `L2`.
`enforced_by` is a nonempty list of `check:<path-or-job>` values or the singleton list `["none"]`.
`review_by` is a timestamp with an explicit offset.
`valid_until_event` is a nonempty event key.
When `fired_events` in the scope schema contains the key, validation reports `fired_event: true`.
A missing field is unknown.
A project can require any of these fields per type through `required_authoring_fields`.
For example, `required_authoring_fields: {Rule: [enforced_by]}` requires an explicit enforcement declaration for a Rule checked with `omni validate --authoring`.
This opt-in leaves existing-page checks unchanged.

A `sources` entry requires a resource and can carry a unique ID.
A Markdown `[^id]` citation must match an ID in that page's `sources`.
A Markdown link such as `/path.md` resolves from the bundle root, and `./path.md` resolves from the containing directory.
Missing in-bundle targets produce warnings.
Paths that leave the bundle fail validation.
Link checks use the selected library only and make no network requests.
`source_refs` shape checks leave target resolution and digest verification to the reference owner.
All unknown optional YAML remains in the authored bytes.

### Page and asset annotations

Page frontmatter owns page annotations; `sources/<source-id>.md` owns asset annotations and its Markdown body is the authored summary.
The source ID comes from the pointer filename, not a content hash.
Pointer frontmatter contains `mount_id`, `path`, `digest_state`, `digest`, `size_bytes`, `media_type`, `file_id`, `availability`, `title`, `description`, and `tags`.
It may preserve optional origin/capture facts and authored extensions when known, but never fabricates them.
A verified `digest` is lowercase SHA-256; an unverified pointer uses `digest_state: unverified` and `digest: null`.
Digest-required operations hash first or return missing coverage; neither size nor a placeholder supplies a digest.
Backend-qualified file ID evidence may be null and is never content version identity.
Raw frontmatter and authored extension fields survive annotation updates; rewrite only the requested recognized fields.
Preserve exact tag spelling; retrieval can compare whole tags case-insensitively without changing the authored values.
Pre-release hidden sidecars are not an annotation authority for version 2.
Cheap discovery does not require a pointer file for every unannotated NAS object.
Durable annotations create/update a pointer; journal/inventory mappings support unannotated discovery without a second authored annotation registry.
Deleted/unavailable assets retain their pointers and annotations as tombstones, not garbage-collectable cache.
User-supplied or corrected timed transcripts are visible authored companion files with their own digest and recording link.
Generated ASR remains derived cache data until the user explicitly adopts/corrects it.

## Mount Backend And Identity

One `MountBackend` boundary exposes `capabilities`, bounded `list(cursor,budget)`, `stat`, `open_range(expected_version,range)`, and optional `watch`/conditional writes.
These are backend operations, not a provider plugin registry.
Return typed `available`, `offline`, `denied`, `placeholder`, `unknown`, `changed`, `unsupported`, or `deleted` observations.
Offline/denied/incomplete enumeration must not become a successful empty directory.
A cursor is backend observation state, not durable source identity or access permission.

| Backend | Required capability and limitation |
| --- | --- |
| Local directory | Confined regular-file list/stat/range reads, stable file IDs when available, safe create/rename primitives, FSEvents on macOS and inotify on Linux. |
| NAS/SMB/NFS | Use an existing user-selected OS mount; bounded list/stat/range reads and qualified stable server IDs where reliable. Watch reliability defaults false and writes default off. No share authentication or OS mounting. |
| Cloud-synced folder | OS-folder reads plus tested provider residency/conflict-copy metadata. Events are hints; placeholders and unknown cloud residency are metadata-only without selected-file read/hydration authorization. No mandatory cloud account/API. |
| Git remote | Explicit system-Git clone/sync into a visible local working copy, then ordinary local content access. The history owner governs network consent and Git state. |
| S3 | Reserved later capability variation only; no S3 implementation, delta API, or storage-plugin registry in this delivery. |

Never follow an undeclared escaping symlink or admit special files as source bytes.
Non-UTF-8 filenames fail explicitly; regular unknown binary formats remain metadata-searchable.
Recognized or explicitly selected child libraries are boundaries; arbitrary unmarked subfolders remain ordinary folders.
A malformed recognized marker still requires repair/explicit resolution rather than silent parent ownership.
Parent operations exclude child-owned paths; recursive search returns distinct labelled libraries.
Captured work binds the opened root and library identity; root replacement/removal must not redirect work to an ancestor.

Content digest identifies a byte version; source ID identifies an asset; file ID is move/rename evidence.
Qualify file IDs with mount/backend and available volume, generation, or birth-time facts to guard against inode reuse.
Within a backend, reliable continuity plus current observations preserves annotations through moves/renames.
Across mounts, preserve source identity only for an explicit transfer or confirmed association.
Equal digests prove equal bytes, not that two duplicate files are the same asset.
If IDs are unstable/unavailable, retain distinct paths and offer association; never infer a rename from names alone.
Stat snapshots retain size, high-resolution modification/change times, file-ID evidence, provider version, and residency facts.
A same-name new file must not revive a deleted asset's annotations without identity evidence.

## Observation Journal And Rebuildable State

Append one visible JSONL stream per writer at `journal/<writer-id>.jsonl`.
Every record contains `writer_id`, `sequence`, `observation_id`, `operation_id` when applicable, `source_id`, old/new digest and path, `availability`, `evidence_kind`, and `observed_at`.
Digest fields are null for unverified observations; a digest timeline is not retention of historical media bytes.
Operation records also bind intent/affected digests and final outcome/commit where applicable.
Use writer-local monotonic sequence numbers; there is no global ordering, causal clock, consensus, or vector-clock protocol.
Per-writer streams avoid concurrent append races in synced folders.
A truncated final record is recoverable, but retain/report malformed bytes and never silently discard observations.
Do not journal source bodies, query text, raw tool arguments, private keys, or credentials.
Journal append traffic is not an automatic text-commit trigger.
SQLite projections of inventory, event cursors, jobs, and lookup are rebuildable from visible files/journal plus scans.
They are not a hidden annotation authority, and cache eviction cannot delete visible journal history.

## Four Tracking Layers

All four layers are required together.

| Layer | Required behavior |
| --- | --- |
| Verify on read | Before delivering hits or bytes, check current mount availability and source stat/version. Rehash changed/uncertain candidates, withhold stale hits, and recheck after reads for detected concurrent drift. Cached vectors do not make changed originals current. |
| Reliable events | Debounce FSEvents/inotify hints, wait for a quiet period and stable before/after observations, then process. Start/resume catches up or scans when continuity is lost. |
| Reconciliation | Stat-first bounded enumeration and known-descendant inspection; hash new/changed/uncertain candidates or explicit verification requests. Local startup/periodic catch-up; NAS defaults nightly/manual with visible schedule and last-complete time. |
| Cost tiers | Eager metadata, prioritized text extraction, lazy/budgeted idle-time or selected media/ASR/embedding work; pinned/project-priority sources first. Show pending, unsupported, failed, and partial work independently of matches. |

FSEvents persists event IDs with volume/root identity only after the corresponding inventory transaction is durable.
Dropped/coalesced/must-scan/root-change events require affected-tree reconciliation; changed volumes invalidate old cursors.
Inotify has no durable replay; startup, overflow, and watch-limit exhaustion require reconciliation even after a previously healthy watch.
Directory mtime is not proof that descendant content is unchanged.
Prune a subtree only with trustworthy event/delta continuity; otherwise inspect known descendant metadata and perform bounded enumeration.
Coarse timestamps, unreliable IDs, and forced verification enter the hash-candidate set.
Offer full hash verification because restored-stat unobserved edits can defeat cheap freshness checks.
Do not claim stat-only detection of a stat-preserved edit.

Only a complete successful relevant enumeration establishes absence and emits deletion tombstones.
An incomplete, denied, offline, or cancelled scan cannot infer deletion.
Reconnect reconciles tombstones with current identity, not just path names.
Growing files and renamed temporary files remain `writing` until quiet/stable; retry a new version instead of indexing half a file.
Cloud conflict copies are separate assets with an explicit conflict relation; do not auto-merge/delete them or transplant annotations.
Never sniff, hash, or open a cloud-only placeholder merely to identify its type or complete a scan.
Use tested public residency APIs where available; unknown residency on cloud mounts remains metadata-only until explicit authorization.
Selected download/available-offline actions are permitted; recursive mass hydration is never the default.

## Bounded Jobs And Cache

Use one small bounded queue with per-mount concurrency, cancellation, priority, and resource reservations.
A job key binds source digest, recipe, and input dependencies; duplicate delivery is idempotent and newer versions supersede obsolete work.
Use finite classified retries/backoff; offline waits for reconnect, invalid models need intervention, and capacity failures must not spin.
Publish only complete derived generations; interruption preserves the previous generation and truthful coverage.
Interactive exact/regex scans use admitted text/representations, not BM25 candidates, and never synchronously extract a whole NAS.

### Effective Resource Accounting

Use one process-wide memory budget, defaulting to 50% of the physical memory available at process start.
Every job reserves its memory before allocating; charge child-process, runtime, model, and reader-pinned memory to the job that caused those costs.
Keep charges alive while their resources remain live, including after worker completion when readers still pin memory.
When current reservations exhaust the budget, queue work with a visible `waiting for memory` state rather than refusing it or spinning.
Refuse a single job whose required memory exceeds the whole effective budget with a typed error.
Reserve generated storage before writing against the cache volume's available free space, retaining a floor of the greater of 2 GiB and 5% of that volume's capacity.
Physical free-space observations do not themselves settle outstanding reservations or establish that a worker has stopped.
Expose effective memory/storage budgets in status and over MCP, and permit configuration overrides.
Retain existing per-format hostile-input ceilings; this policy introduces no whole-corpus cap.
These are required product defaults and lifetimes, not a claim that a cooperative queue counter physically bounds an opaque processor.

### Private Cache Placement And Lifetime

Resolve an app-owned OS cache root outside every home, mount, cloud-sync folder, and external history store.
If the OS cache root is synced/network-hosted, require an explicit local alternative.
Revalidate overlap when mounts/locations change, rather than trusting only initial configuration.
All extracted text, generated transcripts, clips/keyframes, embeddings, thumbnails/previews, indexes, and private processor temporary output stay there.
Use per-library namespaces, restrictive OS permissions, and visible bounded disk/RAM settings and usage.
Sensitive libraries never share cache namespaces with exposed libraries.
Cache keys are `(content_digest, effective_processor_identity)` with hashed fan-out paths and atomic complete-object installation.
Processor identity includes code/version/options/model/package/space/dimensions/preprocessing and input dependencies.
Corrected transcript digests and embedding-relevant annotations invalidate dependent objects.
A caller accesses an object through its current admitted library/source mapping, never a naked cache hash.
Readers/jobs pin objects; garbage collection deletes only unpinned recognized derived objects and updates coverage after eviction.
Unknown files or symlinks in retired generations remain with cleanup warnings; never broaden cleanup to authored data.
An exhausted budget stops dependent work without deleting originals, annotations, history, or pinned data.
The actual previous complete generation survives failed publication; retirement must respect every active reader pin.

## Safe Writes And Recovery

`apply_text_change(expected,candidate,operation_id)` returns saved, conflict, or indeterminate domain outcomes, mapped by service DTOs.
Expected state includes verified digest and stat/file identity, not mtime alone; compare current bytes before changing existing files.
Serialize omni writers for one home; acquire a fresh admitted owner/generation context for each operation.
Create new files exclusively with no-clobber; import copies and never deletes its source.
Initialization preflights every template destination and writes the manifest last; a failed partial unmarked initialization is reported for inspection before retry.
Import a source named `omni-knowledge.json` as `omni-knowledge.asset.json` so an asset cannot replace the manifest.
Preserve child ownership and destination annotation collisions during explicit transfers.
An explicit transfer preserves annotations; failure removes only its own provably unchanged staged data.
Interrupted staged reservations are inspectable recovery conflicts, never permission to guess and overwrite.
A selected-file inspector reads live properties and authored annotations without loading a full index or hashing source content.
Metadata saving does not synchronously build an index; it reports saved values and pending reconciliation separately.

A cooperative lock plus stat plus unconditional rename is not compare-and-swap against unrelated editors.
Use real conditional-write support where available.
On local filesystems, preserve the displaced target through a no-clobber same-filesystem recovery step before exclusive candidate installation.
Validate the displaced version and final outcome; retain both versions if the displaced bytes differ or another writer creates the destination.
Never overwrite a competitor to simulate rollback, and never retire recovery copies while an external writer may still change them.
For insufficient backend primitives, create an inspectable proposal/conflict file and refuse in-place replacement.
Raw originals are read-only by default.
Unresolved recovery files are visible conflict material, not hidden authored cache.
Record intent and affected digests before multi-file effects; do not claim atomic visibility across files, Git refs, cloud upload, or NAS.
After interruption, inspect actual files, journal, and refs; complete the same operation only when provable, otherwise expose recovery.
Do not blindly replay uncertain writes or create duplicate commits.

For confirmed proposals, derive the file delta from the immutable Git trees of the approved base and candidate.
Require the selected home bytes to match the approved base before capturing native file witnesses.
Install that delta and verify the final journal record against the same History integration and operation ID.
Under the same approval and operation ID, retry installation while Git still proves the exact preparation and every selected file is unstarted, displaced by that operation, or installed by that operation.
Verify the complete set before resuming any file effect.
Bind each independent install copy to a durable native version before its no-replace move so equal bytes on another inode cannot prove installation.
Retain incomplete copy attempts and refuse contradictory evidence.

An accepted read snapshot binds the selected library, the immutable accepted revision and its verified Storage publication record.
Read the page list, page bytes and scope schema from that revision under the current native selection.
Unpublished home edits do not change those bytes.
A Git-only baseline or ref update supplies no published snapshot.
Cooperating readers share the Storage and History proof locks while they verify a snapshot.

Confirmed macOS Trash is not permanent deletion.
It rejects manifests, internal state, symlinks, and child-owned sources, preserves annotations, and reports pending reconciliation.
Library detach removes only the declaration, never the attached originals.

## Pre-release Format And Acceptance

Engineer decision, 2026-11-09: version 1 was a pre-release development format with no installed base; legacy migration is dropped.
Libraries created before `7852835` require a new empty library initialized as version 2 and re-import of their originals.
Keep the old library untouched; version-1 inventory/preview remains readable and native Query or mutation refuses with this re-import guidance.
Do not silently rewrite its marker, move annotations, delete sidecars, or install a migration writer.
New imports write canonical source pointers through the existing owner.

Primary acceptance uses public operations with real disposable files and observable outcomes.
Prove offline is not deletion, rename differs from duplicate content, placeholders remain unopened, and external writer races retain both versions.
Prove cache/history never overlap sync roots, inotify overflow/startup scans reconcile, budget/cancelled work does not publish half a generation, and restart preserves operation identity.
Mac FSEvents, actual cloud residency, and NAS continuity require their own platform observations under product qualification.
No storage-format or documentation gate alone proves those runtime effects.
