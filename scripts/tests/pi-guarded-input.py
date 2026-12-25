"""Run with python3 and the absolute unbundled CLI path from npm Pi 1.7.0."""

import json
import os
import select
import socket
import pty
import subprocess
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread


HOOKS = Path(__file__).resolve().parents[2] / "crates/desktop/assets/hooks"
BRIDGE = HOOKS / "pi-guarded-runtime.mjs"
EXTENSION = r"""
import { appendFileSync, existsSync, readFileSync, unlinkSync } from "node:fs";
const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const { PROBE_LOG: log, PROBE_REQUEST: path, PROBE_SOCKET, PROBE_DELIVERY } = process.env;
const delivery = PROBE_DELIVERY ? await import(PROBE_DELIVERY) : undefined;
const mark = (event, extra = {}) => appendFileSync(log, JSON.stringify({ event, ...extra }) + "\n");
export default function (pi) {
  let timer;
  let close;
  const generationKey = Symbol.for("guild.pi.test-generation");
  const generation = (process[generationKey] ?? 0) + 1;
  process[generationKey] = generation;
  pi.on("session_start", async (_, ctx) => {
    const manager = ctx.sessionManager;
    const identity = {
      sessionId: manager.getSessionId(),
      sessionFile: manager.getSessionFile(),
      leaf: manager.getLeafId(),
    };
    if (delivery) close = await delivery.startDelivery(PROBE_SOCKET, "fixture", generation, ctx);
    mark("bound", { ...identity, generation });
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
  pi.on("session_shutdown", async () => {
    clearInterval(timer);
    await close?.();
  });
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


def frames(path, message):
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as peer:
        peer.settimeout(6)
        peer.connect(path)
        peer.sendall(json.dumps(message).encode() + b"\n")
        peer.shutdown(socket.SHUT_WR)
        with peer.makefile("r", encoding="utf-8") as lines:
            for line in lines:
                yield json.loads(line)


def check(cli: Path, transport=False):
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
        socket_path = root / "r.sock"
        if transport:
            env.update(PROBE_SOCKET=str(socket_path),
                       PROBE_DELIVERY=(HOOKS.parents[2] / "terminal/assets/pi/pi-delivery.mjs").as_uri())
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
                replies = []
                clients = []

                def events():
                    return [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []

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
                            for entry in [*events(), *replies]:
                                if entry["event"] == event and all(entry.get(k) == v for k, v in facts.items()):
                                    return entry
                            assert process.poll() is None, terminal.decode(errors="replace")
                            time.sleep(0.025)
                        raise AssertionError((event, facts, log.read_text(), terminal.decode(errors="replace")[-2000:]))

                    def send(id, text="", **identity):
                        if transport and id != "sample":
                            latest = next(entry for entry in reversed(events()) if entry["event"] == "bound")
                            binding = {key: identity.get(key, latest[key])
                                       for key in ["generation", "sessionId", "sessionFile"]}
                            binding["runtime"] = "fixture"

                            def deliver():
                                try:
                                    inspected = list(frames(str(socket_path), {"op": "inspect", "binding": binding}))
                                    if inspected == [{"op": "refused"}]:
                                        replies.append({"event": "receipt", "id": id, "disposition": "refused"})
                                        return
                                    assert len(inspected) == 1 and inspected[0]["binding"] == binding, inspected
                                    for frame in frames(str(socket_path), {
                                        "op": "submit", "binding": binding, "leaf": inspected[0]["leaf"],
                                        "id": id, "text": text,
                                    }):
                                        assert frame["op"] == "delivery"
                                        replies.append({"event": "receipt", **frame})
                                except (OSError, AssertionError, KeyError) as error:
                                    replies.append({"event": "transport error", "id": id, "error": str(error)})

                            client = Thread(target=deliver)
                            client.start()
                            clients.append(client)
                            return
                        temporary = root / "request-next"
                        temporary.write_text(json.dumps({"id": id, "text": text, **identity}))
                        temporary.rename(request)

                    first = wait("bound")
                    if transport:
                        pinned = {key: first[key] for key in ["generation", "sessionId", "sessionFile"]}
                        pinned["runtime"] = "fixture"
                        stale = list(frames(str(socket_path), {
                            "op": "submit", "binding": pinned, "leaf": "stale entry",
                            "id": "wrong leaf", "text": "do not submit this",
                        }))
                        assert stale == [{"op": "delivery", "id": "wrong leaf", "disposition": "refused"}]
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
                    wait("bound", generation=2)
                    if transport:
                        send("old generation", "stale generation", generation=1)
                        wait("receipt", id="old generation", disposition="refused")
                    send("old", "old conversation", sessionId=first["sessionId"],
                         sessionFile=first["sessionFile"], leaf=first["leaf"])
                    wait("receipt", id="old", disposition="refused")
                    bound = [json.loads(line) for line in log.read_text().splitlines()
                             if '"bound"' in line]
                    assert len(bound) == 2 and bound[-1]["sessionId"] != first["sessionId"], bound
                    os.write(master, b"/reload\r")
                    wait("bound", generation=3)
                    time.sleep(0.3)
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
                    for client in clients:
                        client.join()
            finally:
                os.close(master)
                os.close(slave)
        finally:
            provider.shutdown()
            provider.server_close()
            server.join()


if __name__ == "__main__":
    check(Path(sys.argv[1]).resolve(), transport="--transport" in sys.argv[2:])
