# Knowledge Storage

`Store::apply_confirmation` routes an exact History approval through the existing no-clobber installer and journal using its original operation ID.
On retry, it checks the full affected set against the retained Git preparation and native install evidence before resuming.
`Store::accepted_snapshot` verifies the current accepted publication under shared Storage and History locks.
The snapshot pins its page and scope schema reads under the selected native scope and claim.
The snapshot exposes bounded body reads and projects hidden unresolved Observation holds only onto admitted targets.
A subject pin uses the exact accepted target bytes, even if the live page has changed.
It supplies the selected manifest text root for resolving page IDs and link targets.

This crate owns home bytes, visible writer observations and inspectable same-filesystem recovery under the [storage owner](../../docs/specs/storage.md).
It consumes the existing process admission account and [local Git seam](../knowledge-history/README.md); it is neither authority nor another annotation/Git/resource engine.
Native authorized context comes from the actual service owner, never a manifest declaration, wire boolean or recovery record.
The [M1 native consumer freeze](m1-interface.md) gives compatible compiled calls and exact migration notes for the seven corrections of review subject `24f1d9f3535f3d932b8858883a0099bd2bd2a31d`.

`okf` checks caller-supplied page and schema bytes against the [local OKF contract](../../docs/specs/storage.md#local-okf-validation) for both retained OKF 0.2 (`openkit-knowledge-profile-v1` / `openkit-scope-knowledge-schema-v1`) and shared OKF 0.3 (`openkit-knowledge-profile-v2` / `openkit-scope-knowledge-schema-v2`) bundles.
The default entry points stay pinned to OKF 0.2; callers validating or projecting an OKF 0.3 bundle select `Convention::V0_3` explicitly through the `*_with_convention` functions and supply bundle link checks.
`AcceptedSnapshot::hidden_conflict_targets_with_convention` projects hidden unresolved Observation holds under the caller's admitted convention.
`okf::prepare_page_attribution` returns the exact candidate text and the automatic changes to a human submission.
It preserves unrelated bytes and refuses a substitution that cannot be confined to the owned values.
Non-human proposals retain their canonical encoding for History retries.
The attribution owner and `okf::assert_no_agent_human_verified_change` enforce the [actor and verification rules](../../docs/specs/storage.md#local-okf-validation) before diffing.
The validator reports conformance and never installs or rewrites bytes.
The body editor uses `okf::authored_header` to compare exact front matter, including delimiters and line endings.

## Durable Encodings And Safe Boundary

Visible `journal/<writer-id>.jsonl` records use `format_version: 1` with writer-local canonical decimal-string sequence numbers.
Every record contains writer_id, sequence, observation_id, nullable operation_id/source_id, nullable old_digest/new_digest and old_path/new_path, availability, evidence_kind and UTC observed_at.
Operation records additionally bind the immutable normalized intent digest, Git candidate and outcome.
No source bodies, query strings, raw arguments, credentials or signing keys are journal fields.
A truncated/malformed final record is preserved and reported; appending never silently repairs or discards it.

`journal/recovery/<operation-hash>/intent.json` is visible recovery evidence, not a second authored authority or permission store.
Its explicit version-1 encoding binds the operation, writer, normalized intent digest, selected root/policy revision, exact Git base/destination and each selected path's expected native version/new digest.
Confirmed integrations also retain the exact approved proposal tuple in the optional `confirmation` field.
Use a reader that supports this field to recover a confirmed integration.
`prepared.json` retains the actual Git owner's immutable preparation; `begin.json` and `saved.json` contain writer, offset, length and SHA-256 proofs of exact synchronized visible journal records.
Inspection reconstructs the normalized candidate intent and compares actual Git facts; sidecar declarations alone cannot manufacture a save.
Exclusive text-save `new-N` files contain exact staged candidate bytes independently from editable home inodes; exclusive `old-N` names retain displaced originals on the SAME home filesystem.
Only the selected operation's candidate is copied to an independent install inode, then installed by no-replace rename; simultaneous copy costs are pre-admitted, and partial copies remain visible for inspection.
Unknown recovery files and contradictory facts require inspection, never deletion or adoption.
A successful save requires actual matching home bytes, actual Git publication and a synchronized visible final journal record; Git Published alone is not saved_local.
The completion receipts `saved.json` and `initialized.json` are written as a synchronized private attempt, then renamed without replacement, so a stop never leaves a partial receipt at the final name.
A present receipt counts only after it verifies against its journal record; then no second terminal record is appended. A receipt that fails verification returns `Recovery` and stays unchanged; the [storage owner](../../docs/specs/storage.md#safe-writes-and-recovery) states the operator steps.

Prepare records visible intent before effects, stages exact candidates exclusively and prepares the immutable Git operation.
Install checks expected full SHA-256 plus native identity/stat, rechecks live claim and current policy immediately before displacement, moves the selected old entry into a no-clobber recovery name, rechecks the displaced bytes and installs the candidate exclusively.
The installer synchronizes an independent `copy-new-N-<id>` and records its native version in `install-N.json` before the exclusive move.
Retry reuses a recorded copy only when its identity and bytes match.
An incomplete attempt without a published copy record stays visible while retry makes a fresh copy from intact `new-N` evidence.
Confirmed mid-install recovery requires the recorded inode to prove an already installed replacement or addition.
The complete legacy `installed` marker remains valid with matching current bytes.
Publication re-admits every intent path against current exclusions, selected text root and raw-write policy before Git/native effects, including proposals.
A competing destination is never overwritten, and no automatic rollback can overwrite a later writer.
An interrupted/conflicting operation retains original, competing and candidate versions with typed recovery facts.
Inspect observes facts without replay; resume/install/publish are explicit operations under fresh current admission.
The mechanism does not promise atomic multi-file/filesystem/Git publication or immutable behavior against a malicious same-UID directory mover.

Published OKF inspection returns validated subject and supersession fields, normalized Markdown page links, and optional enforcement and review facts for the native corpus projection.
The link checker shares one probe per local target across Markdown, source resources and succession, but returns only authored links and local page resources in `local_links`.
Current access and cross-page conflict holds remain with the selected read owner.

## Current Native Owner And Costs

The selected root is bound by no-follow descriptor identity and rechecked; exclusions and child markers are boundaries, including malformed markers.
Raw-original mutation is disabled by default; explicit import copies to an exclusive destination and never deletes or overwrites its source.
An imported basename omni-knowledge.json becomes omni-knowledge.asset.json.
Initialization preflights all destinations, records intent and installs the manifest LAST; failed partial unmarked initialization is reported rather than cleaned broadly.
Unknown authored manifest/frontmatter extensions are not reserialized by the byte installer; callers supply only the explicitly approved delta.

Text operations borrow the existing jobs Claim and a matching Key from the SAME process Account.
An explicit scratch reservation is split from that claim before allocation and can rejoin only that exact still-live claim generation without releasing aggregate charge; caller-owned input/result and Git child/index/object costs remain covered by the parent's admitted costs.
Complete metadata costs are checked before collection, sorting or cloning, and duplicate inspection destroys the outer temporary buffers before returning the loan.
The exact claim generation/key is checked for cancellation and supersession between controlled reads and effects, without settling unfinished resources.
Initialization/import use Preflight with an actual BeforeVerification holding and finite Core Budget, without inventing a verified original or a source job key.
The caller retains that holding through owned template/source/result lifetimes.
Storage work ceilings, monotonic deadlines and native buffers are checked; holding drop never stands for child termination.
Authored home/recovery bytes are not misrepresented as generated cache-volume bytes; generated processing writers use the account's selected-volume promises separately.
No opaque parser/RSS/watchdog or physical filesystem quota guarantee is invented.
M6/root startup must establish Account before actual callers; no second empty pool is created on NotStarted.

## Initialization And Import Encoding

`init.json` and `import.json` use explicit format_version 1 and kind init/import, operation/library/writer/root identities, and selected files with path, nullable digest and exact length.
The import source_stamp is unverified native metadata only: device, inode, length, mtime seconds/nanoseconds, then ctime seconds/nanoseconds; it is never a fabricated verified digest.
Initialization stages exact supplied bytes in new-N files and validates supported marker bytes with Core without reserializing their metadata projection.
`stage_initialization` changes no home payload; initialize runs a newly staged operation, while resume_initialization explicitly verifies retained stages and installs the root manifest last.
`initialized.json` proves the final initialized journal record; this does not claim a Git commit or saved_local.
Import hashes actual copied bytes into verified.json, installs exclusively, and writes imported.json with actual destination Version and final journal proof.
The final visible import record binds the actual new path/digest; inspection checks it against current native inode/stat/bytes without copying again or associating a different original by digest.
Duplicate/partial initialization or import is an explicit conflict/inspection path, never implicit replay.
No original or unknown recovery artifact is deleted.

## Tracking And Verification

Native watches are hints, not content/version or absence evidence.
Startup/lost continuity/overflow triggers bounded current-source reconciliation, and only a complete successful relevant scan may infer deletion.
Qualified inode and birth or generation evidence support continuity. A device number, digest, bare inode or restored mtime cannot establish a move or a loss.
Previous complete generations and live pins remain the cache owner's responsibility; this module never evicts them to obtain capacity.
Builder checks use actual private files, competing native destinations, interrupted/reopened operations and real Git; they are not independent admission/durability acceptance.
The local adapter supplies admitted full-source verification, admitted stat-first enumeration and the shared inotify/FSEvents watch interface.
`Store::reconcile_watched` acknowledges only a complete reconciliation without intervening hints. Startup always reconciles without assuming event continuity.

## File State

`tracking` alone reads and replaces `journal/tracking.json`. It is authoritative, not cache data.
`Store::reconcile_local` groups hard links only when birth time or generation qualifies the inode. Without that evidence each name has a separate ID and separate notes.
It matches qualified file evidence before unclaimed names. Several competing files without an evidence winner cannot inherit one ID. Equal bytes never transfer an ID.
The state contains the library ID, generation and records sorted by source ID. The first name is the stat path. `links` holds the remaining names in order. A nullable digest belongs to that stat.
`Reconciled` reports failed and deferred body checks for the call. Its paid refusal list prevents an extractor from retrying a denied read during the same refresh. A change in the caller's budget does not change the stored digest or generation.
Unobserved names reserve their ID. A confirmed vacancy ends the name's claim even without full coverage. Only full coverage can retire the ID.
Writers share the home lane. They sync and rename a whole replacement only on change and sync the directory. Only the next writer reclaims interrupted scratch.
A nonempty operation stream without file state requires conversion or restoration. The product does not decode old tracking streams.
`Store::snapshot` reads an immutable descriptor under live selection and exclusion checks. The consumer retains the paid view and checks for a newer selection before continuing. The state size, not the number of past runs, determines working memory.
`Store::with_tracking_effect` protects explicit creates and removals. It accepts owned originals outside `raw/` under explicit original-write admission, without changing the publication path list.
A removal uses the same matching rules under the same lane before it withdraws the actual held file. Its metadata walk does not read source bodies.
Every walk checks the selected marker and applies `index_exclude` in addition to the caller's access restrictions. An excluded target of a direct action joins that walk by its exact name. Its siblings remain unobserved.
`Store::reconcile_original` returns only the imported name's row for pointer creation. It does not add that name to the corpus. A direct `snapshot` follows its own read admission and can inspect tracked originals outside the corpus.
A missing last claim remains unavailable until complete reconciliation proves the result. A deleted ID is not a candidate for name matching.
If a stop precedes removal, an untouched original can recover its ID only with birth or generation evidence. Otherwise its old ID stays deleted and the file gets a new ID.

## Retained Root Adapter And Migration

Root storage.rs now routes JSON writes through native expected-version/no-clobber installation, and resident snapshots retain same-account memory through the last Arc reader.
Cold manifest decoding caps actual held-FD consumption at its pre-admitted encoded extent before parsing, even when an in-place writer grows the file.
Actual index builds reserve complete working memory and generated-volume promises before construction, and reconcile completed output bytes.
Enclosing builds lend their actual holding to JSON writes rather than double-charge the same generated output.
Authored metadata recovery remains visible; derived index JSON recovery is outside the home on the selected same native volume.
The retained v1 index layout is not silently converted, and auxiliary JSON publication does not claim v2 Git saved_local.
Auxiliary JSON streams through a fixed buffer and synchronizes the candidate before checking its version and installing it.
Read-only migration_inventory reports Core marker interpretation, pages/wiki conflicts, known legacy indexes/sidecars and unknown preserved state.
It performs no migration, deletion, secret lookup, configuration/account action or unknown-state adoption.

The composed Git seam includes correction 2c86db624bc705343e51483b70f087588b29ad4a; the native writer's earlier frozen seam remains historical evidence.
Native FSEvents now has an explicit locked macOS binding and a real native-only delivery test.
Native macOS compilation/execution and consequential independent review remain qualification gaps, not Linux-derived successes.
See the [M1 change record](../../docs/changes/2026-11-05-m1-storage.md) for exact gates, remaining integration ownership, historical ENOSPC receipts and later actual positive Linux event/resource-lifetime passes without limit changes.

Persisted Storage `Intent.root`, `Version.device`, and bootstrap `Payload.root` records use `knowledge_core::volume::durable_identity` (`fstatvfs().f_fsid` on Linux btrfs, native `st_dev` elsewhere), while within-command containment and race checks continue to compare live `st_dev`.
