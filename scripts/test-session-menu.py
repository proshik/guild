"""Run from the checkout after just bundle. No status item, window or real Desktop."""
import fcntl
import json
import os
from pathlib import Path
import select
import shutil
import signal
import socket
import subprocess
import tempfile
import uuid


LIMIT = 262144
COMPLETE = b"menu control complete\n"


def build(root):
    tokens = subprocess.check_output(["python3", "-I", "scripts/penpot-tokens.py", "."])
    assets = root / "MenuAssets.swift"
    assets.write_bytes(subprocess.check_output(
        ["python3", "-I", "scripts/session-menu-assets.py"], input=tokens))
    source = root / "main.swift"
    shutil.copyfile("crates/desktop/src/system/session_menu.swift", source)
    helper = root / "guild-menu"
    subprocess.run(["xcrun", "--no-cache", "swiftc", "-O", "-warnings-as-errors",
                    "-D", "MENU_CONTROL_TEST", "-target", "arm64-apple-macos13.0",
                    source, assets, "-o", helper], check=True)
    return helper


def exchange(helper, case):
    boot, ticket = str(uuid.uuid4()), str(uuid.uuid4())
    peer, child = socket.socketpair()
    with peer, child:
        peer.settimeout(3)
        process = subprocess.Popen([helper, boot, "activate", str(os.getpid())],
                                   stdin=child, stderr=subprocess.PIPE)
        child.close()
        try:
            with peer.makefile("rb") as requests:
                seq = 0

                def expect(op, **fields):
                    nonlocal seq
                    seq += 1
                    try:
                        line = requests.readline(1025)
                    except socket.timeout as error:
                        raise AssertionError(f"{case}: timed out awaiting {op} on the open socket") from error
                    assert line.endswith(b"\n") and len(line) <= 1024, (case, op, line)
                    assert json.loads(line) == dict(op=op, boot=boot, seq=seq, **fields), line

                expect("open")
                peer.sendall(json.dumps(dict(status="activate", token=ticket)).encode() + b"\n")
                expect("check", token=ticket)
                peer.sendall(b'{"status":"pending"}\n')
                expect("check", token=ticket)
                peer.sendall(b'{"status":"opened"}\n')
                expect("work")
                work = b'{"status":"work","revision":42,"rows":[]}'
                if case == "fragmented":
                    for part in (work[:7], work[7:]):
                        peer.sendall(part)
                        assert not select.select([peer], [], [], 0.05)[0], "accepted before LF"
                    peer.sendall(b"\n")
                elif case == "limit":
                    peer.sendall(work.ljust(LIMIT - 1) + b"\n")
                elif case in ("oversize", "unterminated"):
                    peer.sendall(work.ljust(LIMIT))
                    if case == "oversize":
                        try:
                            peer.sendall(b"\n")
                        except BrokenPipeError:
                            # The helper can reject the full prefix before the extra LF arrives.
                            pass
                else:
                    peer.sendall(work + b"\n")
                if case not in ("oversize", "unterminated"):
                    expect("stop", revision=42)
                    if case in ("eof", "truncated"):
                        if case == "truncated":
                            peer.sendall(b'{"status":"stopping"}')
                        peer.shutdown(socket.SHUT_WR)
                    else:
                        peer.sendall(b'{"status":"stopping"}\n')
                # Keep the peer alive until the helper has accepted or refused the frame.
                _, diagnostic = process.communicate(timeout=3)
                refused = case in ("eof", "truncated", "oversize", "unterminated")
                assert process.returncode == (3 if refused else 0), (case, diagnostic)
                assert (COMPLETE in diagnostic) == (not refused), diagnostic
                assert not requests.read(1), "unexpected extra request or replay"
        finally:
            if process.poll() is None:
                process.kill()
                process.wait()
        print(f"PASS socketpair: {case}", flush=True)


def bundled(root, helper):
    app = root / "Guild.app"
    subprocess.run(["ditto", "target/release/Guild.app", app], check=True)
    binaries = app / "Contents/MacOS"
    menu = binaries / "guild-menu"
    shutil.copyfile(helper, menu)
    for path in (menu, app):
        subprocess.run(["codesign", "--force", "--sign", "-", path], check=True)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    state = root / "state"
    state.mkdir(mode=0o700)
    gate = root / ".Guild.app.guild-server.lock"
    gate.touch(mode=0o600, exist_ok=False)
    with gate.open("r+b") as lease:
        fcntl.flock(lease, fcntl.LOCK_SH | fcntl.LOCK_NB)
        server = subprocess.Popen([binaries / "guild-server", "--state-dir", state],
                                  stdin=lease, stderr=subprocess.PIPE, start_new_session=True,
                                  cwd=root)
        try:
            _, diagnostic = server.communicate(timeout=15)
        except BaseException:
            if server.poll() is None:
                os.killpg(server.pid, signal.SIGKILL)
                server.wait()
            raise
        assert server.returncode == 0 and diagnostic.count(COMPLETE) == 1, diagnostic
    assert (state / ".terminal-runtime.lock").stat().st_size == 0
    print("PASS signed Rust server + Swift helper: launch, pending, work, stopping, retired")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="guild-menu-", dir="/private/tmp") as directory:
        root = Path(directory)
        home = root / "home"
        home.mkdir(mode=0o700)
        os.environ.clear()
        os.environ.update(HOME=str(home), ZDOTDIR=str(home), CODEX_HOME=str(home / ".codex"),
                          GUILD_NO_GLOBAL_HOOKS="1", GUILD_STATE_DIR=str(root / "state"),
                          PATH="/usr/bin:/bin:/usr/sbin:/sbin", SHELL="/bin/sh", LANG="en_US.UTF-8")
        helper = build(root)
        for case in ("short", "fragmented", "limit", "oversize", "eof", "truncated", "unterminated"):
            exchange(helper, case)
        bundled(root, helper)
