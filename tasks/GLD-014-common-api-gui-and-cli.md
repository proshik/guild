---
id: GLD-014
title: One API for the window and the guild CLI, served by the session server
kind: feature
status: backlog
priority: 3
component: server
depends_on: [GLD-012]
touches:
  - crates/server/**
  - crates/session/src/**
  - crates/cli/src/**
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/workflow.rs
  - crates/desktop/src/root/workflow/**
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-11-07"
---

## Goal

The window and `guild` talk to the session server through one API: a
snapshot plus subscriptions with sequence numbers, reconnect from a sequence
number, and protection against a command executing twice. `guild` keeps its
commands and their `--json` words; what changes is who answers. The
provenance rule — `GUILD_SESSION` looked up by the owner, never trusted from
the caller — becomes the server's.

## Acceptance

- [x] WHEN supported `guild agent list|wait|send`, session or terminal-job
      commands reach the server THEN the CLI preserves its existing JSON
      and exit semantics. A runtime-only action can work without an attached
      window, subject to provenance and input restrictions. A request for
      a tab, workspace, worktree, workflow or another window deed routes
      only to the qualified local Desktop; for a fresh request without it,
      return `WindowRequired` before a reservation or effect. No headless
      git or workflow.
- [x] WHEN the bundled `guild` runs inside a server-managed agent with no
      manually supplied `GUILD_SOCKET` THEN it discovers and qualifies the
      endpoint for that session's state directory, preserving caller
      provenance. Replace the Desktop while the agent stays alive; the same
      agent's next invocation reaches the same server and, for window deeds,
      only the qualified replacement Desktop. A bogus endpoint, a genuine
      endpoint for another state directory, or one from a stale owner/boot
      grants no authority and receives no mutation. No fallback to ambient
      Desktop sockets or another state directory.
- [x] WHEN the bundled `guild` runs inside an ordinary server-owned shell
      without an exported `GUILD_SOCKET` THEN `guild status` reaches the
      correct state directory before and after Desktop replacement. The
      shell does not inherit a managed agent's privileges.
- [x] WHEN that managed caller uses `guild session new`, simple `guild session resume
      SESSION`, `guild worktree create NAME --from-file PATH`, `guild agent
      send`, or a supported attached workflow command THEN the visible
      result, target and CLI output match Standalone, including input and
      provenance refusals. A fresh window deed while detached returns
      `WindowRequired` with no effect; a lost reply from an already admitted
      deed is resolved by its receipt or reported unknown, never replayed
      or reclassified as a fresh `WindowRequired`.
- [x] WHEN a client subscribes THEN it receives a snapshot with a sequence
      number and every change after it, in order; WHEN it reconnects with its
      last sequence number THEN it receives what it missed, or a new snapshot
      when that is gone.
- [x] WHEN a mutation is retried with the exact operation ID, caller and
      arguments inside its advertised lifetime THEN return its original
      pending state or result, not a second effect. Changed intent conflicts.
      An expired or wrong-boot request is unknown without a matching durable
      receipt; the existing durable job and continuation contracts stay intact.
- [x] WHEN a qualified Desktop's reply is lost after a guarded deed THEN
      the original Desktop writer retains the result by operation ID and
      reconciles it with the server on reattach. A retry checks the admission
      before deciding whether a window is required. If the writer is lost
      and the outcome cannot be proved, return unknown; a replacement writer
      does not repeat the action.
- [x] WHEN a caller names a session THEN the server checks provenance
      (decision 35) against its own records; the 0600 socket stays the outer
      gate.
- [x] WHEN a client and the server meet THEN the handshake carries the
      protocol generation and capabilities GLD-010 decided, because the same
      API later goes through the ssh bridge (GLD-065) between two builds:
      an unknown field is skipped, an unknown enum value does not break the
      client, a method missing on one side disables only its own action, and
      an incompatible generation is refused with a plain "update Guild on
      machine X" — each tested.
- [x] WHEN the server describes a session THEN it may carry the session's
      project and worktree path, an optional field (GLD-066's column is built
      from it); a client that does not know it ignores it.
- [x] A command still calls the deed a person's gesture calls: nothing new
      spells a git verb or parses git's output (`AGENTS.md`, "`guild` is a
      door").

## Design

The scenarios above and GLD-010's [wire](GLD-010-session-server-design.md#wire-and-error-contract)
and [routing](GLD-010-session-server-design.md#domain-routing) are the contract.
Implementation choices below are local to the experimental backend. References
are to `e38ae0c`, relative to `crates/`.

- Reuse generation 1, `session/src/server/client.rs:1342`'s bounded Wire,
  the private SocketPath and the existing Desktop attachment. No extra listener,
  protocol library or CLI dependency. A second HTTP proxy to the hooks socket
  would bind a surviving caller to the wrong lifetime and bypass admission.
  Standalone keeps HTTP. All CLI paths (including list for read/wait, groups,
  terminal and workflow) select the launch route before considering HTTP.
  In Server, strip inherited socket and identity, put the sibling CLI on PATH
  and supply the canonical state, server PID, boot, terminal generation and
  per-launch proof. Pin tool provenance for Codex too. Check the existing
  state inode, kernel peer, local identity and boot **before** sending any
  command. Never start an owner, follow a changed selector or downgrade.
- `server/src/terminals.rs:442` owns the proof. Bind it to the live terminal,
  including the original session, managed launch nonce, workspace, project,
  task flag and bound conversation. No role from an RPC or PID alone. An
  ordinary shell has its own proof, not an agent's; a missing/mismatched named
  caller cannot become an operator. Keep the separate external-operator
  namespace. Check embedded caller fields even on a retry. Desktop rechecks
  the live terminal and desk binding before entering `Root::take_command`.
  Keep the existing task, target, workflow and continuation guards; do not
  expose a second unguarded command door on the server backend.
- Session lifecycle is a pull subscription: one boot-scoped ordered topic,
  atomic bounded cuts of the terminal/agent projection with optional location,
  retained by revision. Read the next change from the last complete cursor,
  or a fresh baseline on a gap or boot change. No screen replay or input grant.
  Use the same projection for runtime queries and Desktop. Unknown optional
  fields and features are inert; unknown actions fail locally. Negotiate
  methods separately, with an actionable generation refusal.
- Without a window serve runtime inventory/list/wait and owned job status,
  not saved tabs or repository state. Use Desktop's complete desk for status
  and list only after the current attachment's first command pull and while
  its writer lease is valid. Until then, or if Desktop becomes unavailable
  between `command.runtime` and a fresh `command.execute`, answer those two
  reads from runtime state, including retained exits. Existing admissions
  still take precedence. Unlike the ID-free `command.runtime` query, a
  successful `command.execute` read binds its ID to the original intent and
  result before replying, even without Desktop. `WindowRequired` reserves
  nothing. Showing, launching or resuming a tab, sending
  guarded input to a task, job presentation/launch, overlays, workspace,
  worktree and workflow actions need the exact writer. Reuse GLD-012's launch,
  native input and job paths; ordinary send is not durable continuation and
  succeeds only after an observed start. No blind paste or permission answer.
- Use `session/src/server/receipts.rs:129` with a separate bounded command
  budget and advertised boot/caller epoch. Validate intent, inspect prior
  admission (including expiry/conflict), then check writer availability for
  **new** work only. Reserve before dispatch. Poll the result by exact ID,
  never resubmit a mutation on IO failure. The original writer pulls a deed
  once on its qualified control link; the Desktop worker reserves its reply
  channel before handing it to the window and retains the result until
  acknowledged or expired. Only settlement may be retried on reconnect.
  While the same writer can still answer, report pending. Losing that writer,
  an unprovable handoff or an expired receipt gives unknown, never a second
  dispatch. Job, continuation and workflow request IDs still reach their
  existing durable owners. No command extends idle grace. Bound live requests,
  frames, retained results and polling deadlines; do not wait on the UI thread.

### Specification review clarifications

- The non-attaching client uses Wire directly. Shells are named by their own
  session, not external operators or workflow parents. An explicit qualified
  server selector without a launch or session is the operator namespace. The
  old `/command` entry may not bypass server authorization. A review observer
  must use its actual parent binding. `agent read` still reads transcripts in
  CLI; only its list travels. No expansion of group, continuation or adapter
  support: an unavailable launch must refuse before Git or tab creation.
- Detached `status` has a running backend and no Desktop projects; list/wait
  report retained runtime presence and exit, not a claim about saved tabs.
  Session subscription rows are extensible independently of strict launch
  inputs. Unknown values must never confer input rights.
- Distinguish vacant from expired before admission, make settlement ACK loss
  harmless, and release overdue pending slots. CLI holds the operation ID
  across a reconnect within its wait, then reports uncertainty rather than
  inventing a new key. Preserve existing explicit durable retry keys. Fence
  Stop/Restart on outstanding mutations and advance the affected revision
  across admission and settlement; do not count read polls as work.

### Implementation notes

- `GUILD_SERVER_ROUTE` is launch-local, including for a shell. The CLI makes
  a non-attaching `command.v1` connection; `session.lifecycle.v1` is separate.
  The writer pulls once and settles by operation ID. An oversized reply settles
  as unknown rather than blocking subsequent commands. Read traffic cannot
  consume the space reserved for mutations.
- A new unprompted session needs `agent.open`, not startup or reconnect.
  A task's first prompt uses `agent.startup`. An ordinary follow-up uses
  `agent.send`/`agent.sent`, not a continuation ID. Refresh projected turns
  before the next wait; wait for the original close before answering stop.
- A workspace move cannot silently rebind a server launch. Refuse before
  writing while agent tabs in the affected projects are open. On workflow
  Start retry retain the original area (layout IDs can change on restore),
  but still compare the initiating session, workspace, repository and intent.
  Do not advertise workflow recovery without an owned local process. No extra
  native assignment, group launch or Pi input adapter was added here.

## Plan

Each step starts with its failing behavior tests, reruns them and affected
neighbors green, and ends in a local commit. Use private state, no global
hooks, inherited sockets, personal status line or real providers throughout.

- [x] **Runtime API.** In `server/tests/control.rs` exercise ordered subscription,
      resync, optional location, wrong launch/boot and detached queries. Extend
      `session/src/server/`, `server/src/{lib,peer,terminals,jobs}.rs` and
      Desktop launch metadata. Check server control and session protocol tests.
- [x] **Window admissions.** Exercise fresh refusal, exact retry, changed intent,
      expiry, lost response, same-writer reconciliation and replacement with real
      sockets. Add bounded command receipts and the qualified pull/settle path
      in server, shared client and `desktop/src/root/{server,command,status}.rs`.
      Verify one dispatch, including asynchronous replies, and no fallback.
- [x] **CLI and guarded deeds.** Drive the real binary against both transports,
      including malformed endpoints, generation and method skew. Connect all
      CLI entry points and the launch environment. Pin first prompt, resume,
      worktree plus task, send and workflow through the existing Desktop paths
      in `root/{tabs,command,agent_submit,workflow,server}.rs`. Check real PTYs,
      caller/target refusals, jobs, continuation and the workflow queue.
- [x] **Integration.** Exercise the Checks below with marked diagnostic windows,
      stand-ins and an independent state directory. Review the branch, verify
      corrections, run isolated `just check`, update development notes and
      Unreleased, and record evidence and limitations here.
- [x] **Lasting decisions.** Amend decisions 35 and 61 for the qualified launch
      route, subscription and receipt lifetime; check the final diff and commit.

## Checks

- Tests first: the CLI tests that run the binary against a socket playing
  the owner, now playing the server; idempotency and reconnect tests in
  crates without GPUI. Exercise attached workflow through its guarded window
  path and headless refusals. Drop the control link after a successful
  write but before its reply, retry before and after the original Desktop
  rejoins, and separately lose that Desktop entirely. Assert no repeated
  git, spawn, input or external review.
- Run the bundled CLI from a managed stand-in and an ordinary shell in an
  isolated Desktop and state directory, without exporting `GUILD_SOCKET`.
  Run the commands above on both backends; on Server, repeat after Desktop
  replacement. Exercise fresh requests while detached and after a lost reply;
  include a second state directory with a real endpoint and fixtures for
  bogus and stale endpoints. No live provider is needed.
- `just check` (`guild-cli` still links only `guild-session` and
  `serde_json`, or `just boundaries` is updated deliberately, with the reason
  in decisions).

### Evidence and limits (macOS, 2026-12-29)

- Independent specification review before implementation clarified routing,
  admission order and authority above. One independent code review found five
  important issues. Reproduced and fixed stale completion after send, workspace
  moves orphaning launches, excessive launch capability requirements, reads
  exhausting mutation capacity and unsupported recovery being advertised.
  Regression tests: `isolated_common_api_launch_and_guarded_send`,
  `unprompted_launch_does_not_need_startup_or_reconnect` and
  `common_api_parallel_reads_leave_space_for_window_mutations`.
- Isolated `just check` passed after those fixes, including CLI socket tests,
  server control, handshake, receipts, Desktop and dependency boundaries.
  The separately gated `session-server-preview` built and passed Clippy with
  warnings denied. The final preview refused non-executable stand-ins.
- Ran the [native command trial](../docs/desktop-dev.md#common-command-api-standalone-and-experimental-server)
  with fresh private state and HOME, no inherited sockets or status line,
  global hooks disabled and local stand-ins only. The shell and managed agent
  invoked the built CLI on both backends. Verified status, literal Unicode
  prompts, wait/send/stop, same-conversation resume, worktree plus task,
  duplicate job start and wait, workflow start/retry/status. Server retained
  both caller PIDs and the same workflow run across Desktop replacement.
  Detached reads worked and four fresh window requests returned
  `WindowRequired` (exit 1). Substitution of a second live endpoint failed
  (exit 4) without creating the foreign workspace.
- The native RPC probe discarded replies after worktree creation with a task
  and after input. Exact retries returned the original results while attached,
  detached and on a replacement. One post-checkout witness, one process start
  and one prompt. An evicted cursor returned a current baseline. Separately,
  the Desktop fixture interrupted the writer link at workspace creation;
  server control tests cover losing the writer itself, wrong boot, changed
  intent and one review handoff. No provider or external review was launched.
- Early trials exposed startup timing and a stand-in reading only part of an
  HTTP status line. The final trial waits for the isolated IDE announcement
  and reads the complete line. An earlier missing resumed-child witness was
  not independently explained; both final server resumes were witnessed.
  Deferred minor: detached Pi `agent read` lacks a verified transcript path.
  No claim of live harness or full native workflow adapter parity.

## Limits / non-goals

- Several observers of one terminal and input rights: GLD-015.
- Resumable lifecycle subscriptions (2026-09-23, from
  the former `docs/backlog/2026-10-17-product-improvements.md`) are this
  task's subscriptions with a sequence number; durable message inboxes are
  GLD-049. A message that survives does not mean a process survived.
- **Not here:** remote connection — the ssh bridge is GLD-065, the
  remote-machine window GLD-066; this task only makes the API fit for them.
  Out of scope altogether: files and git on the server (language servers:
  GLD-100); a TUI editor; surviving a server crash.

## Context

- Today provenance is the `GUILD_SESSION` value looked up by the window with
  the 0600 socket as the outer gate ([caller
  resolution](../crates/desktop/src/root/command.rs#L1779)) *(code)*.
- GLD-012 owns managed runtimes, identity, hooks, jobs and overlays. This
  task owns the CLI endpoint and routing, not a replacement implementation.
  The managed spawn path deliberately [removes `GUILD_SOCKET`](../crates/server/src/terminals.rs#L526-L534)
  *(code)*; exporting the old Desktop socket is not a discovery test. The
  earlier [ordinary-shell check](GLD-011-session-server-terminals.md#L672)
  failed before and after reconnect; the same CLI worked outside the shell.
- `docs/decisions.md` — decision 35 (provenance).
- GLD-010's protocol.
