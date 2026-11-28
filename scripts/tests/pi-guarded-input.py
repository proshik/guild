"""Run with python3 and the absolute unbundled CLI path from npm Pi 1.7.0."""

import json
import os
import select
import pty
import subprocess
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread


BRIDGE = Path(__file__).resolve().parents[2] / "crates/desktop/assets/hooks/pi-guarded-runtime.mjs"
EXTENSION = r"""
import { appendFileSync, existsSync, readFileSync, unlinkSync } from "node:fs";
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const { PROBE_LOG: log, PROBE_REQUEST: path } = process.env;
const mark = (event, extra = {}) => appendFileSync(log, JSON.stringify({ event, ...extra }) + "\n");
export default function (pi) {
  let timer;
  pi.on("session_start", (_, ctx) => {
    const manager = ctx.sessionManager;
    const identity = {
      sessionId: manager.getSessionId(),
      sessionFile: manager.getSessionFile(),
      leaf: manager.getLeafId(),
    };
    mark("bound", identity);
    timer = setInterval(async () => {
      if (!existsSync(path)) return;
      const request = JSON.parse(readFileSync(path, "utf8"));
      unlinkSync(path);
      if (request.id === "sample") {
        mark("draft", { text: ctx.ui.getEditorText() });
        return;
      }
      const target = { ...identity, leaf: manager.getLeafId() };
      await process[Symbol.for("guild.pi.guarded-input.v1")](
        ctx.ui, { ...target, ...request }, (reply) => mark("receipt", reply));
    }, 20);
  });
  pi.on("session_shutdown", () => clearInterval(timer));
  pi.on("input", async (event) => {
    if (event.text === "early" || event.text === "overlap") {
      mark("preparing", { text: event.text });
      await delay(800);
    }
  });
  pi.on("before_agent_start", async (event) => {
    if (event.prompt === "/literal\n@file café") {
      mark("preparing-agent");
      await delay(700);
    }
  });
  let turn = 0;
  pi.on("agent_settled", () => mark("settled", { turn: ++turn }));
}
"""


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.turns.append(body["messages"][-1]["content"][0]["text"])
        response = {
            "id": "chat", "object": "chat.completion.chunk", "created": 1, "model": "fake",
            "choices": [{"index": 0, "delta": {"role": "assistant", "content": "fixture"},
                         "finish_reason": "stop"}],
        }
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        self.wfile.write(f"data: {json.dumps(response)}\n\ndata: [DONE]\n\n".encode())


