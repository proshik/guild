---
id: GLD-105
title: Reconcile live server inventory with saved layout after interruption
kind: fix
status: backlog
priority: 3
component: desktop
depends_on: [GLD-103, GLD-104]
touches:
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/server/panels.rs
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/src/root/status.rs
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/resume_handoff.rs
  - crates/desktop/src/root/projects.rs
  - crates/desktop/src/root/workspaces.rs
  - crates/session/src/desk.rs
  - crates/session/src/persist.rs
  - crates/session/src/store.rs
  - crates/session/src/server/client.rs
  - crates/server/src/lib.rs
  - crates/server/src/terminals.rs
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
---

## Goal

Prove and, where needed, close the gaps between server runtime inventory and
Desktop layout when a launch or close is interrupted. An uncertain reply
must not cost a live session or bring back a closed one.

## Acceptance

- [ ] WHEN the link drops or the Desktop is replaced before or after the
      launch/close effect and before or after the layout save THEN reconcile
      the qualified inventory and saved records. Confirmed work appears once;
      confirmed closure does not revive a process, view or startup text.
- [ ] WHEN a launch or close result cannot be confirmed THEN keep it distinct
      from success and failure. Unbound live work remains discoverable and
      attachable to the exact runtime, not hidden, relaunched or killed. An
      unknown entry does not authorize closing or replacing a live process.
- [ ] WHEN reconciliation opens one project while another stays unopened THEN
      the unopened project's saved layout and session records are not erased
      or rewritten from a partial inventory. Repeating reconciliation is
      idempotent; a wrong boot or identity cannot bind a stale view.

## Design

Desktop owns the layout. The server owns the runtime identity and whether a
process was admitted, is live, or was retired with verified cleanup. A saved
open flag, a missing reply and an omitted inventory row are not process facts.
Do not infer identity from a name or directory, replay startup text, or route
work to the other runtime owner.

Reconciliation is read-only towards the server. Match only a saved view or
launch intent in a loaded seat against evidence from the original server boot.
An exact admission may attach to an unbound PTY before its harness reports a
conversation. An exact binding additionally checks the harness conversation.
Only positive retirement of the exact generation may suppress a stale saved
view; pending, unverified and unknown outcomes preserve the record and do not
admit a new process or a close. Repeating this work does not move a view or
write an unread seat. The existing tab and terminal controls are the UI boundary.

The fault cases point to two separate ordering requirements for review:

- Record a fresh launch intent with the Desktop's placement before admitting a
  server effect. The intent must qualify the original boot and exact admission,
  carry no startup text, and survive loss of the first layout checkpoint. On
  restore, inspect the qualified same-boot runtime; absence or an older peer
  cannot turn the intent into a fresh launch. This also needs a guard against
  binding a replacement generation to an older intent.
- Do not retire a Desktop view merely because its Close was queued. If the
  effect happened but the old layout survived, reconcile using the server's
  verified retirement of the exact target, not absence from `session.list`.
  That distinction matters because decoding can omit unsupported agent rows.
  Reuse bounded same-boot retirement evidence; eviction returns unknown, not
  closed. Keep this separate from a naturally exited runtime's retained screen.

## Plan

- [x] **Baseline.** Start a real server and local harness stand-in at `29ddfa4`.
      Discard the launch reply after admission, replace Desktop without capturing
      the receipt, and load the actual saved state. Compare the original boot,
      runtime generation, session count and startup marker. Cover the converse
      close boundary, no effect, unqualified identity, repeat restore and an
      unread checkout. Record existing passes and demonstrated failures first.
- [x] **Architecture gate.** One scoped `codex-only` architecture call, no
      synthesis, verification or retries. The reviewer reported one of one
      source and five findings. Local inspection confirmed the three baseline
      failures, that the inventory decoder drops unsupported agent rows, and
      that the existing recovery history excludes unbound PTYs. Keep exact
      retirement evidence separate from that conversation history; a surviving
      view's local detach is not evidence of retirement. Preserve the single
      writer, asynchronous checkpoint and loaded-seat rules.
- [x] **Repair.** Fix only demonstrated gaps; run each failing fixture against
      the final implementation and check adjacent GLD-103/104 behavior. Validate
      process count, exact generation and physical layout/records in two
      disposable projects against the real local server and, if possible, the
      isolated native Desktop. No new interface without Penpot approval.
- [x] **Finish.** Run the configured code review within this card's limits and
      `just check` with private state, config and shell startup. Record evidence
      and lasting rules in decisions, or state that none arose.

## Checks

Interrupt requests and the original Desktop separately; restart the Desktop
on the same boot and inspect the resulting layout, inventory and child count.
Run `just check`. Any proposed visible recovery change needs Penpot approval
before coding and an Unreleased line.

### Baseline evidence

The tests use a real local server, a Claude stand-in and replacement Desktop
Roots with an isolated state directory. The startup witness contains the
original argument; the inventory confirms one live target on the original
boot before restoration. These results are against `29ddfa4` behavior:

