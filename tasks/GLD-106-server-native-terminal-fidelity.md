---
id: GLD-106
title: Preserve native terminal behavior after server reattach
kind: fix
status: backlog
priority: 3
component: terminal
depends_on: [GLD-014]
touches:
  - crates/desktop/src/terminal/**
  - crates/desktop/src/root/server.rs
  - crates/terminal/src/terminal/**
  - crates/session/src/server/**
  - crates/server/src/terminals.rs
  - crates/server/src/viewing.rs
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
needs_person: true
---

## Goal

A reattached terminal is still the same working terminal: native selection,
Find, Copy and Paste work and its final screen is complete.

## Acceptance

- [ ] WHEN a visible isolated Desktop reattaches THEN selection and Find span
      scrollback and the viewport as in Standalone, native Copy writes the
      exact selection to the system pasteboard, and Paste reaches the current
      qualified PTY exactly once. Test mouse and keyboard, not just a fixture
      clipboard.
- [ ] WHEN a soft-wrapped logical line crosses history and the viewport THEN
      wide glyphs, continuation cells and word/line boundaries survive
      detach, resize and reattach. Hard line breaks and partially erased
      wrap edges still select, copy and find correctly.
- [ ] WHEN a person invokes Clear Terminal on a qualified active view THEN
      the owner clears the screen and scrollback without sending a command
      into the PTY. Reattach cannot bring the erased text back. A lost reply
      or stale view cannot clear newly arrived output or another terminal.
- [ ] WHEN a detached process emits a burst with a final marker and exits
      immediately THEN reattach shows the complete final screen and exit,
      not a truncated tail or resurrected PTY.
- [ ] WHEN reconnect delivers a snapshot after live output THEN visual state
      is restored without replaying historical clipboard/notification effects
      or PTY queries. An eligible live effect under the existing policy
      happens once and only the owner sends each terminal reply.

## Design

Proposal: keep rendering from authoritative state, not replayed bytes.
Check wrap boundaries and exit drain at the producer and the native
selection/search/clipboard path at the consumer before changing either.

## Plan

- [ ] Add failing fixture cases for wrap edges, Clear Terminal, final output
      and effects.
- [ ] Close demonstrated gaps, then repeat gestures in a visible isolated
      Desktop against real PTYs in both modes.
- [ ] Record lasting rules in decisions, or state that none arose.

## Checks

Use an isolated desktop account or explicitly permitted system pasteboard
access; do not overwrite the user's clipboard without permission. Assert
exact pasted input, copied text and query reply counts, and inspect the
visible result. Run `just check`. Get Penpot approval before visible design
changes and add an Unreleased line for user-visible fixes.

## Limits / non-goals

Do not redo [GLD-011](GLD-011-session-server-terminals.md)'s projection or
[GLD-012](GLD-012-session-server-agents-and-jobs.md)'s managed final-screen
work. No new clipboard privileges or historical side effects.

## Context

[GLD-010 prior art](GLD-010-session-server-design.md#checked-prior-art): agterm
soft-wrap, partial-erase and drain-on-exit patches. Guild's
[terminal projection contract](GLD-010-session-server-design.md#terminal-projection-and-probe),
[embedded Clear Terminal path](../crates/desktop/src/terminal/view/source.rs#L268)
and [earlier Clear Terminal finding](GLD-011-session-server-terminals.md#L579-L582).
