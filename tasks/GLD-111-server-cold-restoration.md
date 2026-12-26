---
id: GLD-111
title: Restore saved local sessions after the previous runtime has ended
kind: feature
status: backlog
priority: 3
component: desktop
depends_on: [GLD-013, GLD-103, GLD-105]
touches:
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/src/root/sessions.rs
  - crates/desktop/src/terminal/view/**
  - crates/session/src/desk.rs
  - crates/session/src/server/**
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
---

## Goal

Match Standalone's cold restoration when there is no prior live server
runtime to attach to, without starting work after an intentional Stop.

## Acceptance

- [ ] WHEN Desktop returns after a normal quit and the server's clean grace
      expiry, or first switches from Standalone with a cleanly retired owner,
      THEN restore eligible shell tabs in their saved cwd, with no last
      command run. Preserve available history accurately and restore saved
      agent identity, launch settings and history with a new qualified runtime
      where Standalone would continue it; do not replay a turn or startup text.
- [ ] WHEN reopening after a clean Stop or update THEN preserve saved layout,
      history and agent settings. Respect the actual end reason: ordinary quit
      or an eligible update may restore as above; after explicit Stop, leave
      stopped work stopped until a fresh explicit launch or continuation.
      Never resurrect an intentionally closed tab; an update involving
      explicit Stop does not annul it.
- [ ] WHEN a prior owner still lives THEN reattach only to its exact qualified
      runtime; WHEN the end is unclean, uncertain or a foreign owner holds
      the state directory THEN refuse a replacement rather than fabricate an
      old boot or start a second runtime. A saved screen can remain read-only.

## Design

Proposal: separate same-boot reconnect from cold restoration. A cold launch
is a new runtime, qualified through existing ownership and launch rules.
Distinguish proven clean retirement from intentional Stop and tab closure;
old runtime IDs and resume hints are not authority to spawn.

## Plan

- [ ] Write failing restoration fixtures for missing runtime IDs, grace
      expiry, explicit Stop, updates, first switch and unknown ownership.
- [ ] Close the gaps on the guarded path; compare both modes with real PTYs,
      saved history and managed stand-ins in isolated Desktop state.
- [ ] Record lasting rules in decisions, or state that none arose.

## Checks

Use separate fresh and populated state directories, real grace expiry and
clean update/reopen checks. Count commands and child launches and compare
history and options; include an intentionally closed tab and an uncertain
exit. Run `just check`. Get Penpot approval before visible changes and add
an Unreleased line for user-visible changes.

## Limits / non-goals

No server-crash recovery, live cross-mode handoff or automatic replay.
[GLD-105](GLD-105-server-layout-reconciliation.md) owns same-boot inventory
reconciliation; this task owns the clean cold path.

## Context

[Saved tabs](../crates/desktop/src/root/tabs.rs#L604-L633),
[restore without the prior command](../crates/desktop/src/terminal/view/mod.rs#L2353),
[Desktop runtime restore](../crates/desktop/src/root/server.rs#L392-L415),
[same-boot client restore](../crates/session/src/server/client.rs#L771) and
[boot checks](../crates/session/src/server/client.rs#L846).
