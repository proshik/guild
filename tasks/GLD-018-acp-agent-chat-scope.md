---
id: GLD-018
title: "Scope a Guild Chat surface for agents over ACP"
kind: design
status: backlog
priority: 3
component: docs
depends_on: [GLD-010]
touches:
  - tasks/GLD-018-acp-agent-chat-scope.md
harness: any
reviews: {spec: 1, code: 0}
created: "2026-11-07"
---

## Goal

A native Chat surface beside Terminal: the person opens a compatible agent
either in its own terminal interface or in a Guild-rendered conversation with
readable messages, streamed tool activity, links to changed files and diffs,
permission requests and cancellation. Agent Client Protocol (ACP) would give
one transport for compatible agents; it supplies neither the UI nor better
models. This task scopes it and records the decision; it builds nothing.

**Where it runs** (decided 2026-11-27, recorded in GLD-010): the ACP agent is
a session of the session server, not a process of the window. The server
starts the agent, is its ACP client and keeps the conversation. Chat in the
window is one client of that session, as a terminal tab is of a terminal. So
a conversation can outlive a window restart if the server is still running. The TUI
can see it, and an agent that waits reaches the shared waiting list. Chat is
therefore designed on GLD-010's protocol, after it.

**Agreed with the person** (2026-11-27):

- **A client never speaks ACP.** ACP runs only between the server and the
  agent. The window and the TUI speak Guild's own protocol (GLD-010), for a
  terminal session and a conversation alike.
- **Terminal sessions are used as today.** GLD-010 confirmed that the server
  alone parses the PTY and owns the screen. A client draws its render
  snapshot and changes and sends input through the server, one keyboard
  at a time (GLD-015). Neither Chat nor a terminal client needs a replica
  terminal parser.
- **A conversation's interface is Guild's own.** The server sends the
  conversation as events (messages, tool calls, plans, permission requests)
  under the same snapshot and sequence rules as a terminal. The window or the
  TUI draws them, and answers to permissions and cancellation go back
  through the server. The server keeps the conversation itself within
  the announced retention bounds; reattach does not rely on the agent's
  `session/load`.

**Agreed in GLD-010 (2026-11-29):** the server translates supported ACP
updates to Guild's event types and advertises no `fs/*`. `terminal/*` uses
server-owned terminals, not the window or a separate shell API. A remote
window remains terminal-only, though a conversation can be in its machine's
waiting list. [GLD-099](GLD-099-server-acp-runtime.md) implements the runtime
after this card chooses and qualifies the first agent.

**No switch in place.** Terminal and Chat open separate runtimes. Guild
neither shares their history nor promises that the agent's own history stores
are isolated from one another.

**Agreed with the person (2026-12-25):** OpenCode is first; Chat offers
only one-time permission decisions.

The four Penpot boards below establish the approved visual direction. The
Desktop interaction and the client split below are also approved. The
additional states described in the interaction are not confirmed Penpot
boards. These approvals do not authorize implementation, publication or
external review; external review was deferred.

## Acceptance

