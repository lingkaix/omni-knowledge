# Omni shell

NSH 0.8.1 window for Omni Knowledge. The crate is `shell/`. It shows one window and a placeholder page. It does not browse, edit, import, or publish.

`nsh package` in `shell/` builds the Linux directory and `.tar.gz`, and the macOS `.app`. The workflow `.github/workflows/omni-ui-shell.yml` wraps the `.app` in an unsigned ad-hoc disk image and does not launch the Mac app. Linux linking needs WebKitGTK 6.0.

The download directory contains both archives, `LICENSE`, `NOTICES.txt`, `LAUNCH.txt`, and `SHA256SUMS`. Check it from that directory with `sha256sum -c SHA256SUMS`. The launch line names one library root: `OmniKnowledge --root /absolute/path/to/library`. This reader hides Import and Edit.

`OmniKnowledge --root` selects that root for the packaged shell. The page reads `raw/hello.md` and shows it as `ungoverned_source`. A file under the declared text root is not read and is not labeled published. `linux-packaged-bridge` launches the Linux ELF under Xvfb. `OMNI_BRIDGE_DISCONNECT` makes that job fail.

Grep and tag intersection call native search for this library. A hit is a native grep file that has every requested tag. The reply reports the native limit and coverage. The reader does not scan bodies or parse tags. The lifecycle field filter stays off the page until the query projection exists, and only then does it call the query owner.

Refresh calls the native refresh owner for this library. Embeddings stay off. The reader does not build an index. A refresh that hits the native wall-time budget is incomplete, and search keeps serving the previous generation.
