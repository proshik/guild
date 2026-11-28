---
id: GLD-084
title: Browse and read exact Pi conversations
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-083]
touches:
  - crates/session/src/history.rs
  - crates/session/src/history/**
  - crates/session/src/transcript.rs
  - crates/session/src/harness/**
  - crates/session/tests/**
  - crates/desktop/src/root/history.rs
  - crates/desktop/src/root/history/**
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/resume_handoff.rs
  - crates/desktop/src/root/sessions.rs
  - crates/desktop/src/root/start.rs
  - crates/desktop/src/root/start/**
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/tests/**
  - docs/decisions.md
  - tasks/GLD-084-pi-history-and-restore.md
harness: any
reviews: {spec: 0, code: 2}
created: "2026-11-28"
---

## Goal

Show Pi conversations in existing worktree history, read the bound conversation
through `guild agent read`. GLD-082 qualified read-only access. Offer native
restore only if a later investigation establishes writer exclusion.

## Acceptance

- [ ] History shows saved Pi conversations belonging to that worktree,
      including sessions started outside Guild and supported custom storage.
      The session header establishes worktree identity even when two paths
      map to the same storage directory. Reading and indexing run off the
      window's thread and leave Pi data unchanged.
- [ ] `guild agent read SESSION --last N` resolves the saved Pi identity
      for that Guild session and reads assistant text from the active branch.
      With two conversations in one worktree, or with branches in the
      same transcript, the answer comes from the selected conversation
      and branch. Failure to resolve either gets an explicit refusal.
- [ ] History entries offer read-only access. Ordinary `guild session resume`
      and automatic desktop or workspace restore report Pi restore as
      unavailable. They retain the selected record and never create a
      replacement conversation or start another harness.
- [ ] Prior Claude Code, Codex and OpenCode records and historical
      selections still load and reopen through their existing paths.

## Design

Use the versioned Pi session header and, where the qualified format allows
it, its entry-parent links to project the active branch. Treat an ID and
a validated file location as parts of the same session identity. Limit
reads and handle partial writes, unsupported versions and malformed files.
GLD-082 found that Pi accepts a second writer, and its managed launcher
hides session arguments from macOS process inspection. A process census and
a preflight path check alone cannot establish a write lease.

Leave write access unavailable across automatic restore
(`root/tabs.rs::restore_tab` and `continue_or_forget`) and explicit history
and CLI reopen (`reopen_with`). Any later restore implementation must
revalidate the exact transcript, worktree and ownership at launch.

## Plan

1. Use sanitized real Pi files from GLD-082 to pin versioned parsing, worktree
   matching and active branch projection.
2. Reuse the history and transcript entry points. Pin Pi restore refusal
   and record retention at all entry points.
3. Check mixed history and persisted state in an isolated build. Apply the
   existing history design and obtain Penpot approval before any visual
   change. Update Unreleased, run `just check` and complete code review.
   Record any lasting rule in the decisions log or state here that none arose.

## Checks

Use two real Pi conversations in one worktree plus a second worktree. Include
a forked or switched branch, custom storage, an incomplete final entry, a
removed or replaced session file and an external Pi writer. Check history,
read and restore refusal. Repeat with a missing file and an existing
writer during restart and workspace change, and verify record retention.

## Limits / non-goals

Writable restore requires its own evidence and a follow-up task. GLD-085
can investigate exact ownership and managed input separately.

## Context

[Pi sessions](https://docs.pi.dev/latest/sessions) ·
[Pi session format](https://docs.pi.dev/latest/session-format) ·
[Guild traps](../docs/traps.md)
