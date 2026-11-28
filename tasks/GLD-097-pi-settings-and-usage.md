---
id: GLD-097
title: Configure Pi launch and view session usage
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-091, GLD-092]
touches:
  - crates/desktop/src/i18n/**
  - crates/desktop/src/root/pi_managed.rs
  - crates/desktop/src/root/pi_managed/**
  - crates/desktop/src/root/resume_handoff.rs
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/body.rs
  - crates/desktop/src/root/usage.rs
  - crates/desktop/src/root/usage/**
  - crates/desktop/src/terminal/view/**
  - crates/desktop/src/theme/mod.rs
  - crates/desktop/src/view/settings/**
  - crates/desktop/src/view/usage.rs
  - crates/session/src/history/pi/**
  - crates/session/src/settings.rs
  - docs/decisions.md
  - docs/design-system.md
  - tasks/GLD-097-pi-settings-and-usage.md
harness: any
reviews: {spec: 1, code: 1}
created: "2026-11-29"
needs_person: true
---

## Goal

Give Pi the existing Launch command row in Tabs & agents and show the
focused Pi conversation's usage in the title bar.

The user approved the Settings and Usage boards in Penpot on 2026-11-29.

## Acceptance

- [x] When a person opens Tabs & agents, the common Launch command setting
      includes Pi. Its values persist independently and apply on the next Pi
      launch, including a managed reopen.
- [x] When the Pi prefix is empty or contains `env NAME=value` with one or
      more literal assignments, Guild starts the same owned native Pi
      process. Values are passed literally in its environment. Commands,
      wrappers and overrides of reserved runtime, session and Network
      settings are refused before launch.
- [x] When a person provides launch arguments, Guild accepts the reviewed
      value forms for `--model`, `--provider`, `--models` and `--thinking`.
      It refuses malformed options, free positional input and flags that
      change the launch mode or session storage before starting Pi. Native
      project trust and workflow task initiation still use their existing
      paths.
- [x] When Usage opens from a focused Pi pane with an exact session binding,
      it shows that conversation's cumulative input, output, cache read and
      cache write tokens and its estimated USD cost when known. A different
      pane or conversation invalidates the displayed result. Missing data
      has its own state, distinct from a reported zero.
- [x] When the local source is unavailable, changing or mismatched, Usage
      has no values for that conversation until an exact result is available.
      Refresh leaves the window responsive. Pi Usage displays session
      totals without account allowance, reset windows or credential access.

## Design

Reuse the Launch command row and its fields. Interpret Pi's prefix as
literal environment assignments inside the existing launch path. Inserting
a shell or a process wrapper could break the link between the PTY owner,
the runtime lease and the first Pi binding. Reserve runtime selectors such
as PATH, HOME, and XDG data and config paths, dynamic linker, Node, Guild and
Pi ownership variables, and Network's proxy keys. Settings options take
separate values. An explicit workflow model takes precedence over the
Settings provider and model, and explicit workflow thinking takes
precedence over Settings thinking. With no explicit option for a restored
choice, native Pi reads the model or thinking level from the saved branch.
An existing Pi live-delivery receipt keeps its request identity when these
next-launch settings change. Startup deliveries keep the launch options in
their identity.

Read a bounded snapshot of the live binding's exact JSONL transcript on
one background worker. Validate the header against the native ID and
canonical original worktree. Accept results only for the same focused pane,
owner runtime and generation, and bound file. While the card is open, check
again about every two seconds and reuse an unchanged snapshot by file identity,
size and timestamps. The accepted checkpoint pins the device and inode even
after a failed read. Refresh rereads the file. Pi gestures ask only for local
usage. Count assistant, tool result, standalone usage, compaction and branch
summary records across the saved tree as Pi 1.7.0 does. Show the estimated cost
only when all counted usage records supply it.

The boards are on **Guild — Screens → Proposals**, page
`f8703b5a-600a-8013-8008-faa7b6c797d7`. The Settings board is
`811aeb02-1724-80c0-8009-04495c3c652a`. The Usage totals and empty-state
boards are `811aeb02-1724-80c0-8009-04495c70a37d` and
`811aeb02-1724-80c0-8009-044a005ab447`. [Penpot workflow](../docs/penpot.md)

## Plan

1. [x] Obtain approval for the Settings and Usage boards. Review the launch
   grammar, environment ownership and candidate read-only usage source.
2. [x] Pin allowed and refused launches with tests. Wire the Pi row and
   settings into native launch, then verify saved values, fresh launch and
   exact managed reopen in a disposable window.
3. [x] Pin usage totals and identity changes with tests. Connect the worker
   and Pi Usage UI, then compare real Pi totals against a deterministic
   local-model session and exercise missing data and scope changes.
4. [ ] Run the project checks and review. Compare the window with the
   approved boards, update the changelog, and sync the Penpot Library and
   Screens as directed by the project's design workflow.
5. [x] Record lasting launch and usage rules in decision 60.

## Checks

The existing native Pi integration already passed end-to-end Network checks
for Direct, Proxy and Follow policy. A Pi-originated Terminal Job ran through
Guild, retained its exit code and receipt, reopened its output, and refused
reuse of the request ID with a different descriptor. These are baseline
checks for existing behavior.

The Settings checks launched native Pi with a literal Unicode environment value
and a thinking option, then reopened the exact managed conversation with those
settings. A reserved environment variable was refused before launch. Direct,
Proxy and Follow were exercised with a configured Pi prefix. The Settings
review findings were addressed.

Usage history tests cover all five native usage sources across branches,
known zero and unknown cost, exact file identity and worktree, incomplete
writes, duplicate entries, and replacement of a cached transcript. The
desktop fixture exercises delayed readings across focus and generation changes.

The isolated native run on `08f890c` opened Pi, delivered a prompt through a
local model and reopened the same conversation in its next managed generation.
Tabs & agents exposed the Pi fields through the native Settings sidebar.
Stock Pi 1.7.0 RPC and the rendered card agreed on recorded token counts and
estimated cost after the fresh launch, restore and a turn on another branch.
The first turn showed 1,160 input, 257 output, 71 cache read and 76 cache write
tokens and $0.2191. A record with unknown cost preserved the accumulated token
counts and hid the price. Pi's `/new` showed the empty state. An atomic
replacement with the same session header was refused on both the periodic
check and manual Refresh.

The Settings row matched the approved position and fields. Its argument hint
includes the supported provider option. The Usage card matched the 22-point
metric rows, four-decimal USD presentation, empty state and shared All
providers section. Formatting, Clippy and workspace boundaries passed.
Workspace test results and Penpot promotion are pending.

## Limits / non-goals

Account quotas, provider-specific allowance requests, executable prefixes and
changes to Network or Terminal Jobs are outside this proposal.

## Context

[Managed live input](GLD-091-pi-session-integration.md) ·
[Managed resume](GLD-092-pi-managed-resume.md) ·
[Pi session statistics](https://docs.pi.dev/latest/rpc-commands#get_session_stats)
