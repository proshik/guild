---
id: GLD-107
title: Qualify and fix local server release performance and terminal capacity
kind: fix
status: backlog
priority: 3
component: server
depends_on: [GLD-014]
touches:
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/terminal/**
  - crates/server/src/terminals.rs
  - crates/server/src/jobs.rs
  - crates/server/src/viewing.rs
  - crates/server/src/peer.rs
  - crates/session/src/server/**
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
needs_person: true
---

## Goal

A release build remains responsive during runs, output floods and a cold
reattach to many panes without unbounded buffering or hidden capacity loss.

## Acceptance

- [ ] WHEN matched release builds run paired, interleaved trials THEN report
      output drain for `cat` and a fixed build, cold attach with many panes,
      time to first acknowledged input in the focused pane, and foreground
      dispatch-to-render latency at idle and while a neighbor floods. Pass
      the agreed budgets; record medians, tails, sample counts and exclusions
      so a faster workload or an occluded window cannot masquerade as parity.
- [ ] WHEN a subscriber stalls THEN the healthy window and PTYs keep making
      progress; per-peer queued bytes/items and process memory stay within
      the declared bounds. On reattach or a dropped render base, the client
      receives a full resync. Only redundant render projections may be
      replaced; controls, replies and effects are never coalesced or replayed.
- [ ] WHEN exercising 31, 32 and 33 terminals in both modes, and churning
      tabs over a long run, THEN measure admission, visible refusal, memory
      and capacity recovered after verified close or Release. Include retained
      exited non-job PTYs, outstanding cleanup and the separate job-stream
      limit. At saturation preserve existing work; never evict or pretend a
      new terminal started. A real-work capacity regression against Standalone
      blocks [GLD-108](GLD-108-local-server-parity-qualification.md).

## Design

Proposed budgets, to agree before measuring: at least 20 paired trials per
workload with a fixed pane count, grid, output and build input. At 24 panes,
measure cold attach to a usable focused pane. For both drain workloads,
Server median elapsed time must be at most 110% of Standalone; for cold attach
and first acknowledged input, Server p95 at most 125% of Standalone. For
steady foreground input, including a flooding neighbor, Server p95 must be
within 16 ms of Standalone with zero lost or duplicate input. Run a stalled
subscriber for at least 60 seconds; require the documented queue caps and
an RSS plateau (proposed: at most 16 MiB growth between the two final 15 s
windows, after warm-up). Fix the measured bottleneck, not the format by
assumption; do not remove capacity guards blindly.

## Plan

- [ ] Pin overload and saturation cases with tests; agree budgets and take
      paired baselines before changing the writer or admission policy.
- [ ] Close measured gaps; rerun paired trials with visible, isolated release
      windows, real PTYs and a genuinely stalled client.
- [ ] Record lasting rules in decisions, or state that none arose.

## Checks

Capture the revision, machine, workload, geometry, raw timing per trial,
queue high-water marks, RSS and exit/marker counts. Exercise last-view close,
job Release and cleanup not yet verified separately. Run `just check`.
Any visible design change needs Penpot approval before coding and an
Unreleased line if user-visible behavior changes.

## Limits / non-goals

No transport rewrite by default, silent admission loss or control coalescing.
The earlier result is historical, not a fresh measurement.

## Context

[GLD-011 historical FAIL](GLD-011-session-server-terminals.md#L604-L606):
cat/build took 124.7/146.3 ms in Standalone vs 191.0/216.0 ms in Server.
[Desktop stream handling](../crates/desktop/src/root/server.rs#L2451),
[ordinary terminal cap](../crates/server/src/terminals.rs#L37),
[admission counting](../crates/server/src/terminals.rs#L333-L348) and
[separate job cap](../crates/server/src/jobs.rs#L25): 32 ordinary terminal
slots (including retained exited entries and unverified cleanup), separate
from 32 job streams. See the [Herdr/agterm comparison](GLD-010-session-server-design.md#checked-prior-art).