| Fault or check | Result |
| --- | --- |
| Launch effect happened, reply lost, saved view has no runtime binding | FAIL: replacement never attaches to the one original generation. |
| Close effect settled, replacement loads the still-open layout | FAIL: replacement keeps the retired runtime's view and record open. |
| Close expires before effect, replacement loads Desktop's last save | FAIL: the server still owns the live PTY, but its view is hidden. |
| Wrong boot and unknown generation | PASS: neither attaches to nor closes the live target. |
| Repeated restore of those unknown views and an unread second checkout | PASS: no duplicate view or process; the second checkout's physical state file is unchanged and readable after it returns. |
| Normal same-boot reattach for the four supported harnesses | PASS after removing the controlling session's `GUILD_RUNTIME` from the test process. |

The isolated baseline `just check` passed formatting, Clippy and dependency
boundaries, then stopped in the Desktop library suite (1,175 passed, the three
new regressions failed, 370 ignored).

### Repair evidence

- With both physical checkpoint destinations blocked, the former path still
  ran the stand-in. The corrected path refuses before sending the launch and
  the real server inventory stays empty. A separate test replaces just the
  tab strip with an older strip after committing the record: the existing
  Settings tab survives and exactly one original agent is attached.
- A transport break injected before the Close effect used to cause a second
  Close after reconnect and retire the live PTY. The original mutation is now
  attempted once; reconnect observes without sending another. The pane and
  the checkout stay recoverable if Close cannot be confirmed. An existing Pi
  fixture closes its source pane after a replacement starts but before adoption:
  the permit is revoked on the gesture, even while the pane is retained.
- An isolated native preview replaced the Desktop process while keeping the
  server and its Claude stand-in. The test supplied a saved launch intent
  without an admission or conversation binding. The replacement captured the
  same boot and terminal generation, and its screen showed the same process
  and conversation. The fixture recorded one launch. Captures: `before.png`
  and `after.png` in `/private/tmp/gld105-native.dKSIJ4xD`. Transport interruption
  and Close fault injection were covered by the automated real-server tests,
  not by that native preview.
- Isolated `just check` passed format, Clippy and dependency boundaries on
  both attempts. The first passed Desktop (1,182 library and 1,566 integration
  tests) but stopped on `stop_rechecks_a_new_job_and_saves_its_final_receipt`
  reading an empty PID file. The fixture is unchanged from `29ddfa4`, where
  it passed in isolation. The second stopped on a Desktop CLI availability
  probe timeout that had passed in the first run. That test and the full
  `guild-server`, `guild-session` and `guild-terminal` suites passed separately
  on the branch. Neither of those full `just check` invocations returned success.

### Code review and corrections

The authorized `codex-only` round delivered all four sources, synthesis and
verification against `29ddfa4` and diff SHA-256
`39dcd3a89a839b09d2ece7cccbe722c589fc15d32c9f879b9179dc56729e6491`.
Its saved report is `/tmp/gld105-review.fvXWcI5R/tasks/gld-105/code-1/report.md`.
No external re-review was requested or run. Local real-server checks of the
corrections: 27 passed, 2 ignored.

| Boundary | Evidence |
| --- | --- |
| Definite launch refusal | RED: Close waits for a receipt for a process never started. GREEN: closes locally and discards the exact failed reservation; inventory is empty. |
| Older server | The `29ddfa4` decoder denies unknown managed options. Mixed binaries rejected the intent-backed request before any process started; the tab remained locally dismissible. |
| Old strip, new runtime receipt | RED: the newer checkout binding is skipped. GREEN: the still-open launch retains its fallback placement and attaches to the original generation, once. |
| Lost reply, checkout write fails | Both checkout files were blocked; a new Desktop recovered the exact generation from the global copy. The fixture received startup text once. |
| Close after the owner admits a Pi replacement | RED: Desktop retained the predecessor. GREEN: Desktop adopts the reported live successor, suppresses the cancelled startup text, and does not retarget Close. |
| Replacement Desktop starts during cleanup | RED: the stale view survives verified cleanup. GREEN: a bounded read-only check of the observed exact closing generation resolves retirement and removes the view. |
| A broken placeholder and an unqualified target | RED: tab Close discarded the sole broken placement. GREEN: it stays open without closing the live runtime. The wrong-boot/generation cases also invoke the normal Close gesture. |

The final isolated `just check` after the review corrections exited 0:
format, Clippy, dependency boundaries and all workspace test binaries passed.
Desktop: 1,187 library and 1,566 integration tests passed. Server control:
74 passed. `git diff --check` was clean. The final native build also opened
its restored session tab with the original process output, on the same boot
and generation, with one recorded launch. The verified restored frame is
`/tmp/gld105-native-attached.p1lGLNIL/after.png`. Native verification loaded
an injected saved intent; request and reply interruption was automated
against the real server.

The additional review suggestions about a dedicated pre-binding Close case, a
full project-close callback assertion, and a separate pre-admission Pi case
remain untested as standalone scenarios. The fresh managed launch barrier is
not a new checkpoint protocol for Retry, checked continuation, dock shells
or Run. The existing live-server tests exercise their normal paths.

## Limits / non-goals

Not [GLD-014](GLD-014-common-api-gui-and-cli.md)'s command receipts or
[GLD-013](GLD-013-session-server-keep-running.md)'s Stop. No server crash
survival, auto-respawn, or layout ownership on the server.

## Context

[Ownership and mode transitions](GLD-010-session-server-design.md#ownership-packaging-and-mode-transitions),
[Desktop records](../crates/session/src/desk.rs) and the
[server adapter](../crates/desktop/src/root/server.rs).