- [x] WHEN the task is taken THEN a mockup (Guild's components and tokens) and
      the open choices are put to the person, and the approved shape recorded
      before code; the rollout below scopes the work, not the open UI choices.
- [ ] WHEN the official Rust `agent-client-protocol` SDK is evaluated THEN its
      fit with Guild's process ownership, runtime and dependency boundaries is
      recorded, with the stable protocol surface preferred.
- [ ] WHEN the first agent is chosen THEN its native ACP support or adapter,
      authentication, configuration and capability limits are verified and
      recorded.
- [ ] WHEN the surface is specified THEN messages, streamed tool activity,
      file/diff links, permission requests and cancellation are mapped to what
      the chosen agent actually reports; unsupported capabilities are handled
      explicitly.
- [ ] WHEN the surface is specified THEN Chat is a client of the server's
      conversation session (GLD-010): what it draws comes from the server's
      events, a permission request is answered by the client that holds
      input (GLD-015), and ACP's `fs` and `terminal` capabilities follow
      GLD-010's answer.
- [ ] WHEN Chat sessions are mapped to tabs, panes, worktrees, status and
      caller identity THEN the existing permission and managed-session
      provenance rules hold.
- [ ] WHEN history and resume are considered THEN only what the chosen agent
      supports is promised: terminal and ACP sessions are not assumed to share
      history or switch surfaces in place.
- [ ] WHEN the rollout is specified THEN file the implementation slices for
      local Desktop Chat, the TUI conversation view and explicit `guild`
      access, each after GLD-099 and its client base. Record the supported
      actions per client, including how a permission answer is issued only
      by the current input holder. None of these slices gates current-feature
      parity, adds remote Chat or enlarges the terminal-only slices.
- [ ] Terminal stays available for provider features ACP lacks.

## Design

### First agent and qualification

| Candidate | Entry point, sign-in and configuration | History, tools, permissions and cancellation |
| --- | --- | --- |
| **OpenCode** | Native `opencode acp` over stdio. Use the server host's existing provider credentials; sign in explicitly in Terminal with `opencode auth login`. `session/new` takes an absolute `cwd`; the directory supplies project settings and the initial model and agent mode. | `session/load` replays saved messages; `session/resume` does not. Version 2.6.7 documents streamed tool activity, permission choices and `session/cancel` returning `cancelled` for the prompt. Its permission code provides locations and preview diffs where available. It can report unfinished tools as `failed` after cancellation. [Versioned docs](https://github.com/anomalyco/opencode/blob/v2.6.7/services/site/src/docs/content/cli/acp.mdx), [permission and diff code](https://github.com/anomalyco/opencode/blob/v2.6.7/packages/cli/src/acp/permission.ts). |
| **Codex** | The separate `codex-acp` adapter starts Codex App Server. It supports ChatGPT sign-in and API keys; Codex settings and adapter overrides control the model, sandbox and approval policy. | Version 2.18.0 implements `load` and `resume` and forwards foreground interruption to App Server. It translates tools, file changes and approval requests; compact diff patches are an extension. A provider change can prevent resume. [Adapter and auth docs](https://github.com/agentclientprotocol/codex-acp), [versioned server](https://github.com/agentclientprotocol/codex-acp/blob/v2.18.0/src/CodexAcpServer.ts). |
| **Claude Agent** | Separate `claude-agent-acp` adapter over Claude Agent SDK. It can offer terminal sign-in via the wrapped CLI, with methods varying by environment. It uses `.claude` settings for the working directory and skips Claude Code's workspace trust dialog. | The adapter documents session history, tools and permissions; compact diff patches require an extension. The reviewed sources do not establish the v1 foreground cancellation and restart behavior for Guild. [Adapter docs](https://github.com/agentclientprotocol/claude-agent-acp), [versioned auth methods](https://github.com/agentclientprotocol/claude-agent-acp/blob/v0.120.0/src/auth-methods.ts). |

OpenCode avoids an extra executable and protocol translation and has
versioned evidence for the first interaction set. This is source qualification,
not a live compatibility claim or an approved minimum version. Before offering
Chat, GLD-099 must qualify the exact executable/version and negotiated
capabilities against the contract below. No model provider was called for this
comparison. Do not infer compatibility from the Terminal launcher's OpenCode
version floor, or invoke an unknown CLI just to populate a menu.

### Server and protocol boundary

Use [ACP v1](https://agentclientprotocol.com/protocol/v1/overview) over the
agent child's newline-delimited JSON-RPC stdio, not Guild's framed client
socket. Evaluate the official [`agent-client-protocol` 5.10.0
SDK](https://docs.rs/agent-client-protocol/5.10.0/agent_client_protocol/) first:
its MSRV is 1.88, matching Guild; default features are empty. The v1 client
supports supplied `ByteStreams` over async reads and writes, without using the
SDK's optional process launcher. Keep this dependency and the connection driver
inside `guild-server`; do not put SDK types on the Guild wire or introduce an
async runtime for all of Guild. The server owns bounded framing and queues,
child stdin/stdout/stderr, cancellation, and stopping and reaping the group.
With a stand-in, check that the proposed SDK integration bounds messages before
allocation, interrupts partial reads/writes, and cannot block server admission
or leave a process behind. If the SDK does not fit these requirements, return
with the concrete gap before choosing another implementation. Do not use draft
v2, unstable flags, or private extensions to meet the first slice.

Following [decision 61](../docs/decisions.md#L879) and [GLD-010 domain
routing](GLD-010-session-server-design.md#domain-routing), use initialize,
new session, text prompt, supported session updates, permission requests and
cancel. Load/resume, model and mode pickers, provider login flows inside Chat,
agent questions, attachment uploads, and private history or tool formats are
not required. Use only the agent's configured defaults and scoped working
directory; do not change its config, forward credentials over Guild's wire or
silently substitute another provider/model. Do not advertise `fs/*` or expose
editor buffers. Advertise `terminal/*` only if GLD-099 qualifies that path;
any supported operations use authorized server-owned terminals in the same
scope. Not advertising a capability is not an OS sandbox: tools and configured
plugins may still act using the agent process's ordinary access.

### Desktop interaction

Use the existing `+` menu to open **OpenCode Chat** separately from Terminal;
do not change the default launcher. Only offer a live Chat path for an eligible
local worktree in server mode. The Chat pane projects a server session: window
pane and tab identities stay local, and the same session can have several views.
Use the worktree association and the existing activity/waiting vocabulary; an
ACP wait can appear in GLD-067 without making remote Chat available. Closing a
view detaches it; it does not answer a permission or stop an active turn.

The approved visual direction is recorded in [Guild — Screens → Proposals][proposals].
The four boards use Guild's existing window chrome and tab identity:

| Board | What it shows |
| --- | --- |
| [Running turn][running-turn] | One left-aligned timeline for messages and streamed tool activity above a multiline composer. |
| [Permission required][permission-required] | `View proposed diff` opens a read-only preview without applying changes. The strip above the composer offers `Reject` and `Allow once`. |
| [Narrow pane reconnecting][reconnecting] | In a split pane, Chat keeps the last received snapshot visible and disables input while reconnecting. |
| [Tab launcher][tab-launcher] | `OpenCode Chat` is a distinct entry in `+`, alongside the existing Terminal launch. |

Use Guild tabs, activity marks, Markdown typography, Changes rows, read-only
diff and button treatments. Bind `color.surface.app`, `color.surface.sunken`,
`color.surface.divider`, `color.text.primary` and `color.text.muted`, with
`color.accent.brass_bg` and a text label for permission waiting. Use
`font.size.body` for prose and the configured code face for paths and
snippets. The observer, stopping and unavailable-launch states are described
below but are not confirmed Penpot boards. The shared Library and existing
Screens are outside this proposal.

[proposals]: https://design.penpot.app/#/workspace?team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7
[running-turn]: https://design.penpot.app/#/workspace?team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7&board-id=d983b6db-28ff-8008-8009-26dcbbaaa7d5
[permission-required]: https://design.penpot.app/#/workspace?team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7&board-id=d983b6db-28ff-8008-8009-26dd0a38c186
[reconnecting]: https://design.penpot.app/#/workspace?team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7&board-id=d983b6db-28ff-8008-8009-26dd0ca0a0be
[tab-launcher]: https://design.penpot.app/#/workspace?team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7&board-id=d983b6db-28ff-8008-8009-26dd0eba08cc

- **Send and read.** Start with an empty composer; Send (or Cmd+Enter) submits
  one text prompt while idle and entitled to input. Enter inserts a newline.
  Do not queue another prompt during a turn. Assemble chunks into selectable
  messages; text wraps, code stays distinct, and scrolling up pauses follow
  without moving focus. Render a supported plan as a compact progress block.
  Keep tool rows at their first position, updating the same ID as status and
  details arrive. Use labels for waiting, running, completed and failed; don't
  invent a result for a missing or unknown status. No raw RPC, hidden thought
  stream, or execution of Markdown content.
- **Files and diffs.** Turn a structured location into `Open file` only when
  the qualified local Desktop verifies it belongs to this worktree (including
  path traversal and symlink checks). Jump to its reported 1-based line if
  available. When a complete structured diff is present, label it `View
  proposed diff` at permission time or `View reported diff` in results. It is a
  read-only snapshot, not a live buffer, proof of a write, or a way to apply or
  stage changes. Missing, oversized or out-of-scope data is non-actionable;
  never guess a path or synthesize a diff from output or the current Git state.
- **Permission.** Keep each pending request inline at its tool and accessible
  in a strip above the composer. If several are pending, show the count and let
  the holder choose among them without scrolling through history. Show only
  actual `allow_once` and `reject_once` choices and submit the exact offered ID;
  never reinterpret a remembered choice as a one-time answer. If no one-time
  decision is available, explain why and offer Stop turn to the holder.
  Permission buttons are keyboard reachable, without stealing focus or
  binding ordinary Enter to approval. An observer sees the request and can use
  explicit Take input, not answer until the server grants it. The server
  checks caller, session generation, request ID and input epoch at admission
  and the writer; disconnect drops the lease, not the pending requests.
  This controls answers to ACP requests, not tools the agent has independently
  allowed in its own settings. See [ACP tool calls and permission
  outcomes](https://agentclientprotocol.com/protocol/v1/tool-calls.md).
- **Stop turn.** The holder requests [ACP cancellation](https://agentclientprotocol.com/protocol/v1/prompt-turn.md#cancellation)
  and sees `Stopping…`; admission blocks a new prompt and new permissions for
  that turn. The owner settles each outstanding permission with `cancelled`
  once, keeps final tool updates, and reports the prompt's final outcome. Show
  `Stopped` only on a confirmed cancelled outcome; if the turn already ended,
  show its actual result. On transport failure, release records without claiming
  delivery. Stop is not undo, detach, process restart or a guarantee that every
  background action was reversed.
- **Return and failure.** Reattach by endpoint, server boot and exact session
  generation. A live attach consumes Guild's snapshot plus ordered changes;
  resync replaces the baseline without duplicating a message, tool or wait
  notification. Show a retention boundary rather than inventing missing
  history. A disconnected view keeps a visibly stale snapshot and disables
  mutation; reconnect does not grant input or replay an uncertain send. If the
  live session still exists, show its current state and all pending requests.
  A missing or ended session is not silently recreated. Explain missing agent,
  incompatible ACP, unavailable server mode, unconfirmed outcomes and
  authentication separately. For OpenCode sign-in, offer instructions to use
  Terminal; do not start a login without a gesture or resend the prompt after
  login. Terminal is a separate launch, not a view switch or resume guarantee.
  The server's lifetime still follows [GLD-013](GLD-013-session-server-keep-running.md).

### Client slices (approved, no cards filed)

All require [GLD-099](GLD-099-server-acp-runtime.md); its own prerequisites
remain GLD-018 and GLD-015. These are local Guild protocol clients, not ACP
peers. Only Desktop starts new Chat sessions in the first release; TUI and
`guild` attach to existing sessions. None is a parity gate or expands a
terminal-only or remote slice.

| Slice | Client base | First actions |
| --- | --- | --- |
| Desktop Chat | [GLD-011](GLD-011-session-server-terminals.md) local server-mode Desktop; [GLD-015](GLD-015-terminal-observers-input-rights.md) handover | Explicit start, attach/observe, take input, send, answer by request ID, stop turn, detach, and qualified local file/diff navigation. |
| TUI conversation view | [GLD-016](GLD-016-tui-client.md) | Attach from the local session list, read, take input, send, answer by request ID, stop turn and detach. Paths and diff summaries are text; no editor, Git or remote Chat. |
| Explicit `guild` access | [GLD-014](GLD-014-common-api-gui-and-cli.md) common API and GLD-015 | Explicit conversation list, inspect and watch; send, answer and stop turn only through a qualified live attachment holding input. Acquire control explicitly on the same connection; never borrow a Desktop lease, let a one-shot invocation seize control, or answer the latest request by default. No implied change to `agent send` or `session resume`. |

## Plan

1. Record the approved visual direction, Desktop interaction and client split
   (done). Additional visual states need their own approval before they are
   implemented.
2. Review this card once with an independent architectural reviewer only after
   separate authorization for the review route. Verify findings against the
   agreed behavior and update only this design. No code review, implementation
   or live provider call.
3. After the spec review, file the three agreed dependent slices. Keep the
   runtime and permission contracts under decision 61 and GLD-010; no change
   to the lasting decision is proposed here.

## Checks

- The decision recorded in this file: its Design and Plan sections written
  and agreed with the person.
- No production code.

## Limits / non-goals

- No implementation; agent choice, interaction design and rollout are this
  task's output.
- Out of scope: cross-agent conversation transfer, automatic recovery, and a
  remote machine's conversation in GLD-066's terminal-only window.

## Context

- https://agentclientprotocol.com/protocol/v1/overview
- https://github.com/agentclientprotocol/rust-sdk
- GLD-010 — the server that runs the agent's process and keeps its
  conversation; GLD-015, input handover; GLD-067, the waiting list.
