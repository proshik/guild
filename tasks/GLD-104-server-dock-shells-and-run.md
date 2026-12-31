---
id: GLD-104
title: Run Terminal dock shells and Run configurations on the session server
kind: feature
status: backlog
priority: 3
component: desktop
depends_on: [GLD-013, GLD-014]
touches:
  - crates/desktop/src/i18n/english.rs
  - crates/desktop/src/i18n/mod.rs
  - crates/desktop/src/i18n/russian.rs
  - crates/desktop/src/root/column.rs
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/docks.rs
  - crates/desktop/src/root/projects.rs
  - crates/desktop/src/root/terminal_panel.rs
  - crates/desktop/src/root/run*
  - crates/desktop/src/root/workspaces.rs
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/server/panels.rs
  - crates/desktop/src/run/source.rs
  - crates/desktop/src/run/tabs.rs
  - crates/desktop/src/terminal/view/source.rs
  - crates/desktop/src/view/menu/terminal_panel_tests.rs
  - crates/desktop/src/view/run.rs
  - crates/desktop/src/view/terminal_panel.rs
  - crates/desktop/src/view/worktree_removal.rs
  - crates/desktop/tests/all/run.rs
  - crates/server/src/commands.rs
  - crates/server/src/lib.rs
  - crates/server/src/peer.rs
  - crates/server/src/terminals.rs
  - crates/server/tests/control.rs
  - crates/session/src/server/**
  - docs/decisions.md
  - docs/guide.md
  - docs/runtime-ownership.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
---

## Goal

Keep the everyday Terminal dock and Run workflows when the server owns the
processes. The Desktop still owns shell tabs, Run configuration and layout.

## Acceptance

- [x] WHEN a dock shell or Run configuration starts THEN its actual cwd,
      shell or command, applicable environment and project target match
      Standalone. Two projects or Run tabs select and control only their
      own runtimes, even with identical names.
- [x] WHEN a dock is hidden or the Desktop detaches with the server alive
      THEN hiding affects visibility and detaching loses only the view;
      reopening attaches to the same running process without launch or input
      replay. Explicit shell close or Run Stop ends only the confirmed
      target under its existing guard; neither is inferred from detach.
- [x] WHEN Run exits while detached THEN reattach shows its exit status and
      retained output tail. Explicit Rerun starts one new execution after
      settling the prior one; repeated attach or a lost reply does not rerun.

## Design

Use the existing server terminal owner, screen transport and bounded operation
receipts. Keep dock shell and Run tabs, configuration, selection and layout in
Desktop; store only Desktop-owned reconnection metadata, scoped to the exact
project identity, checkout path and server boot. A layout load or transport
reconnect may only attach to an exact retained terminal generation; it never
launches or replays input.
Use the same shell argv and scoped proxy policy as Standalone. The server
starts from the Desktop's bounded UTF-8 launch environment instead of inheriting
its own; a dock shell keeps shell integration without `GUILD_*` caller state.
The launch receipt keeps an intent digest rather than the environment. Run
shell lines allow up to 64 KiB without widening the other argv limits.

Run uses the existing supervised PTY primitive for actual exit and cleanup,
not the Terminal Jobs registry or its CLI, overlays or durable job receipts.
Server Stop and its admission fence remain unchanged; the new PTYs must be
accounted for by its existing owner. Run Stop is scoped to its exact terminal
and retains its screen. Rerun must wait for verified predecessor cleanup,
reserve one explicit launch, and reconcile a lost reply without a second launch.
An unverified predecessor, stale boot or unavailable server never falls back to
an embedded PTY. A saved visible dock without a retained shell does not start
one. An explicit Terminal gesture can open the first shell; a stale Run cannot
be rerun. Restore preserves the saved set if the connection worker cannot yet
accept it, and Rerun waits for the selected target to be known. A restored Run
shows its actual exit code without estimating elapsed time.

Close keeps the exact view until the owner confirms retirement. An unconfirmed
Close leaves the view available for retry. Releasing the final project or
workspace holder waits before discarding saved references. Automatic release of
a group folder leaves it open if it has unrestored terminal references. This
keeps the existing controls rather than adding recovery actions.

## Plan

- [x] Pin the current gesture and targeting behavior with failing server-mode
      cases, including exact Close and Stop targets, failed launch, and a lost
      rerun reply. Run the architecture review against this card.
- [x] Extend the existing server terminal owner and qualified Desktop transport
      for dock shell and supervised Run PTYs. Keep attachment read-only and
      distinguish retained Run completion from disconnected screen state.
- [x] Wire existing Desktop actions and restore exact saved views; prove the
      full lifecycle with two disposable projects and an isolated native window.
- [x] Run the configured code review and `just check`; record evidence and
      lasting rules in decisions, or state that none arose.

## Checks

Use two disposable projects, shell env/cwd markers and a Run command that
prints a final marker and exits nonzero. Exercise mouse and keyboard,
hide/show, detach, close, Stop and Rerun; count children and output. Run
`just check`. Get Penpot approval before visible changes and add the
Unreleased line.

### Automated evidence

- `cargo test -p guild-server --test control dock_`: the real-PTY regressions
  check exact shell Close, a failed cwd, Run Stop, live Run Close, a Run line
  over 8 KiB and rejection above 64 KiB. A read-only observer proves the Run
  has finished before Desktop reattaches and reads code 37 and the final line.
  The socket test drops the replacement reply and verifies one new generation
  and one launch. Before the live Close fix the server reported unverified
  cleanup; keeping the PTY open for the supervisor's cancellation confirms
  retirement.
- `cargo test -p guild-desktop --lib project_dock_and_run_use_the_selected_server`:
  the real-server Root fixture checks passive reveal, explicit launch, stale
  boot and pre-poll Rerun, queue backpressure, changed Desktop environment,
  exact reattachment, Close timeout and input retry, and workspace deletion
  before the first restore poll. It discards a real successful reply at the
  connection worker and counts the exact starts and input markers across two
  projects. Before the workspace fix the holder was discarded while Close
  was pending. A separate slot regression checks a concurrent Close when
  launch is definitively refused. The state-line test covers both locales
  without an invented duration.
- `just check` passed formatting, Clippy, dependency boundaries and the full
  workspace suite: 3,872 passed, 0 failed, 394 ignored, both with the ordinary
  PATH and with local harness-name stand-ins. A minimal PATH without the expected
  launcher reproduced the same three harness-related failures on the unchanged
  base. Every run kept state, target and ZDOTDIR private, removed inherited Guild
  variables, disabled global hooks and kept Cargo offline.
- The architecture review completed without findings. The initial code review
  was partial, and the final code review completed all configured stages. All
  ten final findings were confirmed and addressed. No further review was run.
- Decision 61 records the lasting ownership, launch and retirement rules. No
  visual design, runner discovery, provider calls in tests or `test-live` were
  needed.

### Native window evidence

The macOS trial ran implementation `9663232` in an offline diagnostic preview
with private HOME, state and server. The preview seeded two disposable projects
and empty shell strips, and scheduled the existing Run poll; it did not change
Terminal, Run or server behavior. Cua Driver 0.38.0 sent background-only events
to the identified preview PID and window; the native confirmation used its
accessibility buttons. The installed Guild was not targeted.

- **Terminal:** Alt+F12 revealed the dock; pointer presses opened shells in both
  projects. Marker files recorded the expected cwd and environment and distinct
  shell PIDs. Pointer hide and Alt+F12 show kept the processes alive. Closing the
  first shell ended only its PID; its sibling accepted another marker.
- **Run:** the same `./same` command was launched by pointer selection in one
  project and Enter in the other. Both logged their own cwd and environment.
  Stop ended only the selected Run and retained its output. Cancel preserved
  both live Runs; confirming Close ended only the captured Run and removed its tab.
- **Detach and Rerun:** Cmd+Q exited Desktop while the selected Run and two shells
  were live. The released Run exited 37 before Desktop relaunched. After reopening
  the docks, Desktop showed `RUN-FINAL` and `exit 37` on the same server boot and
  terminal generations. No earlier shell marker or Run launch was replayed.
  The first shell accepted a fresh marker; the second attempt typed `m f` into
  sidebar search (`/private/tmp/g104.moL9jZ/e/53-f-input.png`) and did not reach
  its PTY (`fixture-two-shells.txt` contains only `d`). Rerun after Stop and after
  reattach each added exactly one launch; the latter replaced only the Run generation.

Local evidence: `/private/tmp/g104.moL9jZ/e`, including `15-hidden.png`,
`17-closed-a.png`, `35-stop-complete.png`, `42-cancelled.png`,
`44-two-closed.png`, `48-reattached-run.png`, `60-final-verified.png`,
`fixture*-starts.txt`, `fixture*-shells.txt` and the before/after target records.
The native run did not exercise production startup's implicit first shell or
reopening dock visibility; it opened shells with `+` and revealed the restored
docks explicitly. Actual wire reply loss remains covered by the socket test.

#### Reattach and input focus repeat

A fresh offline fixture used the same preview binaries and a new background
Cua Driver session. After Cmd+Q and reattach, both shell PIDs, the server PID,
boot and terminal generations matched. The marker logs were unchanged until
new input. Switching projects while Terminal was visible left keyboard focus
in the sidebar; a probe key opened sidebar search without reaching the PTY.
After dismissing search and explicitly clicking the terminal body, the command
was visible at the shell prompt before Enter. Each project recorded exactly
one old and one new marker: `aa`/`az` at PID `33302` and `ba`/`bz` at PID `34226`.
The shell attachment and focused input behaved as expected; no code changed.

Repeat evidence in `/private/tmp/g104-focus.07s0SK/e`: `06-first-before.png`
and `18-first-after.png`, `11-second-before.png` and `24-second-after.png`,
`20-focus-probe.png`, `first-before.txt`, `first-after.txt`, `second-before.txt`,
`second-after.txt`, and matching `11-before-targets.json` and
`24-after-targets.json`. The original evidence was not overwritten.

#### Retest after the final review

A fresh background preview loaded a visible Terminal dock with no saved shell
references; it stayed empty. Hiding it then pressing Alt+F12 opened one shell.
The preview detached with that shell and `./same` live. The Run exited 37 before
Desktop returned; the reopened Run showed `RUN-FINAL` and `exit 37`, without a
new elapsed time. The saved boot and both terminal generations matched. The
shell wrote exactly `a` and `b` at the same PID and cwd, and Rerun added one
start with a new Run generation and left the shell generation unchanged. The
native test did not force a lost reply, queue backpressure or input before the
first connection poll; those are automated checks.

Evidence: `/private/tmp/g104-final.amzVIQFU/e`, including `03-empty-visible.png`,
`04-hidden.png`, `05-opened-shell.png`, `11-detach-targets.json`,
`13-detached-results.txt`, `14-reattached-run.png`, `14-reattach-targets.json`,
`15-rerun-targets.json`, `fixture-run-starts.txt`, `fixture-shell-before.txt`
and `fixture-shell-after.txt`. Cancelling the next live Run Close left it
running (`17-cancelled.png`), but confirmation reproduced unverified cleanup
(`19-inventory.json`); that result was not counted as a successful Close.

A second new preview on the corrected server repeated the same live-command
Close. The captured Run disappeared from the panel and saved views and its
process was reaped. The other shell kept its exact generation and PID until
closed separately. Evidence: `/private/tmp/g104-close.Zevczs8L/e`, including
`09-before-targets.json`, `09-live-pids.txt`, `10-confirmation.png`,
`11-run-retired.png`, `11-after-targets.json`, `12-shell-still-live.png` and
`13-shell-closed.png`. The previews loaded saved panel geometry in the
fixture; their Terminal, Run and server actions were the production paths.

## Limits / non-goals

No new runner discovery, job receipts or headless Run workflow. Keep server
Stop and keep-running in [GLD-013](GLD-013-session-server-keep-running.md).

## Context

[Terminal dock launch](../crates/desktop/src/root/terminal_panel.rs#L54),
[Run server launch](../crates/desktop/src/root/run.rs#L327) and
[terminal job boundaries](../docs/runtime-ownership.md#terminal-jobs).