def check(cli: Path):
    with tempfile.TemporaryDirectory(prefix="guild-pi-admission-") as name:
        root = Path(name)
        log = root / "events"
        request = root / "request"
        extension = root / "probe.mjs"
        extension.write_text(EXTENSION)
        store = root / "sessions"
        store.mkdir()
        provider = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
        provider.turns = []
        server = Thread(target=provider.serve_forever)
        server.start()
        config = root / "agent"
        config.mkdir()
        (config / "models.json").write_text(json.dumps({"providers": {"fixture": {
            "api": "openai-completions", "baseUrl": f"http://127.0.0.1:{provider.server_port}/v1",
            "apiKey": "fixture", "models": [{"id": "fake", "compat": {"supportsDeveloperRole": False}}],
        }}}))
        env = {"HOME": name, "PI_CODING_AGENT_DIR": str(config),
               "PATH": os.environ["PATH"], "TERM": "xterm-256color",
               "PROBE_LOG": str(log), "PROBE_REQUEST": str(request)}
        argv = ["node", str(BRIDGE)]
        try:
            verified = subprocess.run([*argv, "--check", str(cli)], check=True,
                                      env=env, cwd=root, capture_output=True, text=True)
            assert verified.stdout == "guild-pi-guarded-input-v1\n"
            assert not log.exists(), "the version check launched Pi"
            counterfeit = root / "@earendil-works/pi-coding-agent"
            (counterfeit / "dist").mkdir(parents=True)
            (counterfeit / "package.json").write_bytes((cli.parents[1] / "package.json").read_bytes())
            changed_cli = counterfeit / "dist/cli.js"
            changed_cli.write_bytes(cli.read_bytes() + b"\n")
            changed = subprocess.run([*argv, "--check", str(changed_cli)],
                                     capture_output=True, env=env, cwd=root)
            assert changed.returncode != 0 and b"unsupported Pi runtime file: dist/cli.js" in changed.stderr
            rejected = subprocess.run([*argv, "--check", str(cli.parent / "bundle/cli.js")],
                                      capture_output=True, env=env, cwd=root)
            assert rejected.returncode != 0
            master, slave = pty.openpty()
            try:
                process = subprocess.Popen(
                    [*argv, str(cli), "--offline", "--no-mcp", "--model", "fixture/fake",
                     "--session-dir", str(store), "--extension", str(extension)],
                    stdin=slave, stdout=slave, stderr=slave, env=env, cwd=root)
                terminal = bytearray()
                def drain():
                    while select.select([master], [], [], 0)[0]:
                        try:
                            terminal.extend(os.read(master, 65536))
                        except OSError:
                            break
                try:
                    def wait(event, **facts):
                        deadline = time.monotonic() + 8
                        while time.monotonic() < deadline:
                            drain()
                            events = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
                            for entry in events:
                                if entry["event"] == event and all(entry.get(k) == v for k, v in facts.items()):
                                    return entry
                            assert process.poll() is None, terminal.decode(errors="replace")
                            time.sleep(0.025)
                        raise AssertionError((event, facts, log.read_text(), terminal.decode(errors="replace")[-2000:]))

                    def send(id, text="", **identity):
                        temporary = root / "request-next"
                        temporary.write_text(json.dumps({"id": id, "text": text, **identity}))
                        temporary.rename(request)

                    first = wait("bound")
                    time.sleep(0.5)
                    os.write(master, b"/model\r")
                    time.sleep(0.3)
                    send("picker", "picker")
                    wait("receipt", id="picker", disposition="refused")
                    os.write(master, b"\x1b")
                    time.sleep(0.35)
                    send("early", "early")
                    wait("preparing", text="early")
                    os.write(master, b"draft during preflight")
                    wait("receipt", id="early", disposition="refused")
                    os.write(master, b"\x15")
                    time.sleep(0.2)
                    send("first", "overlap")
                    wait("preparing", text="overlap")
                    send("second", "overlap second")
                    wait("receipt", id="second", disposition="refused")
                    wait("receipt", id="first", disposition="started")
                    wait("settled")
                    send("literal", "/literal\n@file café")
                    wait("receipt", id="literal", disposition="admitted")
                    wait("preparing-agent")
                    os.write(master, b"next draft")
                    send("sample")
                    wait("draft", text="next draft")
                    wait("receipt", id="literal", disposition="started")
                    wait("settled", turn=2)
                    assert provider.turns == ["overlap", "/literal\n@file café"], provider.turns
                    os.write(master, b"\x15/new\r")
                    time.sleep(0.6)
                    send("old", "old conversation", sessionId=first["sessionId"],
                         sessionFile=first["sessionFile"], leaf=first["leaf"])
                    wait("receipt", id="old", disposition="refused")
                    bound = [json.loads(line) for line in log.read_text().splitlines()
                             if '"bound"' in line]
                    assert len(bound) == 2 and bound[-1]["sessionId"] != first["sessionId"], bound
                    os.write(master, b"/reload\r")
                    time.sleep(0.8)
                    send("after reload", "early", sessionId=bound[-1]["sessionId"])
                    wait("receipt", id="after reload", disposition="admitted")
                    wait("receipt", id="after reload", disposition="started")
                    lines = Path(first["sessionFile"]).read_text().splitlines()
                    user_text = [record["message"]["content"][0]["text"]
                                 for line in lines if (record := json.loads(line)).get("type") == "message"
                                 and record["message"]["role"] == "user"]
                    assert user_text == ["overlap", "/literal\n@file café"], user_text
                finally:
                    process.terminate()
                    try:
                        process.wait(timeout=3)
                    except subprocess.TimeoutExpired:
                        process.kill()
                        process.wait()
            finally:
                os.close(master)
                os.close(slave)
        finally:
            provider.shutdown()
            provider.server_close()
            server.join()


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve())
