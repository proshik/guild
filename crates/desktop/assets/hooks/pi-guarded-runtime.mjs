import { createHash } from "node:crypto";
import { readFileSync, realpathSync } from "node:fs";
import { createRequire } from "node:module";
import { basename, dirname, isAbsolute, join } from "node:path";
import { pathToFileURL } from "node:url";

// The npm distribution also contains a bundled CLI with separate copies of
// these classes. Guard only the unbundled entry point of this exact release.
const packageName = "pi-coding-agent";
const qualified = {
  "package.json": "032cb167937cb453b3d3d8565ce1e4d91cc05ccbaa01169a4794988373477583",
  "dist/cli.js": "8189b66abc4f9f431dbb70941dcba690d76d040de1fbfff212886be35a53639d",
  "dist/main.js": "4351b7e992e1b55f41c8bfcdb155d7436b3e12db9cad4d0f5e3f8d022f220c43",
  "dist/modes/index.js": "42bd65ff8aee4f60dfcfcfb9db66772219281585cdbef845df747c8846618a87",
  "dist/core/extensions/index.js": "9a99fd14edb60079a3c604d6045cbad7d461c3ba1ce88331f5d549372f14c46d",
  "dist/index.js": "4569157e6038be9840fa514db4b00a27fd0be9e3622cc7b49a281de6c027d7ff",
  "dist/core/agent-session.js": "3b3fd8453952e6c892d80f1e04f38462736c4758681a38ca1a865bf73ccb844f",
  "dist/core/agent-session-runtime.js": "d4a7b91eea5ca280870ebcf05dd8bfe67355dbb7136bd8365466ccae98685582",
  "dist/core/session-manager.js": "bd7a15cc87b3e0ee99c9093fcd4b66694eb6fb6a0db9a809fe03d4fa80242e1f",
  "dist/core/extensions/runner.js": "f69b040c5144987a467176ccc4bc219423005e93149a569400c95ec6c69164a4",
  "dist/modes/interactive/interactive-mode.js": "7e5b0d760ee281e0b6c263a7460c716ab2806c5b1f576a21d2aea0780e03f388",
  "../pi-tui/package.json": "e8841fb636c2b2a772dace355f73063b1a2d2e1612cfe3308254c2d521eb8a85",
  "../pi-tui/dist/index.js": "968593848d31fc18921fac7b065e0e81a0c95c99916e04bf4de5c877dee14d03",
  "../pi-agent-core/package.json": "ebc6e0d7afd24087309c8936ba6083c907e074a9d91286d486b10a2bff00b5e9",
  "../pi-agent-core/dist/index.js": "40cb358d7f05594e9b67845a78ae50ad05e8375f0cfa8cee8a74801556c09afd",
  "../pi-tui/dist/tui.js": "de38710a983e5f67d81ad47fa60cdb80971e9944c32e0899fcadb4fe314d3a5e",
  "../pi-tui/dist/components/editor.js": "7305bb832608276e405b661eb6b0307e0471224b84dafe3be0d51096556f4941",
  "../pi-agent-core/dist/agent.js": "f45ae001e2b14fced8ae151f0a00303b5fbdb5fc4b25418d45de6a5546f48a8c",
  "../pi-agent-core/dist/agent-loop.js": "804c6b15e67f265cb1fe5f09b4e0c7a3fd502e3e5f086ae0378ca6864436b75e",
};

function validate(path) {
  if (!path || !isAbsolute(path)) throw new Error("expected an absolute Pi CLI path");
  const cli = realpathSync(path);
  const root = dirname(dirname(cli));
  if (cli !== join(root, "dist", "cli.js") ||
      basename(root) !== packageName || basename(dirname(root)) !== "@earendil-works") {
    throw new Error("expected the unbundled npm Pi CLI");
  }
  for (const [name, expected] of Object.entries(qualified)) {
    const actual = createHash("sha256").update(readFileSync(join(root, name))).digest("hex");
    if (actual !== expected) throw new Error(`unsupported Pi runtime file: ${name}`);
  }
  const sdk = join(root, "dist", "index.js");
  const resolve = createRequire(sdk).resolve;
  for (const dependency of ["pi-tui", "pi-agent-core"]) {
    const installed = resolve(`@earendil-works/${dependency}/package.json`);
    const checked = realpathSync(join(root, "..", dependency, "package.json"));
    if (installed !== checked) throw new Error(`unexpected Pi dependency layout: ${dependency}`);
  }
  return { cli, sdk };
}

function trackTransitions(prototype, methods, transitions) {
  for (const method of methods) {
    const original = prototype[method];
    prototype[method] = async function (...args) {
      transitions.set(this, (transitions.get(this) ?? 0) + 1);
      try {
        return await original.apply(this, args);
      } finally {
        transitions.set(this, transitions.get(this) - 1);
      }
    };
  }
}

function observeSessionWrites(SessionManager) {
  const metadata = new Set(["session_info", "compaction", "model_change", "thinking_level_change", "label"]);
  const subscriptions = new WeakMap();
  process[Symbol.for("guild.pi.session-writes.v1")] = (manager, checkpoint) => {
    if (!(manager instanceof SessionManager) || typeof checkpoint !== "function") return;
    const subscription = { checkpoint, pending: false, running: false };
    subscriptions.set(manager, subscription);
    return () => {
      if (subscriptions.get(manager) === subscription) subscriptions.delete(manager);
    };
  };

  const append = SessionManager.prototype._appendEntry;
  SessionManager.prototype._appendEntry = function (entry) {
    const result = append.call(this, entry);
    const subscription = subscriptions.get(this);
    const checkpoint = metadata.has(entry.type) ||
      (entry.type === "message" && entry.message?.role === "bashExecution") ||
      (entry.type === "usage" && entry.kind === "cache_warm");
    // Pi keeps setup entries in memory until the first conversation message.
    if (!subscription || !checkpoint || !this.persist ||
        !this.flushed || !this.getSessionFile()) return result;

    subscription.pending = true;
    if (!subscription.running) {
      subscription.running = true;
      queueMicrotask(async () => {
        while (subscription.pending && subscriptions.get(this) === subscription) {
          subscription.pending = false;
          try {
            await subscription.checkpoint();
          } catch (error) {
            process.emitWarning(String(error));
          }
        }
        subscription.running = false;
      });
    }
    return result;
  };
}

