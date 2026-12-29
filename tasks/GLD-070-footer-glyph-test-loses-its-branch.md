---
id: GLD-070
title: The footer glyph test loses its title-bar branch controls under load
kind: fix
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - crates/desktop/src/root/render/footer_tests.rs
harness: any
reviews: {spec: 0, code: 1}
created: "2026-11-27"
---

## Goal

`root::render::footer_tests::fixed_footer_glyph_corner_alignment` (run
through `isolated_fixed_footer_regressions`) failed once in a loaded
`just check` while GLD-068 was checked:

```
panicked at crates/desktop/src/root/render/footer_tests.rs:1202:75:
called `Option::unwrap()` on a `None` value
```

At `e38ae0c`, line 1202 measures `branch-button`, not `update-branch`
(line 1203). Both title-bar controls must remain available throughout the
layout checks, however long the run takes.

## Acceptance

- [x] WHEN the task is handed over THEN the cause is recorded here with the
      evidence that established it.
- [x] WHEN the glyph scenario runs under load THEN the branch controls it
      measures are drawn on every iteration, or the test fails with a
      message naming what is missing instead of an `unwrap` on `None`.
- [x] WHEN the cause is in the test THEN the fix is in the test; WHEN it is
      in production code THEN a regression test pins it, failing before
      the fix for the right reason.
- [x] WHEN the fix is in THEN `isolated_fixed_footer_regressions` passes
      in at least three full `just check` runs beside another session's
      tests, and in a loop of the isolated run beside a synthetic load.

## Checks

- The isolated run in a loop, before and after, alone and beside a
  synthetic load.
- `just check`, repeated, with `GUILD_STATE_DIR` in a scratch folder,
  `GUILD_NO_GLOBAL_HOOKS=1` and the `GUILD_*` session variables unset.

## Limits / non-goals

- No change to what the footer or the title bar draws, as a person sees it.
- Not a rework of the footer fixture beyond what the cause needs.

## Context

Seen once in six isolated `just check` runs on 2026-11-27, with eight
synthetic busy loops and another session's tests beside it (load median
51, peak 128); the other five passed.

## Cause and fix (2026-12-29)

`workspace_controls_fixture` seeded the branch and its read time in memory
but opened a temporary folder without a repository. `Root::from_state` uses
`Policy::Production`. Even with `isolated_render`, `Root::render` calls
`request_branch` (`root/render.rs:126`). After the two-second `BRANCH_PROBE`,
`git::branch` looks for `HEAD` on disk. With no repository in the folder or
its ancestors, the reply replaces the seed with `None` (`lib.rs:2145–2183`).
The title bar then omits both controls (`view/titlebar.rs:271`). Setting a
long branch on every `single-row` iteration did not prevent a reply from
landing between that assignment and the measurement.

Only `glyph` and `single-row` now initialise a repository in their own
`TempDir`. They let Root read the branch from the first render onwards.
`glyph` uses `fixture`. The code review caught that `git::branch` displays
only the last component of a ref. `single-row` uses
`feature-long-current-branch-for-minimum` so all 39 characters reach the
label, rather than 31 after a slash. The other scenarios retain their original
setup, including deliberate branch removal. Missing required bounds now name
the scenario and selector. No timing, geometry assertion or production change.

## Verification (2026-12-29)

All runs used a separate Cargo target, private temporary state, `TMPDIR`
and empty `ZDOTDIR`, `GUILD_NO_GLOBAL_HOOKS=1`, and no inherited `GUILD_*`.

- **Forced refresh:** ran each case with `--ignored --exact` and
  `GUILD_FOOTER_TEST=1`. Paused only its test process with `SIGSTOP` for
  2.2 s, then `SIGCONT`: 100 ms after project creation for `glyph`, 110 ms
  after `settings.json` appeared for `single-row`. At `e38ae0c` both exited
  101: `fixed_footer_glyph_corner_alignment` lost `branch-button` at 1202;
  `fixed_single_line_footer` lost `update-branch` at 1104. Both passed with
  the same pauses after the fix and again after the label correction. The
  paused processes' project `HEAD` files named the expected branches.
- **Isolated wrapper:** `isolated_fixed_footer_regressions` passed 3/3 alone
  and 3/3 beside eight CPU busy loops at each stage: base, initial fix and
  final label. Load alone did not reproduce the failure. The final runs took
  12.68–12.73 s alone and 15.65–18.50 s under load. Each successful run
  covered all 64 `glyph` and eight `single-row` combinations.
- **Paired runs:** the wrapper passed in all three ordinary `just check`
  invocations. The other session confirmed overlap with the `fixed_` child
  and a passing PTY test each time. Run 1 used the initial repository fix;
  runs 2 and 3 included the label correction. Only run 2 passed end to end.

| Run | Footer | `just check` | Failure in `guild-server --test control` |
| --- | --- | --- | --- |
| 1 | PASS | FAIL (101) | `a_hidden_job_survives_reattach_and_recovers_its_original_receipt`: fixture did not finish (`control.rs:4237`) |
| 2 | PASS | PASS (0) | None |
| 3 | PASS | FAIL (101) | `stopped_managed_codex_startup_uses_the_same_exact_admission`: exact startup turn never qualified (`control.rs:659`) |

Each server test passed in the other two runs and alone with `--exact` on
the same workspace test binary. Their causes are unknown. Neither failure
was in the desktop tests; Cargo stopped before the remaining suites in runs
1 and 3. No server tests were changed.
