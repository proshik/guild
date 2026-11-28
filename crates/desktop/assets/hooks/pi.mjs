import { realpathSync, readFileSync, unlinkSync } from "node:fs";
import { managedSession, postManagedBinding } from "./managed-session.mjs";
import { startDelivery } from "./delivery.mjs";
import { request } from "node:http";

const launch = __GUILD_PI_LAUNCH__;
const counter = Symbol.for("guild.pi." + launch.runtime);

export default function (pi) {
  const generation = (process[counter] ?? 0) + 1;
  process[counter] = generation;
  let sequence = 0;
  let turn = 0;
  let active = false;
  let closeDelivery;
  let startupText;
  let startupTurn = false;
  let startupInput = false;
  const managed = launch.bindingSocket ? managedSession(pi, launch, (event, cwd, report) =>
    process[counter] === generation
      ? postManagedBinding(launch.bindingSocket, { event, cwd, generation, ...report })
      : undefined) : undefined;

  async function post(event, cwd, extra = {}) {
    if (process[counter] !== generation || realpathSync(cwd) !== launch.cwd) return false;
    const body = JSON.stringify({
      guild_session: launch.session, guild_runtime: launch.runtime,
      pi_event: { event, generation, sequence: ++sequence, pid: process.pid,
        cwd: launch.cwd, turn, ...extra },
    });
    return new Promise((resolve) => {
      const req = request({
        socketPath: launch.socket, path: "/hook", method: "POST",
        headers: { "Content-Type": "application/json", "Content-Length": Buffer.byteLength(body) },
      }, (res) => {
        res.resume();
        resolve(res.statusCode === 204);
      });
      req.on("error", () => resolve(false));
      req.on("close", () => resolve(false));
      req.setTimeout(1000, () => req.destroy());
      req.end(body);
    });
  }

  function report(event, ctx, extra = {}) {
    const id = ctx.sessionManager.getSessionId();
    const file = ctx.sessionManager.getSessionFile();
    if (!id || !file) return false;
    return post(event, ctx.cwd, { id, file, ...extra });
  }

  pi.on("project_trust", async (_event, ctx) => {
    await post("project_trust", ctx.cwd);
  });

  pi.on("session_start", async (_event, ctx) => {
    if (managed && !await managed.bind(ctx)) return;
    try {
      closeDelivery = await startDelivery(launch.delivery, launch.runtime, generation, ctx,
                                          () => active && process[counter] === generation && (!managed || managed.isReady(ctx)));
    } catch {
      // Pi remains usable if the private endpoint cannot be opened.
    }
    active = await report("bind", ctx, { delivery: !!closeDelivery });
    if (!active) {
      await closeDelivery?.();
      if (launch.prompt) ctx.ui.notify("Guild could not bind this Pi session. Enter the initial prompt manually.", "error");
      return;
    }
    if (!launch.prompt) return;
    let text;
    try {
      text = readFileSync(launch.prompt, "utf8");
      unlinkSync(launch.prompt);
    } catch (error) {
      if (error.code === "ENOENT") return;
      throw error;
    }
    setTimeout(async () => {
      if (!active || process[counter] !== generation) return;
      try {
        startupText = text;
        await pi.sendUserMessage(text, { expandPromptTemplates: false });
      } catch {
        startupText = undefined;
        await report("input_failed", ctx);
        ctx.ui.notify("Guild could not submit the initial Pi prompt.", "error");
      }
    }, 150);
  });

  pi.on("input", (event) => {
    startupInput = startupText !== undefined && event.source === "extension" &&
      event.text === startupText;
    if (!startupInput) startupText = undefined;
  });

  pi.on("before_agent_start", (event) => {
    startupTurn = turn === 0 && startupInput && startupText !== undefined &&
      event.messageType === "user" && event.prompt === startupText;
    startupText = undefined;
    startupInput = false;
    if (active) return { systemPrompt: event.systemPrompt + "\n" + launch.instructions };
  });

  let running = false;
  pi.on("agent_start", async (_event, ctx) => {
    if (!active || running) return;
    running = true;
    turn += 1;
    const startup = startupTurn;
    startupTurn = false;
    await report("begin", ctx, { startup });
  });
  pi.on("agent_settled", async (event, ctx) => {
    if (!active || !running) return;
    running = false;
    if (managed) await managed.checkpoint(ctx);
    await report("settle", ctx, { aborted: event.aborted });
  });
  pi.on("session_shutdown", async (_event, ctx) => {
    active = false;
    managed?.suspend();
    await closeDelivery?.();
    await report("unbind", ctx);
  });
}
