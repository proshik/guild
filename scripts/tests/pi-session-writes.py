"""Exercise native metadata writes in an isolated PTY using npm Pi 1.7.0."""

from http.server import ThreadingHTTPServer
from pathlib import Path
import json
import os
import runpy
import select
import shlex
import shutil
import sys
import tempfile
import threading
import time


SCRIPTS = Path(__file__).resolve().parents[1]
BRIDGE = SCRIPTS.parent / "crates/desktop/assets/hooks/pi-guarded-runtime.mjs"
HARNESS = runpy.run_path(str(SCRIPTS / "test-pi-managed-native.py"))
Model = HARNESS["Model"]
Pi = HARNESS["Pi"]
rows = HARNESS["rows"]

EXTENSION = r"""
import { appendFileSync, existsSync, readFileSync } from "node:fs";

export default function (pi) {
  const generationKey = Symbol.for("guild.pi.write-fixture-generation");
  const generation = (process[generationKey] ?? 0) + 1;
  process[generationKey] = generation;
  let unsubscribe;
  function mark(event, manager, extra = {}) {
    appendFileSync(process.env.FIXTURE_LOG, JSON.stringify({
      event, generation, file: manager.getSessionFile(), leaf: manager.getLeafId(), ...extra,
    }) + "\n");
  }
  pi.on("session_start", (_, ctx) => {
    const manager = ctx.sessionManager;
    const subscribe = process[Symbol.for("guild.pi.session-writes.v1")];
    if (typeof subscribe !== "function") {
      mark("missing observer", manager);
      return;
    }
    unsubscribe = subscribe(manager, async () => {
      const file = manager.getSessionFile();
      const entries = readFileSync(file, "utf8").trimEnd().split("\n");
      const tail = JSON.parse(entries[entries.length - 1]);
      mark("written", manager, { tail });
      if (tail.name === "holds callback") {
        await new Promise(resolve => setTimeout(resolve, 550));
        mark("released", manager);
      }
    });
    mark("bound", manager, { persisted: existsSync(manager.getSessionFile()) });
  });
  pi.on("agent_settled", (_, ctx) => mark("settled", ctx.sessionManager));
  pi.on("session_shutdown", () => unsubscribe?.());
  pi.registerCommand("fixture-cache-usage", {
    description: "Append the native cache-warming usage record without a provider call",
    handler: (_, ctx) => ctx.sessionManager.appendUsage("cache_warm", "fixture", "fixture", {
      input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
    }),
  });
  pi.registerCommand("fixture-title-burst", {
    description: "Append several titles during one input event",
    handler: () => {
      pi.setSessionName("first title");
      pi.setSessionName("latest title");
    },
  });
}
"""


def exercise(root, cli, model):
    for name in ("agent", "store", "work"):
        (root / name).mkdir()
    (root / "fixture.mjs").write_text(EXTENSION)
    (root / "agent/models.json").write_text(json.dumps({"providers": {"fixture": {
        "api": "openai-completions",
        "baseUrl": f"http://127.0.0.1:{model.server_port}/v1",
        "apiKey": "local-fixture",
        "models": [{"id": "fixture", "compat": {"supportsDeveloperRole": False}}],
    }}}))
    (root / "agent/settings.json").write_text(json.dumps({
        "compaction": {"enabled": False, "keepRecentTokens": 1},
        "retry": {"enabled": False},
    }))
    node = shutil.which("node")
    assert node, "node is required"
    wrapper = root / "pi"
    wrapper.write_text(f'#!/bin/sh\nexec {shlex.join([node, str(BRIDGE), str(cli)])} "$@"\n')
    wrapper.chmod(0o700)

    with Pi(str(wrapper), root, root / "store", "writes") as pi:
        first = pi.observation(1)
        assert first["event"] == "bound", first
        assert not first["persisted"]
        pi.send("/name before first turn")
        pi.send("FIRST")
        assert pi.observation(2)["event"] == "settled"
        pi.send("SECOND")
        assert pi.observation(3)["event"] == "settled"
        pi.send("THIRD")
        assert pi.observation(4)["event"] == "settled"

        def written(index, kind, **metadata):
            event = pi.observation(index)
            assert event["event"] == "written", event
            assert event["tail"]["type"] == kind and event["tail"]["id"] == event["leaf"], event
            assert all(event["tail"].get(key) == value for key, value in metadata.items()), event
            return event

        pi.send("/name saved title")
        written(5, "session_info", name="saved title")
        pi.send("/model")
        deadline = time.monotonic() + 5
        picker = b"Ctrl+S to set as default"
        while picker not in pi.output:
            assert time.monotonic() < deadline, "The native model selector did not open"
            if select.select([pi.fd], [], [], .05)[0]:
                pi.output += os.read(pi.fd, 65536)
        pi.send("")
        written(6, "model_change", modelId="fixture")
        pi.send("/compact")
        written(7, "compaction")

        pi.send("/name holds callback")
        written(8, "session_info", name="holds callback")
        pi.send("/fixture-title-burst")
        assert pi.observation(9)["event"] == "released"
        written(10, "session_info", name="latest title")
        names = [entry.get("name") for entry in rows(Path(first["file"]))]
        assert "first title" in names and "latest title" in names

        pi.send("/reload")
        reloaded = pi.observation(11)
        assert reloaded["event"] == "bound" and reloaded["generation"] == 2, reloaded
        assert reloaded["file"] == first["file"], reloaded
        pi.send("/name after reload")
        assert written(12, "session_info", name="after reload")["generation"] == 2
        pi.send("!printf PERSISTED_BASH")
        bash = written(13, "message")["tail"]["message"]
        assert bash["role"] == "bashExecution" and bash["output"] == "PERSISTED_BASH", bash
        pi.send("/fixture-cache-usage")
        usage = written(14, "usage")["tail"]
        assert usage["kind"] == "cache_warm" and usage["model"] == "fixture", usage

        prompts = [messages[-1]["content"][0]["text"] for messages in model.messages]
        assert prompts[:3] == ["FIRST", "SECOND", "THIRD"], prompts[:3]
        assert len(prompts) > 3 and all("FIRST" in text or "THIRD" in text
                                       for text in prompts[3:])


if __name__ == "__main__":
    cli = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="guild-pi-writes-") as directory:
        with ThreadingHTTPServer(("127.0.0.1", 0), Model) as provider:
            provider.messages = []
            worker = threading.Thread(target=provider.serve_forever)
            worker.start()
            try:
                exercise(Path(directory).resolve(), cli, provider)
            finally:
                provider.shutdown()
                worker.join()
    print("PASS native Pi writes, coalescing and reload")
