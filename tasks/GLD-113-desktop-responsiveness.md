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
  - crates/desktop/tests/all/forge.rs
  - crates/session/tests/all/store.rs
  - crates/session/tests/all/workspace.rs
  - crates/session/tests/all/project_state.rs
  - CHANGELOG.md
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

- [x] WHEN the settled desk is quiet through old cadence and activation cycles THEN no Git process is launched by observation; a change, command or write in one repository starts none in another. Edits need no branch source enumeration. Visible work takes priority without starving old requests.
- [x] WHEN linked checkouts are added, moved, locked, unlocked or removed externally, refs, config, HEAD, index or files change, or observation is interrupted THEN the affected snapshots catch up. Linked statuses stay local. An unchanged worktree list is not proof of unchanged counts or destinations.
- [x] WHEN writes complete, fail or race a captured read, or a root disappears THEN CLI settlement, forge, auto fast-forward, hunk barriers and checkout turns still use authoritative results. A removed subscriber cannot publish into a replacement. Repeated notifications coalesce without cancelling progress indefinitely.
- [x] WHEN hundreds of roots are retained THEN Git scheduling uses at most four execution threads, one runnable token per lane and one shared read plus one follow-up per common directory. Watch registrations share one batch owner and a bounded number of native streams, not a pair of threads per project. Background reconciliation advances a limited slice, not a simultaneous sweep.
- [x] WHEN switching tabs, sessions, projects or restored workspaces THEN the window neither probes transcripts or Git on disk nor reads/encodes every project's file. The last front per area and per workspace, hidden records and seen state survive a flush and reload. Closing, unmounted and unread seats, interrupted moves, error reporting and quit retain their guards.
- [x] WHEN retained terminals are hidden THEN display work follows visibility, without changing runtime identity, generation, output or input ownership. Large column and switch fixtures exercise inactive seats; actual display tails are reported only if measured.
- [x] WHEN an ordinary inactive, single-checkout repository with a committed `main` and no remotes opens THEN at most seven Git reads cover identity, private status, shared rows and opening auto-update before any registration repair. A later selection must not trigger deferred enumeration. A source request must still see new refs.
- [x] WHEN drawing or scrolling the column THEN classify each tab at most once per draw, build no folded tab lists and keep hover-only redraws out of the docks. Preserve action widths, labels, keyboard behavior and tooltip ownership.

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
- [x] Measure and constrain retained work in `column.rs`, `root/column.rs`, `root/terminal_visibility.rs` and affected rendering. Exercise the production Root and visibility regressions. Run isolated optimized probes, independent code review, verify findings before changes and repeat affected checks.
- [x] Record enduring rules in `AGENTS.md`, `docs/decisions.md`, `docs/traps.md`, add the Fixed line, record evidence and run isolated `just check` and `git diff --check`.
- [x] Acceptance extension: trace the cold process arguments, enforce the budget and remove repeated gesture work. Repeat the same optimized probes, complete the last independent whole-branch review, verify corrections and record the rules and isolated checks.

### Spec review decisions

Keep the pool: a descriptor permit does not bound retained threads. Adaptive visibility is an independent opt-in path, not evidence of a default-mode stall. Check saturated readers and fair admission, batched rearming/rescan and late registration, and separate CLI freshness from list equality (including failure or closure). Distinguish cold restore from warm navigation; never defer a partial strip over a complete one. A pending typed value must participate in read-back and flush before the writer starts encoding it. Verify the final flush beyond GPUI's 200 ms quit budget. Check physical files, not just pending snapshots. The five-workspace creation limit stays; use legacy loaded state for hundreds.

## Checks

Use a private target and GUILD_STATE_DIR, GUILD_NO_GLOBAL_HOOKS=1, no GUILD_USER_STATUSLINE or connection to an existing window. Disposable Git repositories and synthetic records only. Ordinary tests enforce counts, isolation and ordering, not machine-dependent frame times. Compare release distributions (median, tails and max), process counts, bounded queues and thread ownership before/after. Hidden native windows must not take focus; an occluded window or GPUI test frame cannot qualify physical input-to-display timing.

### Engineering rulings and reproduction (2026-12-28)

