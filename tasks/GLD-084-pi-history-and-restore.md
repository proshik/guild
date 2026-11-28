---
id: GLD-084
title: Browse, read and restore exact Pi conversations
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
through `guild agent read`, and restore it in a native Pi terminal. The design
below is proposed pending agreement and the results of GLD-082.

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
- [ ] Opening an entry, using ordinary `guild session resume SESSION`, or
      restoring tabs after restart or workspace change uses the same exact
      preflight and restores the saved conversation in its own worktree. Missing,
      replaced or ambiguous history, a worktree mismatch and an existing
      or uncertain writer get an actionable refusal. A recovery attempt
      leaves the original session record intact and makes no replacement
      conversation or fallback harness. Automatic restore keeps the retained
      record available to reopen after the refusal is resolved.
- [ ] Prior Claude Code, Codex and OpenCode records and historical
      selections still load and reopen through their existing paths.

## Design

Use the versioned Pi session header and, where the qualified format allows
it, its entry-parent links to project the active branch. Treat an ID and
a validated file location as parts of the same session identity. Limit
reads and handle partial writes, unsupported versions and malformed files.
Validate the exact transcript at launch and require the existing writer
exclusion policy plus any Pi-specific witness qualified in GLD-082. Use
the Pi invocation proven to open an existing session without falling back
to a prefix match, fork or creation. Share the same preflight between
automatic restore (`root/tabs.rs::restore_tab` and `continue_or_forget`) and
the explicit history and CLI reopen path (`reopen_with`).

## Plan

1. Use sanitized real Pi files from GLD-082 to pin versioned parsing, worktree
   matching and active branch projection.
2. Reuse the history and transcript entry points. Pin exact restore and
   external writer refusal, then connect the qualified restore path to all
   three entry points.
3. Check mixed history and persisted state in an isolated build. Apply the
   existing history design and obtain Penpot approval before any visual
   change. Update Unreleased, run `just check` and complete code review.
   Record any lasting rule in the decisions log or state here that none arose.

## Checks

Use two real Pi conversations in one worktree plus a second worktree. Include
a forked or switched branch, custom storage, an incomplete final entry, a
removed or replaced session file and an external Pi writer. Check history,
read and explicit restore. Repeat the missing-file and concurrent-writer
cases during automatic restore on restart and workspace change, then
verify the retained records can be reopened when the conflict is resolved.

## Limits / non-goals

Ordinary restore reopens the native terminal. Prompt-bearing restore and
programmatic live input are covered by the research in GLD-085.

## Context

[Pi sessions](https://docs.pi.dev/latest/sessions) ·
[Pi session format](https://docs.pi.dev/latest/session-format) ·
[Guild traps](../docs/traps.md)
