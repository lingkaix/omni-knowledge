# Omni Knowledge

Omni Knowledge keeps original files in ordinary folders and returns source-linked search results through a headless CLI and MCP.
The first usable version is qualified on Linux x86_64 from code commit `c330983`.
It covers lexical/BM25 search, Japanese BM25, DOCX extraction, and canonical and legacy MCP.
See the [qualification summary](first-usable-version.md) for the exact artifact and evidence.

## Start On Linux

Use `omni-knowledge-linux-x86_64-n07-c330983.tar.gz` supplied with this version.
Its SHA-256 is `c179f63dc1ebfc86822291a3439bc69fb780ec6b11e08240b3ffd13c4357e217`.
Keep the complete extracted directory, including `parser-worker`, licenses, and notices.

```sh
set -e
OMNI_ARCHIVE=/absolute/path/to/omni-knowledge-linux-x86_64-n07-c330983.tar.gz
printf '%s  %s\n' 'c179f63dc1ebfc86822291a3439bc69fb780ec6b11e08240b3ffd13c4357e217' "$OMNI_ARCHIVE" | sha256sum --check
mkdir -p "$HOME/.local/opt"
OMNI_INSTALL="$HOME/.local/opt/omni-knowledge-c330983"
mkdir "$OMNI_INSTALL"
tar -xzf "$OMNI_ARCHIVE" -C "$OMNI_INSTALL" --strip-components=1
OMNI_BIN="$OMNI_INSTALL/omni"
"$OMNI_BIN" --help
```

The block stops on a checksum mismatch or an existing installation directory.
Initialize a new library and add a small source:

```sh
OMNI_LIBRARY=/absolute/path/to/new-library
"$OMNI_BIN" init "$OMNI_LIBRARY" --name "My Knowledge"
printf '%s\n' '---' 'tags: [research]' '---' '# Hello' 'Hello knowledge library.' > "$OMNI_LIBRARY/raw/hello.md"
"$OMNI_BIN" --root "$OMNI_LIBRARY" index
"$OMNI_BIN" --root "$OMNI_LIBRARY" search knowledge --mode bm25 --tag research --canonical --json
"$OMNI_BIN" --root "$OMNI_LIBRARY" search Hello --mode literal --tag research --canonical --json
"$OMNI_BIN" --root "$OMNI_LIBRARY" add /absolute/path/to/document.docx --tag research
"$OMNI_BIN" --root "$OMNI_LIBRARY" index
"$OMNI_BIN" --root "$OMNI_LIBRARY" search "document phrase" --mode literal --tag research --canonical --json
```

Foreground search in an ordinary library uses the published native corpus; run `omni index` after source edits.
Canonical JSON includes library identity, coverage, and source evidence; omit `--canonical` for the retained result-array format.
Repeated `--tag` filters require every complete tag, ignoring case unless `--case-sensitive` is set.
Markdown front-matter tags and `add --tag` both reach these filters.
Import writes tags to `sources/<source-id>.md`. Keep that filename when you edit annotations. The current path and version come from `journal/tracking.json`.
If Omni stops after withdrawing the last name but before removing a file, a filesystem without birth time or generation cannot prove continuity: the unchanged file gets a new ID and the old links no longer resolve to it.
Use `--mode regex` (or `grep`) for regular expressions and `--mode files` for metadata discovery.
The installed parser succeeded on a small DEFLATE DOCX, refused a new source while its sibling was absent, and succeeded after restoration.
Do not remove the parser for normal use.

## Search local files with ripgrep

Put ripgrep 15.2.0 on `PATH`.
Run `omni --root LIBRARY rg -n 'PATTERN'` for the selected library, or `omni rg -n 'PATTERN' /absolute/library-a /absolute/library-b` for several libraries.
Put Omni's `--root` before `rg` and pass ripgrep options and paths after it.
The command runs ripgrep with absolute original paths, preserves its stdout and uses its exit codes.
Use `omni --root LIBRARY rg --json 'PATTERN'` for ripgrep's native JSON Lines.

