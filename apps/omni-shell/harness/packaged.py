#!/usr/bin/env python3
"""Drive one installed Linux archive in a private Xvfb and D-Bus session, never a user desktop."""

import argparse
import os
from pathlib import Path
import subprocess
import time
import uuid

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def run(*argv):
    """Require a successful process and return its stdout, preserving exact bytes."""
    return subprocess.check_output(argv, timeout=30)


def wait(label, probe, timeout=20):
    """Poll a public observation until settled, allowing transient defunct accessibility nodes."""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            result = probe()
            if result:
                return result
        except GLib.Error:
            pass
        time.sleep(0.15)
    raise AssertionError(f"Packaged journey did not observe {label}")


def nodes():
    """Traverse the private session's AT-SPI tree, not the WebView implementation."""
    stack = [Atspi.get_desktop(0)]
    while stack:
        node = stack.pop()
        if not node:
            continue
        yield node
        stack.extend(node.get_child_at_index(i) for i in range(node.get_child_count()))


def named(label, *, button=False):
    """Locate a rendered accessible control, not a hidden or zero-sized duplicate."""
    for node in nodes():
        if button and node.get_role() != Atspi.Role.PUSH_BUTTON:
            continue
        if (node.get_name() or "").strip(" ▸▾") != label:
            continue
        if label in ("Light", "Dark") and node.get_role() != Atspi.Role.RADIO_BUTTON:
            continue
        if label in ("Page body", "Search", "Require all tags") and not node.get_state_set().contains(Atspi.StateType.EDITABLE):
            continue
        box = node.get_extents(Atspi.CoordType.SCREEN)
        if box.width > 0 and box.height > 0 and 0 <= box.x < 1440 and 0 <= box.y < 1050:
            return node
    return None


