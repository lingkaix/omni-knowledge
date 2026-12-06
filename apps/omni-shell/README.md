# Omni shell

The `shell/` crate runs the NSH 0.8.1 reader window for Omni Knowledge and sends its messages through the selected-library bridge.
The shell loads an inline HTML document and serves the compiled reader JavaScript and CSS through NSH's WebView URL-scheme handler on Linux and macOS.
The handler reads the exact bundle bytes embedded in the binary and can serve only those two assets.

`nsh package` in `shell/` builds the Linux directory and `.tar.gz`, and the macOS `.app`. The workflow `.github/workflows/omni-ui-shell.yml` wraps the `.app` in an unsigned ad-hoc disk image and does not launch the Mac app. Linux linking needs WebKitGTK 6.0.

The download directory contains both archives, `LICENSE`, `NOTICES.txt`, `LAUNCH.txt`, and `SHA256SUMS`. Check it from that directory with `sha256sum -c SHA256SUMS`. The launch line names one library root: `OmniKnowledge --root /absolute/path/to/library`. This downloaded reader hides Import and Edit. The separate editor bundle shows both controls; the packaged reader URL handler does not serve that bundle.

`OmniKnowledge --root` selects that root for that launch. Without `--root` or `OMNI_LIBRARY`, the shell reopens the library last chosen in its native folder picker. If none is remembered or it cannot be loaded, the shell shows an Open library screen. The File menu's Open Library item and the page's Switch library button open the picker again. Picker choices are remembered in `library.json` under the platform application-support configuration directory (`~/Library/Application Support/dev.omniknowledge.shell/` on macOS, `$XDG_CONFIG_HOME/dev.omniknowledge.shell/` or `~/.config/dev.omniknowledge.shell/` on Linux). A load failure names the path and whether it is missing, is not an Omni library, or has no permission.

When a different valid library is chosen, the shell tells the already loaded reader the new canonical root instead of depending on a page navigation. The reader rejects unanswered requests from the old root, clears the list, search, selection, and editor state, and loads the new root. An unsaved editor draft stays only in memory under the root and page where the edit began; returning to that root and reopening the page restores it with its original accepted revision, so a later save cannot cross into the other root. Closing the window discards it.

The shell supplies the semantic color variables and system font required by the shared knowledge component stylesheet. The packaged Linux bridge proves from the running WebView that `reader.css` computed the shared grid and control styles; a missing stylesheet or missing host variables fails that job.

The browser lists direct folder children rather than flattening the library. It opens `raw`, the declared text root, and their child folders through native Browse. Internal writer state such as `journal` is not a browsable document. The page reads `raw/hello.md` and shows it as `ungoverned_source` when a library is open. A file under the declared text root is not read and is not labeled published. `linux-packaged-bridge` launches the Linux ELF under Xvfb. `OMNI_BRIDGE_DISCONNECT` makes that job fail.

In the editor bundle, Import copies a browser-selected file through the same in-process bridge into the existing native `KnowledgeBase::import` owner. The browser sends exact bytes as hexadecimal inside the existing bounded message; the bridge stages them only in the library's private journal area before calling that owner. The owner copies the file into `raw/` without overwriting. A same-name import is refused and the pre-existing original remains byte-for-byte intact. After a successful import the component refreshes and opens the real `raw` parent instead of inserting the node into whichever authored folder or search result is visible.

Grep and tag intersection call native search for this library. A hit is a native grep file that has every requested tag. The reply reports the native limit and coverage. The reader does not scan bodies or parse tags. The lifecycle field filter stays off the page until the query projection exists, and only then does it call the query owner.
A grep with no tags returns each file that contains the text and omits each file that does not.
Tag intersection keeps a file that has every requested tag and omits a file that misses one.

Refresh calls the native refresh owner for this library. Embeddings stay off. The reader does not build an index. A refresh that hits the native wall-time budget is incomplete, and search keeps serving the previous generation.
The Settings screen's Refresh index control is that call. A complete refresh shows the published file count, and a file written after the previous generation becomes searchable only then.

The editor's native Save action can bind an exact `saveText` message with `ui_bridge::bind_curator` on the selected bridge library.
Send the approved message to `ui_bridge::answer` with `library_id`, the logical `page_id` from the published read, `expected_version` set to the accepted OID, and `body` set to the full authored Markdown.
The writer validates the complete frontmatter and body candidate and applies changed bytes through the confirmed History and Storage integration.
The reply reports the accepted `version`, its `content_digest` and whether it `changed`.
A stale save returns `kind: "version-conflict"`, `currentVersion` and the unchanged draft.
The reader build keeps Edit hidden. A WebView message cannot issue native approval.

Selecting a row also sends the read-only `history` page message for that path.
For an accepted page, the reply rows contain only `commit`, Unix `time`, and affected `paths` from the existing History owner.
The fixed outcomes `absent`, `denied`, and `failed` stay distinct on the bridge and in the History panel.
Author and committer names and emails never enter the bridge payload or the panel.

## Reader bundle rebuild

The compiled bundles are committed because the shell embeds their exact bytes. Use the pinned module cache, then run esbuild from `reader/` with `reader.tsx` as the entry, `--bundle --minify --format=iife --platform=browser --jsx=automatic`. Build `dist/reader.js` with `capabilities.ts`, temporarily copy `capabilities.editor.ts` over that module for `dist/editor.js`, restore the reader capability file, and remove the duplicate `dist/editor.css` esbuild emits. After changing `KnowledgeBrowser.tsx`, update the `successor-browser` SHA-256 in `reader/PIN` and the matching HTML pin in `page/src/lib.rs`.
