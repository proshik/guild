---
id: GLD-109
title: Make Server the local default after qualified parity and approval
kind: feature
status: backlog
priority: 3
component: desktop
depends_on: [GLD-108]
touches:
  - crates/session/src/server/local.rs
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/settings.rs
  - crates/desktop/src/view/settings/**
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
needs_person: true
---

## Goal

Make Server the normal local owner without taking away a person's explicit
choice or working rollback. Start only after a PASS in GLD-108 and separate,
explicit approval to change the default.

## Acceptance

- [ ] WHEN an approved build starts with a fresh profile or upgrades an
      existing profile with no mode setting THEN the new default applies
      only on launch, with the upgrade preserving prior projects, layout
      and saved conversations. Verify these two cases separately.
- [ ] WHEN an upgrade has an explicitly saved Standalone or Server mode THEN
      keep that choice. WHEN the selection is unreadable or unknown THEN
      show the problem and start neither owner on a guess.
- [ ] WHEN switching modes would interrupt live work THEN name it and require
      confirmation. Cancel preserves the mode and owner. There is no live
      handoff, implicit Stop, or automatic fallback after start/attach failure.
- [ ] WHEN no server answers THEN explicit rollback to Standalone is still
      available without a handshake; launch only after exclusivity is proved.
      Return to Server explicitly too, with state still readable and no
      surviving runtime duplicated or ended implicitly.

## Design

Proposal: change the meaning of a missing mode only; keep explicit
selections, on-disk format, guarded restart and existing recovery intact.
Agree any visible upgrade or recovery changes separately.

## Plan

- [ ] Confirm qualification and approval; add failing startup/upgrade tests
      for absent, explicit and damaged selections and failed attach.
- [ ] Change the default; repeat real upgrades and rollback in both directions
      against isolated release bundles, including rollback with no server.
- [ ] Record the approved lasting rule in decisions, or state that none arose.

## Checks

Run `just check`. Use isolated fresh and migrated state, a live/disconnected
server, and a second state directory on the same test installation. Get
Penpot approval before visual changes and add the Unreleased line.

## Limits / non-goals

Do not remove Standalone, the mode setting or the explicit rollback path.
No release, install or permission to retire the embedded backend is implied.

## Context

[GLD-108 qualification](GLD-108-local-server-parity-qualification.md),
[mode selection](../crates/session/src/server/local.rs) and
[GLD-010 rollout](GLD-010-session-server-design.md#desktop-rollout-agreed).
