---
id: GLD-013
title: Keep sessions running after the window closes — a setting and a menu bar item
kind: feature
status: backlog
priority: 3
component: desktop
depends_on: [GLD-012]
touches:
  - crates/server/**
  - scripts/bundle.sh
  - justfile
  - crates/session/src/settings.rs
  - crates/desktop/src/root/quit.rs
  - crates/desktop/src/root/settings.rs
  - crates/desktop/src/view/settings/**
  - crates/desktop/src/system.rs
  - crates/desktop/src/system/**
  - crates/desktop/src/i18n/**
harness: any
reviews: {spec: 0, code: 2}
created: "2026-11-07"
---

## Goal

In experimental server mode the server owns sessions. A setting controls how
long it keeps agents and terminals running after the last interactive client
detaches, including an option to never stop automatically. A macOS menu bar
item shows that the local `guild-server` is running, with or without an open
window. From it, the person can open Guild on that same server or stop the
server after confirming which work would end.

For remote access (GLD-065, GLD-066), another machine can reach this Mac's
sessions with no window open here while the server is still running and the
Mac is awake. While any agent is working, the server also keeps the Mac from
idle sleep.

## Acceptance

- [ ] WHEN no shutdown policy has been saved THEN GLD-011's 60-second grace
      remains the default. The person can choose 1 minute, 1 hour, 1 day, a
      positive custom duration (including hours or days), or **Never**. The
      choice is saved across Guild launches. Standalone starts no server or
      helper; `cmd-q` retains its confirmation for interrupted work.
- [ ] WHEN the last interactive client detaches and a finite timeout is
      selected THEN the server keeps its sessions running until the timeout
      expires, then shuts down through the existing guarded drain. A qualifying
      interactive reattach before expiry cancels the timer; the next last
      detach starts a full interval. A one-shot CLI, hook or job does not
      cancel or extend the timer.
- [ ] WHEN **Never** is selected and the last interactive client detaches THEN
      there is no idle shutdown deadline. The server and its sessions keep
      running with no window open, and the person can still stop the server
      explicitly.
- [ ] WHEN the local `guild-server` is running THEN the macOS menu bar item
      shows that it is running, whether or not a desktop window is open and
      regardless of the keep-running setting. WHEN the server stops THEN
      the item disappears. The setting controls the server's lifetime, not
      whether a desktop window opens or whether a running server is shown.
- [ ] WHEN the person chooses **Open Guild** in the menu bar item THEN Guild
      brings the window already connected to that server to the front, or,
      if no such window exists, launches `guild-desktop` and connects it to
      the same server instance. Neither path starts a second server or
      restarts live sessions. When Guild is reopened, every tab comes back
      with its exact screen and status.
- [ ] WHEN the person chooses Stop in the menu bar item THEN a confirmation
      lists the sessions and jobs that would end, including admitted launches
      (working agents first). A confirmed stop compares the boot and inventory
      revision while closing admission. WHEN work starts or changes before
      confirmation THEN no work is stopped on the old confirmation; the
      person sees the current list and decides again.
- [ ] WHEN any agent is working THEN the server holds a no-idle-sleep power
      assertion (an `IOPMAssertion`, as `caffeinate -i` takes), and WHEN
      every agent rests THEN it is released; a closed lid on battery is not
      covered (*Limits*).
- [ ] The menu bar item is the signed macOS accessory helper inside the same
      Guild.app. WHEN it exits THEN the server is not stopped; WHEN the
      exact server boot ends THEN the helper removes its item and exits.
      Open Guild attaches to that boot or reports it gone, with no restart.
      AppKit stays in the helper's platform code, outside the core.
- [ ] `CHANGELOG.md`; the settings row, the menu bar item and the stop sheet
      designed in Penpot and approved before they are coded (`docs/penpot.md`).

## Checks

- Tests first for the default, a saved custom duration, expiry after the last
  interactive detach, reattach cancelling and resetting the timeout, one-shot
  traffic not extending it, and **Never** keeping even an empty server alive
  until explicitly stopped. Test the power assertion too. In the Stop test,
  admit a job after capturing the inventory: the stale confirmation must leave
  both old and new work running until reconfirmed. Run `just check`.
- The assertion seen held by the server's PID (`pmset -g assertions`) while
  a stand-in agent works, and gone once it rests.
- A dev-window check: with the default timeout and the server running, verify
  the macOS menu bar item is visible. Choose **Open Guild** while the connected
  window exists and verify it comes to the front. Choose **Never**, quit the
  desktop with a stand-in agent still reporting, and
  verify the item remains visible with no desktop window. Choose **Open
  Guild** again and verify that the desktop reconnects and every tab's exact
  screen and status are restored. For both opens, compare the server and
  live session identities before and after: no second server starts and no
  live session restarts. Choose Stop from the menu, confirm it, and verify
  that the server stops and the item disappears.

## Limits / non-goals

- **Launch at login is not part of this task** — an optional later item.
- **Not here:** remote connection — GLD-065 and GLD-066. Out of scope
  altogether: surviving a server crash (a crash ends the sessions); files
  and git on the server (language servers: GLD-100); a TUI editor.
- Keeping a Mac awake with its lid closed on battery, and any change to the
  person's energy settings.

## Context

- GLD-010 (lifetime and menu bar decisions), GLD-011, GLD-012.
- `root/quit.rs`, `closing.rs` — what `cmd-q` asks today.
- `docs/decisions.md` — decision 61: keep-running changes lifetime, not
  ownership.
