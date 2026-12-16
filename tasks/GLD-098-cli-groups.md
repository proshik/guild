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

- [ ] Use group list, show, create NAME PATH..., add GROUP PATH..., remove GROUP PATH..., rename GROUP NAME, dissolve GROUP and move GROUP --to WORKSPACE_ID, plus repo move PATH --to WORKSPACE_ID. Each command accepts --json. Instructions include examples. Group selection accepts a stable ID or an unambiguous exact name. Workspace selection follows the existing CLI rules. Group check and session new --group stay compatible.
- [ ] Membership uses the identities of repositories already opened in the selected workspace. All worktrees of an identity stay together. Validate the entire batch before making changes. Preserve existing reparenting, last-member removal and separate folder release rules. Dissolve keeps member repositories open.
- [ ] A group move preserves its ID, name, membership, folder binding and group state. Member worktrees and the opened bound folder travel with live and saved tabs and sessions. The active workspace stays selected and paths stay unchanged. Restart preserves the result.
- [ ] Refuse the entire move if the destination has any opened worktree of a member repository, a conflicting folder binding or a conflicting folder root. Validate caller and move eligibility before changing seats or state.
- [ ] A standalone repository move transfers its opened roots and seat state, leaves it ungrouped in the destination and rejects conflicts. Managed task placement observes existing scoped caller rules.
- [ ] Exercise the built CLI against isolated running Guild state using disposable repositories, including real argv with spaces and Unicode, JSON, rejected batches, conflicting worktrees, an open bound folder, retained tab or session and restart.

## Design

Route typed requests through the owning window. Resolve paths to opened repository identities there. Use the existing Desk for membership and the column's workspace migration for seat state. Check destinations at repository identity and folder level before entering the migration path. Keep UI commands on their existing behavior.

## Plan

1. [ ] Pin CLI routing and model acceptance with failing tests. Add the protocol and window routing with shared membership and move behavior.
2. [ ] Verify conflict, batch, state and caller cases. Exercise the new CLI and real window using isolated state. Run affected suites and review the change.
3. [ ] Record the workspace migration rule in decisions and add usage and release notes.

## Checks

CLI and session suites, targeted desktop coverage, repository checks and the isolated window scenario above.

## Limits / non-goals

Scope is CLI and existing window state. UI controls, settings, filesystem relocation and publication are outside the task.

## Context

The existing group check and session new --group commands use the window's project group model. The column already moves repository seats between workspaces.