- Keep the existing notify backend and Store rather than a new runtime, polling service or database. The desktop owns these resources in either mode. Checkout identity remains separate from a project ID. There is one event owner, a 4,096-event channel, a one-batch channel per subscription and a 2,048-path spill to rescan. Rotate over four local stamps per turn. Advance one of at most four shared directory cursors by at most 128 entries per turn, without sorting a wide ref directory. A large scan can take more than one reconciliation period. Git workers consume one runnable token per lane, with at most three priority choices in a row. Four is the observation executor limit, not a claim about every subprocess in Desktop.
- The first version of the placement fast path still entered the old all-project synchronous save on an empty checkpoint and an agent update. A test holding the real writer found `.guild` created before release. Submit checkout record patches and a shared recovery set to that same writer instead. The window's checkpoint does not call the synchronous `save_checkouts`. A placement that supersedes an agent update must still carry its fallback. A second test unplugged the unchanged project, changed another one, switched and reloaded. The follow-up navigation-only case showed that availability can change between two placements. Recheck on the writer for each global snapshot actually encoded after coalescing, not on submission or pending read-back. Resolve unread ownership on open/restore, not while observing changes in unrelated agents.
- Keep explicit fresh group validation separate from background group labels. Use the first startup read for both menu and dormant strips, invalidate on edits behind the current workspace and transfers. Do not invent an asynchronously empty strip. First visits still adopt actual GPUI bodies; warm selection uses already adopted views. A transcript probe is single-flight, takes up to 16 requests plus any remaining panes in the last tab and checks the live view, offset and server identity at publication. A late answer and a truncated synthetic transcript are exercised with a local PTY.
- One target directory inside this worktree. Set `GUILD_STATE_DIR` and `ZDOTDIR` to fresh private directories, `GUILD_NO_GLOBAL_HOOKS=1`, `CARGO_TARGET_DIR=$PWD/target`, unset `GUILD_USER_STATUSLINE`, `GUILD_SESSION` and `GUILD_SOCKET`. For synthetic Git measurements use `GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null`. No account, provider or installed window is needed.
- Build `cargo build --release --locked -p guild-desktop --features native-preview --example runtime-remediation-worktrees`. In a new private directory create an empty `.owned-runtime-worktrees` and `root-0` through `root-99`, each `git init -qb main` and `git -c user.name=Fixture -c user.email=fixture@example.invalid commit --allow-empty -qm initial`. Run the example with `GUILD_WORKTREES_FIXTURE` set to that absolute directory and `GUILD_WORKTREES_ROOTS=100`. Repeat with `GUILD_WORKTREES_WATCH=1` for physical registrations and 400 project selections on this branch. Count children with a fresh local `GIT_TRACE2_EVENT` file, pair start/exit by sid, sample only the example PID (`ps -M`, `ps -o rss=`). The hidden trial drives Git, not the whole interactive integration loop. Setup and cleanup are outside 20 measured intervals.
- Run `cargo test --release --locked -p guild-desktop --lib retained_navigation_distribution -- --ignored --nocapture` (copy the same fixture to the baseline for comparison). It uses 200 held roots, 200 loaded workspaces, 800 synthetic session bodies, 400 warm session selections and a physical flush/reload. The baseline intentionally fails the unrelated-file invariant after printing times. For the GPUI test window use `BENCH_REPOS=70 BENCH_WT=3 BENCH_TABS=2 cargo test --release --locked -p guild-desktop --lib column_frame_cost_at_scale -- --ignored --nocapture` and repeat with `BENCH_EXPANDED=1`. This is 350 rows, 210 open roots and two pages of 420 synthetic tabs. A simulated event may run more than one draw. Do not interpret a hidden or simulated frame as input-to-display latency.

### Independent code review and correction evidence

The first independent whole-branch code review found six issues. Each failed on the reviewed code and passed after correction:

