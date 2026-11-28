---
id: GLD-092
title: Resume managed Pi conversations
kind: feature
status: backlog
priority: 1
component: desktop
depends_on: [GLD-087, GLD-090, GLD-091]
touches:
  - crates/desktop/assets/hooks/pi-managed-session.mjs
  - crates/desktop/src/root/pi_managed.rs
  - crates/desktop/src/root/start.rs
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/src/view/start.rs
  - scripts/test-pi-managed-session.mjs
  - scripts/test-pi-managed-native.py
  - CHANGELOG.md
harness: codex
reviews: {spec: 1, code: 2}
created: "2026-11-28"
---

## Goal

Resume the same native Pi conversation at the exact selected leaf, with
the whole tree intact.

## Acceptance

- [ ] Start managed Pi in a private generation using the window-owned
      launch coordinator. Preserve native project trust.
- [ ] Recent and closed Sessions show Resume ↵ for eligible managed
      rows and Read ↵ for legacy and external files. An ordinary
      `guild session resume`, desktop restart, and workspace reopen all
      use the same managed restoration transaction. Preserve seat and
      focus semantics and existing non-Pi behavior.
- [ ] Verify process ownership, native UUID, canonical cwd, private file,
      instance generation and leaf. Flush the binding journal before
      acknowledging the exact request and admitting ordinary Pi input.
- [ ] Record a durable marker when selecting a non-last native branch.
      Retain the entire original JSONL and resume through a fresh
      private generation, using the same native TUI dialog.
- [ ] An interrupted binding preserves both generations and permits a
      retry only after the previous owner is disproven. Refuse legacy
      activation, failed validation, or an unaccounted owner without
      opening a fresh conversation or replaying input.
- [ ] A native /new stays in the private directory and only becomes the
      current binding after durable acceptance.

## Design

The approved interaction is on Penpot board
`ba8b318f-d7b3-8057-8009-042851968b64`, Guild Screens Proposals
`f8703b5a-600a-8013-8008-faa7b6c797d7`. Reuse the existing start-screen
actions and native Pi trust and session dialogs. Final promotion is
owned by the parent integration.

Use the snapshot and ownership APIs from GLD-087 and GLD-090. Disk
coordination runs off the UI thread. The native extension reports its
binding and saves branch markers. A matching reply confirms journal
acceptance. The window keeps the stable launch and process identity
separate from the changing native binding.

## Plan

1. Pin branch marking and bind acknowledgment in adapter tests, then add
   the managed native session module.
2. Exercise private launch, checkpoint, recovery and read-only refusal
   through the controller, then connect the shared hooks and restore
   entry points in coordination with GLD-091.
3. Run an isolated native Pi fixture with a localhost model, including
   GUI and CLI resume, crash and retry, native /new and external refusal.
4. Review the composed diff, run project checks with a private Cargo
   target and global hooks disabled, and record any enduring rules in
   decision 60.

## Checks

`node --test scripts/test-pi-managed-session.mjs` passed receipt matching,
blocked input and branch marker publication. The controller test passed
legacy refusal and retry after an ungranted reservation.
`python3 scripts/test-pi-managed-native.py` ran Pi 1.7.0 in an isolated PTY
with the adapter and a localhost fixture model and reopened a copied
tree at a non-last branch.
The model received the selected context, the unselected branch survived
in JSONL, and native `/new` produced a distinct ID in the same private
directory. The probe used an echoing receipt callback to isolate native
behavior. The composed window acknowledgment, crash, retry, and GUI
and CLI restore are still pending.

With a private Cargo target and global hooks disabled, formatting,
Clippy, dependency boundaries, four runtime ownership tests and five
snapshot tests passed. The second workspace check failed in the
existing real harness retry test after its fixture deadline elapsed.
It passed in the first workspace run and failed in a targeted rerun.
The navigation and workflow fixtures that failed to spawn in the
first workspace run both passed when rerun individually.

## Limits / non-goals

Use disposable state only. Live user windows, provider accounts, and
Penpot promotion are outside this worktree's scope.

## Context

[GLD-087](GLD-087-pi-managed-restore.md) ·
[GLD-090](GLD-090-pi-runtime-ownership.md)
