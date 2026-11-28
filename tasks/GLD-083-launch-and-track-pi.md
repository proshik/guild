---
id: GLD-083
title: Launch and track Pi sessions in Guild
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-082]
touches:
  - CHANGELOG.md
  - README.md
  - crates/session/src/**
  - crates/session/tests/**
  - crates/desktop/src/**
  - crates/desktop/assets/hooks/**
  - crates/desktop/assets/ui/mark-pi.svg
  - crates/desktop/tests/**
  - crates/cli/src/**
  - crates/cli/tests/**
  - docs/decisions.md
  - tasks/GLD-083-launch-and-track-pi.md
harness: any
reviews: {spec: 0, code: 2}
created: "2026-11-28"
needs_person: false
---

## Goal

Make Pi available as a Guild tab and a fresh CLI-started worktree session.
Let callers wait for a turn using the same status board as the existing
harnesses. The launch and status constraints follow the measured GLD-082
qualification.

## Acceptance

- [ ] When Pi is installed and compatible, a person can select it in the
      start screen, tab launcher and default-agent settings. A fresh automatic
      choice tries Pi after Claude Code, Codex and OpenCode and before Terminal.
      Previously saved choices and session records still load.
- [x] When Pi is unavailable, explicit launch gives a localized install or
      version notice before creating a session or worktree. Availability
      checks leave a Pi installation the person has never used alone.
- [x] From the UI or `guild session new --harness pi` and
      `guild worktree create --harness pi --prompt …`, Pi opens its own TUI
      in the requested root. Explicit fresh CLI prompts reach that launch
      once as literal text, including from file or stdin and with embedded
      newlines. A prompt Pi cannot carry literally is refused with an
      actionable message. Agent status and exit are visible through `guild agent list`
      and `guild agent wait`.
- [x] A Pi tab launched by Guild can find the bundled `guild` command and
      use the same socket and session provenance as other Guild-owned
      sessions. Apply the scoped `SESSION_PROMPT` injection qualified in
      GLD-082, or record its deferral in this task and preserve Pi and
      project instructions.
- [x] Guild observes native OSC 7501 for the owned launch and binds the
      exact Pi conversation with the qualified identity evidence.
      A stale, nested, foreign or mismatched event leaves the current status
      alone. A retry stays working through low-level run boundaries. A real
      settled turn completes the wait, a cancelled or failed turn is reported
      according to the verified signals, and closing or process exit follows
      the existing wait contract. Before reliable telemetry, status remains
      unknown.
- [x] Pi retains control of its native trust and permission prompts. Guild
      reports a human wait only when it has a matching qualified event.
      The Pi extension loads only for launches Guild owns and leaves
      user and repository config unchanged. Commands requiring an
      unimplemented Pi capability give a stable, actionable refusal.
      Pi stays ineligible for generic OSC-based live send and prompt-bearing
      continuation even after an idle or completed turn.
- [x] Until GLD-084 ships, Guild keeps saved Pi records across close, restart
      and workspace changes. Automatic tab restore leaves those records
      available without launching a process. Explicit reopen explains the
      limitation. Both paths avoid launching a new Pi conversation or a
      fallback harness.

## Design

The user approved all four boards in Guild — Screens → Proposals
(`f8703b5a-600a-8013-8008-faa7b6c797d7`) on 2026-11-28.
Use the neutral π mark. The start grid shows five tiles, with Pi after
Codex and before Terminal, and wraps to 3+2 in narrow panes. Pi uses
key 4 and Terminal uses T. Missing Pi uses the existing not-on-PATH
treatment. Append Pi as the fifth entry in launcher and persisted
default order, preserving Terminal ordinal 4. Tabs & agents offers Pi
in both the default chooser and the reorder control. Automatic fallback
is Claude Code, Codex, OpenCode, Pi, Terminal. Pi retains native trust
and permissions.

Add Pi to the shared harness catalog and persisted run vocabulary. Reuse
the launch and availability paths and existing terminal ownership and
status board. Use native OSC 7501 for status and attach a Guild-owned
extension by absolute path for session identity where GLD-082 requires it.
Gate release on verified status and identity. Treat lifecycle
evidence, submission readiness and successful process launch as separate
facts. Follow the existing version-floor and localized notice patterns.

Pi 1.7.0 is the initial supported floor. Use the qualified OSC 7501
probe and root states. Before advertising `agent wait`, distinguish Pi's
`working → idle` cancellation from the current generic settled result.
If status alone cannot resolve the outcome, use a matching owned extension
abort witness for wait semantics and keep native OSC as the status board's
source. If the outcome is unqualified, return a refusal or an unavailable
result rather than claim completion. Pass the startup payload to the owned extension as
single-use launch data, then use `sendUserMessage` with expansion disabled
after `session_start`. An argv prompt is unsafe for literal file and slash
prefixes. Append the Guild instructions to the chained system prompt and
leave Pi's trust prompt under Pi's control. Match Pi's pre-bind trust hook
to the owned launch and working directory, then use its native root Blocked
report to show a human wait. Binding the session replaces the provisional
trust state.

## Plan

1. Approve the Penpot proposal for the Pi entries in the existing surfaces
   before writing code. Incorporate GLD-082's verified version and startup
   constraints.
2. Pin the public launch and compatibility cases in tests, then wire the
   catalog, settings, PTY launch and CLI entry points.
3. Pin status identity and ordering in tests, then wire the per-launch
   identity and native wait behavior. Run the isolated real Pi check.
4. Update the installation guidance and Unreleased changelog, run
   `just check` and complete code review. Record any lasting rule in the
   decisions log or state here that none arose.

## Checks

Exercise UI launch and an actual CLI-started task in an isolated Guild dev
window using the qualified real Pi build. Cover absent and old binaries,
normal completion, retry, process exit and simultaneous launches. Abort the
first turn and check that wait reports no successful completion or Done
notification.
Close a Pi tab and restart Guild or switch workspaces to verify record
retention and absence of a replacement launch.
Check the old three harnesses and saved default settings with the same
entry points. Verify the final UI against the approved Penpot proposal.

## Verification

The catalog and wait regressions failed against the old behavior: Pi was
an unknown choice and an idle Pi record with a previous turn finished a
wait. The isolated dev window used Pi 1.7.0 with a loopback SSE fixture
and a fixture key. It exercised concurrent sessions, literal Unicode and
multiline input, a retry after 429, permanent failure after 401, Escape
cancellation, missing and old binaries, a fresh CLI worktree task,
unsupported command refusals and retention of both closed and previously
open records after restart. A fixture extension invoked the bundled CLI
from Pi with the assigned Guild socket and session environment.
Stopping the owned Pi process returned wait exit code 6. With an untrusted
fixture project, Pi drew its native trust dialog and Guild kept the pending
initial task at unknown, with no request to the fixture model. A standalone
version probe created no files in its disposable agent directory.
The exact Pi UUID and absolute session file were present in the saved
project record, including after terminating the dev window as soon as
`agent list` returned the binding and restarting it. The cancellation returned a nonzero wait result with
`cancelled`; reducer tests cover the absence of Done publication.
Decision 60 records the launch, status and retention boundaries.

Verified the wide start screen and its unavailable tile in an isolated
native window. Key 4 opened Pi. Tests cover the narrow breakpoint and
launcher ordinal. A visual pass through the narrow pane, launcher and
Tabs & agents controls remains outstanding.

Formatting, Clippy, boundaries, session and CLI tests passed. The desktop
suites had intermittent failures in retained-PTY cleanup, legacy OpenCode
continuation and the Git fetch-timeout fixture. Each passed on an isolated
rerun. The Pi lifecycle tests passed, as did the final loopback check
after moving identity persistence before the CLI response.

## Limits / non-goals

GLD-084 owns history and `guild agent read`. Writable restore remains
unavailable until separately qualified. GLD-085 evaluates
automated continuation and live input. Workflow-managed Pi assignment, usage
limits and an RPC or ACP UI are outside this task.

## Context

[Pi CLI](https://docs.pi.dev/latest/cli) ·
[Pi extensions](https://docs.pi.dev/latest/extensions) ·
[Pi terminal integration](https://docs.pi.dev/latest/terminal-setup) ·
[Guild decisions](../docs/decisions.md) · [Penpot](../docs/penpot.md)
