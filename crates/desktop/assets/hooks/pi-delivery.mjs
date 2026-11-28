import { lstatSync, chmodSync } from "node:fs";
import { createServer } from "node:net";
import { dirname } from "node:path";

const guarded = Symbol.for("guild.pi.guarded-input.v1");
const MAX_TEXT_BYTES = 32 * 1024;
const MAX_FRAME_BYTES = 6 * MAX_TEXT_BYTES + 8192;
const SOCKET_TIMEOUT_MS = 5000;
const ADMISSION_TIMEOUT_MS = 4000;

function sameBinding(a, b) {
  return a?.runtime === b.runtime && a.generation === b.generation &&
    a.sessionId === b.sessionId && a.sessionFile === b.sessionFile;
}

function reply(socket, message, last = true) {
  if (socket.destroyed || socket.writableEnded) return;
  const line = JSON.stringify(message) + "\n";
  if (last) socket.end(line);
  else socket.write(line);
}

/** Own the socket for one bound extension instance. Await close before rebinding. */
export async function startDelivery(path, runtime, generation, ctx, ownsGeneration = () => true) {
  if (typeof process[guarded] !== "function") return;
  const parent = lstatSync(dirname(path));
  if (!parent.isDirectory() || parent.uid !== process.getuid() || (parent.mode & 0o777) !== 0o700) {
    throw new Error("Pi delivery needs a private launch directory");
  }
  const manager = ctx.sessionManager;
  const binding = {
    runtime, generation,
    sessionId: manager.getSessionId(),
    sessionFile: manager.getSessionFile(),
  };
  let closing;
  let busy = false;
  const sockets = new Set();
  const server = createServer({ allowHalfOpen: true }, (socket) => {
    sockets.add(socket);
    const admissionDeadline = performance.now() + ADMISSION_TIMEOUT_MS;
    const isCurrent = () => !closing && !socket.destroyed && ownsGeneration() &&
      performance.now() < admissionDeadline;
    const timeout = setTimeout(() => socket.destroy(), SOCKET_TIMEOUT_MS);
    socket.on("error", () => socket.destroy());
    socket.on("close", () => {
      clearTimeout(timeout);
      sockets.delete(socket);
    });
    let chunks = [];
    let length = 0;
    socket.on("data", (chunk) => {
      length += chunk.length;
      if (length > MAX_FRAME_BYTES) {
        socket.destroy();
        return;
      }
      chunks.push(chunk);
    });
    socket.on("end", () => {
      let request;
      try {
        const frame = new TextDecoder("utf-8", { fatal: true }).decode(Buffer.concat(chunks));
        if (!frame.endsWith("\n") || frame.indexOf("\n") !== frame.length - 1) {
          socket.destroy();
          return;
        }
        request = JSON.parse(frame);
      } catch {
        socket.destroy();
        return;
      } finally {
        chunks = [];
      }
      const current = isCurrent() && manager.getSessionId() === binding.sessionId &&
        manager.getSessionFile() === binding.sessionFile;
      const leaf = manager.getLeafId() ?? null;
      if (request?.op === "inspect") {
        const matches = current && sameBinding(request.binding, binding);
        reply(socket, matches ? { op: "snapshot", binding, leaf } : { op: "refused" });
        return;
      }
      const id = request?.id;
      if (request?.op !== "submit" || typeof id !== "string" || !id || Buffer.byteLength(id) > 128) {
        socket.destroy();
        return;
      }
      const report = (disposition) => reply(socket, { op: "delivery", id, disposition },
                                            disposition !== "admitted");
      const { text, expires } = request;
      const admittedInTime = () => isCurrent() && (expires === undefined ||
        (Number.isSafeInteger(expires) && Date.now() < expires));

      if (!current || !admittedInTime() || !sameBinding(request.binding, binding) || request.leaf !== leaf || busy ||
          typeof text !== "string" || !text.trim() || text.includes("\0") ||
          Buffer.byteLength(text) > MAX_TEXT_BYTES) {
        report("refused");
        return;
      }
      let ui;
      try {
        ui = ctx.ui;
      } catch {
        report("refused");
        return;
      }
      busy = true;
      void process[guarded](ui, { ...binding, leaf, id, text, isCurrent: admittedInTime }, ({ id: response, disposition }) => {
        if (response === id) report(disposition);
      }).catch(() => {
        // Dispatch was attempted. A closed channel represents unknown delivery.
        socket.destroy();
      }).finally(() => { busy = false; });
    });
  });
  server.maxConnections = 8;
  await new Promise((resolve, reject) => {
    const failure = (error) => { reject(error); };
    server.once("error", failure);
    server.listen(path, () => {
      server.removeListener("error", failure);
      try {
        chmodSync(path, 0o600);
        resolve();
      } catch (error) {
        server.close(() => reject(error));
      }
    });
  });

  function close() {
    closing ??= new Promise((resolve) => {
      for (const socket of sockets) socket.destroy();
      server.close(resolve);
    });
    return closing;
  }
  server.on("error", () => { void close(); });
  return close;
}
