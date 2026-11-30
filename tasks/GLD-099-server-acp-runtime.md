---
id: GLD-099
title: Run the first qualified ACP agent as a server-owned conversation session
kind: feature
status: backlog
priority: 4
component: server
depends_on: [GLD-018, GLD-015]
touches:
  - crates/server/**
  - crates/session/src/**
  - Cargo.toml
  - Cargo.lock
  - scripts/check-boundaries.sh
  - docs/runtime-ownership.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-11-29"
---

## Goal

Provide the headless runtime for the first ACP adapter qualified by
[GLD-018](GLD-018-acp-agent-chat-scope.md). ACP is between the server and the
agent only. Clients use the [Guild conversation projection and input
contract](GLD-010-session-server-design.md#domain-routing).

## Acceptance

- [ ] WHEN the qualified adapter starts THEN the server owns its process
      group, lifecycle and ACP handshake. It advertises no `fs/*`; any
      supported `terminal/*` operation creates an authorized Guild terminal
      in that session's scope and has bounded cleanup. The server links no
      GPUI or Desktop, and no opaque ACP RPC is relayed to a Guild client.
- [ ] WHEN messages, tool calls, plans and status change THEN the adapter
      translates them into versioned Guild events. Attach to the same
      runtime receives a bounded conversation snapshot and subsequent
      changes, including the entire bounded set of pending permissions.
      A slow client can resync without blocking the adapter or duplicating
      tool activity. An excess permission request receives an ACP error
      before admission; an existing request is never evicted to make room.
- [ ] WHEN permissions are pending THEN only the valid input epoch and
      exact request ID may answer each one. Disconnect relinquishes input,
      not permission; a stale answer after handover/refusal/exit has no
      effect. On `session/cancel`, reply `cancelled` to every pending
      permission exactly once; on transport failure release every pending
      record without claiming delivery. An ACP wait is projected
      independently of remote window support for Chat.

## Checks

- Tests first with an isolated ACP stdio stand-in: fragmented output,
  capability mismatch, snapshot plus deltas and resync, repeated/late
  permission answers, cancellation, owned shell/agent cleanup and no
  window. Queue two permissions, detach and reattach, and verify both IDs
  survive; exceed the cap without evicting one, then count one `cancelled`
  reply per pending request. Assert no ACP file request becomes a Guild
  file operation.
- `just check` and `just boundaries`. Use recorded fixtures; no live
  provider call is implied by this task.

## Limits / non-goals

- Chat design, first-agent selection and client follow-up cards: GLD-018.
  Desktop, TUI and `guild` access ship separately, after this runtime. No
  remote Chat, terminal-to-ACP switch, unverified history/resume guarantee,
  automatic replay or survival of server crashes.

## Context

- [GLD-010 Design](GLD-010-session-server-design.md#domain-routing).
- [Agent Client Protocol v1](https://agentclientprotocol.com/protocol/v1/overview)
  *(ext)*. Agent support depends on GLD-018 qualification.
