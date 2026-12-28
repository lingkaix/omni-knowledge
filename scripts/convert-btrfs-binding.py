#!/usr/bin/env python3
"""Offline, supervised conversion of a version 1 btrfs Omni History binding to version 2.

Replaces dynamic st_dev with btrfs fstatvfs().f_fsid for btrfs roots, preserves every existing
binding member, updates intent.root[0] on already-finished publication intents so historical
snapshot reads continue to verify without altering intent fingerprints or journals, refuses while
any operation is unfinished, replaces files atomically, and is repeatable.
"""

from __future__ import annotations

import argparse
import ctypes
import fcntl
import json
import os
from pathlib import Path
import platform
import struct
import subprocess
import sys
import tempfile

BTRFS_SUPER_MAGIC = 0x9123683E


class ConversionError(Exception):
    """Typed refusal for supervised conversion failures."""


def durable_dir_identity(path: Path) -> tuple[int, int, bool]:
    """Open a canonical non-symlink directory and return (durable_device, inode, is_btrfs)."""
    if not path.is_absolute():
        raise ConversionError(f"path must be absolute: {path}")
    resolved = path.resolve(strict=True)
    if resolved != path:
        raise ConversionError(f"path must be canonical without symlinks: {path}")
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
    fd = os.open(path, flags)
    try:
        st = os.fstat(fd)
        is_btrfs = False
        device = st.st_dev
        if platform.system() == "Linux":
            libc = ctypes.CDLL("libc.so.6", use_errno=True)
            buf = ctypes.create_string_buffer(256)
            if libc.fstatfs(fd, buf) != 0:
                err = ctypes.get_errno()
                raise ConversionError(f"fstatfs failed on {path}: errno={err}")
            f_type = struct.unpack_from("@q", buf, 0)[0]
            if f_type == BTRFS_SUPER_MAGIC:
                vfs = os.fstatvfs(fd)
                if vfs.f_fsid == 0:
                    raise ConversionError(f"btrfs f_fsid unavailable on {path}")
                device = vfs.f_fsid
                is_btrfs = True
        return device, st.st_ino, is_btrfs
    finally:
        os.close(fd)


def acquire_exclusive_lock(path: Path) -> int:
    """Acquire a non-blocking exclusive flock on a lock file, refusing if active."""
    fd = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW | os.O_CLOEXEC, 0o600)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except OSError as exc:
        os.close(fd)
        raise ConversionError(f"library is busy ({path.name} is locked)") from exc
    return fd


