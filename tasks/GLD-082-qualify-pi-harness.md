---
id: GLD-082
title: Qualify Pi as a Guild terminal harness
kind: research
status: backlog
priority: 2
component: docs
depends_on: []
touches:
  - tasks/GLD-08[2-5]-*.md
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 0}
created: "2026-11-28"
---

## Goal

Establish the Pi CLI behavior Guild can rely on for native terminal tabs,
turn status and exact-session restore. Record results and revise the dependent
tasks before implementation starts. The design below describes the qualified launch and the limits on restore.

## Acceptance

- [x] Record the real Pi version tested and the supported version floor, with
      evidence for PTY startup, version detection, enhanced keys and paste,
      and loading a Guild-owned extension by absolute path in a disposable
      config and worktree. Record how Pi trust decisions affect launch and
      explicit extension loading.
- [x] Verify how a startup prompt reaches Pi with multiline text, Unicode,
      leading dashes, leading at signs and slash commands. Identify which
      path preserves literal content without shell, file inclusion or
      command interpretation. Record when the first prompt is accepted and
      how launch failures are observed.
- [x] Verify the existing Guild CLI discovery and caller provenance inside a
      Pi-launched process. Evaluate a scoped extension hook such as
      `before_agent_start` for adding Guild's `SESSION_PROMPT` while
      preserving Pi and project instructions. Record the safe injection
      path or the reason to defer it.
- [x] Record the observed session identity and native OSC 7501 root events
      for startup, normal completion, retry, interruption, exit and any
      in-process session reload, switch or fork. Identify which evidence identifies a Guild
      launch and current turn, including with two terminals in one worktree.
      Verify that Guild already consumes the required status semantics.
      Inspect any OSC 7577 resume signal as evidence only and never execute
      a reported command. State which cases remain unverified.
- [x] Identify how to find and reopen a session by exact ID and path, including
      a custom session or agent directory, a missing file, ambiguous ID prefixes,
      another worktree and Pi running outside Guild. Record what can reliably
      be checked for an existing writer before opening the same session.
- [x] Record the go/no-go result for launch and status and for history and
      restore separately. Update the dependent tasks where evidence changes
      their acceptance, and resolve one independent spec review.

## Design

Start with Pi's interactive CLI in Guild's existing PTY and load a local
extension only for launches Guild owns. Qualify native OSC 7501 through
Guild's existing terminal observer as the source of turn status. Use the
extension for exact session binding and other launch evidence where needed.
Preserve Pi's native trust and input flows.
An isolated Pi CLI plus a local deterministic model endpoint, if supported,
can exercise the lifecycle without credentials or billable model calls.

## Plan

1. Run the real CLI with temporary config, session state and worktrees. Verify
   the launch, extension loading, trust and exact-resume behaviors first.
2. Capture sanitized lifecycle traces and a representative session file.
   Probe prompt edge cases and prove which signals distinguish a retry,
   a cancellation and completion.
3. Write the compatibility matrix here, including unsupported cases and the
   effect on GLD-083 to GLD-085. Resolve review feedback, then record any lasting
   rule in the decisions log or state here that none arose.

## Checks

Record the commands, Pi version and observed output. Use two PTYs in the same
worktree and a second disposable worktree. Include a missing or replaced
session file and a deliberately untrusted project.

## Limits / non-goals

Use isolated state and an offline fixture or local endpoint. Ask before any
paid model call. Keep throwaway probes outside the repository and use this
task file for evidence.

## Qualification results

Measured with Pi **1.7.0**, the managed `pi` launcher on macOS arm64, on
2026-11-28. Use **1.7.0** as the initial minimum supported version. Older
versions were outside this probe. All model requests went to a disposable
OpenAI-compatible SSE endpoint on `127.0.0.1` using a fixture key.

