---
id: GLD-095
title: Continue stopped managed Pi tasks
kind: feature
status: backlog
priority: 1
component: desktop
depends_on: [GLD-091, GLD-092, GLD-094]
touches:
  - crates/desktop/src/root/resume_handoff*
  - crates/session/src/resume_handoff.rs
  - crates/desktop/assets/hooks/pi-managed-session.mjs
  - crates/desktop/src/terminal/view/pi/
harness: codex
reviews: {spec: 0, code: 1}
created: "2026-11-28"
---

## Goal

Continue a stopped managed Pi task with one literal prompt, and retain
native metadata changes when the conversation is reopened.

## Acceptance

- [x] Restore an eligible closed or retained exited Pi task through the same
  private journal and exact native conversation and leaf as ordinary resume.
- [x] Reserve the continuation request before launch. Deliver the literal prompt
  once through native guarded transport after the restored runtime is ready.
- [x] Keep process launch and native input evidence separately. Expired callers
  cannot trigger later admission. A repeated request ID returns its durable
  receipt, including after restart, without replaying input.
- [x] Retain accepted /name, same-model and /compact metadata across immediate
  close. Apply the existing ability checks to external and unsupported Pi.

## Design

The continuation ledger owns delivery knowledge. The managed restore journal
owns native binding and process ownership. Native metadata notifications use
the same checkpoint path as settled and tree notifications.

## Plan

1. [x] Reproduce missing startup receipt support and implement its durable states.
2. [x] Integrate the completed GLD-092 restore path and GLD-094 observer.
   Coordinate the guarded delivery adapter with GLD-093.
3. [x] Exercise private headless and native localhost fixtures, review the diff,
   add the changelog entry and record enduring decisions.


## Checks

The continuation ledger regression first failed on the rejected stopped Pi
descriptor. The targeted suite then passed, including restart, launch
witness, and no replay. The private native fixture uses Pi 1.7.0 and an
isolated localhost model. It checks closed and retained exited tasks, the
unchanged tab ID, a single literal multiline delivery, receipt lookup after
restart, and retained /name, same-model selection and /compact checkpoints.
It also accepts project trust after the caller expires and confirms that a
fresh live send works without delivery of the expired prompt.

The follow-up composition passed the native fixture for concurrent CLI
no-prompt resume, Recent and Sessions resume, stopped delivery, and idle
Bash persistence through close and reopen. A read-only status query during
Bash identified the same bound live owner, and retrying the request
returned the earlier receipt without replay. The native adapter fixture
also covered cache-warm records and reload. Exact runtime observations
remain separate from Pi's native admission check and unresolved receipts
take precedence over that readiness limitation.

## Limits / non-goals

Externally opened or unsealed Pi histories require the existing read-only
route. Custom wrappers and unsupported runtimes do not get guarded input.
A managed task remains independently owned by its workflow when applicable.
The stopped prompt path shares the private restore and guarded transport
adapters. GLD-093 owns workflow admission and its composition.

The installed revust profile uses a remote model. Independent local
review was unavailable under the no-paid-calls constraint.

## Context

[GLD-091](GLD-091-pi-session-integration.md) ·
[GLD-092](GLD-092-pi-managed-resume.md) ·
[GLD-094](GLD-094-pi-session-writes.md) ·
[Decision 60](../docs/decisions.md)
