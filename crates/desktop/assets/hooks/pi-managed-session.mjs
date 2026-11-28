import { randomUUID } from "node:crypto";
import { closeSync, constants, fsyncSync, lstatSync, openSync } from "node:fs";
import { createConnection } from "node:net";
import { dirname, extname } from "node:path";

function syncPath(path) {
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    fsyncSync(fd);
  } finally {
    closeSync(fd);
  }
}

// post resolves to the receipt echoed by the journal owner after persistence.
export function managedSession(pi, launch, post) {
  let accepted;
  let ready = false;
  let revision = 0;
  let subscription;
  let queue = Promise.resolve();

  let queued;
  function checkpoint(ctx) {
    if (!accepted) return Promise.resolve(false);
    ready = false;
    const generation = revision;
    if (queued?.generation === generation) return queued.next;
    const next = queue.then(() => {
      if (queued?.next === next) queued = undefined;
      if (generation !== revision || !accepted) return false;
      return publish("checkpoint", ctx);
    });
    queued = { generation, next };
    queue = next.catch(() => {});
    return next;
  }

  function suspend() {
    subscription?.();
    subscription = undefined;
    revision += 1;
    accepted = undefined;
    ready = false;
  }


  function observe(ctx, binding = false) {
    const id = ctx.sessionManager.getSessionId();
    const file = ctx.sessionManager.getSessionFile();
    let leaf = ctx.sessionManager.getLeafId() ?? "";
    if (ctx.cwd !== launch.cwd || !id || !file ||
        dirname(file) !== launch.directory || extname(file) !== ".jsonl") {
      throw new Error("Pi switched outside its reserved conversation directory.");
    }
    // A fresh session can have in-memory entries before Pi creates its file.
    if (binding && !lstatSync(file, { throwIfNoEntry: false })) leaf = "";
    return { id, file, leaf };
  }

  async function publish(event, ctx) {
    ready = false;
    const publishing = revision;
    const binding = event === "bind";
    if (binding) accepted = undefined;
    try {
      const observed = observe(ctx, binding);
      if (event === "checkpoint" &&
          (observed.id !== accepted?.id || observed.file !== accepted?.file)) {
        throw new Error("Pi changed its conversation before binding it.");
      }
      if (observed.leaf) {
        syncPath(observed.file);
        syncPath(launch.directory);
      }
      const receipt = randomUUID();
      if (await post(event, ctx.cwd, { ...observed, receipt }) !== receipt) {
        throw new Error("Guild did not accept this Pi binding.");
      }
      if (publishing !== revision) return false;
      const current = observe(ctx, binding);
      if (current.id !== observed.id || current.file !== observed.file ||
          current.leaf !== observed.leaf) return false;
      accepted = observed;
      ready = true;
    } catch (error) {
      ctx.ui.notify(error.message, "error");
    }
    return publishing === revision && ready;
  }

  pi.on("input", () => {
    if (!accepted) return { action: "handled" };
  });
  pi.on("session_tree", async (_event, ctx) => {
    if (!accepted) return;
    ready = false;
    try {
      const { leaf } = observe(ctx);
      pi.appendEntry("guild.managed-leaf-v1", { parent: leaf || null });
      if (observe(ctx).leaf === leaf) throw new Error("Pi did not append its selected branch marker.");
      await checkpoint(ctx);
    } catch (error) {
      ctx.ui.notify(error.message, "error");
    }
  });

  return {
    async bind(ctx) {
      suspend();
      const binding = revision;
      await queue;
      if (binding !== revision || !await publish("bind", ctx) || binding !== revision) return false;
      const subscribe = process[Symbol.for("guild.pi.session-writes.v1")];
      subscription = subscribe?.(ctx.sessionManager, () => checkpoint(ctx));
      return true;
    },
    checkpoint,
    isReady(ctx) {
      if (!ready || !accepted) return false;
      try {
        const current = observe(ctx, true);
        return current.id === accepted.id && current.file === accepted.file &&
          current.leaf === accepted.leaf;
      } catch {
        return false;
      }
    },
    suspend,
  };
}

// The private socket identifies the window's process reservation. The echoed
// nonce is sent only after the coordinator flushes the new binding.
export function postManagedBinding(socket, message) {
  return new Promise((resolve) => {
    const client = createConnection(socket);
    let reply = "";
    function finish(value) {
      resolve(value);
      client.destroy();
    }
    client.setTimeout(5000, () => finish(undefined));
    client.setEncoding("utf8");
    client.on("error", () => finish(undefined));
    client.on("close", () => finish(undefined));
    client.on("data", (chunk) => {
      reply += chunk;
      if (reply.length > 37) finish(undefined);
      else if (reply.endsWith("\n")) finish(reply.slice(0, -1));
    });
    client.on("connect", () => client.write(JSON.stringify(message) + "\n"));
  });
}
