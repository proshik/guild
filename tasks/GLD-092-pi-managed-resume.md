---
id: GLD-092
title: Resume managed Pi conversations
kind: feature
status: backlog
priority: 1
component: desktop
depends_on: [GLD-087, GLD-090, GLD-091]
touches:
  - CHANGELOG.md
  - crates/desktop/assets/hooks/pi*.mjs
  - crates/desktop/src/lib.rs
  - crates/desktop/src/root/body.rs
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/history.rs
  - crates/desktop/src/root/pi_managed.rs
  - crates/desktop/src/root/pi_managed/**
  - crates/desktop/src/root/resume_handoff.rs
  - crates/desktop/src/root/session_page.rs
  - crates/desktop/src/root/sessions.rs
  - crates/desktop/src/root/settled.rs
  - crates/desktop/src/root/start.rs
  - crates/desktop/src/root/status.rs
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/src/terminal/view/mod.rs
  - crates/desktop/src/terminal/view/pi.rs
  - crates/desktop/src/view/body.rs
  - crates/desktop/src/view/column/sessions_tests.rs
  - crates/desktop/src/view/start.rs
  - crates/session/src/history/pi.rs
  - docs/decisions.md
  - scripts/test-pi-managed-session.mjs
  - scripts/test-pi-managed-native.py
  - scripts/tests/pi-live-session.py
  - scripts/window-check/winctl.swift
harness: codex
reviews: {spec: 1, code: 2}
created: "2026-11-28"
---

## Goal

Resume the same native Pi conversation at the exact selected leaf, with
the whole tree intact.

## Acceptance

- [x] Start managed Pi in a private generation using the window-owned
      launch coordinator. Preserve native project trust.
- [x] Recent and closed Sessions show Resume ↵ for eligible managed
      rows and Read ↵ for legacy and external files. An ordinary
      `guild session resume`, desktop restart, and workspace reopen all
      use the same managed restoration transaction. Preserve seat and
      focus semantics and existing non-Pi behavior.
- [x] Verify process ownership, native UUID, canonical cwd, private file,
      instance generation and leaf. Flush the binding journal before
      acknowledging the exact request and admitting ordinary Pi input.
- [x] Record a durable marker when selecting a non-last native branch.
      Retain the entire original JSONL and resume through a fresh
      private generation, using the same native TUI dialog.
- [x] An interrupted binding preserves both generations and permits a
      retry only after the previous owner is disproven. Refuse legacy
      activation, failed validation, or an unaccounted owner without
      opening a fresh conversation or replaying input.
- [x] A native /new stays in the private directory and only becomes the
      current binding after durable acceptance.

## Design

The approved interaction is on Penpot board
`ba8b318f-d7b3-8057-8009-042851968b64`, Guild Screens Proposals
`f8703b5a-600a-8013-8008-faa7b6c797d7`. Reuse the existing start-screen
actions and native Pi trust and session dialogs. Final promotion is
owned by the parent integration.

Use the snapshot and ownership APIs from GLD-087 and GLD-090, including
the sealed checkpoint and pre-copy stopped-owner check. Disk coordination
runs off the UI thread. The pending body holds its original pane and
focus handle until the asynchronous launch is ready.

The extension saves branch markers and sends a request through a private
socket. The journal worker authenticates the Unix peer PID against the
owned PTY process, checks the generation and exact context, and flushes the
binding before echoing the request receipt. The window only projects a
matching attested identity onto its status and history. Checkpoint
receipt delay gates automated delivery while the native editor accepts
the person's input. A late receipt cannot reopen admission for another
leaf. A continuation's retry fingerprint identifies the native
conversation while dispatch independently checks the currently bound file.

An explicit custom Pi launch prefix retains the existing ordinary launch
with read-only history and no managed restore. Managed sessions require
a direct, process-bound launch and keep Pi's native project trust.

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

The Node adapter regression checks receipt matching, blocked startup,
manual input during a delayed checkpoint, and stale leaf and shutdown
replies. The Rust tracker regression reproduces native Idle arriving
before the durable bind. The controller test checks legacy refusal and
retry after an ungranted reservation.

`scripts/test-pi-managed-native.py` exercises Pi 1.7.0 in a private PTY with
a localhost model. It verifies the marker for a non-last branch, the same
native UUID at reopen, the complete original tree, selected model context
and the private directory used by native `/new`.

The composed macOS fixture
`GUILD_TEST_WINCTL=<winctl> python3 scripts/tests/pi-live-session.py <debug-bin> <pi-cli> --restore`
passed at the product entry points. It uses a sandboxed Guild window
with a disposable home and state, PID-targeted gestures and a localhost
model. The test selects an earlier native branch, restores through CLI,
Recent and the closed Sessions row, and sees the same bytes and native
ID in each new directory. The prior continuation request retains its
receipt across rotation. It checks that a runtime whose stopped process
still owns the lease prevents allocation after a window crash, then
retries after the owner is gone. A legacy record with an external file
is refused by CLI. The next local model request sees the selected
context. Native `/new` retains the old file and binds a new ID in its
private directory. Both deferred workspace restore and immediate
desktop startup restore reopen the saved native conversation. The
Recent screenshot shows **Resume ↵** on the managed row. Two concurrent
CLI resumes are also exercised against the same closed record.

A local code review identified early CLI success, a competing preparation
that could replace an ungranted reservation, and stale GUI row identity.
The CLI now answers after durable exec grant or reports the launch
failure. The coordinator claim stays held from reservation until grant.
The selected row preserves its native UUID at restore and only focuses a
running tab that has the same attested UUID in the current workspace.

The final `just check` passed with a private Cargo target and
`GUILD_NO_GLOBAL_HOOKS=1`. The composed GLD-091 live fixture also passed
the guarded send and receipt scenarios, wrapper fallback, and native
startup with a custom Node preload.

## Limits / non-goals

Use disposable state only. Live user windows, provider accounts, and
Penpot promotion are outside this worktree's scope.

## Context

[GLD-087](GLD-087-pi-managed-restore.md) ·
[GLD-090](GLD-090-pi-runtime-ownership.md)
