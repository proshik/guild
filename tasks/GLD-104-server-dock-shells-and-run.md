---
id: GLD-104
title: Run Terminal dock shells and Run configurations on the session server
kind: feature
status: backlog
priority: 3
component: desktop
depends_on: [GLD-013, GLD-014]
touches:
  - crates/desktop/src/root/terminal_panel.rs
  - crates/desktop/src/root/run*
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/view/terminal_panel.rs
  - crates/desktop/src/view/run.rs
  - crates/server/src/terminals.rs
  - crates/session/src/server/**
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
---

## Goal

Keep the everyday Terminal dock and Run workflows when the server owns the
processes. The Desktop still owns shell tabs, Run configuration and layout.

## Acceptance

- [ ] WHEN a dock shell or Run configuration starts THEN its actual cwd,
      shell or command, applicable environment and project target match
      Standalone. Two projects or Run tabs select and control only their
      own runtimes, even with identical names.
- [ ] WHEN a dock is hidden or the Desktop detaches with the server alive
      THEN hiding affects visibility and detaching loses only the view;
      reopening attaches to the same running process without launch or input
      replay. Explicit shell close or Run Stop ends only the confirmed
      target under its existing guard; neither is inferred from detach.
- [ ] WHEN Run exits while detached THEN reattach shows its exit status and
      retained output tail. Explicit Rerun starts one new execution after
      settling the prior one; repeated attach or a lost reply does not rerun.

## Design

Proposal: use the existing server terminal owner and distinguish Desktop
view identity from runtime identity. Keep named Run targeting and its
lifecycle distinct from caller-owned Terminal Jobs; do not implement a
second jobs API for the dock.

## Plan

- [ ] Pin the current gesture and targeting behavior with failing server-mode
      cases, including close/stop while changing projects and failed launch.
- [ ] Wire dock shells and Run to the server owner; prove attach, exit and
      explicit rerun in an isolated Desktop with real local child processes.
- [ ] Record lasting rules in decisions, or state that none arose.

## Checks

Use two disposable projects, shell env/cwd markers and a Run command that
prints a final marker and exits nonzero. Exercise mouse and keyboard,
hide/show, detach, close, Stop and Rerun; count children and output. Run
`just check`. Get Penpot approval before visible changes and add the
Unreleased line.

## Limits / non-goals

No new runner discovery, job receipts or headless Run workflow. Keep server
Stop and keep-running in [GLD-013](GLD-013-session-server-keep-running.md).

## Context

[Terminal dock guard](../crates/desktop/src/root/terminal_panel.rs#L49),
[Run guard](../crates/desktop/src/root/run.rs#L152) and
[terminal job boundaries](../docs/runtime-ownership.md#terminal-jobs).
