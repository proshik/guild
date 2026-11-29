---
id: GLD-011
title: Session server owns terminals; the window attaches to them
kind: feature
status: backlog
priority: 3
component: server
depends_on: [GLD-009, GLD-010]
touches:
  - crates/server/**
  - crates/terminal/**
  - crates/desktop/src/terminal/**
  - crates/desktop/src/root/sessions.rs
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/src/root/settings.rs
  - crates/desktop/src/view/settings/**
  - crates/desktop/src/i18n/**
  - crates/session/src/**
  - Cargo.toml
  - Cargo.lock
  - scripts/check-boundaries.sh
  - justfile
  - AGENTS.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-11-07"
---

## Goal

The first, terminal-only slice of the
[GLD-010 rollout](GLD-010-session-server-design.md#desktop-rollout-agreed).
One Guild.app and one UI use the same GLD-009 terminal core in both modes.
Standalone mode keeps the current embedded owner. In experimental server
mode, a headless process owns each terminal's PTY, child process,
authoritative screen and OSC 7501 records. The same terminal tab draws from
the server's snapshot and change stream and sends input through it.

Harness bookkeeping (the board, hooks, IDE) and terminal jobs stay where
they are until GLD-012. The `guild` CLI still talks to the window; its move
to the common server API is GLD-014. GLD-010 may re-scope this slice.

## Acceptance

- [ ] WHEN a new or existing install has no mode setting THEN the desktop
      starts in standalone mode, without starting or requiring `guild-server`.
      An ordinary update neither switches the mode nor breaks the standalone
      path, including on upgrade from a build with no mode setting.
- [ ] WHEN the desktop starts in explicitly selected experimental server mode
      THEN the window starts or attaches to the server for its state directory
      through the versioned handshake and names that server in its logs and
      in `guild` output answered by the window. Features not available in
      this mode are identified as unavailable; their operations are not sent
      to the other backend.
- [ ] WHEN server startup, handshake or attach fails THEN the
      desktop explains the failure and offers an explicit return to
      standalone on the next launch, even when no server connection is
      available. It does not silently start the embedded backend.
- [ ] WHEN the person switches modes in either direction THEN the change takes
      effect only on the next desktop launch. No live PTY or screen moves
      between owners. If the switch would interrupt work, confirmation names
      the affected live sessions; cancelling leaves the working mode and
      owners unchanged. Returning to standalone does not silently stop
      sessions the server still owns or restore duplicates of them.
- [ ] WHEN the desktop switches to server mode and back THEN settings,
      projects, layout and saved conversations are still readable. Shared
      state is not irreversibly changed in a way that prevents standalone
      rollback, including when the server cannot be reached.
- [ ] WHEN a terminal tab is opened THEN its selected backend owns the PTY
      and process, and the tab works as today (typing, paste, resize,
      selection, find, scrollback, links).
- [ ] WHEN the window detaches and reattaches in server mode while the same
      server runs THEN the screen, scrollback, OSC 133 marks, hyperlinks and
      the OSC 7501 record are exactly as they were, from a snapshot plus the
      changes after its sequence number. This is not a cross-mode restore.
- [ ] WHEN a client is slow or stops reading THEN the PTY reader keeps
      reading and the program never blocks on it; the client catches up by a
      new snapshot.
- [ ] WHEN the last client leaves THEN the server ends after the decided
      grace and its children are reaped (no keep-running yet — GLD-013).
- [ ] The server crate links no GPUI, guarded by `just boundaries`.
- [ ] WHEN the same output stream is measured before and after the move, in
      a release build (a large `cat`, a build's output) THEN both numbers are
      in the commit body, and the extra process and socket between the PTY
      and the screen do not eat the release build's output speed.

## Checks

- Test both modes. Cover new installs and upgrades without a setting:
  standalone works without starting or requiring a server. With explicit
  opt-in, check startup, an ordinary update that preserves the selection,
  and unavailable features without cross-backend routing. Exercise server
  launch, handshake and attach failures and explicit standalone rollback with
  no server connection. Exercise restarts in both directions, including
  confirmation and cancellation with live sessions. Check that sessions
  still owned by the server are neither stopped unexpectedly nor duplicated,
  and that settings, projects, layout and saved conversations survive the
  round trip.
- Tests first in crates without GPUI: protocol handshake and versions,
  snapshot + stream equivalence (screen after replay = screen in the server),
  the slow-client case and child reaping on server exit.
- The output-throughput measurement above, release build, one and the same
  stream before and after: today's release build is eight times faster on
  output, and the extra hop must not eat it (large frames, no intermediate
  copy).
- `docs/traps.md`, the terminal section, read before touching the reader loop.
- `just check`; in an isolated dev window, check a shell and an agent session
  through a stand-in program (no provider) in both modes. Check exact reattach
  after a window reload in server mode and a return to standalone without a
  working server connection.

## Limits / non-goals

- **Not here:** remote connection — the ssh bridge is GLD-065 and the
  remote-machine window GLD-066; this task's protocol carries the generation
  and capabilities they rely on. Out of scope altogether: files, git, search
  and buffers on the server (language servers: GLD-010); a TUI editor; surviving a server crash;
  launch at login.
- No change to how harnesses are launched or resumed beyond where the PTY
  lives.
- The server-default change and later retirement of the mode flag and
  embedded backend are not part of this slice. Neither are GLD-013's
  keep-running behavior, the common server API, TUI or ACP Chat.
- New visible settings and states, including any new failure or switch
  states, follow the [Penpot process](../docs/penpot.md#the-process-for-a-visible-change)
  and need approval before code. Reusing an existing notice without changing
  its design does not need a new mockup.
- Up to one spec and two code review rounds, `codex-only` profile.

## Context

- GLD-010's Design and Plan sections.
- `docs/runtime-ownership.md` — "Process lifetime", "Bounded transport
  ownership"; `docs/traps.md` — the terminal section.
