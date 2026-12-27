---
id: GLD-103
title: Match Standalone managed agent launch, submit and recovery in Desktop
kind: feature
status: backlog
priority: 3
component: desktop
depends_on: [GLD-014]
touches:
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/harness_retry*
  - crates/desktop/src/root/agent_submit.rs
  - crates/desktop/src/root/command*
  - crates/desktop/src/root/pi_managed*
  - crates/server/src/terminals.rs
  - crates/session/src/server/**
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
---

## Goal

A person can start, submit to, retry and continue an agent in Server mode
as in Standalone, with the same launch policy and input guards.

## Acceptance

- [ ] WHEN a supported managed launch or retry uses model, effort, a launch
      prefix or other configured launch options THEN one qualified child runs
      with that exact applicable policy. Exercise Pi as well as Claude,
      Codex and OpenCode. Implicit defaults and explicit overrides agree
      with Standalone; a failed retry does not replace another runtime.
- [ ] WHEN a GUI gesture or a programmatic Desktop caller submits text THEN
      the same eligible target receives it once, and a busy, blocked,
      closed or stale target gets the same guarded outcome as in Standalone.
- [ ] WHEN recovering THEN a live reconnect attaches to that runtime, an
      exited runtime's saved final screen is read-only, and a stopped
      conversation can continue only with qualified identity, quiescence and
      a fresh policy check. No startup prompt or submit is replayed.
- [ ] WHEN the executable, wrapper, policy or recovery authority cannot be
      proved THEN return a specific refusal without starting a child or
      dropping the wrapper/sandbox. A refusal for a supported Standalone
      scenario is a gap, not parity.

## Design

Proposal: qualify launch settings through the trusted Desktop/server launch
path, not caller-supplied executable authority. Re-evaluate the wrapper at
retry or stopped continuation; a saved command or resume hint cannot
authorize bypassing the current sandbox. Keep the low-level refusals until
the supported higher-level path can prove the same guards.

## Plan

- [ ] Start with failing parity cases for options, retry, submit and each
      kind of recovery. Inventory both gesture and programmatic callers.
- [ ] Close the guarded launch and input gaps; verify both modes in an
      isolated Desktop with real PTYs and harness stand-ins.
- [ ] Record lasting rules in decisions, or state that none arose.

## Checks

Capture actual argv, wrapper and child counts with stand-ins. Include changed
or unverifiable wrappers, interrupted submit and Pi runtime qualification.
Run `just check`; use separate permission for any paid harness run. Get
Penpot approval before visible changes; add an Unreleased line for changes a
person notices.

## Limits / non-goals

[GLD-014](GLD-014-common-api-gui-and-cli.md) owns CLI discovery and routing;
[GLD-012](GLD-012-session-server-agents-and-jobs.md) owns managed runtime
identity. No weakened sandbox or new cross-mode PTY handoff.

## Context

[Server launch guard](../crates/desktop/src/root/server.rs#L290),
[retry](../crates/desktop/src/root/harness_retry.rs#L180),
[submit](../crates/desktop/src/root/agent_submit.rs#L151), and
[programmatic Desktop callers](../crates/desktop/src/root/command.rs).
