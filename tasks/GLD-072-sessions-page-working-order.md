---
id: GLD-072
title: The Sessions page test sees its two working sessions in the wrong order
kind: fix
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - crates/desktop/src/view/column/sessions_tests.rs
harness: any
reviews: {spec: 0, code: 1}
created: "2026-11-27"
---

## Goal

`view::column::sessions_tests::the_sessions_page_lists_by_urgency_settles_and_takes_keys`
failed once (in its isolated child process, so both it and the wrapper
report it) in a `just check` beside another session's tests while GLD-068
was checked:

```
panicked at crates/desktop/src/view/column/sessions_tests.rs:130:5:
waiting, then the newer working, the older, then done: [116px, 280px, 210px, 374px]
```

The rows are listed as waiting, new working, old working, done; the
newer working session (`Add a search index`, active a minute ago) was drawn
below the older one (`Review the parser`, six minutes ago). When this task
is finished, the cause is known and written down, and the order the test
checks does not depend on timing.

## Acceptance

- [x] WHEN the task is handed over THEN the cause is recorded here with the
      evidence that established it — whether the test's times or the
      page's ordering rule is at fault.
- [x] WHEN two working sessions differ in their last activity THEN the
      Sessions page lists the more recent first, however slowly the
      fixture runs.
- [x] WHEN the cause is in production code THEN a regression test pins it,
      failing before the fix for the right reason; WHEN it is in the test,
      the fix is in the test.
- [x] WHEN the fix is in THEN the test passes in at least three full
      `just check` runs beside another session's tests, and in a loop of
      the test alone beside a synthetic load.

## Checks

- On `e38ae0c`, the original test passed 40/40 alone and 40/40 alongside
  15 synthetic CPU workers. Neither local loop reproduced the row swap.
  With only the input invariant added, the test failed before the fix:
  the older row's effective time was the fresh transition, not its saved
  activity from six minutes ago.
- After the fix, the same loops passed 40/40 alone and 40/40 under load.
  Each run used private state and an empty `ZDOTDIR`, with inherited
  `GUILD_*` variables removed, `GUILD_NO_GLOBAL_HOOKS=1`, and offline Cargo.
  Cycle logs and the red assertion are in `/private/tmp/guild-gld072.XyTzREBj/`
  (`{before,after}-{alone,loaded}/summary.log`, `red-invariant/1/log`);
  the private Cargo target is its `target/` directory.
- The GLD-072 test passed in all three `just check` runs; `paired-1`
  through `paired-3` confirm overlap with the other session's tests.
  The full command exited 101 each time on tests outside this change:
  1. `isolated_real_harness_failure_and_retry`: a wait hit its deadline.
  2. `isolated_configured_prefix_body_launches`: the fake Claude harness
     was not invoked; `isolated_terminal_window_regressions`:
     `archive_quit_closes_view_restores_focus_and_keeps_output` did not finish.
  3. `isolated_managed_server_tabs_reattach_all_four_harnesses`: the
     managed-server fixture received `Busy`.
  Full logs and exit markers are in `/private/tmp/guild-eight-final-91kuk15b/pair/`
  (`check-1.log` through `check-3.log`, `end-1` through `end-3`). Cargo
  stopped after the desktop lib failures, so later suites were not verified.
  No live window or real provider was used.

## Limits / non-goals

- No change to the Sessions page's sections or their order as designed.

## Context

Seen in one of six isolated `just check` runs on 2026-11-27, with no
synthetic load and another session's tests beside it (load median 17,
peak 34); the other five passed. During this investigation, a parallel
run on `main` reproduced the same row coordinates in 3/40 attempts
(`/private/tmp/g8-probe-2fe262y5/main-par-order-*/log`).

`Root::session_last` (`crates/desktop/src/view/agents.rs:151`) takes the
newer of saved activity and the board's last transition. The fixture
saved activity six and one minutes ago, then called `Board::report` for
both Working rows. Those calls stamped fresh transitions, hiding the
saved times. `session_list::newest_first` sorts stably, so equal
transition times keep the tab order, with the older row first. A
separate board/listing probe found equal transitions in 3,574/10,000
attempts; the older row came first in all those ties.

The fixture now takes one `now_ms()` for its saved ages and uses
`Board::seed` for the two turns already in progress. It checks that
`session_last` uses the saved activity for both rows. Done still uses
`report`, since a seeded Done is treated as rest and would remove the
Done row. The rendered row-order and keyboard assertions are unchanged.
