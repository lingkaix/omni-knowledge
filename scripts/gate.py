#!/usr/bin/env python3
"""Run the workspace CI gate with bounded commands and libtest accounting.

Only the existing real-ASR opt-in is excluded; additional ignored cases fail.
Evidence stays in temp/ci-evidence (or --evidence-dir) and contains no user data.
"""

import argparse
from collections import Counter
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import platform
import re
import signal
import subprocess
import sys
import tempfile


class GateError(Exception):
    """Report a failed prerequisite, command, or test-accounting assertion."""


def run(command, evidence, label, timeout, own_group=True, separate_stderr=False, env=None):
    """Run a bounded argument array; return output or raise GateError on FAIL/TIMEOUT.

    Normally own and settle a new process group. Nested bundle preparation keeps
    the enclosing group's ownership; its known supplier spawns no children.
    The caller supplies a private evidence directory and a positive deadline.
    """
    print(f"RUN {label}: {' '.join(map(str, command))}", flush=True)
    log = evidence / f"{label}.log"
    stderr_log = evidence / f"{label}.stderr.log" if separate_stderr else None
    with log.open("w") as output, ExitStack() as streams:
        errors = streams.enter_context(stderr_log.open("w")) if stderr_log else subprocess.STDOUT
        process = subprocess.Popen(
            command, stdout=output, stderr=errors, start_new_session=own_group, env=env
        )
        try:
            try:
                code = process.wait(timeout=timeout)
                status = "PASS" if code == 0 else "FAIL"
            except subprocess.TimeoutExpired:
                code, status = 124, "TIMEOUT"
        finally:
            # The outer owner settles its whole group, including nested Cargo.
            if own_group:
                try:
                    os.killpg(process.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
            else:
                process.kill()
            process.wait()
    text = log.read_text(errors="replace")
    facts = {"command": command, "status": status, "exit_code": code}
    if stderr_log:
        facts["stderr_log"] = str(stderr_log)
    (evidence / f"{label}.json").write_text(json.dumps(facts) + "\n")
    print(f"{status} {label} (exit {code}); {log}", flush=True)
    if status != "PASS":
        print(text[-12000:], flush=True)
        if stderr_log:
            print(stderr_log.read_text(errors="replace")[-12000:], flush=True)
        raise GateError(f"{status}: {label}")
    return text


def canonical_test_name(name):
    """Map rustdoc's compile-only outcome label to its exact inventory identity."""
    compiled = re.fullmatch(r"(.+\.rs - (?:.+ )?\(line \d+\)) - compile(?: fail)?", name)
    return compiled.group(1) if compiled else name


def listed_tests(text):
    """Return a multiset of libtest names, including repeated names across targets."""
    return Counter(canonical_test_name(name) for name in re.findall(r"^(.+): test$", text, re.MULTILINE))


def check_tests(inventory, ignored, output):
    """Require every collected case to finish once, with only declared ignores.

    Raise GateError for empty collection, new ignores, lost cases, or failures.
    Preserve test names instead of treating a cargo exit code as coverage proof.
    """
    if not inventory:
        raise GateError("FAIL: zero tests collected")
    allowed = Counter()
    if platform.system() == "Darwin":
        allowed["actual_local_asr_recognizes_known_speech"] = 1
    if ignored != allowed:
        raise GateError(f"FAIL: ignored inventory {ignored}; declared {allowed}")
    observed = Counter()
    actual_ignored = Counter()
    for name, outcome in re.findall(
        r"^test (.+) \.\.\. (ok|FAILED|ignored[^\n]*)$", output, re.MULTILINE
    ):
        name = canonical_test_name(name)
        observed[name] += 1
        if outcome.startswith("ignored"):
            actual_ignored[name] += 1
        elif outcome != "ok":
            raise GateError(f"FAIL: {name}")
    if observed != inventory or actual_ignored != ignored:
        raise GateError(
            f"FAIL: test accounting: missing={inventory - observed}, "
            f"extra={observed - inventory}, ignored={actual_ignored}"
        )
    print(f"PASS accounting: {sum(observed.values())} cases, {sum(ignored.values())} declared opt-ins")


def prepare_dictionary(evidence, timeout, own_group=True):
    """Supply the pinned dictionary before Cargo, preserving an explicit cache path.

    Earlier heads without the kernel are inapplicable; an incomplete vendor head
    fails before Cargo can invoke a build script or implicitly fetch a dictionary.
    The supplier owns archive identity and verification, not this gate.
    Nested bundle preparation must remain in the enclosing command group.
    """
    supplier = Path("tools/kernel-probe/prepare-dictionary.py")
    vendor = Path("vendor/retrieval-kernel")
    required = vendor.exists() or "vendor/retrieval-kernel" in Path("Cargo.toml").read_text()
    if not supplier.is_file():
        if required:
            raise GateError("FAIL: vendored kernel requires tools/kernel-probe/prepare-dictionary.py")
        print("Dictionary supply: INAPPLICABLE (head has no vendored kernel)")
        return
    if sys.version_info < (3, 11):
        raise GateError("FAIL: pinned dictionary supplier requires Python 3.11 or newer")
    default = Path(os.environ.get("CARGO_TARGET_DIR") or "target") / "dictionary-cache"
    cache = Path(os.environ.get("LINDERA_BUILD_DICTIONARY_CACHE_DIR") or str(default)).resolve()
    cache.mkdir(mode=0o700, parents=True, exist_ok=True)
    os.environ["LINDERA_BUILD_DICTIONARY_CACHE_DIR"] = str(cache)
    run([sys.executable, str(supplier), "--cache", str(cache)], evidence, "dictionary-supply", timeout, own_group=own_group)


@contextmanager
def isolated_test_environment(base_dir=None):
    """Own disposable temporary, XDG cache, and Omni cache directories on one volume.

    Honors the caller's TMPDIR when base_dir is omitted, leaves the account's ordinary
    cache untouched, and removes all owned temporary state on both success and failure.
    """
    with tempfile.TemporaryDirectory(prefix="omni-gate-runtime-", dir=base_dir) as runtime:
        root = Path(runtime).resolve()
        tmp_dir = root / "tmp"
        xdg_dir = root / "xdg-cache"
        cache_dir = root / "omni-cache"
        for directory in (tmp_dir, xdg_dir, cache_dir):
            directory.mkdir(mode=0o700, parents=True, exist_ok=True)
            os.chmod(directory, 0o700)
        env = os.environ.copy()
        env["TMPDIR"] = str(tmp_dir)
        env["TEMP"] = str(tmp_dir)
        env["TMP"] = str(tmp_dir)
        env["XDG_CACHE_HOME"] = str(xdg_dir)
        env["OMNI_CACHE_DIR"] = str(cache_dir)
        yield env, root


def test_workspace(evidence, timeout, gui=False):
    """Inventory and execute workspace tests, including doctests and optional GUI.

    The gui flag selects the macOS feature configuration in addition to headless.

    Record FSEvents as pending when no adapter tests exist, never as a zero-test pass.
    Once names containing fsevent exist on macOS, require their actual completion.
    """
    cargo = ["cargo", "test", "--workspace", "--no-default-features", "--locked", "--no-fail-fast"]
    if gui:
        cargo += ["--features", "gui"]
    with isolated_test_environment() as (test_env, _):
        inventory = listed_tests(
            run(cargo + ["--", "--list", "--format=terse"], evidence, "test-inventory", timeout, env=test_env)
        )
        ignored = listed_tests(
            run(cargo + ["--", "--ignored", "--list", "--format=terse"], evidence, "ignored-inventory", timeout, env=test_env)
        )
        (evidence / "inventory.json").write_text(
            json.dumps({"tests": inventory, "declared_ignored": ignored}, indent=2) + "\n"
        )
        fsevents = [name for name in inventory if "fsevent" in name.lower()]
        status = "PENDING adapter tests on macOS"
        (evidence / "fsevents.json").write_text(json.dumps({"status": status, "tests": fsevents}, indent=2) + "\n")
        print(f"FSEvents: {status} ({len(fsevents)} inventoried)")
        summary = os.environ.get("GITHUB_STEP_SUMMARY")
        if summary:
            with open(summary, "a") as stream:
                stream.write(f"\nFSEvents: **{status}**; {len(fsevents)} adapter cases inventoried.\n")
        # Preserve diagnostics separately: stderr need not end in a newline and
        # must not prefix/corrupt the canonical libtest stdout records.
        output = run(
            cargo + ["--", "--test-threads=2", "--format=pretty"],
            evidence,
            "tests",
            timeout,
            separate_stderr=True,
            env=test_env,
        )
    check_tests(inventory, ignored, output)
    if platform.system() == "Darwin" and fsevents:
        status = "EXECUTED and accounted"
        (evidence / "fsevents.json").write_text(json.dumps({"status": status, "tests": fsevents}, indent=2) + "\n")
        print(f"FSEvents: {status}")
        if summary:
            with open(summary, "a") as stream:
                stream.write(f"\nFSEvents: **{status}**; {len(fsevents)} adapter cases passed.\n")


def smoke(binary, evidence, timeout):
    """Run the exact artifact's help and JSON health command without opening a library."""
    binary = str(Path(binary).resolve())
    with isolated_test_environment() as (smoke_env, _):
        run([binary, "--help"], evidence, "artifact-help", timeout, env=smoke_env)
        health = run([binary, "doctor", "--json"], evidence, "artifact-doctor", timeout, env=smoke_env)
    try:
        facts = json.loads(health)
    except json.JSONDecodeError as error:
        raise GateError("FAIL: artifact doctor did not return JSON") from error
    if not isinstance(facts, dict) or not facts.get("ffmpeg") or not facts.get("ffprobe"):
        raise GateError("FAIL: artifact cannot discover required ffmpeg/ffprobe")


def self_test(evidence):
    """Admit PASS, FAIL, TIMEOUT and accounting refusals with stable stand-ins.

    These observations test the gate instrument only, not product behavior.
    """
    run([sys.executable, "-c", "print('ready')"], evidence, "admit-pass", 5)
    for label, program, deadline, expected in [
        ("admit-fail", "raise SystemExit(7)", 5, "FAIL"),
        ("admit-timeout", "import time; print('ready', flush=True); time.sleep(30)", 1, "TIMEOUT"),
    ]:
        try:
            run([sys.executable, "-c", program], evidence, label, deadline)
        except GateError as error:
            if not str(error).startswith(expected):
                raise
        else:
            raise GateError(f"FAIL: {label} incorrectly passed")
    if "ready" not in (evidence / "admit-timeout.log").read_text():
        raise GateError("FAIL: timeout target did not reach deciding path")
    ignored = Counter()
    if platform.system() == "Darwin":
        ignored["actual_local_asr_recognizes_known_speech"] = 1
    inventory = Counter({"fixture": 1}) + ignored
    output = "test fixture ... ok\n" + "".join(f"test {name} ... ignored\n" for name in ignored)
    check_tests(inventory, ignored, output)
    ignored_output = "".join(f"test {name} ... ignored\n" for name in ignored)
    clean = run(
        [sys.executable, "-c", "import os; os.write(2, b'diagnostic without newline'); print('test fixture ... ok')"],
        evidence, "admit-separate-stderr", 5, separate_stderr=True,
    )
    check_tests(inventory, ignored, clean + ignored_output)
    if (evidence / "admit-separate-stderr.stderr.log").read_text() != "diagnostic without newline":
        raise GateError("FAIL: separate stderr diagnostic was lost")
    doc = "crates/example/src/lib.rs - (line 66)"
    doc_inventory = Counter({doc: 1}) + ignored
    doc_output = f"test {doc} - compile ... ok\n" + ignored_output
    check_tests(doc_inventory, ignored, doc_output)
    for selected, excluded, observed in [
        (Counter(), ignored, output),
        (inventory, ignored + Counter({"undeclared": 1}), output),
        (inventory, ignored, ""),
        (inventory, ignored, output.replace("... ok", "... FAILED")),
        (inventory, ignored, "diagnostic without newline" + output),
        (doc_inventory, ignored, doc_output + f"test {doc} ... ok\n"),
        (doc_inventory, ignored, doc_output.replace("... ok", "... FAILED")),
        (inventory, ignored, output.replace("fixture ...", "fixture - compile ...")),
    ]:
        try:
            check_tests(selected, excluded, observed)
        except GateError:
            pass
        else:
            raise GateError("FAIL: accounting mutation incorrectly passed")
    with tempfile.TemporaryDirectory(prefix="omni-gate-standin-") as standin:
        standin_path = Path(standin).resolve()
        prior_xdg = os.environ.get("XDG_CACHE_HOME")
        os.environ["XDG_CACHE_HOME"] = str(standin_path)
        try:
            with isolated_test_environment() as (iso_env, runtime_root):
                for key in ("TMPDIR", "XDG_CACHE_HOME", "OMNI_CACHE_DIR"):
                    path = Path(iso_env[key])
                    if not path.is_dir() or (path.stat().st_mode & 0o777) != 0o700:
                        raise GateError(f"FAIL: isolated {key} is not a private 0700 directory")
                devs = {Path(iso_env[k]).stat().st_dev for k in ("TMPDIR", "XDG_CACHE_HOME", "OMNI_CACHE_DIR")}
                if len(devs) != 1:
                    raise GateError("FAIL: isolated test directories span multiple volumes")
                if Path(iso_env["XDG_CACHE_HOME"]).resolve() == standin_path:
                    raise GateError("FAIL: isolated XDG_CACHE_HOME aliased the normal stand-in")
                run(
                    [
                        sys.executable,
                        "-c",
                        "import os, pathlib; pathlib.Path(os.environ['OMNI_CACHE_DIR'], 'probe').write_text('ok')",
                    ],
                    evidence,
                    "admit-isolated-cache",
                    5,
                    env=iso_env,
                )
            if runtime_root.exists():
                raise GateError("FAIL: isolated runtime directory survived normal exit")
            try:
                with isolated_test_environment() as (_, failing_root):
                    raise RuntimeError("injected isolation failure")
            except RuntimeError:
                pass
            if failing_root.exists():
                raise GateError("FAIL: isolated runtime directory survived failure")
            if list(standin_path.iterdir()):
                raise GateError("FAIL: isolated test wrote into the normal cache stand-in")
        finally:
            if prior_xdg is None:
                os.environ.pop("XDG_CACHE_HOME", None)
            else:
                os.environ["XDG_CACHE_HOME"] = prior_xdg
    print("PASS harness admission: success, deliberate exit 7, timeout, empty/ignored/lost/failed cases, cache isolation")


def check_storage_owners():
    """Refuse retired tracking, attribution, in-place receipt and direct-save conflict paths."""
    root = Path(__file__).resolve().parents[1]
    storage = root / "crates/knowledge-storage/src"
    if (storage / "inventory.rs").exists():
        raise GateError("retired tracking projection")
    retired = re.compile(r"\b(replay_tracking(?:_readonly)?|append_tracking|latest_complete_checkpoint|append_event_cursor|TrackingEvidence)\b")
    for directory in (root / "crates", root / "src"):
        for path in directory.rglob("*.rs"):
            text = path.read_text(encoding="utf-8")
            if path == root / "src/publication/curator.rs" and re.search(
                r"\bif\s+base\s*!=\s*&self\.expected\s*\{\s*return\s+Ok\(\s*CuratorSaveOutcome::Conflict\b",
                text,
            ):
                raise GateError("retired whole-head direct save conflict")
            if re.search(r"\battribute_page\b", text):
                raise GateError(f"retired attribution path: {path.relative_to(root)}")
            if retired.search(text):
                raise GateError(f"retired tracking path: {path.relative_to(root)}")
            if "src" in path.relative_to(root).parts and path != storage / "tracking.rs" and '"tracking.json"' in text:
                raise GateError(f"tracking state outside Storage: {path.relative_to(root)}")
    # A receipt written in place can be left partial at its final name by a stop.
    in_place_receipt = re.compile(r'\bcontrol_new(?:_checked)?\(\s*[^,]+,\s*"(?:saved|initialized)\.json"')
    for path in storage.rglob("*.rs"):
        if in_place_receipt.search(path.read_text(encoding="utf-8")):
            raise GateError(f"completion receipt written in place: {path.relative_to(root)}")


def read_mcp_source(name):
    """Read the named Rust source or return empty text if absent from the export. Propagate read errors."""
    source = Path(__file__).resolve().parents[1] / "src" / name
    try:
        source.lstat()
    except FileNotFoundError:
        return ""
    return source.read_text(encoding="utf-8")


def check_capture_terminal():
    """Reject the retired terminal poll when the export includes the capture source."""
    if re.search(r"\bPollFd\b", read_mcp_source("mcp_capture.rs")):
        raise GateError("capture must use the shared bounded terminal wait")


def check_direct_reads():
    """Reject the retired direct stdio arm that refused reads together with drafting."""
    stub = r"StdioTool::KnowledgeRetrieval\s*\|\s*StdioTool::NotebookList\s*\|\s*StdioTool::ProposalDraft\s*=>\s*\{?\s*Err\(ErrorCode::Unsupported"
    if re.search(stub, read_mcp_source("mcp.rs")):
        raise GateError("retired direct stdio notebook refusal")


def main():
    """Dispatch one documented gate mode and return nonzero on any failed observation."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["self-test", "prepare", "bundle-build", "headless", "tests", "gui", "smoke"])
    parser.add_argument("--binary", default="target/release/omni")
    parser.add_argument("--evidence-dir", type=Path, default=Path("temp/ci-evidence"))
    parser.add_argument("--timeout-seconds", type=float, default=1800)
    arguments = parser.parse_args()
    check_storage_owners()
    check_capture_terminal()
    if arguments.timeout_seconds <= 0:
        parser.error("timeout must be positive")
    check_direct_reads()
    evidence = arguments.evidence_dir.resolve()
    evidence.mkdir(parents=True, exist_ok=True)
    timeout = arguments.timeout_seconds
    if arguments.mode == "bundle-build":
        # Replace this internal helper instead of creating an escaped Cargo group.
        # The enclosing gui gate owns the bundle group and its effective deadline.
        prepare_dictionary(evidence, timeout, own_group=False)
        command = ["cargo", "build", "--workspace", "--locked", "--release", "--features", "gui"]
        print(f"EXEC bundle-build: {' '.join(command)}", flush=True)
        os.execvp(command[0], command)
    if arguments.mode not in {"self-test", "smoke"}:
        prepare_dictionary(evidence, timeout)
    if arguments.mode == "prepare":
        pass
    elif arguments.mode == "self-test":
        self_test(evidence)
    elif arguments.mode == "smoke":
        smoke(arguments.binary, evidence, min(timeout, 60))
    elif arguments.mode == "tests":
        test_workspace(evidence, timeout)
    else:
        run(["git", "rev-parse", "HEAD"], evidence, "head", 10)
        for tool in ["ffmpeg", "ffprobe"]:
            run([tool, "-version"], evidence, tool, 10)
        if arguments.mode == "headless":
            run(["cargo", "fmt", "--all", "--", "--check"], evidence, "fmt", timeout)
            test_workspace(evidence, timeout)
            run(["cargo", "clippy", "--workspace", "--all-targets", "--no-default-features", "--locked", "--", "-D", "warnings"], evidence, "clippy", timeout)
            run(["cargo", "build", "--workspace", "--release", "--no-default-features", "--locked"], evidence, "release", timeout)
            target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
            smoke(target / "release/omni", evidence, min(timeout, 60))
        else:
            if platform.system() != "Darwin" or platform.machine() != "arm64":
                raise GateError("FAIL: GUI artifact requires a native macOS ARM64 runner")
            run(["cargo", "clippy", "--workspace", "--all-targets", "--features", "gui", "--locked", "--", "-D", "warnings"], evidence, "gui-clippy", timeout)
            gui_evidence = evidence / "gui-tests"
            gui_evidence.mkdir(exist_ok=True)
            test_workspace(gui_evidence, timeout, gui=True)
            run(["sh", "scripts/bundle-macos.sh", "--ci-unsigned"], evidence, "bundle", timeout)
            smoke("dist/Omni Knowledge.app/Contents/MacOS/omni", evidence, min(timeout, 60))
    print(f"PASS {arguments.mode}")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        main()
    except KeyboardInterrupt:
        print("INTERRUPTED: command group stopped", file=sys.stderr)
        sys.exit(130)
    except (GateError, OSError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
