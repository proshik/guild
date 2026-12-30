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
- [ ] Wire existing Desktop actions and restore exact saved views; prove the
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

### Manual window verification (not yet run)

Use a disposable, offline dev window with a private state directory, private
home and the matching server binary. Do not drive the installed Guild or bring
an automated test window to the foreground. The worker's Accessibility and
Screen Recording preflight returned false for both.

1. Open two temporary projects with an identically named `./same` script.
   Make it append to a project-local start log, wait for a project-local release
   file, print the checkout name and a final marker, then exit 37.
2. Use the Terminal dock by mouse and `Alt+F12`. Open two shells, record `$$`
   and `$PWD` in each, and type a marker once. Hide and show the dock; the same
   shell must accept the next marker. Close one shell and check its sibling.
3. Launch `./same` in each project through the Run chooser, once by click and
   once by keyboard. Use Stop on the selected project; verify the other still
   runs. Cancel a live Run close, then confirm a close and check its target.
4. Start a Run, detach the dev window and release that Run. Reattach to the same
   server boot and verify the original shell PID, one typed marker, Run's exit
   37 and final output. Explicit Rerun adds exactly one line to the start log.
   Lost-reply admission is exercised separately by the socket regression.

## Limits / non-goals

No new runner discovery, job receipts or headless Run workflow. Keep server
Stop and keep-running in [GLD-013](GLD-013-session-server-keep-running.md).

## Context

[Terminal dock guard](../crates/desktop/src/root/terminal_panel.rs#L49),
[Run guard](../crates/desktop/src/root/run.rs#L152) and
[terminal job boundaries](../docs/runtime-ownership.md#terminal-jobs).