- A moved strip was initially right but closing its tab in an already visited destination did not stick. `cli_group_move_keeps_an_unvisited_source_strip_in_the_active_destination` now closes and reloads. Carry unread destination history from successful background preparation before granting write ownership.
- `navigation_alone_keeps_a_disconnected_checkout` lost the absent root on reload. Checking availability only after structural edits was insufficient; the extra cost is a directory check per saved root per emitted placement on the writer.
- `manual_server_watch_projects_bindings_and_activity_without_acknowledging` saw the old conversation on disk behind a 350 ms writer. Keep the asynchronous pre-drain, then drain synchronously after final binding capture only at irrevocable shutdown. This can extend quit on a slow filesystem, not normal navigation.
- `blocked_commits_leave_room_for_an_unrelated_status` blocked a fifth checkout behind four real commit hooks. Reserve one of four executors for read batches and recheck after dequeue. A fourth concurrent write waits; writes are never timed out or reordered to free a slot.
- `an_unopened_linked_checkout_reports_staged_and_unstaged_counts` timed out with an old count. Keep a shared-owner subscription per shown, unopened checkout and recalculate that row without a status lane or new list. This adds subscription memory and one initial registration repair per such checkout.
- `cold_explorer_follows_the_active_file_after_installation` found no selection, then exposed synchronous directory loading during follow. Re-evaluate on installation and prepare missing paths off-thread, retaining current selection and tree ownership guards.

The focused runs passed (135 session tests, one ignored; 21 desktop tests; then 37 desktop and seven integration checks for Explorer, watch and shared reads). Registration before the first Git read now repairs only the file tree; a read already started still gets a rotating repair. The earlier full run caught a stationary edge-drag failure with narrower overscan. Keep full overscan while dragging. The isolated two-direction gesture passed after correction.

### Optimized measurements through 07e7265 (Darwin arm64, 2026-12-28)

**Real Git, hidden native window.** The untraced d471bf2 run launched 2,000 lists over 60.814 s (20 old intervals). Trace2 changes timings; compare the following two traced trials. Both used the same 100 synthetic repositories and had zero unfinished Git processes. The new trial additionally drained real watch batches and selected 400 projects. The default driver without these explicit selections also returned zero additional lists. These are not measurements of 0b7c7e3 or a provider session.

| Quantity | d471bf2 | GLD-113 with watch delivery |
| --- | ---: | ---: |
| Setup seconds, including settle | 7.695 | 7.526 |
| Setup lists / status calls | 101 / 100 | 105 / 104 |
| Additional lists in 60.8 s | 1,507 | 0 |
| All Trace2 starts / exits, including setup | 3,709 / 3,709 | 2,158 / 2,158 |
| Concurrent Git peak in trace | 4 | 4 |
| Sampled peak threads, excluding ps header | 312 | 17 |
| Sampled peak RSS, KiB | 130,976 | 120,112 |
| Measured own CPU user / system, s | 1.984 / 1.359 | 1.280 / 0.683 |
| Measured child CPU user / system, s | 5.846 / 7.177 | 0 / 0 |

On this branch the last Git start was 5.183 s after the first. Whole-run command counts: 508 each of symbolic-ref and for-each-ref, 413 rev-parse, 208 remote, 105 worktree and 104 each of status, show, merge-base and diff. All 100 statuses, groups and watch registrations were ready before measurement; close left zero roots, groups and watchers. The first implementation did 200 statuses at setup; check whether the lane had actually begun before repairing an arm gap. Sampled peaks (about twice per second) are lower bounds. Four Git executors do not cap independent auto-update operations, explicit commands or other applications. The five-minute auto fast-forward policy and forge requests are separate from observation and were not exercised over their full periods.

**Warm handlers, microseconds, 400 selections each.** The synthetic session test includes workspace changes, not actual terminal execution. It checks the active session, counts and physical file sentinel after flush. The project test uses the native hidden window, not a rendered frame.

| Case | p50 | p95 | p99 | max |
| --- | ---: | ---: | ---: | ---: |
| Session and workspace, d471bf2 | 37,458 | 43,844 | 56,784 | 78,516 |
| Session and workspace, GLD-113 | 99 | 163 | 211 | 706 |
| Project, GLD-113 | 8 | 52 | 85 | 317 |

