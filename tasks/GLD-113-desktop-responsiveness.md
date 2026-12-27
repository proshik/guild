---
id: GLD-113
title: Keep the desktop responsive across many repositories and retained seats
kind: fix
status: backlog
priority: 1
component: desktop
depends_on: []
touches:
  - crates/desktop/src/**
  - crates/desktop/tests/all/watch.rs
  - crates/session/src/**
  - docs/decisions.md
  - docs/traps.md
  - AGENTS.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-27"
---

## Goal

Remove periodic work proportional to the entire desk from the input path. Aim for 8.33 ms per frame at 120 Hz; measure input, model updates and frames separately. The reported 250–340 ms stalls at three-second intervals and allocator fork waits were on 0b7c7e3. At d471bf2 `git/read_budget.rs` already limits ordinary reads to four; neither 45 simultaneous forks nor the video latency is assumed reproduced.

## Acceptance

- [ ] WHEN the settled desk is quiet through old cadence and activation cycles THEN no Git process is launched by observation; a change, command or write in one repository starts none in another. Edits need no branch source enumeration. Visible work takes priority without starving old requests.
- [ ] WHEN linked checkouts are added, moved, locked, unlocked or removed externally, refs, config, HEAD, index or files change, or observation is interrupted THEN the affected snapshots catch up. Linked statuses stay local. An unchanged worktree list is not proof of unchanged counts or destinations.
- [ ] WHEN writes complete, fail or race a captured read, or a root disappears THEN CLI settlement, forge, auto fast-forward, hunk barriers and checkout turns still use authoritative results. A removed subscriber cannot publish into a replacement. Repeated notifications coalesce without cancelling progress indefinitely.
- [ ] WHEN hundreds of roots are retained THEN Git scheduling uses at most four execution threads, one runnable token per lane and one shared read plus one follow-up per common directory. Watch registrations share one batch owner and a bounded number of native streams, not a pair of threads per project. Background reconciliation advances a limited slice, not a simultaneous sweep.
- [ ] WHEN switching tabs, sessions, projects or restored workspaces THEN the window neither probes transcripts or Git on disk nor reads/encodes every project's file. The last front per area and per workspace, hidden records and seen state survive a flush and reload. Closing, unmounted and unread seats, interrupted moves, error reporting and quit retain their guards.
- [ ] WHEN retained terminals are hidden THEN display work follows visibility, without changing runtime identity, generation, output or input ownership. Large column and switch fixtures exercise inactive seats; actual display tails are reported only if measured.

## Design

Engineering choices under delegated authority, reversible without changing saved formats:

1. Keep the `root/git/shared.rs` canonical common-directory coordinator and its write epochs. Replace permanent per-project threads by serial mailboxes on a fixed fair executor. Keep Git's own command semantics and existing descriptor permits, suppress optional status index writes. Use ordinary non-revoking dirty follow-ups for watcher noise; completion/explicit freshness supersedes old results. Keep the last good shared answer across refusal. Avoid cloning a full list per root and repeating unrelated enrichment. A longer poll or just a semaphore still creates work on quiet data.
2. Keep notify 8's native backend and batched registration rather than integrating another file watcher. Canonicalize on the watch owner. Route worktree-private and shared metadata separately, coalesce events and reconcile metadata off-thread in rotation, including the interval before arming. Ordinary unchanged reconciliation is not a Git request. Reuse activation as a priority hint, not a broadcast. Keep group roots out of Git status. No new runtime or dependency.
3. Separate navigation from structural persistence. Retain the single ordered Store writer, pending read-your-writes, per-path coalescing, failures and flush. Submit owned state for off-thread encoding and preserve the unread-seat merge, prepared move and removal fences. Index records and tabs once instead of scanning every session for every root. Do not put an independent writer beside Store: it would race panel edits, restores and quit. Use prepared snapshots on restore where possible. Read transcripts off-thread, accepting results only for the same live session and offset.
4. Index column membership, avoid updating every retained view on every frame, preserve spacer geometry, keyboard and drag order. No visual changes. Git and persistence remain Desktop concerns in Standalone and local Server (decision 61); no changes to GLD-010–014 or GLD-103–112, transport, default mode, workspace creation limit or release policy.

## Plan

Each code step starts with a failing behavior check, ends with targeted green checks and a local commit. Use the assigned worktree throughout.

- [x] In `root/git/shared_tests.rs` and `tests/all/watch.rs` reproduce idle and unrelated launches, metadata gaps and burst pressure. Change `root/git.rs`, `root/git/shared.rs`, `watch.rs`, `root/watch.rs`, activation and CLI callers. Exercise real linked Git, slow/current vs revoked replies, closure, failed writes and worker replacement. Compare actual launches and retained resources.
- [x] Pin switch and flush behavior, unread records, writer ordering and terminal probe freshness. Change `session/{store,persist,desk,project_state}.rs`, Desktop `lib.rs`, `root/{tabs,workspaces,projects,sessions}.rs` and affected callers. Exercise restore, moves, quit and server bindings. Measure many repeated switches including non-front workspaces.
- [ ] Measure and constrain retained work in `column.rs`, `root/column.rs`, `root/terminal_visibility.rs` and affected rendering. Exercise the production Root and visibility regressions. Run isolated optimized probes, independent code review, verify findings before changes and repeat affected checks.
- [ ] Record enduring rules in `AGENTS.md`, `docs/decisions.md`, `docs/traps.md`, add the Fixed line, record evidence and run isolated `just check` and `git diff --check`.

### Spec review decisions

Keep the pool: a descriptor permit does not bound retained threads. Adaptive visibility is an independent opt-in path, not evidence of a default-mode stall. Check saturated readers and fair admission, batched rearming/rescan and late registration, and separate CLI freshness from list equality (including failure or closure). Distinguish cold restore from warm navigation; never defer a partial strip over a complete one. A pending typed value must participate in read-back and flush before the writer starts encoding it. Verify the final flush beyond GPUI's 200 ms quit budget. Check physical files, not just pending snapshots. The five-workspace creation limit stays; use legacy loaded state for hundreds.

## Checks

Use a private target and GUILD_STATE_DIR, GUILD_NO_GLOBAL_HOOKS=1, no GUILD_USER_STATUSLINE or connection to an existing window. Disposable Git repositories and synthetic records only. Ordinary tests enforce counts, isolation and ordering, not machine-dependent frame times. Compare release distributions (median, tails and max), process counts, bounded queues and thread ownership before/after. Hidden native windows must not take focus; an occluded window or GPUI test frame cannot qualify physical input-to-display timing.

## Limits / non-goals

No provider calls, publication, installation, deployment, integration, user configuration, live user state or window control. This is not the server capacity qualification in GLD-107.

## Context

Baseline d471bf2: `root/git.rs:1247,1295,1745`, `root/render.rs:1022`, `root/command.rs:1374,1388`, `watch.rs:246`, `lib.rs:1712`, `root/tabs.rs:732`, `root/workspaces.rs:197`, `root/sessions.rs:58`, `session/src/persist.rs:398`. See GLD-060 for unread seats and GLD-063 for post-write snapshot authority.
