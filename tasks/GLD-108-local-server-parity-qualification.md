---
id: GLD-108
title: Qualify local Server parity in real work and across updates
kind: research
status: backlog
priority: 3
component: docs
depends_on: [GLD-013, GLD-014, GLD-103, GLD-104, GLD-105, GLD-106, GLD-107, GLD-111, GLD-112]
touches:
  - tasks/GLD-108-local-server-parity-qualification.md
harness: any
reviews: {spec: 1, code: 0}
created: "2026-12-26"
needs_person: true
---

## Goal

Produce a PASS/FAIL/UNVERIFIED matrix with evidence for whether Server can
replace Standalone in the person's ordinary local work without regressions.

## Acceptance

- [ ] WHEN terminal, agent and project workflows are exercised in comparable
      release bundles THEN record a Standalone baseline and Server verdict
      for each: launch, retry, send, native terminal fidelity, Terminal dock,
      Run, job receipts, overlays, identity/status, saved layout, reattach,
      cold restoration, guarded CLI/workflow and release performance/capacity.
      Exercise Claude, Codex, OpenCode and Pi; for supported questions and
      permissions, replace Desktop while waiting and verify no answer or
      effect is delivered twice.
- [ ] WHEN ordinary updates and rollback are exercised THEN record actual
      bundle versions and outcomes for both mode directions, including
      offline and no-server recovery, with projects, layout and conversations
      still readable. Use two isolated state directories sharing an
      installation. Race update with starts and verify a live or unverified
      owner defers the swap, not an implicit Stop or duplicate owner.
- [ ] WHEN the same local projects exercise Desktop-owned LSP throughout
      THEN diagnostics, navigation, indexing and save behavior show no
      regression. LSP hosting on the server is not required.
- [ ] WHEN evidence is assessed THEN any required FAIL or UNVERIFIED row
      blocks the default change. Record exact versions, fixtures, duration,
      observed failures and missing permissions; automated checks alone are
      not a PASS for real use.

## Design

Proposed qualification window: at least one week of actual opted-in work
on Server, with a paired Standalone baseline and repeatable isolated tests
for failure paths. Agree coverage and duration before starting. Keep product
changes in their own slices; this task records findings, not a bypass.

## Plan

- [ ] Agree the matrix, bundle versions and permitted scenarios before running
      them; obtain separate explicit permission for any paid run for each
      harness.
- [ ] Collect isolated and real-use evidence, then record verdicts and gaps;
      rerun affected rows after fixes before qualifying.
- [ ] Record any lasting rules through the decision process, or say none arose.

## Checks

Use real release bundles and ordinary update/rollback mechanics, with
isolated state and an authorized test installation for races. Run `just check`
on the candidate revision. Stand-ins can verify mechanics but cannot qualify
real harness runs. No provider run, production install or publication without
its own approval.

## Limits / non-goals

A PASS qualifies the evidence; it does not authorize changing the default,
retirement, publishing or installing globally. No remote/TUI/ACP dependency
and no server ownership of LSP in this task.

## Context

[Rollout work order](GLD-010-session-server-design.md#plan) and
[default change](GLD-109-local-server-default.md).
