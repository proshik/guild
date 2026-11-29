---
id: GLD-024
title: "Resolve a text merge conflict in the window and mark it resolved"
kind: feature
status: backlog
priority: 1
component: desktop
depends_on: []
touches:
  - crates/desktop/src/changes.rs
  - crates/desktop/src/file_tab.rs
  - crates/desktop/src/root/files.rs
  - crates/desktop/src/root/changes.rs
  - crates/desktop/src/view/changes.rs
  - crates/desktop/src/diff_tab.rs
  - crates/desktop/src/diff_tab/**
  - crates/desktop/src/git.rs
  - crates/desktop/src/git/conflict.rs
  - crates/desktop/src/git/read_budget.rs
  - crates/desktop/src/lib.rs
  - crates/desktop/src/i18n/**
  - crates/desktop/tests/all/git_writes.rs
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-11-07"
---

## Goal

Open a conflicted file, combine the versions, save, and explicitly mark it
resolved. Today an unmerged file is shown and refused for commit
(`changes.rs`, `EligibilityError::Conflict`) but cannot be resolved in Guild.
The user approved the comparison and saved-result proposals on 2026-11-29.

## Acceptance

- [x] Opening a supported unmerged text file from Changes shows the editable
      working-tree result. Previous and next navigate between conflict blocks.
- [x] An optional comparison above the editor shows the current and incoming
      sides of the active block. Taking either side replaces only that block,
      and Undo restores it. Manual edits can combine the sides.
- [x] Cmd+S saves without staging. Mark resolved stages only the saved result
      for the named path. It is disabled while the editor has unsaved changes.
- [x] If the saved result still contains conflict markers, Mark resolved asks
      for explicit confirmation, with Return to editor as the default.
- [x] A changed merge, index entry, or on-disk file invalidates the pending
      action. Refusal leaves the current editor content available.

## Design

The approved [Penpot proposals](https://design.penpot.app/#/workspace?team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7)
show comparison and the saved result. The editable result uses the full width.
A fixed toolbar holds conflict navigation, the comparison toggle, and Mark
resolved. Comparison is scoped to the active block. Use the existing editor
and Git worker ownership. The resolve action needs a named, guarded Git write
under decisions 21 and 30. Prepare the draft with Git's check-in conversion
and index-backed attributes before taking the live index lock. Publish only
the selected path's resolution, after fresh worktree, merge and index checks.
Ambiguous delimiter lines require manual editing. An ineligible conflict
retains the existing HEAD comparison.

## Plan

1. Add failing tests for the text cases and a real merge fixture for the
   guarded index write. Implement validation and the named write.
2. Add failing interaction checks for opening, navigation, replacement and
   Undo, saving, and explicit resolution. Connect the UI and Git worker.
3. Run the targeted checks and `just check`. Exercise the approved states,
   confirmation, and refusal in an isolated dev window. Record the lasting
   Git write rule in the decisions log and add the Unreleased changelog entry.

## Checks

- Tests first for each acceptance item; `just check`.
- A check in an isolated dev window (`just desktop-dev`) for what is drawn.

## Limits / non-goals

- Text files and a merge only; continue/abort, rebase/cherry-pick,
  rename/delete and binary are GLD-025.

## Context

- `crates/desktop/src/changes.rs:154-192, 245-282` (unmerged rows).
- `docs/decisions.md` — decisions 21 and 30.
