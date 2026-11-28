---
id: GLD-086
title: Assign workflow roles to Pi
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-084]
touches:
  - crates/desktop/assets/hooks/pi.mjs
  - crates/desktop/src/terminal/view/mod.rs
  - crates/desktop/src/terminal/view/pi.rs
  - crates/session/src/workflow/definition.rs
  - crates/session/src/harness/selection.rs
  - crates/session/tests/all/workflow.rs
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/status.rs
  - crates/desktop/src/root/workflow*
  - tasks/GLD-086-pi-workflow.md
harness: any
reviews: {spec: 0, code: 1}
created: "2026-11-28"
needs_person: false
---

## Goal

Let a Guild workflow assign its first task to Pi and receive a checked report from the resulting conversation.

## Acceptance

- [x] A managed role can select Pi with a model and thinking level. Validate the frozen prompt, selection and installed version before Git creates the checkout.
- [x] Fresh assignment delivers the literal prompt in the native Pi TUI and records the bound turn. The child can inspect its assignment and submit a report.
- [x] Unsupported Pi continuation, recovery and correction refuse without input, replay or replacement sessions. Retain assignment and history across restart.

## Checks

An isolated desktop and the installed Pi 1.7.0 ran against a localhost OpenAI-compatible fixture. The provider received one request whose user text matched the frozen assignment byte for byte, including multiline Cyrillic and shell metacharacters. Pi received the configured model and thinking flags. Guild recorded delivery and completion, read the assistant response from Pi history, and accepted the child's source-qualified checkpoint. After a desktop restart, the conversation and checkpoint were retained with one child record and one model request. Workflow recovery and reopening refused explicitly. A Pi 1.6.99 version fixture produced a refusal before any checkout or child session existed.

The workflow store tests exercise a retained Pi checkout without the current native callback and refusal to retry a failed Pi launch. Correction is guarded before reservation and was inspected in independent review.

Formatting, Clippy, dependency boundaries, the session integration suite and targeted desktop workflow and Pi tests passed. The parallel desktop suites reported intermittent fixture failures in terminal, harness retry, update discovery and Git fetch tests. Each failing test passed in an isolated rerun, with global hooks disabled. The harness retry and Git fetch cases also passed on the base revision.

## Design

Use the existing workflow effect journal and Pi launch extension. Pi remains a managed child only. Record delivery through the existing owner-correlated turn and conversation witnesses. Require the live checkout observation to launch Pi from a checkout receipt. Preserve the same-session continuation boundary from decision 60.

## Plan

1. Reproduce rejected Pi role admission and exercise the real Pi localhost fixture.
2. Connect selection, preflight, identity and report admission. Guard unsupported operations before reserving effects.
3. Verify fresh assignment and restart behavior with isolated state, run project checks and obtain independent review.
4. Decision 60 covers the continuation boundary. No new lasting decision is needed.

## Limits / non-goals

This task covers initial managed assignments. Managed restoration, live input and automated correction await separate qualification. The existing Process layout is used.

## Context

[GLD-084](GLD-084-pi-history-and-restore.md) supplies retained Pi conversation history. See [decision 60](../docs/decisions.md) for the Pi continuation boundary.