def click(label, *, button=True):
    """Deliver a real pointer press and release to the selected accessible control."""
    node = wait(label, lambda: named(label, button=button))
    box = node.get_extents(Atspi.CoordType.SCREEN)
    run("xdotool", "mousemove", str(box.x + box.width // 2),
        str(box.y + box.height // 2), "click", "1")


def key(chord):
    """Send one physical key chord to the focused window in the private display."""
    run("xdotool", "key", "--clearmodifiers", chord)


def text(node):
    """Read the full accessible text without changing focus or the clipboard."""
    return node.get_text(0, -1) if node and "Text" in node.get_interfaces() else ""


def visible(fragment):
    """Require the selected page or status to appear on a non-editable accessibility node."""
    for node in nodes():
        if node.get_role() not in (Atspi.Role.STATIC, Atspi.Role.PARAGRAPH, Atspi.Role.HEADING,
                                    Atspi.Role.LABEL, Atspi.Role.TEXT, Atspi.Role.STATUS_BAR, Atspi.Role.ALERT):
            continue
        if node.get_state_set().contains(Atspi.StateType.EDITABLE):
            continue
        if fragment in (node.get_name() or "") or fragment in text(node):
            return True
    return False


def capture(args, stage):
    """Save one settled Xvfb desktop image for independent visual inspection."""
    image = args.images / f"{args.edition}-{args.scheme}-{stage}.png"
    assert not image.exists()
    run("import", "-window", "root", image)
    assert run("identify", "-format", "%wx%h", image) == b"1440x1050"


def accepted(repo, ref="refs/heads/omni-accepted"):
    """Resolve only the disposable fixture's accepted commit or a named first parent."""
    return run("git", "--git-dir", repo, "rev-parse", "--verify", ref).decode().strip()


def engine(name):
    """Select a real IBus engine and wait for its public active name."""
    run("ibus", "engine", name)
    wait(f"IBus engine {name}", lambda: run("ibus", "engine").decode().strip() == name)


def pinyin():
    """Compose the same two syllables with the real input method, without accepting a candidate."""
    engine("libpinyin")
    for letter in "nihao":
        key(letter)


def hits():
    """Return the fixture paths carried by rendered result buttons, not the tree or preview."""
    return {path for node in nodes() if node.get_role() == Atspi.Role.PUSH_BUTTON
            for path in ("pages/one.md", "pages/two.md") if (node.get_name() or "").endswith(path)}


def search(args):
    """Compose in the focused field and prove the applied all-tag search drops just one match."""
    pinyin()
    key("space")
    wait("composed Chinese query", lambda: text(named("Search")) == "你好")
    capture(args, "search-ime")
    engine("xkb:us::eng")
    key("ctrl+a")
    run("xdotool", "type", "quartztrail")
    key("Return")
    wait("two keyword results", lambda: hits() == {"pages/one.md", "pages/two.md"})
    click("Require all tags", button=False)
    run("xdotool", "type", "alpha,beta")
    assert hits() == {"pages/one.md", "pages/two.md"}
    key("Return")
    wait("applied all-tag results", lambda: visible("Require all tags alpha, beta") and
         hits() == {"pages/one.md"} and visible("Coverage"))
    capture(args, "filtered")
    click("Clear search")
    wait("browse restored", lambda: named("raw", button=True) and not hits())


def conflict(args, home, repo, base, published):
    """Install an intervening accepted revision and require conflict with the local draft intact."""
    click("Edit")
    click("Page body", button=False)
    key("ctrl+End")
    engine("xkb:us::eng")
    key("x")
    local = published.decode().replace("\r\n", "\n") + "x"
    wait("new unsaved draft", lambda: text(named("Page body")) == local and visible("Unsaved"))
    run(args.harness, "--publish-intervening", args.root)
    winner = accepted(repo)
    assert winner != base and accepted(repo, winner + "^1") == base
    expected = published + b" winner"
    assert run("git", "--git-dir", repo, "show", f"{winner}:pages/one.md") == expected
    key("ctrl+s")
    wait("conflict with winning revision", lambda: visible("This page changed.") and visible(winner))
    assert text(named("Page body")) == local and named("Compare", button=True)
    assert (home / "pages/one.md").read_bytes() == expected and accepted(repo) == winner
    capture(args, "conflict")


def journey(args, home, repo):
    """Verify reading, keyboard access, edition restrictions and a settled native save."""
    page = home / "pages/one.md"
    original = page.read_bytes()
    base = accepted(repo)
    assert run("git", "--git-dir", repo, "show", f"{base}:pages/one.md") == original
    assert original.endswith("quartztrail e\u0301  \nFirst line\r\nSecond line\nLast line".encode())
    click("Settings")
    mode = args.scheme.title()
    click(mode, button=False)
    wait(mode, lambda: named(mode) and named(mode).get_state_set().contains(Atspi.StateType.CHECKED))
    click("Back to app")
    key("ctrl+k")
    wait("focused search", lambda: named("Search") and
         named("Search").get_state_set().contains(Atspi.StateType.FOCUSED))
    search(args)
    click("raw")
    click("note.md")
    wait("raw original", lambda: visible("Unreviewed original"))
    assert not named("Edit", button=True)
    click("pages")
    click("one.md")
    wait("accepted page", lambda: visible("Last line") and visible(base))
    capture(args, "reading")
    if args.edition == "reader":
        assert not named("Edit", button=True) and not named("Import file", button=True)
        key("ctrl+s")
        key("ctrl+k")
        wait("reader remains responsive", lambda: named("Search") and
             named("Search").get_state_set().contains(Atspi.StateType.FOCUSED))
        assert page.read_bytes() == original and accepted(repo) == base
        return

    click("Edit")
    click("Page body", button=False)
    key("ctrl+End")
    normalized = original.decode().replace("\r\n", "\n")
    wait("complete authored bytes in the editor", lambda: text(named("Page body")) == normalized)
    pinyin()
    wait("active preedit before cancellation", lambda: text(named("Page body")).startswith(normalized)
         and len(text(named("Page body"))) > len(normalized))
    capture(args, "composing")
    key("Escape")
    wait("cancelled composition", lambda: text(named("Page body")) == normalized and visible("Unchanged"))
    pinyin()
    assert accepted(repo) == base and page.read_bytes() == original
    key("space")
    wait("IBus Pinyin composition committed 你好", lambda: text(named("Page body")) == normalized + "你好")
    wait("unsaved state", lambda: visible("Unsaved"))
    key("ctrl+z")
    wait("undo of committed composition", lambda: text(named("Page body")) == normalized and visible("Unchanged"))
    assert accepted(repo) == base and page.read_bytes() == original
    pinyin()
    key("space")
    wait("new committed draft", lambda: text(named("Page body")) == normalized + "你好" and visible("Unsaved"))
    assert accepted(repo) == base and page.read_bytes() == original
    capture(args, "unsaved")
    key("ctrl+s")
    expected = original + "你好".encode()
    wait("home and published head", lambda: page.read_bytes() == expected and accepted(repo) != base)
    revision = accepted(repo)
    assert revision != base and accepted(repo, revision + "^1") == base
    assert run("git", "--git-dir", repo, "show", f"{revision}:pages/one.md") == expected
    wait("confirmed revision and reopened preview", lambda: visible("Saved") and
         visible(revision) and visible("Last line你好") and not named("Page body"))
    capture(args, "saved")
    assert accepted(repo) == revision
    conflict(args, home, repo, revision, expected)


def main():
    """Run one edition and color scheme under private roots provided by the Linux job."""
    parser = argparse.ArgumentParser()
    for name in ("app", "harness", "root", "images"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--edition", choices=("reader", "editor"), required=True)
    parser.add_argument("--scheme", choices=("light", "dark"), required=True)
    args = parser.parse_args()
    if not __debug__ or not os.environ.get("DBUS_SESSION_BUS_ADDRESS") or not os.environ.get("DISPLAY"):
        raise SystemExit("Requires Python assertions, private Xvfb and a private session bus")
    assert args.app.is_absolute() and args.harness.is_absolute() and args.images.is_absolute()
    assert args.root.is_absolute() and args.root.resolve() == args.root
    assert args.root.stat().st_mode & 0o077 == 0
    for name in ("HOME", "XDG_RUNTIME_DIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME",
                 "OMNI_CACHE_DIR", "OMNI_HISTORY_ROOT", "OMNI_SHELL_CONFIG"):
        target = Path(os.environ[name]).resolve()
        assert args.root in target.parents, name
    home = args.root / "library"
    assert not home.exists() and not args.images.resolve().is_relative_to(args.root)
    args.images.mkdir(parents=True, exist_ok=True)
    identity = uuid.UUID(run(args.harness, "--init-packaged", args.root).decode().strip())
    repo = Path(os.environ["OMNI_HISTORY_ROOT"]) / str(identity)
    assert repo.is_dir()
    run("gsettings", "set", "org.gnome.desktop.interface", "toolkit-accessibility", "true")
    Atspi.init()
    run("ibus-daemon", "--daemonize", "--xim", "--panel=disable")
    try:
        wait("libpinyin engine (real Chinese IME required)", lambda: b"libpinyin" in
             subprocess.run(["ibus", "list-engine"], stdout=subprocess.PIPE, timeout=10).stdout)
        engine("xkb:us::eng")
        with subprocess.Popen([args.app, "--root", home]) as app:
            try:
                # Bare Xvfb has no window manager to focus the newly mapped native surface.
                run("xdotool", "search", "--sync", "--onlyvisible", "--pid", str(app.pid),
                    "windowfocus", "%1")
                journey(args, home, repo)
                assert app.poll() is None
            except Exception:
                capture(args, "failure")
                raise
            finally:
                if app.poll() is None:
                    app.terminate()
                    try:
                        app.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        app.kill()
                        app.wait()
    finally:
        run("ibus", "exit")
        Atspi.exit()
    print(f"Packaged {args.edition} {args.scheme} journey passed")


if __name__ == "__main__":
    main()
