---
id: GLD-096
title: Keep Codex rollout reads off the window thread
kind: fix
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - crates/session/src/codex_transcript*
  - crates/desktop/src/terminal/view/
  - crates/desktop/src/root/status.rs
  - crates/desktop/src/hooks/server.rs
  - crates/desktop/src/view/menu/terminal_panel_tests.rs
harness: codex
reviews: {spec: 0, code: 2}
created: "2026-11-28"
---

## Goal

Keep project and group scrolling responsive while periodic Codex rollout reads stall.

## Acceptance

- [x] When a tab switches away from and back to a blocked rollout, a peer advances and the project list scrolls before the blocked read is released.
- [x] When data is appended after an EOF observation or an input generation changes, delayed readings respect backlog order and cannot acknowledge newer input.
- [x] When a rollout contains a long or incomplete record, periodic jobs bound read and frame size and recover at the next valid boundary.

- [x] When an existing conversation sends SessionStart, disk-only records appended after its receipt and before the first periodic read are delivered without replaying the historical prefix.

## Design

Reserve the exact Codex home and conversation while a scheduled read owns it. A result lease can be revoked independently. A later off-thread length observation confirms a completion batch. Files can grow after that observation, so confirmation is evidence of progress through the observed boundary.

The hook connection observes the regular SessionStart transcript’s length and file identity before sending its receipt. The periodic reader uses the boundary only on the exact resolved file with matching device and inode and sufficient length. When the boundary splits a record, it skips the historical tail through its newline. Missing or invalid observations fall back to the first periodic EOF and exact-turn replay. Disk-only records in that fallback gap cannot be separated from history by byte order alone. Length and identity also cannot detect an in-place truncate and regrow past the saved boundary on the same inode.

A disk-only start without an observed input boundary can update lifecycle but cannot acknowledge pending input.

Each periodic job reads at most 1 MiB. A frame buffers at most 4 MiB, emits a diagnostic when it exceeds that limit, and resumes after its newline. Provisional lifecycle through that gap is discarded because the missing record could have started a newer turn.

## Plan

1. Pin the stale observation, switch, framing, input and scrolling cases.
2. Bound periodic jobs and apply their results after local events.
3. Run focused checks and an accessory-window trial. The boundaries and limitations belong with the implementation.

## Checks

Run the Codex transcript, input, continuation and terminal status fixtures, and measure scrolling using task-owned rollouts.

## Limits / non-goals

Permission hooks, Escape, explicit submission and PTY delivery retain their existing paths. The trial uses a private state directory and synthetic scroll events.

## Context

Commit `ceda3aa` implemented this fix under GLD-082. The Codex task was
assigned GLD-096 when the branches came together because
[the Pi qualification task](GLD-082-qualify-pi-harness.md) already held GLD-082.