**GPUI test window, ms, median / p90 / max.** Forty samples per operation, sixty scrolls. The 8.33 ms goal is not met for all simulated gestures. The initial expanded-to-folded swipe reached 112.80 ms before the last change: reuse measured ungrouped row geometry only when the tab lists' pitch and gap change it by whole device pixels. A test checks positions and heights of every item, including off-screen cards with varying tab counts, against full layout. Mismatched shapes, grouping, renames or fractional deltas can still require a full layout.

| Operation | d471bf2 folded | GLD-113 folded | GLD-113 expanded |
| --- | --- | --- | --- |
| Root notification | 11.35 / 11.88 / 12.79 | 6.12 / 6.17 / 6.18 | 7.01 / 7.08 / 7.15 |
| Scroll | 22.43 / 25.71 / 27.00 | 12.25 / 14.91 / 15.67 | 14.06 / 14.36 / 15.08 |
| Column notification | 11.52 / 13.26 / 15.48 | 6.10 / 6.16 / 6.41 | 7.05 / 7.17 / 7.30 |
| Build only | 3.23 / 3.49 / 4.74 | 0.99 / 1.02 / 1.08 | 2.31 / 2.34 / 2.37 |
| Swipe forward | 17.21 / 19.88 / 110.97 | 11.58 / 11.74 / 23.30 | 10.93 / 11.14 / 21.97 |
| Swipe back | 16.63 / 17.38 / 33.10 | 11.91 / 12.59 / 24.57 | 11.26 / 11.79 / 23.61 |

### Cold-start acceptance extension (2026-12-28)

The repeated watched run at 07e7265 reproduced 2,158 processes. The argument groups show three independent default-branch resolutions per repository, a second checkout lookup and full source enumeration for inactive roots. Ruling: retain immediate checkout identity, status, worktree membership, times, counts and push destinations; make source choices demand-driven. Share negative evidence for the opening auto-update only, never use it to authorize a write. Recheck actual plans and preflights. Budget at most seven reads per ordinary inactive single-checkout `main` repository with a commit and no remote, before arm-gap repairs. Count the full lifetime, including selection and settlement. Exercise the same retained gestures with draw counters, then perform the final independent code review, isolated checks and measurements on the updated branch.

**Git contract.** The six-repository regression, including three restored keys, failed at 21 reads. The seven necessary processes in this design are combined common directory and checkout discovery, porcelain status with branch headers (no ahead/behind walk), worktree list, origin HEAD, one ref query for default candidates and checked-out branches with timestamps, diff with merge base, and remotes. A repository on a topic with no default initially cost nine: only on the first successful shared publication, for the very same representative, accept either no default or an ordinary default with no upstream. The next due run reads again; the label and plan use the same fresh default. No cached permission to write. An absent index answer initially lost the terminal's branch, and two explicit source reads on opposite sides of a write were initially collapsed into one. Both regressions now check real Git. The seven operation markers were seven processes even with just the last marker present; one query checks the whole set and refuses ambiguous paths.

Additional reads are intentional for a source picker, held update, actual fetch, write preflight, ambiguous discovery, missing or detached timestamps, remote destinations, linked rows, and event repairs. The branch popup reads current sources, not the cold snapshot. Per-remote mappings are still read on that explicit path. A timed-out or failed shared read is not negative evidence. A local edit need not refresh the default branch.

**Gesture diagnosis.** An instrumented release run of the unchanged benchmark before the hover change counted 32 of 60 folded and 37 of 60 expanded scroll events with two column draws. All 32 folded repeats coincided with a worktree hover change; expanded rows also have tab hover. In each 40-move horizontal direction, one move was below the threshold, 37 drew once (two pages) and two drew twice at hover changes. Removing the second draw blindly would leave the wrong actions and text width under a stationary pointer. A separate GPUI regression found 24 list builds for one folded wheel input, then repeated classification on expanded rows. Share strip positions, sessions and tab membership for a draw, index unfolded paths per page, name only visible expanded tabs, and build actions only for the hovered row or departing tooltip owner. The hover test originally rebuilt the open bottom dock; it now checks that only the column rebuilds, then copies, pins and unpins. Temporary event logging was removed before final timings. Neither the benchmark nor GPUI changed in this extension.

### Final independent review and verification (2026-12-28)

