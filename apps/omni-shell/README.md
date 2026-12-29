# Omni shell

The NSH 0.8.1 window embeds the React reader and its stylesheet on Linux and macOS.
The WebView loads only the two packaged assets through the native URL scheme.
The [desktop design guide](../../DESIGN.md) defines presentation and keyboard behavior.

## Open a library

Run `OmniKnowledge --root /absolute/path/to/library` to select a library for one launch.
Without that option, the shell uses `OMNI_LIBRARY`, then the last successful folder choice.
File → Open Library and **Switch library** use the same native folder picker.
The picker validates a library before opening it. It never creates one.
Cancel keeps the original library. A failed switch shows the reason without unloading the editor.

The shell stores the last choice in `library.json` under the application support directory.
On macOS, this is `~/Library/Application Support/dev.omniknowledge.shell/`.
On Linux, this is `$XDG_CONFIG_HOME/dev.omniknowledge.shell/` or `~/.config/dev.omniknowledge.shell/`.
A switch rejects old requests and clears visible content.
An interrupted draft stays in window memory with its original root, library ID, page, revision and line endings.
Reopen that page to restore a draft after access and identity checks. Closing the window discards the drafts.
The browser adapts the shared knowledge browser's request scopes and multiline input from the [pinned source](reader/PIN).
The latest selection retires both success and failure of older requests. A late write can settle without replacing newer typing.
The editor keeps each original line ending separately from the displayed lines.

## Read and search

Browse direct children, including the declared `pages/` or `wiki/` root.
The bridge obtains governed pages from accepted History and labels other admitted text as a source.
Facts and History use the selected page. History omits author and committer identities.
Earlier revisions remain read-only and require current access.
Formatted reading keeps the original header out of the prose. It does not load external images or execute HTML.

Use the same search field for full text, regular expressions, literal text, filenames and exact tags.
Separate alternatives with commas. **Require all tags** applies before the native result limit.
The desktop starts with eligible governed pages. Include sources or inactive pages explicitly.
The results show the applied conditions and coverage. **Clear search** returns to the tree.
Only **Refresh index** requests a lexical refresh. Embeddings stay off. An incomplete refresh does not publish a replacement generation.
Choose System, Light or Dark under **Settings**. The choice lasts for the window.

## Native actions

The downloaded reader has no Edit or Import control.
A separate editor build uses a native file picker to copy one bounded file into `raw/` through the existing import owner.
A collision leaves the existing original intact. A successful copy opens the actual parent. Indexing is separate.

The native host must advertise a complete eligible page and a byte-preserving writer before the editor can offer Edit.
The shell keeps native Edit disabled pending that writer integration under [the Save contract](../../DESIGN.md#96-edit-and-conflict-omni).
The editor stages the exact draft and accepted base. Only the native Save control or its menu shortcut can authorize publication.
The same selected bridge library binds and consumes that command once. Incoming page messages cannot approve a write.
A conflict retains the draft. Compare the winning revision before reconciling.
The success receipt identifies the accepted revision, content digest, whether it changed and the automatic marks supplied by the writer.

## Build the two editions

Use Node.js 26 with esbuild 0.28.2, React and React DOM 19.3.1, Scheduler 0.28.0 and Marked 18.0.11.
Make those exact modules available to Node through the module search path or `NODE_PATH`.
From the repository root, run `node apps/omni-shell/reader/build.mjs OUTPUT_DIRECTORY` with a disposable directory for a local check.
The build reads `reader.tsx` for both editions and resolves the editor capabilities only in the editor build.
It embeds the repository mark and [dependency notices](reader/THIRD_PARTY.md). No network fetch is needed at runtime.
Only the final integration build writes `reader/dist`. Update the successor hash in `reader/PIN` and the matching pin in `page/src/lib.rs` from the final `KnowledgeBrowser.tsx`.

In `shell/`, run `nsh package` for the reader or `OMNI_SHELL_EDITION=editor nsh package` for the editor.
Linux linking requires WebKitGTK 6.0. The [shell workflow](../../.github/workflows/omni-ui-shell.yml) packages a Linux archive and an unsigned macOS disk image per edition.
The reader download includes checksums and the launch line. Run `sha256sum -c SHA256SUMS` in the download directory.
The Linux packaged bridge check uses a synthetic library under Xvfb. Only `OMNI_BRIDGE_PROOF` requests the fixture echo.
The disconnected run must fail to receive that echo. `OMNI_STYLE_PROOF` checks the live grid and search field.
These checks do not establish native input or macOS behavior.