function install({ AgentSession, AgentSessionRuntime, ExtensionRunner, InteractiveMode, SessionManager }) {
  observeSessionWrites(SessionManager);
  const requestOption = Symbol("guarded input request");
  const modes = new WeakMap();
  const contexts = new WeakMap();
  const triggers = new WeakMap();
  const transitions = new WeakMap();
  trackTransitions(AgentSessionRuntime.prototype,
                   ["switchSession", "newSession", "fork", "importFromJsonl", "dispose"], transitions);
  trackTransitions(AgentSession.prototype, ["reload", "navigateTree"], transitions);

  const createContext = InteractiveMode.prototype.createExtensionUIContext;
  InteractiveMode.prototype.createExtensionUIContext = function () {
    const ui = createContext.call(this);
    modes.set(ui, this);
    return ui;
  };
  const bindContext = ExtensionRunner.prototype.setUIContext;
  ExtensionRunner.prototype.setUIContext = function (ui, ...args) {
    const mode = modes.get(ui);
    contexts.get(this.uiContext)?.unsubscribe();
    bindContext.call(this, ui, ...args);
    if (mode) {
      let revision = 0;
      const unsubscribe = ui.onTerminalInput(() => { revision++; });
      contexts.set(this.uiContext, { mode, revision: () => revision, unsubscribe });
    }
  };

  const prepare = AgentSession.prototype._preparePrompt;
  AgentSession.prototype._preparePrompt = async function (text, options) {
    const trigger = await prepare.call(this, text, options);
    const request = options?.[requestOption];
    if (request && trigger) triggers.set(trigger, request);
    return trigger;
  };

  const start = AgentSession.prototype._startRun;
  AgentSession.prototype._startRun = async function (trigger, onStarted) {
    const request = triggers.get(trigger);
    if (!request) return start.call(this, trigger, onStarted);
    triggers.delete(trigger);
    if (trigger.prompt !== request.text || trigger.images?.length || !request.guard()) {
      request.report("refused");
      return;
    }
    // The pinned start sets the session busy synchronously before its first
    // await. Nothing can change the checked TUI state between check and claim.
    const run = start.call(this, trigger, onStarted);
    request.report("admitted");
    await run;
  };

  process[Symbol.for("guild.pi.guarded-input.v1")] = async (ui, { id, text, sessionId, sessionFile, leaf, isCurrent = () => true }, reply) => {
    const context = contexts.get(ui);
    let admitted = false;
    const report = (disposition) => {
      if (disposition === "admitted") admitted = true;
      reply({ id, disposition });
    };
    if (!context || typeof id !== "string" || !id ||
        typeof text !== "string" || !text.trim() ||
        typeof sessionId !== "string" || typeof sessionFile !== "string") {
      report("refused");
      return;
    }
    const { mode, revision } = context;
    const session = mode.session;
    const manager = session.sessionManager;
    const runner = session.extensionRunner;
    const initialRevision = revision();
    const pristine = () =>
      mode.isInitialized && !mode.shutdownRequested && mode.onInputCallback &&
      !mode.pendingUserInputs.length && !mode.activeSelectorToken && !mode.isBashMode &&
      !mode.extensionDialogs.length && !mode.ui.hasOverlay() &&
      mode.editor === mode.defaultEditor && mode.ui.getFocusedComponent() === mode.defaultEditor &&
      !mode.defaultEditor.isShowingAutocomplete() && ui.getEditorText() === "";
    const guard = () =>
      isCurrent() && mode.session === session && session.extensionRunner === runner && runner.uiContext === ui &&
      manager.getSessionId() === sessionId && manager.getSessionFile() === sessionFile &&
      (manager.getLeafId() ?? null) === leaf && revision() === initialRevision &&
      !transitions.get(mode.runtimeHost) && !transitions.get(session) &&
      session.isIdle && !session.pendingMessageCount && !session.agent.hasQueuedMessages() &&
      !session._promptPreflightCount && !session._isEmittingAgentSettled && pristine();
    if (!guard()) {
      report("refused");
      return;
    }
    try {
      await session.prompt(text, {
        expandPromptTemplates: false,
        source: "extension",
        [requestOption]: { text, guard, report },
        preflightResult: report,
      });
    } catch {
      report(admitted ? "failed_after_admission" : "failed_before_admission");
    }
  };
}

const checking = process.argv[2] === "--check";
const firstArgument = checking ? 3 : 2;
let paths;
try {
  paths = validate(process.argv[firstArgument]);
} catch (error) {
  console.error(`Guild Pi guarded input unavailable: ${error.message}`);
  process.exit(1);
}
if (checking) {
  console.log("guild-pi-guarded-input-v1");
} else {
  const args = process.argv.slice(firstArgument + 1);
  install(await import(pathToFileURL(paths.sdk).href));
  process.argv.splice(1, process.argv.length - 1, paths.cli, ...args);
  await import(pathToFileURL(paths.cli).href);
}
