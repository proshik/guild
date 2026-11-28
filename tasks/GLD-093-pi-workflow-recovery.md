---
id: GLD-093
title: Continue managed Pi workflows
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-086, GLD-091, GLD-092]
touches:
  - crates/desktop/src/root/workflow*
  - scripts/test-pi-workflow-native.py
  - tasks/GLD-093-pi-workflow-recovery.md
  - CHANGELOG.md
harness: any
reviews: {spec: 0, code: 1}
created: "2026-11-28"
---

## Goal

Keep an existing workflow and its exact Pi conversations usable across turns,
process exits and desktop restart.

## Acceptance

- A qualified native Pi parent can start and own a run. Managed child authority
  stays scoped to its retained assignment and source-qualified reports.
- Recovery and reconciliation reuse the exact Guild session and Pi conversation.
  A stopped conversation requires the managed restore lease, qualified source
  and checkout, and proof of the new native owner. A live conversation requires
  the exact owned PID and generation.
- A correction uses the retained authorization and settles only from its own
  correlated Pi delivery result. Repeating a request returns its receipt.
  Interrupted or unknown effects and launch races never trigger replay.
- Unqualified Pi installs, legacy files and ambiguous owners produce a refusal
  with the retained run and evidence available for inspection.

## Design

Use the existing workflow journal and its serialized reservation and observation
paths. Correction authorization comes from the workflow reservation and current
native binding. Pass it to the managed input API only after the existing source
and reconciliation checks. Keep Pi runtime lease and restore operations in their
native owners. Treat an accepted restore and an observed live owner as distinct
states. Keep the established workflow authority and recovery paths for other
harnesses.

### Native effect contracts

| Effect observation | Workflow journal | Later request |
| --- | --- | --- |
| Exact PID, process birth, runtime generation, CID and checkout match | Eligible for the existing native permit after source checks | Revalidate at the effect |
| Same PID with a different birth or runtime generation, or missing lease evidence | No live-owner permit | Inspect the retained run |
| Restore reserved, launcher accepted, owner proof pending | Retain an unresolved restore barrier | Reconcile the lease before any further restore |
| Restore witnessed with the same CID and owned new generation | Record the restored holder of the existing assignment or origin | Continue only on the original run |
| Correction denied before admission with no possible write | Record a definite refusal | Apply the existing correction budget rules |
| Correction response correlates to the reserved attempt and the exact Pi owner | Record observed delivery after Pi reports start | Return the existing receipt on retry |
| Correction response lost, mismatched or handled without a qualified start | Retain uncertainty and the consumed reservation | Inspect the existing turn and report evidence without sending again |

## Plan

1. Pin the missing behavior on a built GLD-086 native workflow against an
   isolated localhost model. Preserve the fresh-assignment and report controls.
2. Add effect tests for retained authority, stale owners, correlated delivery
   and unknown-effect barriers. Confirm the failing paths before enabling Pi.
3. Integrate the final GLD-091 and GLD-092 APIs on the isolated branch after
   parent coordination. Wire origin, report, reconciliation, recovery and
   correction through the managed owner. Preserve existing journal receipts.
4. Exercise built Guild and Pi 1.7.0 with isolated state and a loopback-only
   model. Check same-conversation recovery, exact-once correction and qualified
   refusals. Run targeted tests, lint and independent local review.
5. Record verification and any lasting decision. Add the release note and
   commit locally.

## Checks

The native fixture's origin case reaches a bound Pi CID, then fails with
`workflow.origin: Pi is supported for managed child roles only`. Its child
case reaches a saved report and exact CID, then fails with
`Pi sessions cannot yet be reopened in Guild.` Both failures were reproduced
with Pi 1.7.0 against a loopback-only model. The recover case also reaches
the source-qualified child checkpoint, then gets
`workflow.recovery: Pi managed session recovery is unavailable` from the public
workflow command.

The native permit regression fails first on the same-owner positive control
because the base assessment drops Pi process generation evidence. All 29
workflow store unit tests pass with a private Cargo target. The new tests
cover permit invalidation and start admission with and without an exact owner.
The desktop still needs the managed runtime API to supply this witness.

The built GLD-086 child control delivered one assignment to Pi, accepted its
source-qualified checkpoint, refused workflow recovery before reservation, and
retained the exact conversation and report across restart. Reopening at that
revision refused without a further model request.

## Limits / non-goals

Workflow integration only. The parent owns shared runtime composition and UI
design. Use private build output and disable global hooks. Verification uses
disposable repositories and a localhost model without external credentials.
