---
id: GLD-094
title: Observe persisted Pi session metadata
kind: fix
status: backlog
priority: 1
component: desktop
depends_on: [GLD-091]
touches:
  - crates/desktop/assets/hooks/pi-guarded-runtime.mjs
  - scripts/tests/pi-session-writes.py
  - tasks/GLD-094-pi-session-writes.md
harness: codex
reviews: {spec: 0, code: 1}
created: "2026-11-28"
---

## Goal

Let the managed restore owner checkpoint native Pi metadata changes between
turns. The native `/name` and `/compact` commands and reselecting the current
model all advance the transcript leaf. Pi omits its public `model_select`
event when the selection is unchanged, even though it appends a record.

## Acceptance

- [x] In the byte-qualified Pi runtime, notify for successful persisted
      session name, compaction, model, thinking level and label appends.
      Observe the saved Bash result and cache-warming usage that Pi can
      append between turns.
- [x] Scope notifications to the supplied native session manager. Closing or
      replacing a subscription excludes queued callbacks from the old owner.
- [x] Coalesce changes before invoking the callback and preserve a later
      change that arrives while the callback is awaiting persistence.
- [x] Exercise native name, compaction and same-model selection in a real
      Pi 1.7.0 PTY. Verify the callback sees the appended leaf in the file.

## Design

The already-qualified adapter instruments the native session manager
append after it returns successfully. Pi can retain entries in memory
before the first conversation message, so only persisted history is
eligible. `process[Symbol.for("guild.pi.session-writes.v1")]` takes the
active extension's session manager and its checkpoint callback, and
returns an unsubscribe function. Callbacks take no arguments and read
the manager's current leaf. The observer serializes those callbacks and
cancels queued work after unsubscribe. The managed owner supplies runtime
revalidation and journal synchronization, including protection for any
checkpoint already in flight at unsubscribe.

## Plan and checks

1. Reproduce stale metadata in real Pi and add a focused PTY fixture. The
   fixture first failed with the subscription missing.
2. Observe the qualified append, then exercise native rename, compaction,
   same-model selection, an idle `!printf`, callback coalescing and reload
   in disposable state with a deterministic localhost model. The scoped
   review also checked the native cache-warming append path. The fixture
   exercised its usage record directly through Pi's session manager, with
   no live cache-warming timer or request.
3. Keep journal ownership, save policy and the decision on restore
   eligibility in the integration task.
