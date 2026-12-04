"""Checksums, notices, and the one-root launch line for the shell download.

The script copies the project license unchanged. Dependency lines keep the
lockfile name, version, and checksum. They do not add license text.
"""

from __future__ import annotations

import hashlib
import sys
from pathlib import Path

ARCHIVES = (
    "OmniKnowledge-linux-x86_64.tar.gz",
    "OmniKnowledge-macos-arm64-unsigned-adhoc.dmg",
)
PUBLISHED_ROOT = "/absolute/path/to/library"


def launch_line(root: str) -> str:
    """Return the one command that starts the shell on one absolute library root."""
    if not root.startswith("/") or any(character.isspace() for character in root):
        raise ValueError("the launch line needs one absolute library root")
    return f"OmniKnowledge --root {root}"


def notices(lock_text: str) -> str:
    """Name the reader limits and each locked package."""
    lines = [
        "Omni Knowledge shell reader.",
        "Import is hidden.",
        "Edit is hidden.",
        "Project license: LICENSE",
        "",
    ]
    for name, version, checksum in _packages(lock_text):
        if checksum is None:
            lines.append(f"{name} {version}")
        else:
            lines.append(f"{name} {version} {checksum}")
    lines.append("")
    return "\n".join(lines)


def assemble(dest: Path, lock: Path, license_path: Path, root: str) -> None:
    """Add the license, notices, launch line, and checksums to a directory that already holds both archives."""
    dest = Path(dest)
    for name in ARCHIVES:
        path = dest / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"missing archive {name}")
    license_bytes = Path(license_path).read_bytes()
    if not license_bytes:
        raise ValueError("LICENSE is empty")
    (dest / "LICENSE").write_bytes(license_bytes)
    (dest / "NOTICES.txt").write_text(notices(Path(lock).read_text(encoding="utf-8")), encoding="utf-8")
    (dest / "LAUNCH.txt").write_text(launch_line(root) + "\n", encoding="utf-8")
    pin = Path(__file__).resolve().parent.joinpath("reader/PIN")
    (dest / "READER_PIN.txt").write_text(pin.read_text(encoding="utf-8"), encoding="utf-8")
    write_sums(dest)
    verify(dest)


def write_sums(dest: Path) -> None:
    """Write SHA256SUMS for every regular file in dest except the checksum file."""
    names = sorted(
        path.name
        for path in dest.iterdir()
        if path.is_file() and not path.is_symlink() and path.name != "SHA256SUMS"
    )
    rows = []
    for name in names:
        digest = hashlib.sha256((dest / name).read_bytes()).hexdigest()
        rows.append(f"{digest}  {name}")
    (dest / "SHA256SUMS").write_text("\n".join(rows) + "\n", encoding="utf-8")


def verify(dest: Path) -> None:
    """Recompute every listed file. A changed byte, a missing file, or an extra file fails."""
    text = (dest / "SHA256SUMS").read_text(encoding="utf-8")
    listed: dict[str, str] = {}
    for line in text.splitlines():
        digest, separator, name = line.partition("  ")
        if separator != "  " or len(digest) != 64 or any(character not in "0123456789abcdef" for character in digest):
            raise ValueError("checksum line is not sha256sum form")
        if name in listed:
            raise ValueError(f"duplicate checksum entry {name}")
        listed[name] = digest
    present = {
        path.name
        for path in dest.iterdir()
        if path.is_file() and not path.is_symlink() and path.name != "SHA256SUMS"
    }
    if set(listed) != present:
        raise ValueError("checksum list does not match the download directory")
    for name, digest in listed.items():
        path = dest / name
        if path.is_symlink() or not path.is_file():
            raise ValueError(f"checksum path is not a regular file: {name}")
        actual = hashlib.sha256(path.read_bytes()).hexdigest()
        if actual != digest:
            raise ValueError(f"checksum mismatch: {name}")


def _packages(lock_text: str) -> list[tuple[str, str, str | None]]:
    found: list[tuple[str, str, str | None]] = []
    name: str | None = None
    version: str | None = None
    checksum: str | None = None
    inside = False

    def finish() -> None:
        nonlocal name, version, checksum, inside
        if inside and name is not None and version is not None:
            found.append((name, version, checksum))
        name = None
        version = None
        checksum = None
        inside = False

    for line in lock_text.splitlines():
        if line == "[[package]]":
            finish()
            inside = True
            continue
        if not inside:
            continue
        if line.startswith("name = "):
            name = _quoted(line.removeprefix("name = "))
        elif line.startswith("version = ") and version is None:
            version = _quoted(line.removeprefix("version = "))
        elif line.startswith("checksum = "):
            checksum = _quoted(line.removeprefix("checksum = "))
    finish()
    found.sort()
    return found


def _quoted(value: str) -> str:
    if len(value) < 2 or value[0] != '"' or value[-1] != '"':
        raise ValueError("lock field is not a quoted string")
    return value[1:-1]


def main(argv: list[str]) -> int:
    """Assemble dist/ from the two uploaded archives, the repo license, and the shell lock."""
    if len(argv) != 2 or argv[0] != "assemble":
        print("usage: download.py assemble DEST", file=sys.stderr)
        return 2
    here = Path(__file__).resolve().parent
    assemble(
        Path(argv[1]),
        lock=here / "Cargo.lock",
        license_path=here.parents[1] / "LICENSE",
        root=PUBLISHED_ROOT,
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
