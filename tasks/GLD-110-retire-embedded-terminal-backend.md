---
id: GLD-110
title: Retire the embedded terminal backend and mode flag after stable updates
kind: chore
status: backlog
priority: 4
component: desktop
depends_on: [GLD-109]
touches:
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/settings.rs
  - crates/desktop/src/root/quit.rs
  - crates/desktop/src/terminal/**
  - crates/desktop/src/view/settings/**
  - crates/session/src/server/local.rs
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
needs_person: true
---

## Goal

Remove the embedded terminal owner and its mode flag only after separate,
explicit retirement approval and evidence that the new default is stable.
Proposed minimum: two successful ordinary updates with the new default.

## Acceptance

- [ ] WHEN the update evidence and separate approval exist THEN remove the
      embedded terminal launch path and selectable mode flag; no hidden
      fallback starts another owner when the server is unavailable.
- [ ] WHEN a profile from either old mode is opened THEN its old settings,
      projects, single- and multi-pane layouts, history and final screens
      remain readable. Handle the retired setting deliberately; an explicitly
      saved Standalone choice is not silently treated as consent to change
      ownership. No irreversible format rewrite prevents recovery.
- [ ] WHEN no server can answer THEN the agreed local recovery path still
      works without a handshake or access to the network. Verify it with an
      authorized rollback bundle and old state as well as new state. A live
      or unverified owner still blocks a conflicting launch or bundle swap.
- [ ] WHEN the embedded terminal code is removed THEN supported local LSP
      still runs in Desktop with unchanged behavior.

## Design

Proposal: agree the treatment of prior Standalone selections and an offline
recovery path before removing anything. Keep backward-readable state and
qualify the recovery bundle and procedure; a degraded screen alone is not
proof of recovery. Scope retirement to the terminal owner, not Desktop.

## Plan

- [ ] Review the ordinary-update evidence, agree recovery and obtain explicit
      retirement approval; add failing compatibility and no-server tests.
- [ ] Remove the terminal owner and flag; verify recovery and existing
      Desktop behavior with real isolated release bundles in both directions.
- [ ] Record the approved lasting rules in decisions, or state that none arose.

## Checks

Run `just check`; compare startup, upgrade and offline recovery against saved
profiles in both old modes with disposable state. Exercise local LSP outside
terminal-dependent fixtures. Get Penpot approval before changing a visible
surface and add the Unreleased line.

## Limits / non-goals

Do not remove Desktop LSP or layout compatibility. No live handoff, remote
work or automatic recovery with an unverified owner. No publication or
installation permission is implied.

## Context

[GLD-109](GLD-109-local-server-default.md), [GLD-010 rollback and owner rules](GLD-010-session-server-design.md#ownership-packaging-and-mode-transitions)
and the later [GLD-100 LSP move](GLD-100-server-lsp-runtime.md).