The second and last independent code review covered the whole diff from d471bf2, including the uncommitted extension. All six reports reproduced. No third review. The following corrections were checked against the failing cases:

- A move prepared on a clone after remount lost the source history in the live desk. The physical record list was empty after the next checkpoint. Carry recovered source records as well as older destination records into the live desk, preserving edits and removals. Flush and reload the destination.
- An unrelated ref change during a confirmation replaced the picker snapshot with identity only. Keep the exact request shown in the sheet for the worker's fresh checks. A click held behind auto-update still asks for fresh sources when released. The isolated GPUI click test observes a successful merge in the console.
- Renaming an unopened linked directory outside Git changed no common metadata. Track physical checkout changes separately from common-dir rearming. Keep the subscription while a previously shown path is prunable but still listed. Move it away and back and verify both publications. Treating every rearm as a move produced two lists instead of one in the recovery test; the narrower signal passed.
- A single transient refusal after a write could strand Forge. After exhausting siblings, allow one delayed read retry (250 ms) for a forced epoch, never replay a write. A real refusal followed by recovery and no new event now publishes the switched branch. Repeated failure is still a refusal: do not lift Forge's fence on stale data; a later invalidation or explicit refresh is needed.
- `reftable/tables.list` was absent from event routing and fallback stamps. Check common and private manifests, including linked worktrees. With Apple Git 2.50.1, a separate hidden release trial on one real reftable repository moved `main` to its parent via an external `update-ref` with no index or file edit. Trace2 for Desktop alone recorded two status and two list walks in 60.813 s, not zero (native delivery and reconciliation can overlap).
- The batched operation guard rejected a checkout with a newline in its path. For excess lines, ask for the individual paths as bytes; validate all seven and refuse unreadable answers. A clean checkout and an active rebase marker both passed. The normal case still takes one process.

**Watched release comparison.** Same example, fixture, registration mode and 400 selections. Normalize Trace2 `start.argv` by dropping the executable, `-C <root>` and `-c core.quotePath=false`; retain the root for per-checkout totals. Pair with `exit` by `sid`. The post-correction run reproduced the pre-correction total of 730. No artificial delay, timer or read-on-select. Both trials had 100 ready roots/groups/watchers, zero unfinished children and zero retained roots/groups/watchers after close.

| Quantity | 07e7265 repeat | Final |
| --- | ---: | ---: |
| Whole-process starts / exits | 2,158 / 2,158 | 730 / 730 |
| Reads per root (96 ordinary, 3 repaired, 1 repaired with rediscovery) | 21 / 35 / 37 | 7 / 14 / 16 |
| symbolic-ref / for-each-ref / rev-parse / remote | 508 / 508 / 413 / 208 | 104 / 104 / 105 / 104 |
| worktree / status / diff | 105 / 104 / 104 | 105 / 104 / 104 |
| show / merge-base | 104 / 104 | 0 / 0 |
| Full source enumeration | 104 | 0 |
| First to last Git start, s | 5.182 | 2.782 |
| Setup including settlement, s | 7.333 | 5.773 |
| Child CPU at measurement start (user + system), s | 10.883 | 3.980 |
| Quiet seconds / additional processes | 60.811 / 0 | 60.801 / 0 |
| Quiet own CPU user / system, s | 1.206 / 0.656 | 1.091 / 0.531 |
| Quiet child CPU user / system, s | 0 / 0 | 0 / 0 |
| Concurrent Git peak / sampled threads / sampled RSS KiB | 4 / 17 / 121,296 | 4 / 15 / 117,296 |

The reduction is in work, not individual Git speed. Trace2 start-to-exit p50 / p95 / p99 / max in ms was 0.470 / 1.742 / 3.443 / 9.057 before, 0.588 / 2.793 / 4.420 / 9.034 after. Trace2 does not measure pre-spawn waits. The final 105 rev-parse calls were 100 combined discoveries, four top-level reads and one common-directory read. All 104 symbolic-ref calls resolved origin HEAD; all 104 ref queries were limited to main and master here. The 400 native project handlers took 15 / 47 / 73 / 260 microseconds (p50 / p95 / p99 / max), versus 16 / 67 / 132 / 365 on the repeat. The final 400 warm session/workspace handlers took 105 / 187 / 271 / 961 microseconds. These exclude physical display and say nothing about live PTY capacity.