| Scenario | Observed behavior |
| --- | --- |
| Version and terminal startup | The launcher reports `1.7.0`. An isolated version-only invocation created no files. Interactive Pi started with a minimal environment and distinct temporary agent and session directories. Control-D exited an idle Pi. An approved project with a deliberately broken project extension instead gave a startup error before session start. |
| Terminal input | Pi requested enhanced keys. A bracketed paste followed by Enter delivered `alpha\nβeta` in one turn. The Kitty `CSI 13;2u` Shift+Enter sequence inserted a newline inside `first\nsecond`. Both strings arrived at the local endpoint. |
| Trust and owned extension | Absolute `--extension` loaded with project resources declined. The native trust dialog appeared with no trust flag when the fixture contained a local extension. The owned extension observed `project_trust` before any `session_start`. The dialog reported OSC 7501 `blocked`. Guild must let Pi ask and keep the initial input pending until the resulting session starts. |
| Literal startup input | `-- @witness` attached a local file and `-- /fixture-danger` invoked the registered command. In contrast, a deferred call after `session_start` to `pi.sendUserMessage(text, { expandPromptTemplates: false })` delivered exact `@witness`, `/fixture-danger` and `--line\nПривет @witness`, each once. Consume launch input before scheduling so `/new` and `/reload` cannot repeat it. Pi still runs its input hooks. Distinguish launch and input acceptance by the observed turn. |
| Guild discovery | The extension subprocess found the installed `guild` via its inherited PATH and ran `guild instructions`. In a separate run `guild group check --json` reached a disposable Unix socket as `POST /command` with `command=group_check` and the supplied `GUILD_SESSION` as caller. Appending a marker to the current chained `event.systemPrompt` in `before_agent_start` preserved an `AGENTS.md` marker. The localhost endpoint saw both markers. Use the existing Guild instruction constant as that append. The actual Pi adapter and its round trip to a running Guild window are GLD-083 checks. |
| OSC 7501 normal and failed low-level run | Pi sent the support query with ST. The probe answered with the Guild capabilities payload before DA1. A normal turn reported root `idle → working → done → clear`; a 429 followed by success emitted two extension `agent_start`/ `agent_end` pairs and one `agent_settled`, but the same OSC sequence with no intermediate completion. A terminal 401 produced `idle → working → error → clear`. |
| Interrupt and human wait | A pending local response interrupted with Escape reported `idle → working → idle` and `agent_settled(aborted=true)`. The current Guild wait reducer treats idle after an observed turn as finished. GLD-083 must distinguish interruption from completion in the Pi wait path before exposing that capability. The trust dialog's `blocked` had no qualified reason. Guild's current OSC parser accepts the sampled state and app fields and its board maps a root blocked record to waiting. |
| Binding and replacement | Two independently started Pi processes in one worktree reported distinct IDs and files. `session_start` reports ID, path and current CWD. `/new` shut the old runtime down and emitted a new identity. `/reload` shut down and rebound the same identity. Include launch identity plus the runtime generation in the extension bridge and reject stale or unbound hook reports. |
| OSC 7577 | With a fixture token, Pi emitted an argv record for a written session and cleared it on ordinary exit. The record included extension, trust and storage flags. Its contents were inspected without invoking them. GLD-083 has no need to implement this protocol. |
| History and restore | Full ID and absolute file path reopened the same transcript under an explicit custom session directory. The shared directory allowed a partial UUID prefix to reopen a different conversation. A missing absolute path started a new session bound to that path. A replacement file carrying a different ID was accepted by path and reported the replacement identity. An absolute file from a different worktree silently switched Pi to the transcript's original CWD. Require an exact existing header, and revalidate identity and worktree at launch. |
| Existing writer | A second independent PTY opened a conversation already held by the first. Pi did not refuse. On macOS the managed launcher showed `pi pi` in `ps -o comm,args`, which hides session flags. A process census can reject a known actor but cannot establish exclusivity or close the race with an external writer. |

**Go** for native launch and status, using OSC 7501 and an owned extension
for the launch prompt, session binding and CLI instructions. Root OSC 7501
is a PTY observation. An OSC record carries no proof of the originating
process, so it cannot supply trusted session identity or live input readiness. **Go** for
read-only history and transcript parsing with exact header filtering. **No-go**
for writable restore without a qualified exclusion mechanism. GLD-084 can
ship read-only capabilities with restore reported unavailable. The proposed
per-launch structured API qualifies only the fresh launch path. Live sends
and stopped-task continuation remain unavailable.

The isolated PTY invocation was `pi --offline --no-mcp --model
fixture/guild-fixture --session-dir <scratch>/storage --extension
<scratch>/ext.mjs` under a temporary `PI_CODING_AGENT_DIR`.
The probe answered the ST-terminated OSC query with Guild's capabilities,
then sent a DA1 reply. The extension captured `session_start`, `agent_start`,
`agent_end`, `agent_settled` and `session_shutdown`. A representative v3
JSONL file began with a `session` record carrying `id`, `timestamp` and
`cwd`. Message records carried `id`, `parentId`, `timestamp` and a message
with role and content.

The actual dev-window adapter, permission and extension dialogs other than
trust, and switching through Pi's interactive fork picker remain
unverified. The one independent spec review was resolved in the backlog
acceptance and designs. No project-wide rule changes before implementation.

## Context

[Pi CLI](https://docs.pi.dev/latest/cli) ·
[Pi extensions](https://docs.pi.dev/latest/extensions) ·
[Pi sessions](https://docs.pi.dev/latest/sessions) ·
[Pi terminal integration](https://docs.pi.dev/latest/terminal-setup) ·
[Guild traps](../docs/traps.md)
