---
id: GLD-098
title: Manage project groups and workspace placement from the CLI
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - crates/cli
  - crates/session/src/command.rs
  - crates/session/src/desk.rs
  - crates/session/src/project_group.rs
  - crates/session/tests/all/project_group.rs
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/native_preview/tree_occurrences.rs
  - crates/desktop/src/root/appearance.rs
  - crates/desktop/src/root/find_in_files/parity_tests.rs
  - crates/desktop/src/root/history/surface_tests.rs
  - crates/desktop/src/root/lsp.rs
  - crates/desktop/src/root/speed_search/tests.rs
  - crates/desktop/src/view/menu/commit_tests.rs
  - crates/desktop/src/view/settings/action_bar_tests.rs
  - crates/desktop/src/root/command
  - crates/desktop/src/root/column.rs
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/src/root/files.rs
  - crates/desktop/src/root/diff.rs
  - crates/desktop/src/root/annotate.rs
  - crates/desktop/src/root/settings.rs
  - docs/decisions.md
harness: codex
reviews: {spec: 1, code: 2}
created: "2026-12-16"
---

## Goal

Manage the window's existing project groups and change workspace placement from Guild's CLI.

## Acceptance

- [x] Use group list, show, create NAME PATH..., add GROUP PATH..., remove GROUP PATH..., rename GROUP NAME, dissolve GROUP and move GROUP --to WORKSPACE_ID, plus repo move PATH --to WORKSPACE_ID. Each command accepts --json. Instructions include examples. Group selection accepts a stable ID or an unambiguous exact name. Workspace selection follows the existing CLI rules. Group check and session new --group stay compatible.
- [x] Membership uses the identities of repositories already opened in the selected workspace. All worktrees of an identity stay together. Validate the entire batch before making changes. Preserve existing reparenting, last-member removal and separate folder release rules. Dissolve keeps member repositories open.
- [x] A group move preserves its ID, name, membership, folder binding and group state. Member worktrees and the opened bound folder travel with live and saved tabs and sessions. The active workspace stays selected and paths stay unchanged. Restart preserves the result.
- [x] Refuse the entire move if the destination has any opened worktree of a member repository, a conflicting folder binding or a conflicting folder root. Validate caller and move eligibility before changing seats or state.
- [x] A standalone repository move transfers its opened roots and seat state, leaves it ungrouped in the destination and rejects conflicts. Managed task placement observes existing scoped caller rules.
- [x] Exercise the built CLI against isolated running Guild state using disposable repositories, including real argv with spaces and Unicode, JSON, rejected batches, conflicting worktrees, an open bound folder, retained tab or session and restart.

## Design

Route typed requests through the owning window. Resolve paths to opened repository identities there. Use the existing Desk for membership and the column's workspace migration for seat state. Check destinations at repository identity and folder level before entering the migration path. Keep UI commands on their existing behavior.

## Plan

1. [x] Pin CLI routing and model acceptance with failing tests. Add the protocol and window routing with shared membership and move behavior.
2. [ ] Verify conflict, batch, state and caller cases. Exercise the new CLI and real window using isolated state. Run affected suites and review the change.
3. [x] Record the workspace migration rule in decisions and add usage and release notes.

## Checks

The CLI suite checks literal argv, JSON and window routing. The session suite
checks the different-worktree, folder-root and folder-binding conflicts. The
desktop command regression checks batch refusal, managed caller restrictions,
and the saved strip and retained session of an unvisited workspace moved into
the active workspace.

Build both binaries and assemble the test bundle with `scripts/bundle.sh`.
Use the bundled CLI and production window with temporary `GUILD_STATE_DIR`
and disposable Git repositories. Seed the existing bound-folder record and
saved tabs while the fixture is stopped. Restart to open the saved shell and
file tabs before moving, then restart again and verify the same group ID,
binding, repository paths, session and destination tabs. Compare Git HEADs
and checkout inodes before and after the move.

The isolated bundled scenario, the CLI and session suites, and the desktop
workspace-seat regression passed. The broader desktop runs reported failures
in the existing shell integration and branch update tests. Independent review
remains pending.

## Limits / non-goals

Scope is CLI and existing window state. UI controls, settings, filesystem relocation and publication are outside the task.

## Context

The existing group check and session new --group commands use the window's project group model. The column already moves repository seats between workspaces.
