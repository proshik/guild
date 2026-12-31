---
id: GLD-104
title: Run Terminal dock shells and Run configurations on the session server
kind: feature
status: backlog
priority: 3
component: desktop
depends_on: [GLD-013, GLD-014]
touches:
  - crates/desktop/src/root/terminal_panel.rs
  - crates/desktop/src/root/run*
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/server/panels.rs
  - crates/desktop/src/run/source.rs
  - crates/desktop/src/run/tabs.rs
  - crates/desktop/src/terminal/view/source.rs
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

- [ ] WHEN a dock shell or Run configuration starts THEN its actual cwd,
      shell or command, applicable environment and project target match
      Standalone. Two projects or Run tabs select and control only their
      own runtimes, even with identical names.
- [ ] WHEN a dock is hidden or the Desktop detaches with the server alive
      THEN hiding affects visibility and detaching loses only the view;
      reopening attaches to the same running process without launch or input
      replay. Explicit shell close or Run Stop ends only the confirmed
      target under its existing guard; neither is inferred from detach.
- [ ] WHEN Run exits while detached THEN reattach shows its exit status and
      retained output tail. Explicit Rerun starts one new execution after
      settling the prior one; repeated attach or a lost reply does not rerun.

## Design

Use the existing server terminal owner, screen transport and bounded operation
receipts. Keep dock shell and Run tabs, configuration, selection and layout in
Desktop; store only Desktop-owned reconnection metadata, scoped to the exact
project identity, checkout path and server boot. A layout load or transport
reconnect may only attach to an exact retained terminal generation; it never
launches or replays input.
Use the same shell argv and scoped proxy policy as Standalone; a dock shell
keeps shell integration without inheriting a Guild caller identity.

Run uses the existing supervised PTY primitive for actual exit and cleanup,
not the Terminal Jobs registry or its CLI, overlays or durable job receipts.
Server Stop and its admission fence remain unchanged; the new PTYs must be
accounted for by its existing owner. Run Stop is scoped to its exact terminal
and retains its screen. Rerun must wait for verified predecessor cleanup,
reserve one explicit launch, and reconcile a lost reply without a second launch.
An unverified predecessor, stale boot or unavailable server never falls back to
an embedded PTY. Stale saved shell slots stay empty until an explicit launch;
Rerun of a stale target is refused rather than converted into a fresh launch.
This keeps the current UI rather than adding recovery controls.

## Plan

- [x] Pin the current gesture and targeting behavior with failing server-mode
      cases, including exact Close and Stop targets, failed launch, and a lost
      rerun reply. Run the architecture review against this card.
- [x] Extend the existing server terminal owner and qualified Desktop transport
      for dock shell and supervised Run PTYs. Keep attachment read-only and
      distinguish retained Run completion from disconnected screen state.
- [x] Wire existing Desktop actions and restore exact saved views; prove the
      full lifecycle with two disposable projects and an isolated native window.
- [ ] Run the configured code review and `just check`; record evidence and
      lasting rules in decisions, or state that none arose.

## Checks

Use two disposable projects, shell env/cwd markers and a Run command that
prints a final marker and exits nonzero. Exercise mouse and keyboard,
hide/show, detach, close, Stop and Rerun; count children and output. Run
`just check`. Get Penpot approval before visible changes and add the
Unreleased line.

### Automated evidence

- `cargo test -p guild-server --test control dock_`: both real-PTY regressions
  passed. Before implementation the owner returned method unavailable; before
  the review fix the detached agent list incorrectly included the two Runs.
  The tests check cwd and isolated environment markers, a failed cwd, Close
  through verified retirement, exact Stop, code 37 and retained output, and
  the exact original result after losing the reply to one replacement launch.
- `cargo test -p guild-desktop --lib project_dock_and_run_use_the_selected_server`:
  passed in an isolated test process and with a real server executable. It was
  red for the original Desktop guards, for missing view restoration, and for
  an implicit shell launch from a stale boot. The final test uses the Root
  actions: hide, live Rerun and a repeated gesture, then detachment and a new
  Desktop writer. It discards a real successful reply at the connection worker
  before projecting it, verifies exactly two launches in the first project
  and one in the second, then checks the same shell and Run generations, one
  input marker per shell and both final outputs and exit codes. On a new boot,
  restoration and Rerun admit no launch. The socket test separately drops the
  actual wire reply. This does not replace physical mouse and keyboard checks.
- `just check` passed after the fixes: formatting, Clippy with warnings denied,
  dependency boundaries and the full workspace suite, including all three new
  regressions. Every Cargo test ran with a private state directory, target and
  ZDOTDIR, with inherited Guild variables removed, global hooks disabled and
  Cargo offline.
- The architecture review completed with one source, no retries and no
  findings. The first `comprehensive` code review returned 3 of 4 sources.
  The `adversarial` source ended with `no_credential` in both profile-owned
  attempts. The stale-boot finding and the Close, Rerun and documentation gaps
  were addressed; the one remaining code round was not spent against the
  unchanged unavailable source. Final complete code review is outstanding.
- Decision 61 records the lasting ownership and stale-target rules. No visual
  design, runner discovery, provider tests or `test-live` were added or run.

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

## Limits / non-goals

No new runner discovery, job receipts or headless Run workflow. Keep server
Stop and keep-running in [GLD-013](GLD-013-session-server-keep-running.md).

## Context

[Terminal dock guard](../crates/desktop/src/root/terminal_panel.rs#L49),
[Run guard](../crates/desktop/src/root/run.rs#L152) and
[terminal job boundaries](../docs/runtime-ownership.md#terminal-jobs).
