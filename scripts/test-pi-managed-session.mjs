import assert from "node:assert/strict";
import { appendFileSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { managedSession } from "../crates/desktop/assets/hooks/pi-managed-session.mjs";

test("a managed bind needs an exact receipt and a tree selection reports the appended marker", async () => {
  const directory = realpathSync(mkdtempSync(join(tmpdir(), "guild-pi-test-")));
  try {
    const file = join(directory, "session.jsonl");
    const id = "01a2239e-42c3-76c1-93b5-0442af530238";
    const handlers = new Map();
    let leaf = "last";
    writeFileSync(file, "");
    const pi = {
      on(event, callback) { handlers.set(event, callback); },
      appendEntry(customType, data) {
        assert.equal(customType, "guild.managed-leaf-v1");
        assert.deepEqual(data, { parent: "older" });
        leaf = "marker";
        appendFileSync(file, JSON.stringify({ id: leaf, parentId: data.parent }) + "\n");
      },
    };
    const ctx = {
      cwd: directory,
      sessionManager: {
        getSessionId: () => id,
        getSessionFile: () => file,
        getLeafId: () => leaf,
      },
      ui: { notify() {} },
    };
    const reports = [];
    let matching = false;
    let defer;
    const managed = managedSession(pi, { directory, cwd: directory }, async (event, cwd, data) => {
      reports.push({ event, cwd, data });
      if (defer) await defer;
      return matching ? data.receipt : "unrelated";
    });
    assert.equal(await managed.bind(ctx), false);
    assert.equal(handlers.get("input")().action, "handled");
    matching = true;
    assert.equal(await managed.bind(ctx), true);
    assert.equal(handlers.get("input")(), undefined);
    leaf = "older";
    await handlers.get("session_tree")({}, ctx);
    assert.equal(reports.at(-1).event, "checkpoint");
    assert.equal(reports.at(-1).data.leaf, "marker");
    assert.equal(managed.isReady(ctx), true);

    let reply;
    defer = new Promise((resolve) => { reply = resolve; });
    const checkpoint = managed.checkpoint(ctx);
    assert.equal(handlers.get("input")(), undefined);
    await Promise.resolve();
    leaf = "concurrent";
    reply();
    assert.equal(await checkpoint, false);
    assert.equal(managed.isReady(ctx), false);

    defer = new Promise((resolve) => { reply = resolve; });
    const suspended = managed.checkpoint(ctx);
    managed.suspend();
    reply();
    assert.equal(await suspended, false);
    assert.equal(handlers.get("input")().action, "handled");
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
