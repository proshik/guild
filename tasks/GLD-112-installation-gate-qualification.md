---
id: GLD-112
title: Qualify the installation gate across local user accounts
kind: fix
status: backlog
priority: 3
component: server
depends_on: [GLD-013]
touches:
  - crates/session/src/server/**
  - crates/session/src/update/**
  - crates/server/**
  - crates/desktop/src/update/**
  - crates/desktop/src/root/update*
  - scripts/swap-guild.sh
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
needs_person: true
---

## Goal

Qualify the installation-wide launch/swap gate in [decision 61](../docs/decisions.md)
when multiple local users can run the same bundle or its parent is not writable.

## Acceptance

- [ ] WHEN two permitted local accounts race a server start and a swap or
      rollback of one installation THEN the approved gate either coordinates
      all relevant owners under the same installation identity or visibly
      defers the swap if any owner cannot be qualified. A live or unknown
      owner never becomes safe merely because another account cannot see it.
- [ ] WHEN a delayed start crosses the gate or the installation parent is not
      writable THEN qualify the current bundle and gate before launching, or
      refuse boundedly. An unverified gate cannot be bypassed by using a
      second per-user gate, loosening permissions or stopping a process.
- [ ] WHEN verifying with the approved accounts and permission layout THEN
      record the outcome for both directions of the race, the non-writable
      parent and the ordinary update after verified quiescence. Check that
      the permission boundary survives the chosen approach.

## Design

Open decision under 61: qualify safe coordination across all users of the
installation, or agree explicit fail-closed deferral for an unconfirmable
owner. Compare the two against the real account and permission boundaries
before any fix; this card does not amend the contract or approve expanding
access.

## Plan

- [ ] Reproduce the known gate behavior and write the race and refusal tests
      first. Agree the decision and permission scope before changing code.
- [ ] Implement only the agreed path; verify with authorized test accounts
      and a disposable shared installation and state directories.
- [ ] Record approved lasting rules in decisions, or state that none arose.

## Checks

Run `just check`; record the actual gate mode/owner and live start/swap
outcomes for two accounts. Check a non-writable parent with a real filesystem,
not mocks alone. Get Penpot approval before visual changes; add an Unreleased
line for user-visible changes.

## Limits / non-goals

No permission changes to user accounts or installed bundles without explicit
approval, no implicit Stop, no weakening of the private per-state endpoint,
and no broader installation or release work.

## Context

[GLD-011 finding](GLD-011-session-server-terminals.md#L680) and
[still-open verification](GLD-011-session-server-terminals.md#L726): the
observed gate was `0600` and caller-owned; a second account and non-writable
parent were not tested. See [GLD-010](GLD-010-session-server-design.md#ownership-packaging-and-mode-transitions).
