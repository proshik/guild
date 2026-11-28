"""Exercise the managed session adapter in an isolated Pi 1.7.0 PTY."""
import fcntl
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import pty
import select
import shutil
import signal
import struct
import sys
import tempfile
import termios
import threading
import time

HOOK = Path(__file__).resolve().parents[1] / "crates/desktop/assets/hooks/pi-managed-session.mjs"


class Model(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.messages.append(body["messages"])
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta, finish in [({"role": "assistant", "content": "fixture answer"}, None), ({}, "stop")]:
            chunk = {
                "id": "fixture", "object": "chat.completion.chunk", "created": 1,
                "model": "fixture", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
            }
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


class Pi:
    def __init__(self, binary, root, directory, name, *args):
        self.log = root / f"{name}.jsonl"
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            work = root / "work"
            os.chdir(work)
            env = {
                "HOME": str(root), "PATH": "/opt/homebrew/bin:/usr/bin:/bin",
                "TERM": "xterm-256color", "PI_CODING_AGENT_DIR": str(root / "agent"),
                "FIXTURE_LOG": str(self.log), "FIXTURE_DIRECTORY": str(directory),
            }
            os.execve(binary, [
                binary, "--offline", "--no-mcp", "--no-approve",
                "--model", "fixture/fixture", "--session-dir", str(directory),
                "--extension", str(root / "fixture.mjs"), *args,
            ], env)
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", 32, 120, 0, 0))
        self.output = b""

    def send(self, text):
        os.write(self.fd, text.encode() + b"\r")

    def observation(self, count):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if select.select([self.fd], [], [], 0.05)[0]:
                raw = os.read(self.fd, 65536)
                self.output += raw
                if b"\x1b[?u" in raw:
                    os.write(self.fd, b"\x1b[?0u")
                if b"\x1b[c" in raw:
                    os.write(self.fd, b"\x1b[?62;22c")
            if self.log.exists() and len(events := rows(self.log)) >= count:
                return events[count - 1]
        raise AssertionError(self.output[-3000:].decode(errors="replace"))

    def __enter__(self):
        return self

    def __exit__(self, *_args):
        try:
            os.kill(self.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
        os.close(self.fd)
        os.waitpid(self.pid, 0)


def run(binary, root, model):
    for name in ("agent", "source", "destination", "work"):
        (root / name).mkdir(mode=0o700)
    shutil.copyfile(HOOK, root / HOOK.name)
    (root / "agent/models.json").write_text(json.dumps({"providers": {"fixture": {
        "api": "openai-completions", "baseUrl": f"http://127.0.0.1:{model.server_port}/v1",
        "apiKey": "local-fixture", "models": [{"id": "fixture", "compat": {"supportsDeveloperRole": False}}],
    }}}))
    (root / "fixture.mjs").write_text("""
import { appendFileSync } from "node:fs";
import { managedSession } from "./pi-managed-session.mjs";
export default function (pi) {
  const key = Symbol.for("guild.fixture.generation");
  const generation = (process[key] ?? 0) + 1;
  process[key] = generation;
  const managed = managedSession(pi, {
    cwd: process.cwd(), directory: process.env.FIXTURE_DIRECTORY,
  }, async (event, _cwd, data) => {
    appendFileSync(process.env.FIXTURE_LOG, JSON.stringify({ event, generation, ...data }) + "\\n");
    return data.receipt;
  });
  pi.on("session_start", async (_event, ctx) => { await managed.bind(ctx); });
  pi.on("agent_settled", async (_event, ctx) => { await managed.checkpoint(ctx); });
  pi.registerCommand("fixture-select", {
    description: "Select a fixture branch",
    handler: async (id, ctx) => ctx.navigateTree(id, { summarize: false }),
  });
}
""")
    with Pi(binary, root, root / "source", "source") as pi:
        original = pi.observation(1)
        pi.send("KEEP_MARKER")
        selected = pi.observation(2)
        pi.send("UNSELECTED_BRANCH")
        pi.observation(3)
        pi.send(f"/fixture-select {selected['leaf']}")
        marker = pi.observation(4)
    source = Path(original["file"])
    raw = source.read_bytes()
    assert rows(source)[-1]["parentId"] == selected["leaf"]
    assert rows(source)[-1]["id"] == marker["leaf"]
    staged = root / "destination" / source.name
    staged.write_bytes(raw)
    with Pi(binary, root, staged.parent, "restored", "--session", str(staged)) as pi:
        restored = pi.observation(1)
        assert restored["id"] == original["id"] and restored["leaf"] == marker["leaf"]
        pi.send("RESTORED_ONLY")
        pi.observation(2)
        context = json.dumps(model.messages[-1])
        assert "KEEP_MARKER" in context and "UNSELECTED_BRANCH" not in context
        assert staged.read_bytes().startswith(raw)
        assert source.read_bytes() == raw
        pi.send("/new")
        new = pi.observation(3)
        assert new["generation"] == 2 and new["id"] != original["id"]
        assert Path(new["file"]).parent == staged.parent


if __name__ == "__main__":
    pi_binary = str(Path(sys.argv[1] if len(sys.argv) > 1 else shutil.which("pi")).resolve())
    with tempfile.TemporaryDirectory(prefix="guild-pi-native-") as directory:
        with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
            server.messages = []
            worker = threading.Thread(target=server.serve_forever)
            worker.start()
            try:
                run(pi_binary, Path(directory).resolve(), server)
            finally:
                server.shutdown()
                worker.join()
    print("PASS native Pi selected branch, exact tree, and private /new")
