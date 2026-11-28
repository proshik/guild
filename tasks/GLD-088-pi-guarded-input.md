---
id: GLD-088
title: Qualify guarded input in the native Pi runtime
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-083]
touches:
  - crates/desktop/assets/hooks/pi-guarded-runtime.mjs
  - scripts/tests/pi-guarded-input.py
  - tasks/GLD-088-pi-guarded-input.md
harness: codex
reviews: {spec: 0, code: 1}
created: "2026-11-28"
---

## Goal

Give Guild's Pi extension a native, request-correlated input operation with an
admission point that protects whoever is using the TUI.

## Acceptance

- [x] A qualified npm Pi 1.7.0 launches its native CLI through the adapter
      without changing installed files, configuration or project trust.
- [x] Qualification checks the pinned package and code that owns admission.
      A missing, bundled-only or different runtime fails closed before launch.
- [x] A draft, modal, overlapping submission or changed session refuses a
      request before the normal Pi turn writes the requested text.
- [x] A successful request distinguishes admission, prepared start and failure.
      Edits after admission remain in the composer for the next human turn.

## Design

Use the tagged npm release's unbundled CLI and a local module. This keeps Pi's
native UI, resource loading and auth without shipping a fork. The module
guards the transition from Pi's async prompt preparation into the synchronous
busy reservation at the start of the run. Capability depends on an exact
package layout and hashes. Release updates and native executables can keep
using the ordinary Pi launch path.

Use literal input with Pi's prompt expansion disabled. Installed, authorized
input extensions still receive the same event. A handled input reports a
separate disposition. A transform reports refusal before Pi starts a normal
turn. Side effects independently initiated by trusted extensions are outside
the adapter's control. A prepared start occurs before the user message is
durable.

## Plan

1. Pin the observed failure and completion with a real TUI and local model.
2. Validate the runtime and add the guarded call at Pi's admission boundary.
3. Repeat the real test and record the boundary for Guild's integration.
   The qualification rule already lives in Decision 60.

## Checks

The real fixture ran against npm Pi 1.7.0 and a localhost model with a
disposable home and session directory. Qualification refused the bundled
entry point and one changed byte in an unbundled entry point. The adapter
refused a native picker, a draft typed during an async input hook, a
concurrent request, and a stale session identity after `/new`. The model
received only the two accepted prompts in that conversation, including a
multiline slash-prefixed prompt with a literal file reference. The later
draft stayed in the editor. Both messages appeared in the original
transcript, and input worked after a native `/reload`.

```sh
node --check crates/desktop/assets/hooks/pi-guarded-runtime.mjs
python3 scripts/tests/pi-guarded-input.py /path/to/npm/pi-coding-agent/dist/cli.js
```

## Limits / non-goals

IPC, durable receipts, writer ownership, ordinary launch fallback, macOS
window integration and user-visible command admission belong to their
respective Guild integration tasks.

## Context

[Decision 60](../docs/decisions.md) ·
[Pi 1.7.0 agent session](https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/src/core/agent-session.ts)