def git_has_ref(repo: Path, ref: str) -> bool:
    """Return whether the bare Git repository has the exact immutable operation ref."""
    proc = subprocess.run(
        [
            "git",
            f"--git-dir={repo}",
            "rev-parse",
            "--verify",
            "--quiet",
            ref,
        ],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    return proc.returncode == 0


def atomic_replace_json(target: Path, payload: dict) -> None:
    """Write JSON atomically in target's parent directory and sync both file and directory."""
    parent = target.parent
    raw = json.dumps(payload, separators=(",", ":")).encode("utf-8")
    fd, tmp_name = tempfile.mkstemp(prefix=f".{target.name}.convert-", dir=parent)
    tmp_path = Path(tmp_name)
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(raw)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(tmp_path, target)
        dir_fd = os.open(parent, os.O_RDONLY | os.O_DIRECTORY | os.O_CLOEXEC)
        try:
            os.fsync(dir_fd)
        finally:
            os.close(dir_fd)
    except BaseException:
        tmp_path.unlink(missing_ok=True)
        raise


def verify_no_unfinished_operations(repo: Path, home: Path) -> list[Path]:
    """Refuse if any History or Storage operation is unfinished; return finished intent.json paths."""
    ops_dir = repo / "omni-state" / "operations"
    if ops_dir.is_dir():
        for entry in sorted(ops_dir.iterdir()):
            if not entry.is_file() or entry.suffix != ".json":
                raise ConversionError(f"unexpected entry in History operations: {entry.name}")
            data = json.loads(entry.read_text(encoding="utf-8"))
            op_id = data.get("prepared", {}).get("operation_id")
            if not isinstance(op_id, str) or not op_id:
                raise ConversionError(f"malformed History operation intent: {entry.name}")
            if not git_has_ref(repo, f"refs/omni/operations/{op_id}"):
                raise ConversionError(f"unfinished History operation: {op_id}")

    finished_intents: list[Path] = []
    recovery_dir = home / "journal" / "recovery"
    if recovery_dir.is_dir():
        for entry in sorted(recovery_dir.iterdir()):
            if not entry.is_dir():
                raise ConversionError(f"unexpected file in recovery directory: {entry.name}")
            intent_path = entry / "intent.json"
            init_path = entry / "init.json"
            import_path = entry / "import.json"
            if intent_path.is_file():
                intent = json.loads(intent_path.read_text(encoding="utf-8"))
                op_id = intent.get("operation_id")
                if not isinstance(op_id, str) or not op_id:
                    raise ConversionError(f"malformed Storage intent: {entry.name}")
                is_proposal = bool(intent.get("proposal"))
                has_git = git_has_ref(repo, f"refs/omni/operations/{op_id}")
                if is_proposal:
                    if not has_git:
                        raise ConversionError(f"unfinished Storage proposal operation: {op_id}")
                else:
                    if not (entry / "saved.json").is_file() or not has_git:
                        raise ConversionError(f"unfinished Storage publication operation: {op_id}")
                finished_intents.append(intent_path)
            elif init_path.is_file():
                if not (entry / "initialized.json").is_file():
                    raise ConversionError(f"unfinished initialization operation: {entry.name}")
            elif import_path.is_file():
                if not (entry / "imported.json").is_file():
                    raise ConversionError(f"unfinished import operation: {entry.name}")
            else:
                raise ConversionError(f"unrecognized recovery entry: {entry.name}")
    return finished_intents


def convert_library(
    repo: Path,
    home: Path,
    expected_old_repo_dev: int | None = None,
    expected_old_home_dev: int | None = None,
) -> dict[str, object]:
    """Convert one offline btrfs library binding from version 1 to version 2 repeatably."""
    repo_dev, repo_ino, repo_btrfs = durable_dir_identity(repo)
    home_dev, home_ino, home_btrfs = durable_dir_identity(home)
    if not (repo_btrfs or home_btrfs):
        raise ConversionError("neither repo nor home is on btrfs; conversion is not applicable")

    state_dir = repo / "omni-state"
    binding_path = state_dir / "binding.json"
    if binding_path.is_symlink() or not binding_path.is_file():
        raise ConversionError(f"missing binding file: {binding_path}")

    locks: list[int] = []
    try:
        locks.append(acquire_exclusive_lock(state_dir / "writer.lock"))
        journal_dir = home / "journal"
        if journal_dir.is_dir():
            locks.append(acquire_exclusive_lock(journal_dir / ".write.lock"))

        finished_intents = verify_no_unfinished_operations(repo, home)
        binding = json.loads(binding_path.read_text(encoding="utf-8"))
        version = binding.get("version")
        recorded_repo = binding.get("repo", {})
        recorded_home = binding.get("home", {})
        if recorded_repo.get("inode") != repo_ino or recorded_home.get("inode") != home_ino:
            raise ConversionError("directory inode does not match binding.json")

        if version == 2:
            if recorded_repo.get("device") != repo_dev or recorded_home.get("device") != home_dev:
                raise ConversionError("version 2 binding volume identity does not match live roots")
            for intent_path in finished_intents:
                intent = json.loads(intent_path.read_text(encoding="utf-8"))
                if intent.get("root") != [home_dev, home_ino]:
                    raise ConversionError(
                        f"finished intent root mismatch on version 2 library: {intent_path.parent.name}"
                    )
            return {
                "status": "already_converted",
                "version": 2,
                "repo_device": repo_dev,
                "home_device": home_dev,
                "updated_intents": 0,
            }

        if version != 1:
            raise ConversionError(f"unsupported binding version: {version}")

        old_repo_dev = recorded_repo.get("device")
        old_home_dev = recorded_home.get("device")
        if expected_old_repo_dev is not None and old_repo_dev != expected_old_repo_dev:
            raise ConversionError(
                f"binding repo device {old_repo_dev} != expected {expected_old_repo_dev}"
            )
        if expected_old_home_dev is not None and old_home_dev != expected_old_home_dev:
            raise ConversionError(
                f"binding home device {old_home_dev} != expected {expected_old_home_dev}"
            )

        updated_intents = 0
        for intent_path in finished_intents:
            intent = json.loads(intent_path.read_text(encoding="utf-8"))
            root = intent.get("root")
            if root == [home_dev, home_ino]:
                continue
            if root != [old_home_dev, home_ino]:
                raise ConversionError(
                    f"unexpected root {root} in finished intent {intent_path.parent.name}"
                )
            updated_intent = dict(intent)
            updated_intent["root"] = [home_dev, home_ino]
            atomic_replace_json(intent_path, updated_intent)
            updated_intents += 1

        updated_binding = dict(binding)
        updated_binding["version"] = 2
        updated_binding["repo"] = {**recorded_repo, "device": repo_dev}
        updated_binding["home"] = {**recorded_home, "device": home_dev}
        atomic_replace_json(binding_path, updated_binding)
        return {
            "status": "converted",
            "version": 2,
            "old_repo_device": old_repo_dev,
            "old_home_device": old_home_dev,
            "repo_device": repo_dev,
            "home_device": home_dev,
            "updated_intents": updated_intents,
        }
    finally:
        for fd in reversed(locks):
            os.close(fd)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, type=Path, help="Canonical History bare repo path")
    parser.add_argument("--home", required=True, type=Path, help="Canonical library home path")
    parser.add_argument(
        "--expected-old-repo-dev",
        type=int,
        default=None,
        help="Optional prior repo st_dev to verify before converting",
    )
    parser.add_argument(
        "--expected-old-home-dev",
        type=int,
        default=None,
        help="Optional prior home st_dev to verify before converting",
    )
    args = parser.parse_args()
    try:
        result = convert_library(
            args.repo,
            args.home,
            expected_old_repo_dev=args.expected_old_repo_dev,
            expected_old_home_dev=args.expected_old_home_dev,
        )
    except ConversionError as exc:
        print(json.dumps({"error": str(exc)}), file=sys.stderr)
        return 1
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
