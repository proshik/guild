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

- [ ] WHEN supported `guild agent list|wait|send`, session or terminal-job
      commands reach the server THEN the CLI preserves its existing JSON
      and exit semantics. A runtime-only action can work without an attached
      window, subject to provenance and input restrictions. A request for
      a tab, workspace, worktree, workflow or another window deed routes
      only to the qualified local Desktop; for a fresh request without it,
      return `WindowRequired` before a reservation or effect. No headless
      git or workflow.
- [ ] WHEN the bundled `guild` runs inside a server-managed agent with no
      manually supplied `GUILD_SOCKET` THEN it discovers and qualifies the
      endpoint for that session's state directory, preserving caller
      provenance. Replace the Desktop while the agent stays alive; the same
      agent's next invocation reaches the same server and, for window deeds,
      only the qualified replacement Desktop. A bogus endpoint, a genuine
      endpoint for another state directory, or one from a stale owner/boot
      grants no authority and receives no mutation. No fallback to ambient
      Desktop sockets or another state directory.
- [ ] WHEN the bundled `guild` runs inside an ordinary server-owned shell
      without an exported `GUILD_SOCKET` THEN `guild status` reaches the
      correct state directory before and after Desktop replacement. The
      shell does not inherit a managed agent's privileges.
- [ ] WHEN that managed caller uses `guild session new`, simple `guild session resume
      SESSION`, `guild worktree create NAME --from-file PATH`, `guild agent
      send`, or a supported attached workflow command THEN the visible
      result, target and CLI output match Standalone, including input and
      provenance refusals. A fresh window deed while detached returns
      `WindowRequired` with no effect; a lost reply from an already admitted
      deed is resolved by its receipt or reported unknown, never replayed
      or reclassified as a fresh `WindowRequired`.
- [ ] WHEN a client subscribes THEN it receives a snapshot with a sequence
      number and every change after it, in order; WHEN it reconnects with its
      last sequence number THEN it receives what it missed, or a new snapshot
      when that is gone.
- [ ] WHEN a mutation is retried with the exact operation ID, caller and
      arguments inside its advertised lifetime THEN return its original
      pending state or result, not a second effect. Changed intent conflicts.
      An expired or wrong-boot request is unknown without a matching durable
      receipt; the existing durable job and continuation contracts stay intact.
- [ ] WHEN a qualified Desktop's reply is lost after a guarded deed THEN
      the original Desktop writer retains the result by operation ID and
      reconciles it with the server on reattach. A retry checks the admission
      before deciding whether a window is required. If the writer is lost
      and the outcome cannot be proved, return unknown; a replacement writer
      does not repeat the action.
- [ ] WHEN a caller names a session THEN the server checks provenance
      (decision 35) against its own records; the 0600 socket stays the outer
      gate.
- [ ] WHEN a client and the server meet THEN the handshake carries the
      protocol generation and capabilities GLD-010 decided, because the same
      API later goes through the ssh bridge (GLD-065) between two builds:
      an unknown field is skipped, an unknown enum value does not break the
      client, a method missing on one side disables only its own action, and
      an incompatible generation is refused with a plain "update Guild on
      machine X" — each tested.
- [ ] WHEN the server describes a session THEN it may carry the session's
      project and worktree path, an optional field (GLD-066's column is built
      from it); a client that does not know it ignores it.
- [ ] A command still calls the deed a person's gesture calls: nothing new
      spells a git verb or parses git's output (`AGENTS.md`, "`guild` is a
      door").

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
