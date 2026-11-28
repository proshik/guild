---
id: GLD-091
title: Deliver live input to qualified native Pi sessions
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-086, GLD-088, GLD-089]
touches:
  - crates/desktop/src/terminal/view/**
  - crates/desktop/src/root/agent_submit.rs
  - crates/desktop/src/root/resume_handoff.rs
  - crates/desktop/assets/hooks/pi.mjs
  - scripts/tests/pi-live-session.py
  - docs/decisions.md
  - CHANGELOG.md
harness: codex
reviews: {spec: 0, code: 1}
created: "2026-11-28"
---

## Goal

Deliver authorized live input to the native Pi TUI through guarded admission.

## Acceptance

- [ ] A qualified installation preserves native launch and accepts literal
  multiline input through agent send and prompt-bearing live session resume.
- [ ] The original continuation ID returns the stored result on retry.
  A changed immutable request conflicts, and a refused or uncertain delivery
  never replays itself.
- [ ] Input reaches only the same launch, extension generation, conversation,
  file and leaf. Reliable start, refusal and uncertain delivery are distinct.
- [ ] Unsupported installations, custom prefixes and Node preloads preserve
  ordinary launch and history and explicitly refuse live delivery.

## Design

Qualify against the effective launch environment on a worker. Bind the private
socket to the terminal's current extension identity. Reserve the existing
continuation receipt before delivering text. Use the request-correlated result
from Pi to finalize that receipt. Native composer admission and leaf comparison
are enforced by Pi.

## Plan

1. Add a fixture using the built window, real Pi and a local provider.
2. Integrate the finished GLD-086 commit, qualification and private delivery.
3. Connect authorized commands and continuation receipts.
4. Run the real fixture and project checks and record the durable rules under
   Decision 60.

## Limits / non-goals

GLD-090 owns managed restore. This slice leaves the initial prompt and other
harnesses on their existing paths.
