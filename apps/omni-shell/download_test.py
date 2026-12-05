"""Behavior of the shell download directory."""

from __future__ import annotations

import tempfile
import unittest
from pathlib import Path

import download


class DownloadTest(unittest.TestCase):
    def test_launch_line_names_one_absolute_root(self) -> None:
        self.assertEqual(
            download.launch_line("/absolute/path/to/library"),
            "OmniKnowledge --root /absolute/path/to/library",
        )
        for root in ("library", "", "/tmp/library extra", "/tmp/a\nb"):
            with self.assertRaises(ValueError):
                download.launch_line(root)

    def test_notices_hide_import_and_edit_and_keep_lock_checksums(self) -> None:
        text = download.notices(
            "\n".join(
                [
                    "version = 4",
                    "[[package]]",
                    'name = "nsh-core"',
                    'version = "0.8.1"',
                    'checksum = "abc"',
                    "[[package]]",
                    'name = "omni-shell"',
                    'version = "0.1.0"',
                ]
            )
        )
        self.assertIn("Import is hidden.\n", text)
        self.assertIn("Edit is hidden.\n", text)
        self.assertIn("nsh-core 0.8.1 abc\n", text)
        self.assertIn("omni-shell 0.1.0\n", text)
        self.assertNotIn("Copyright", text)

    def test_real_lock_keeps_the_pinned_nsh_core_checksum(self) -> None:
        lock = Path(__file__).resolve().parent / "Cargo.lock"
        text = download.notices(lock.read_text(encoding="utf-8"))
        self.assertIn(
            "nsh-core 0.8.1 ad4d1b16bf80a42175276b5e918fe38babab810f735cad7b72a7253d9d7515b3\n",
            text,
        )

    def test_checksums_match_the_written_bytes_and_fail_after_a_change(self) -> None:
        with tempfile.TemporaryDirectory() as raw:
            dest = Path(raw)
            for name in download.ARCHIVES:
                (dest / name).write_bytes(name.encode() + b"\n")
            download.assemble(
                dest,
                lock=Path(__file__).resolve().parent / "Cargo.lock",
                license_path=Path(__file__).resolve().parents[2] / "LICENSE",
                root="/absolute/path/to/library",
            )
            download.verify(dest)
            self.assertEqual(
                (dest / "LAUNCH.txt").read_text(encoding="utf-8"),
                "OmniKnowledge --root /absolute/path/to/library\n",
            )
            pin_bytes = (dest / "READER_PIN.txt").read_bytes()
            source = Path(__file__).resolve().parent.joinpath("reader/PIN").read_bytes()
            self.assertEqual(pin_bytes, source)
            pin = pin_bytes.decode("utf-8")
            self.assertIn("127eff70e5a3c937c77fc5034098febe3491ec48", pin)
            self.assertEqual(
                (dest / "LICENSE").read_bytes(),
                (Path(__file__).resolve().parents[2] / "LICENSE").read_bytes(),
            )
            archive = dest / download.ARCHIVES[0]
            archive.write_bytes(archive.read_bytes() + b"x")
            with self.assertRaises(ValueError):
                download.verify(dest)


if __name__ == "__main__":
    unittest.main()