Raw sources and ordinary Markdown are searchable.
Omni supplies a temporary ignore file for Markdown pages with invalid or non-current front matter in the library's declared text tree.
If this hides matches, a notice on stderr reports their count.
Add `--no-ignore` or `-u` to include those pages.
The view excludes Git and Omni runtime state and selects nested libraries only when named explicitly.
Options that load external input or launch another command, including `--pre`, `--follow`, `--ignore-file`, and `-f`, return an error.
Use plain `cat` or `sed -n '12,24p'` with the original path printed by ripgrep to read a file or line range.

## Exclude Library Paths From Search

Set `"index_exclude": ["logs", "tools", "wiki/**/*.json"]` in the library's `omni-knowledge.json`.
Omni keeps the originals and prunes matched files from indexing. In the declared text root it still walks matching directories for Markdown pages.
Run `omni --root LIBRARY --json index` to rebuild and see the `excluded` count.
See the [corpus exclusion rules](docs/specs/storage.md#library-corpus-exclusions) for the pattern syntax and counting rules.

## Limit Indexed Text From Generated Files

Omni indexes up to 16 KiB of direct UTF-8 text per JSON, JSONL, or NDJSON file by default.
The original stays listed with its full path, size, and digest.
A truncated representation reports partial extraction coverage.
Set `index_text_limit` in the library manifest to change the byte limit or its extensions.
For a library whose generated reports also use Markdown, include `"md"` in the extension list.
Run `omni --root LIBRARY --json index` to publish the searchable generation.
See the [text prefix policy](docs/specs/storage.md#library-index-text-limit) for the manifest format.

## Connect An MCP Client

Launch the canonical stdio server:

```sh
"$OMNI_BIN" --root "$OMNI_LIBRARY" serve --stdio
```

Give each client the absolute executable path and arguments `["--root", "/absolute/path/to/library", "serve", "--stdio"]`.
This server uses MCP 2025-11-25 and defaults to read-only access.
It exposes the local Skill catalog and can request a separate terminal confirmation to register a raw summary.
See the [direct stdio tools](docs/agents.md#direct-stdio-knowledge-tools) for the capture and Skill workflow.
For existing integrations, `serve-mcp` retains the seven-tool MCP 2024-11-05 interface.
See [agent operations](docs/agents.md) for that compatibility interface.
MCP search returns evidence; it does not generate an answer or validate a source's claims.

## Optional WeMM Setup

Model processing is optional and off by default; normal native search does not load weights or contact an embedding provider.
Real WeMM weights and quality are not qualified, and this artifact has no CLI option to enable the missing native model binding.
Do not put provider settings or weights in the portable `omni-knowledge.json` manifest.

When an approved package exists, the engineer must:

1. Verify its package bytes and manifest against the approved fingerprint, model identity, dimension, and embedding space.
2. Start its provider on the selected loopback endpoint with that package's launch instructions.
3. Complete N03: select the actual opened package and manifest through `NativeLibraryService::select_embedding`, with the existing native owner, provider configuration, and prepaid Work, then connect that selection to foreground refresh/query.
Installing weights or building a compatibility index alone does not make this selection.
4. With that binding installed, run the approved real-weight/quality cases and a native semantic request:

```sh
"$OMNI_BIN" --root "$OMNI_LIBRARY" search "approved quality phrase" --mode semantic --canonical --json
```

Until N03 ships, this request returns `provider_unavailable`.
The [multimodal guide](docs/multimodal.md) describes provider identities, requests, and ASR; historical package measurements do not qualify a new package.

## Build And Install On An Apple Silicon Mac

These steps are for the engineer's acceptance; this version makes no Mac qualification claim.
Use a clean checkout of this version on native `arm64` macOS.
Install Apple command-line tools, Rust 1.99.0 with Cargo, Python 3.11 or newer, and system `ffmpeg`/`ffprobe`.
Run from the repository root, using new stage and installation directories:

```sh
set -e
test "$(uname -s)" = Darwin
test "$(uname -m)" = arm64
export CARGO_TARGET_DIR="$PWD/temp/mac-target"
export CARGO_BUILD_JOBS=2
export LINDERA_BUILD_DICTIONARY_CACHE_DIR="$PWD/temp/mac-dictionary"
python3 tools/kernel-probe/prepare-dictionary.py --cache "$LINDERA_BUILD_DICTIONARY_CACHE_DIR"
cargo build --workspace --release --bins --no-default-features --locked
python3 -B scripts/bundle-headless.py --target aarch64-apple-darwin --stage "$PWD/dist/macos-arm64"
python3 -B scripts/bundle-headless.py --target aarch64-apple-darwin --stage "$PWD/dist/macos-arm64" --verify
mkdir -p "$HOME/.local/opt"
OMNI_MAC_INSTALL="$HOME/.local/opt/omni-knowledge-c330983"
mkdir "$OMNI_MAC_INSTALL"
cp -R "$PWD/dist/macos-arm64/." "$OMNI_MAC_INSTALL/"
OMNI_BIN="$OMNI_MAC_INSTALL/omni"
"$OMNI_BIN" --help
```

The initial checks stop on another OS or an x86_64/Rosetta shell.
The stage must contain distinct sibling executables `omni`, `parser-worker`, and `omni-fsevents`.
Cargo can fetch locked registry dependencies; the verified dictionary cache is only a build prerequisite.
See [toolchain setup](docs/toolchain.md) and [packaging](scripts/README.md#headless-product-archive) for details.

Mac acceptance checklist:

- Repeat the new-library, BM25, literal, and DOCX checks above with the installed Mac executable.
- Run `cargo test -p knowledge-local --test fsevents_native --no-default-features --locked -- --test-threads=1` for real FSEvents callbacks, root drift, deadlines, and helper collection.
Require the actual native test to pass; a zero-test Linux run is not Mac evidence.
- Connect both Claude and Codex clients to that installed executable with `serve --stdio`; check discovery, search evidence, errors, and the default read-only boundary.
- If choosing automatic speech recognition (ASR), follow the [pinned setup and real-model opt-in](docs/multimodal.md#asr-setup-and-evidence), including `actual_local_asr_recognizes_known_speech`.
Record it as unrun if not chosen; ordinary tests do not qualify real speech recognition.

## Validate an OKF page

Run `omni --root LIBRARY --json validate pages/PAGE.md` to check a concept, directory index, or update log.
Add `--authoring` to apply the project's opt-in requirements when writing a page.
Validation leaves the source files and index intact.
See [local OKF validation](docs/specs/storage.md#local-okf-validation) for scope IDs, schemas, citations, and diagnostics.

## Propose and publish an OKF page

Select a private local directory for History outside the library, derived cache, and synchronized folders.
Set `OMNI_HISTORY_ROOT` to that directory or use the OS user-data location under `omni-knowledge/history`.
Put a private bare copy of the intended Git baseline at `$OMNI_HISTORY_ROOT/<library_id>`.
Use a baseline whose tracked authored files match the library home.
In the curator terminal, bind it once with `omni --root LIBRARY history-bind --baseline refs/heads/main --name NAME --email ADDRESS --unsigned`.
This local setup selects unsigned History explicitly and returns the accepted base commit.

Keep the proposed bytes in a separate local file.
Run `omni --root LIBRARY propose PROPOSAL pages/PAGE.md --operation-id DRAFT --base BASE --file CANDIDATE`.
Use `wiki/PAGE.md` when the library manifest selects `text_root: "wiki"`.
For an OKF 0.3 page, submit the complete earlier accepted file at its original path to preserve its attribution.
Keep the local Git store intact.
If a proposal stops before publication, retry with the same operation, proposal, actor, base, path and file bytes.
Use `omni --root LIBRARY proposals` to list pending proposals and `omni --root LIBRARY proposal-diff PROPOSAL` to inspect the full patch.
Pass the response's `base`, `candidate`, and `diff_digest` to `omni --root LIBRARY publish PROPOSAL --operation-id INTEGRATION --base BASE --candidate CANDIDATE_COMMIT --diff-digest DIGEST`.
The curator confirms the displayed patch in the controlling terminal.
Keep the same integration ID and exact tuple when retrying a publication.
The curator can retry an interrupted install when Storage can prove every file state from the retained operation evidence.
If pre-install staging returns `Recovery` before any file displacement, use a new integration ID with the same still-current proposal tuple.
The saved result includes the commit ID and whether the current home still matches that publication.

## Search published pages

For a governed library, `omni search` uses the accepted page and scope-schema bytes.
Live edits become searchable through curator publication.
Use `--include-inactive` to inspect readable pages outside the active lifecycle.
Use `--include-sources` to include readable raw originals and source pointers with the `ungoverned_source` label.
Current access restrictions apply to either option.
The governed search host selects one published library per request.
It examines up to 1,000 entries and 8 MiB of input under a 4 MiB lexical projection limit.

## See which pages link to a page

Run `omni --root LIBRARY read PAGE_ID --json` with a logical ID such as `team/guide`, without the text root or `.md`.
`facts.linked_from` lists the readable pages that link to this page.
To follow a link at the same publication, use the entry's `page_id` and add `--revision` with the returned `notebook_revision`.
Current access restrictions still apply to both pages.

## Assemble rules for a task

Run `omni --root LIBRARY rules --applies-to SUBJECT... --budget-bytes 4096 --json` to retrieve whole applicable Rules from the accepted publication.
Start the brief only when the command succeeds and returns `complete: true`.
For [scoped guidance](docs/specs/search.md#scoped-guidance), run `omni --root LIBRARY rules view --path src/a/new.rs --role builder --type repair --phase derive --json`. Use `apply` to include matching examples.
Read omitted bodies with `omni --root LIBRARY read PAGE --revision OID --json` at the returned notebook revision and verify their digests.
Use `omni --root LIBRARY health --json` to inspect maintenance counts.
See the [rule push and health contract](docs/specs/search.md#governed-rule-push-and-health).

## Known Limits And Open Items

- Explicit local lexical indexing streams the inventory and bounded text shards under a 512 MiB working-memory ceiling.
It has a 600-second deadline across reconciliation and native publication.
Query has a separate 2 GiB aggregate read budget.
Text extraction uses an independent 8 MiB input and decoded-text limit.
The index report includes a bounded summary of extraction warnings, and canonical search carries source coverage.
- There is no persistent CLI watch daemon; the native FSEvents API still needs Mac acceptance.
- libraries created before 7852835 are pre-release format: re-run init and re-import.
Initialize a new empty library and re-import the originals; the old library remains untouched and readable for inventory/preview.
Version-1 native Query and mutations refuse; no migration is planned.
- New libraries use version 2 with `pages/` and canonical `sources/` pointers.
The retained `metadata` editor and generic source-details adapter are not ported; edit visible pointer annotations directly.
Legacy MCP `read` returns bounded text and the same canonical source annotations as Query, including tags and the source-pointer path.
Optional source facts remain null where Query has no admitted observation.
- N03 remains the engineer's optional model selection/real-weight/quality item; N04 remains native Mac, client, and optional ASR acceptance.
Neither blocks this qualified Linux first usable version.
- GUI milestone M7, Linux ARM64, physical resource qualification, and complete implementation of every catalogued command are outside this qualification.
- Dependency notice gaps remain recorded in the archive; public distribution, notarization, and compliance certification are not claimed.

Back up originals, `omni-knowledge.json`, `pages/`, `sources/`, and other authored files, including the journal; generated indexes can be rebuilt.
Read [storage and recovery](docs/specs/storage.md) for the format, [the desktop guide](docs/gui.md) for the retained GUI, and [the documentation map](docs/README.md) for contracts.
Contributors start with [AGENTS.md](AGENTS.md) and [CONTRIBUTING.md](CONTRIBUTING.md).
Original code uses [Apache-2.0](LICENSE); third-party components and [foundational source articles](assets/foundations/README.md) retain their licenses and provenance.
See the [FFmpeg packaging boundary](docs/dependencies.md#ffmpeg-packaging-boundary) before distribution.
