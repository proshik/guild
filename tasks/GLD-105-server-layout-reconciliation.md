---
id: GLD-105
title: Reconcile live server inventory with saved layout after interruption
kind: fix
status: backlog
priority: 3
component: desktop
depends_on: [GLD-103, GLD-104]
touches:
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/src/root/sessions.rs
  - crates/desktop/src/root/projects.rs
  - crates/session/src/desk.rs
  - crates/server/src/terminals.rs
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
---

## Goal

Prove and, where needed, close the gaps between server runtime inventory and
Desktop layout when a launch or close is interrupted. An uncertain reply
must not cost a live session or bring back a closed one.

## Acceptance

- [ ] WHEN the link drops or the Desktop is replaced before or after the
      launch/close effect and before or after the layout save THEN reconcile
      the qualified inventory and saved records. Confirmed work appears once;
      confirmed closure does not revive a process, view or startup text.
- [ ] WHEN a launch or close result cannot be confirmed THEN keep it distinct
      from success and failure. Unbound live work remains discoverable and
      attachable to the exact runtime, not hidden, relaunched or killed. An
      unknown entry does not authorize closing or replacing a live process.
- [ ] WHEN reconciliation opens one project while another stays unopened THEN
      the unopened project's saved layout and session records are not erased
      or rewritten from a partial inventory. Repeating reconciliation is
      idempotent; a wrong boot or identity cannot bind a stale view.

## Design

Proposal: reconcile exact qualified runtime identities against records held
by the single Desktop writer. The server is authoritative about its live
processes, not tabs or the layout; a saved open flag alone is not evidence
of a process. Avoid guessing from names, cwd or missing replies.

## Plan

- [ ] Fault-inject the effect, response and layout-save boundaries first;
      record which scenarios already pass before changing behavior.
- [ ] Fix demonstrated gaps without changing ownership; verify with real local
      server processes and two projects in an isolated state directory.
- [ ] Record lasting rules in decisions, or state that none arose.

## Checks

Interrupt requests and the original Desktop separately; restart the Desktop
on the same boot and inspect the resulting layout, inventory and child count.
Run `just check`. Any proposed visible recovery change needs Penpot approval
before coding and an Unreleased line.

## Limits / non-goals

Not [GLD-014](GLD-014-common-api-gui-and-cli.md)'s command receipts or
[GLD-013](GLD-013-session-server-keep-running.md)'s Stop. No server crash
survival, auto-respawn, or layout ownership on the server.

## Context

[Ownership and mode transitions](GLD-010-session-server-design.md#ownership-packaging-and-mode-transitions),
[Desktop records](../crates/session/src/desk.rs) and the
[server adapter](../crates/desktop/src/root/server.rs).
