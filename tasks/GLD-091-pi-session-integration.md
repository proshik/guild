---
id: GLD-091
title: Deliver live input to qualified native Pi sessions
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-086, GLD-088, GLD-089]
touches:
  - crates/cli/src/main.rs
  - crates/desktop/src/lib.rs
  - crates/desktop/src/main.rs
  - crates/desktop/src/terminal/view/**
  - crates/desktop/src/root/agent_submit.rs
  - crates/desktop/src/root/resume_handoff.rs
  - crates/desktop/assets/hooks/pi*.mjs
  - crates/session/src/resume_handoff.rs
  - crates/session/tests/all/resume_handoff.rs
  - scripts/tests/pi-live-session.py
  - docs/decisions.md
  - docs/traps.md
  - CHANGELOG.md
harness: codex
reviews: {spec: 0, code: 1}
created: "2026-11-28"
---

## Goal

Deliver authorized live input to the native Pi TUI through guarded admission.

## Acceptance

- [x] A qualified installation preserves native launch and accepts literal
  multiline input through agent send and prompt-bearing live session resume.
- [x] The original continuation ID returns the stored result on retry.
  A changed immutable request conflicts, and a refused or uncertain delivery
  never replays itself.
- [x] Input reaches only the same launch, extension generation, conversation,
  file and leaf. Reliable start, refusal and uncertain delivery are distinct.
- [x] Unsupported installations, custom prefixes and Node preloads preserve
  ordinary launch and history and explicitly refuse live delivery.

## Design

Qualify against the effective launch environment on a worker. Bind the private
socket to the terminal's current extension identity. Reserve the existing
continuation receipt before delivering text. Use the request-correlated result
from Pi to finalize that receipt. Native composer admission and leaf comparison
are enforced by Pi. A deadline prevents a delayed input hook from admitting
an expired request. The CLI can read a receipt without re-entering admission.
The recorded start means Pi accepted and prepared the turn.

## Plan

1. Add a fixture using the built window, real Pi and a local provider.
2. Integrate the finished GLD-086 commit, qualification and private delivery.
3. Connect authorized commands and continuation receipts.
4. Run the real fixture and project checks and record the durable rules under
   Decision 60.

## Checks

The macOS fixture ran the built window and CLI with installed npm Pi 1.7.0,
isolated settings, and a localhost model. Both the direct npm and managed
launchers delivered the exact multiline input to the same conversation and
file. An identical retry returned its receipt, a changed prompt conflicted,
and a lost reply did not admit late input or authorize another request. The
fixture also checked the native trust prompt, ordinary launch and history
through a custom wrapper, and ordinary launch with an active Node preload.
The guard fixture exercised stale generation, session and leaf rejection and
native composer conflicts through the real PTY. Focused Rust tests checked
transport disconnects and persisted native dispositions.

## Limits / non-goals

GLD-090 owns managed restore. This slice leaves the initial prompt and other
harnesses on their existing paths.