**Final GPUI test window, ms, median / p90 / max.** Same 70-repository workload as above. Compare the whole event separately from constructing Guild elements; the remainder includes layout, paint, dispatch and any hover pass, not an isolated measurement of GPUI itself.

| Operation | Folded | Expanded |
| --- | --- | --- |
| Root notification | 6.21 / 6.34 / 6.52 | 5.50 / 5.56 / 5.60 |
| Scroll | 12.01 / 14.81 / 15.01 | 10.99 / 11.41 / 11.87 |
| Column notification | 6.10 / 6.37 / 6.72 | 5.55 / 5.89 / 6.02 |
| Build only | 0.94 / 0.97 / 0.99 | 0.92 / 0.97 / 1.00 |
| Swipe forward | 11.65 / 12.26 / 23.96 | 9.35 / 9.50 / 18.67 |
| Swipe back | 11.74 / 12.03 / 23.83 | 9.51 / 9.85 / 19.08 |

**FAIL against 8.33 ms for full simulated gestures.** Expanded construction and gestures improved. Folded swipe medians barely changed. Hover still changes geometry and a swipe still draws two pages. Physical input-to-display timing remains unverified.

### Verification and remaining costs

- PASS: isolated `just check` (format, Clippy with warnings denied, boundaries, workspace tests, four test threads), `git diff --check` and the optimized trials above. After the last corrections the isolated suites included Desktop 1,175 unit and 1,566 integration, server control 53, session integration 681 and terminal 116 passing. Ignored cases are not counted. Two earlier full runs failed in unchanged `crates/server/tests/control.rs`: `grace_shutdown_confirms_cleanup_after_the_shell_exits_first` read no PIDs and `managed_pi_publishes_only_the_binding_accepted_from_its_pty_process` read empty JSON. Both wait for existence before reading a file being written. They passed on rerun without server changes. The earlier forge timing test also passed on isolation and in the full run. Existing linker unwind-size and `block` future-compatibility warnings remain.
- PASS: 3,000 interleaved observation requests accumulated two pending kinds behind one busy lane. A full subscriber channel retained one repair even when a file and its parent crossed the 2,048-path budget. A 1,024-ref directory required multiple turns and a change near its end was detected. Native registration, missing and returning folders, private index, lock/unlock and common ref/config changes used temporary directories. Overflow was injected at the batch boundary, not by forcing an OS-wide event drop.
- The first checkpoint and agent updates still group and compare records in memory. Placement clones workspace/project metadata; the writer still checks roots, reads changed checkout bases and encodes snapshots. Cold startup, previously unread seats, explicit commands, move buffers and restoring live bodies have costs distinct from warm switching. Existing file reload, expanded-directory refresh, removal and auto-update safety checks can still do synchronous filesystem work outside paint. Native subscription setup and worktree enrichment grow with the paths involved. A very large scan can take many turns; a 30 s observation deadline can leave secondary information unavailable. An arbitrary silent ordinary-file change without an event or loss signal cannot be detected from Git metadata alone. A slow filesystem can delay the final drain.
- UNVERIFIED: physical input-to-display latency, sustained 120 Hz, reproduction of the original installed-build allocator stall, live provider workload and hundreds of running PTYs. The tests used synthetic retained bodies, local PTY fixtures, a parked server and isolated local server tests. No claim of GLD-107 capacity qualification. The long-running native trial covers the production Git path and a controlled watch loop, not every service in a visible application.

## Limits / non-goals

No provider calls, publication, installation, deployment, integration, user configuration, live user state or window control. This is not the server capacity qualification in GLD-107.

## Context

Baseline d471bf2: `root/git.rs:1247,1295,1745`, `root/render.rs:1022`, `root/command.rs:1374,1388`, `watch.rs:246`, `lib.rs:1712`, `root/tabs.rs:732`, `root/workspaces.rs:197`, `root/sessions.rs:58`, `session/src/persist.rs:398`. See GLD-060 for unread seats and GLD-063 for post-write snapshot authority.
