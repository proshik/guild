import { randomUUID } from "node:crypto";
import { closeSync, constants, fsyncSync, lstatSync, openSync } from "node:fs";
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

  function observe(ctx) {
    const id = ctx.sessionManager.getSessionId();
    const file = ctx.sessionManager.getSessionFile();
    const leaf = ctx.sessionManager.getLeafId() ?? "";
    if (ctx.cwd !== launch.cwd || !id || !file ||
        dirname(file) !== launch.directory || extname(file) !== ".jsonl") {
      throw new Error("Pi switched outside its reserved conversation directory.");
    }
    return { id, file, leaf };
  }

  async function publish(event, ctx) {
    ready = false;
    const publishing = ++revision;
    try {
      const observed = observe(ctx);
      if (event === "checkpoint" &&
          (observed.id !== accepted?.id || observed.file !== accepted?.file)) {
        throw new Error("Pi changed its conversation before binding it.");
      }
      // Pi can have in-memory startup entries before it creates the JSONL.
      if (event === "bind" && !lstatSync(observed.file, { throwIfNoEntry: false })) {
        observed.leaf = "";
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
      accepted = observed;
      ready = true;
    } catch (error) {
      ctx.ui.notify(error.message, "error");
    }
    return ready;
  }

  pi.on("input", () => {
    if (!ready) return { action: "handled" };
  });
  pi.on("session_tree", async (_event, ctx) => {
    if (!ready) return;
    ready = false;
    try {
      const { leaf } = observe(ctx);
      pi.appendEntry("guild.managed-leaf-v1", { parent: leaf || null });
      if (observe(ctx).leaf === leaf) throw new Error("Pi did not append its selected branch marker.");
      await publish("checkpoint", ctx);
    } catch (error) {
      ctx.ui.notify(error.message, "error");
    }
  });

  return {
    bind: (ctx) => publish("bind", ctx),
    checkpoint: (ctx) => publish("checkpoint", ctx),
    suspend() {
      revision += 1;
      ready = false;
    },
  };
}
