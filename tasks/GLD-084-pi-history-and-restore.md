---
id: GLD-084
title: Browse and read exact Pi conversations
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-083]
touches:
  - CHANGELOG.md
  - README.md
  - crates/cli/src/main.rs
  - crates/cli/tests/cli.rs
  - crates/desktop/src/i18n/**
  - crates/desktop/src/start.rs
  - crates/desktop/src/view/start.rs
  - crates/desktop/src/view/column/sessions_tests.rs
  - crates/session/src/command.rs
  - crates/session/src/history.rs
  - crates/session/src/history/**
  - crates/session/tests/**
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/start.rs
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

- [x] History shows saved Pi conversations belonging to that worktree,
      including sessions started outside Guild and supported custom storage.
      The session header establishes worktree identity even when two paths
      map to the same storage directory. Reading and indexing run off the
      window's thread and leave Pi data unchanged.
- [x] `guild agent read SESSION --last N` resolves the saved Pi identity
      for that Guild session and reads assistant text from an unambiguous saved branch.
      With two conversations in one worktree, or with branches in the
      same transcript, the answer comes from the selected conversation
      and saved branch when it can be proved. Ambiguous trees get an explicit
      refusal.
- [x] History entries offer read-only access. Ordinary `guild session resume`
      and automatic desktop or workspace restore report Pi restore as
      unavailable. They retain the selected record and never create a
      replacement conversation or start another harness.
- [x] Prior Claude Code, Codex and OpenCode records and historical
      selections still load and reopen through their existing paths.

## Design

Approved on 2026-11-28 in Guild — Screens, Proposals page
`f8703b5a-600a-8013-8008-faa7b6c797d7`. Recent board
`2fa65ea8-44b8-8069-8009-040b9b61747e`, transcript board
`2fa65ea8-44b8-8069-8009-040bb2269d71`. The approval authorizes code in
this worktree. The plan keeps independent review and integration with the
parent session.

The Recent row shows the Pi mark and uses Read ↵. Recent shows a Pi chip
whenever Pi rows exist. Mouse and Enter open the selected conversation in
the Start pane. The card shows its title, Pi · Read only, and scrollable
literal You/Pi text. Close and Escape return to the selected row. Loading,
empty and failure states keep the close control.


Use the versioned Pi session header and, where the qualified format allows
it, its entry-parent links to identify the sole saved branch. Treat an ID and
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
   matching and sole saved branch projection.
2. Reuse the history and transcript entry points. Pin Pi restore refusal
   and record retention at all entry points.
3. Check mixed history and persisted state in an isolated build. Apply the
   existing history design and obtain Penpot approval before any visual
   change. Update Unreleased, run `just check` and complete code review.
   Record any lasting rule in the decisions log or state here that none arose.

## Implementation

The reader accepts v3 headers with Pi session IDs and checks canonical
original CWD.
It limits reads to 16 MiB and ignores bytes after the final newline.
Indexing opens at most 2,048 entries per directory and reads up to 64 KiB
per candidate for its header and title. Default buckets, an inherited
absolute `PI_CODING_AGENT_SESSION_DIR`, absolute `sessionDir` in Pi's
agent and worktree settings, and exact files Guild previously bound are
available for discovery. `PI_CODING_AGENT_DIR` locates the agent store.
An arbitrary external `--session-dir` is discoverable only if independently
configured or observed by Guild. Relative and tilde-based directory settings
are outside the supported discovery subset.

Pi 1.7.0 and current source assign the last entry as the leaf when loading
a saved file. `branch()` and `resetLeaf()` change only memory until an
append. A linear saved tree is readable. A persisted tree with multiple
branches is refused because Guild cannot prove the selected branch. A replacement with a
different ID or worktree is refused. A historical rewrite that keeps the
same ID, path and worktree retains the same observable identity.
Decision 60 records the boundary.

## Checks

Use two real Pi conversations in one worktree plus a second worktree. Include
a forked or switched branch, custom storage, an incomplete final entry, a
removed or replaced session file and an external Pi writer. Check history,
read and restore refusal. Repeat with a missing file and an existing
writer during restart and workspace change, and verify record retention.

### Observed checks

- The session regression covers distinct sessions and a colliding CWD bucket,
  absolute configured storage, a partial final write, exact UUID and CWD
  checks, a fork with no persisted branch selection, and a missing file.
- An isolated Pi 1.7.0 fixture used a deterministic localhost SSE provider.
  External print-mode sessions wrote the default store and the environment
  store. Guild-launched sessions used a third directory passed by their
  wrapper. The two same-worktree records returned different mock replies
  via `guild agent read --last 1 --json`.
- Restart retained both records and left both tabs closed. One file was
  present and one was missing. Exact read still worked for the present
  file, and CLI restore refused both. A replacement at the bound path
  with a different UUID was refused.
- An external Pi 1.7.0 RPC fixture appended a second turn, then used its
  extension API to navigate to the first reply without changing the JSONL.
  Appending an alternate turn persisted the divergence. Guild refused
  to guess a branch and refused restore while the external writer stayed
  open. Switching to another workspace and restarting Guild while that
  writer remained open kept both records without restoring their tabs.
- The native dev window showed the two external rows and the Pi chip with
  no real tab. Mouse and Enter opened the selected card. Escape and the
  close control returned to the highlighted row. A 110-line assistant
  message scrolled under the fixed card header and rendered angle brackets
  literally. Screenshots were compared with the approved boards.
  The first gesture attempt triggered the default Codex tile before the
  history row was focused. It exited in the isolated fixture with no
  credentials or provider access. The successful run put only Pi on the
  fixture's harness PATH.
- `just test-headless` and the 23 desktop Start integration tests passed.
  `just check` passed formatting, lint and boundaries. Its first workspace
  run failed on ordering two Working sessions in the existing Sessions
  column test. That test passed on an immediate isolated retry and the
  subsequent full `just check` passed.

### First independent review

- The shared read/index opener already used `O_NONBLOCK | O_NOFOLLOW`
  followed by descriptor metadata. A regular file, final symlink and FIFO
  regression passed before and after the review corrections.
- Recent now carries the file path and exact saved ID together. Replacing a
  file found only through a binding cannot introduce a different conversation.
  A file found independently in the configured store still qualifies by its
  own header. The regression reproduced the stale-binding admission first.
- The installed Pi 1.7.0 `assertValidSessionId` accepts ASCII alphanumerics
  at both ends and allows period, underscore and hyphen inside. Recent and
  read now accept that grammar and require exact matches. Guild-owned launch
  bindings retain their UUID check. The regression reproduced rejection of
  a valid custom ID first and covers prefix refusal and malformed IDs.
- The independent SessionManager probe observed byte-identical JSONL on
  `branch(base)`. Reopening selected the last persisted leaf, which differed
  from the in-memory selection. Guild names its positive result the sole
  saved branch and reports when it cannot prove the selected branch.
- Five Pi history tests, four CLI read tests, 23 Start tests, formatting,
  workspace lint and boundaries passed. Real Pi 1.7.0 ran only against the
  local mock. It wrote `Trace.v1_local-2` under `--session-id`, and the
  isolated Guild window showed the external conversation and reply in
  Recent's card. In the first UI attempt, the commit panel kept arrow
  focus and Enter opened an idle fixture Pi tab. The successful attempt
  clicked the external row directly and verified that no Guild session
  was created by the gesture. Exact CLI reads, replacement refusal,
  branch refusal and restart retention passed in the same live run.

### Final independent review

The final independent review confirmed that all three findings were resolved
and reported no blockers. The parent session ran
`GUILD_NO_GLOBAL_HOOKS=1 just check` on final code `2691a37`. It exited 0.
The desktop library passed 1,188 tests, desktop integration passed 1,554,
and session integration passed 640. There were zero failures, and the
standard ignored tests remained ignored.

## Penpot after merge

Guild — Library now shows the Pi filter chip and a highlighted Pi row with
`Read ↵` in `start / body history`. The new `transcript / card` component
shows a title, Pi read-only label, close control, and plain-text messages
attributed to You and Pi. Server PNG exports verified both components.

Guild — Screens relinks `Start screen — with history` to the updated
Library body. The new `Start screen — Pi transcript` board uses that body
and the linked Library transcript card. The card sits above the selected
row, as in the isolated native window. Server PNG exports verified the
two 1180 × 760 screens. Removed both approved Pi-history proposals after
verifying the saved screens.

Both live token catalogs match `python3 -I scripts/penpot-tokens.py .`
by count and FNV-1a hash. Common has 541 tokens (`d290bc98`), Light has 74
(`c8726182`), and Dark has 74 (`56a32fc0`).

## Limits / non-goals

Independent code review and integration are owned by the parent session.
The native checks did not capture the transient loading or empty state.

Writable restore requires its own evidence and a follow-up task. GLD-085
can investigate exact ownership and managed input separately.

## Context

[Pi sessions](https://docs.pi.dev/latest/sessions) ·
[Pi session format](https://docs.pi.dev/latest/session-format) ·
[Pi 1.7.0 session manager](https://github.com/earendil-works/pi/blob/v1.7.0/packages/coding-agent/src/core/session-manager.ts) ·
[Current session manager](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/src/core/session-manager.ts) ·
[Guild traps](../docs/traps.md)
