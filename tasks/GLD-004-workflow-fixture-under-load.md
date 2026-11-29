---
id: GLD-004
title: Native workflow fixture tests that fail under load
kind: fix
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - crates/desktop/src/root/workflow/native.rs
  - crates/desktop/src/root/workflow/native/tests/**
harness: any
reviews: {spec: 0, code: 1}
created: "2026-11-07"
---

## Goal

A heavy native-workflow test failed during the OSC 7501 stage at a load
average of 11–18, on its 5-second deadline, and passed on rerun. A red
`just check` that is green on rerun teaches everyone to rerun. Find the test,
reproduce the failure under load, and make the test wait for the event it
means rather than for wall-clock time.

The record of the failure did not keep the test's name. The candidates are
the polling loops with a fixed `Duration::from_secs(5)` in
`root/workflow/native.rs` (`:529`, `:1039`, `:1196`, `:1506`, `:1583`,
`:1834`, `:1931`) and `root/workflow/native/tests/{correction,reconciliation}.rs`.

## Acceptance

- [x] WHEN the workflow tests run under a reproducible load (e.g. `just test`
      beside a CPU-bound load of twice the core count) THEN the failing test
      is identified by name and the failure reproduced, with the run recorded
      in the commit body.
- [x] WHEN the cause is a wait on time rather than on the fixture's event
      THEN the test waits on the event (a channel, a state the fixture reports)
      and keeps a generous outer limit only as a hang guard.
- [ ] WHEN the cause is a real ordering bug in `native.rs` THEN it is fixed
      with a test that fails for that reason first.
- [x] WHEN the identified tests run 20 times in a row under the same load
      THEN they pass every time.
- [ ] If the failure cannot be reproduced, the task ends with what was tried
      recorded and no blind deadline increase.

## Checks

- The load reproduction above, before and after.
- `just check`.

## Limits / non-goals

- Raising the deadline alone is not a fix.
- No change to workflow behaviour beyond what a found bug requires.
- `docs/traps.md` gets a trap only if the cause is one others will meet.

## Context

- The same pattern fixed once: `cf66f5aa` (an exit test that waited on
  `exit_status` and raced under load now waits for the reader's `Exited`).
- `docs/traps.md` — tests that fail only under load (`set_current_dir`).

## Investigation

The candidate is `isolated_guarded_checkout_and_selected_session`, which
runs the private `guarded_checkout_fixture` subprocess. Both are ignored by
the default suite, so the outer test was selected explicitly:

```sh
cargo test -p guild-desktop --lib \
  root::workflow::native::tests::isolated_guarded_checkout_and_selected_session \
  -- --exact --ignored --nocapture --test-threads=4
```

The test executable was built before starting the load. The load driver
started 30 `/usr/bin/yes` workers writing to `/dev/null` on a 15-logical-CPU
Mac. It retained the process handles and terminated and reaped them when the
test series ended. The fixture used its own fake harnesses and state.

On base `47345d9`, the first run under load failed after 111 seconds
(one-minute load average 8.25 at start and 37.44 at exit). The private fixture
reached startup recovery, where `HarnessKind::ALL` selected Pi and hit
`unreachable!("Pi is outside this fixture")`. This is a separate fixture
regression. The startup cases now enumerate the three fake terminal harnesses
they can launch: Claude, OpenCode, and Codex. Managed Pi has its own native
fixture in `scripts/test-pi-workflow-native.py`.

With the harness list corrected and the original wait intact, the first 14
runs passed. Run 15 failed after 43.6 seconds (one-minute load average
84.89 at exit) in `reconciliation::ask`, while recovering a live Codex
conversation. The private fixture printed `public reconciliation command did
not settle` at its five-second answer deadline. This reproduces the timeout
named by the existing ignore annotation. The earlier record lacks a test name
and does not establish which command or OSC report was pending.

The command helper now waits on its reply channel between ticks, processes
replies as soon as they arrive, and reports a disconnected sender immediately.
The tick still pumps the production workflow, Git, and status completions.
A 30-second outer guard detects a reply that never arrives and names the
request. No production deadlines changed. No lasting design decision arose.

The first reply-channel revision passed 16 consecutive runs. On run 17,
OpenCode startup reached the durable `assignment_delivered` receipt while
the fixture parent still showed `Idle` (one-minute load average 71.92 at
exit). The fixture previously required both events under the assignment's
five-second deadline. It now waits for the parent's actual OSC 7501
`Working` status before starting the workflow, with an immediate assertion
if the parent exits. The assignment then waits for its own receipt.

With startup status ordered before dispatch, three runs passed before run 4
hit the sibling five-second reply deadline in `reconciliation::navigate`
(one-minute load average 94.72 at exit). Both command paths now use the same
reply-channel wait and hang guard.

The next series reached Codex startup's post-reconciliation assignment
on run 1 and timed out with a durable `launch_observed` receipt while the
fixture was still waiting for correlated task delivery (one-minute load
average 79.58). Waiting for the entire queue to become idle passed eight
runs, then timed out on run 9 even though the last receipt was
`assignment_delivered` (one-minute load average 166.42). Queue idleness
is unrelated to this run's delivery. The fixture now inspects durable
receipts when Root observes a new revision of this run and checks for both
deliveries and all attempt observations. This preserves the evidence check
without rereading the journal on each tick or requiring an idle queue.

With revision-driven receipt checking, run 1 passed. Run 2 failed at
startup recovery (one-minute load average 98.26 at exit). The journal
recorded `recovery_gap`, with `Process inspection timed out` and
`resume_attempted: false`. This is the production two-second `/bin/ps`
owner inspection in `root/workflow/recovery.rs::process_snapshot`, outside
this task's paths. An additional fixture wait cannot turn this terminal
recovery result into a delivery. That series stopped after two runs.
All load-worker batches were terminated and reaped.

The one code-review round on the preceding queue-idle revision was partial.
Three reviewers returned no findings and the fourth provider failed. The
follow-up revision removed the queue-idle prerequisite based on the observed
delivery receipt. The final diff was inspected locally.

`just check` passed on the final revision outside the synthetic load.
The default suite still ignores the explicit native fixture, so this
workspace check is separate from the load results above.

The repeat series on code commit `6dbd73b` passed all 20 consecutive
runs with the same 30 CPU workers and no code changes. One-minute load
averages at run completion ranged from 42.71 to 117.92. Every fixture
confirmed its child processes had stopped, and the driver reaped all
30 load workers. The earlier production inspection timeout did not recur.
