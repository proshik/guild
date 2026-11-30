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
  - crates/desktop/src/main.rs
  - crates/desktop/src/lib.rs
  - crates/desktop/src/root/quit.rs
  - crates/desktop/src/root/workspaces.rs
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
  - scripts/bundle.sh
  - scripts/swap-guild.sh
  - .github/workflows/**
  - crates/desktop/src/update/**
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
the server's render snapshot and row deltas; it never reparses PTY output.
This is the first Desktop client of the ordered JSON-RPC protocol. The
[GLD-010 design](GLD-010-session-server-design.md#design) defines the owner,
startup/rollback fence, signed bundled server and safe update boundary.

Harness bookkeeping (the board, hooks, IDE), managed launch/resume and
terminal jobs become server capabilities only in GLD-012. The `guild` CLI
still talks to the window; its move to the common server API is GLD-014. The
old window endpoint reports the selected backend and must not route missing
features to embedded processes.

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
      sessions the server still owns or restore duplicates of them. An
      active or unverified runtime lease fences embedded restores; an
      offline recovery surface still allows selecting standalone.
- [ ] WHEN the desktop switches to server mode and back THEN settings,
      projects, layout and saved conversations are still readable. Shared
      state is not irreversibly changed in a way that prevents standalone
      rollback, including when the server cannot be reached.
- [ ] WHEN a terminal tab is opened THEN its selected backend owns the PTY
      and process, and the tab works as today (typing, paste, resize,
      selection, find, scrollback, links).
- [ ] WHEN the window detaches and reattaches in server mode while the same
      server runs THEN the screen, scrollback, OSC 133 marks, hyperlinks and
      the OSC 7501 record are exactly as they were, from a bounded consistent
      snapshot plus typed row and metadata changes. Verify cursor/modes,
      terminal queries answered once, alternate screen return and synchronized
      output. This is neither a parser checkpoint nor a cross-mode restore.
- [ ] WHEN a client misses a delta, stops reading or leaves a partial frame
      THEN bounded delivery recovers from a complete fresh baseline or
      disconnects that client. PTY reading and another client's RPC do not
      wait on the slow connection; no half-snapshot is promoted to live.
- [ ] WHEN two Desktop launches race or use alias paths to one state
      directory THEN one Desktop writer lease protects all shared state
      saves and one server claims the runtime lease and publishes its
      private endpoint. The losing Desktop raises the writer's window or
      reports it busy. The next writer reloads state after the first flushes;
      it can attach to the same live server without restoring duplicates.
- [ ] WHEN the endpoint is published without a client, or the sole
      interactive client detaches THEN a new qualifying attachment within
      60 seconds cancels shutdown; after expiry the server exits and reaps
      its groups before releasing the runtime lease.
- [ ] The bundled sibling `guild-server` is signed, verified for the target
      architecture and links no GPUI (`just boundaries`). WHEN an update or
      rollback would replace a bundle THEN defer if any server using that
      installation remains live or unverified. An explicit stop, once
      available, must cover the affected work of every such server. Keep
      a bundle-scoped launch fence across quiescence, swap and recovery,
      not just the lease of one state directory.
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
- Tests first without GPUI: generations and capabilities, malformed bounds,
  lost-response deduplication and expired epoch, real partial IO, exactly
  one live runtime across races, and teardown. Compare the whole client
  projection against the owner's after attach, resize, replay of retained
  deltas and forced resync. Use real disposable PTYs and synthetic VT fixtures.
  Race aliased Desktop starts and verify a successor does not overwrite a
  flushed change. Abort the first attach after endpoint publication and
  verify expiry with no interactive client. Test two state directories on
  one bundle, a launch racing the swap, and failed-swap recovery under the
  installation fence. Stopping one owner must not let the swap proceed.
- The output-throughput measurement above, release build, one and the same
  stream before and after: report throughput, attach/input responsiveness
  and memory bounds. Investigate any material regression before proposing
  a different negotiated codec; do not silently drop output or metadata.
- `docs/traps.md`, the terminal section, read before touching the reader loop.
- `just check`; in an isolated dev window check a shell and an agent-shaped
  stand-in terminal (no provider) in both modes. Do not advertise managed
  harness launch/resume as working before GLD-012. Reattach after a window
  reload; exercise denied input until a current single-client lease exists,
  rollback without a working connection, update deferral while a server
  lives, and the guarded swap after it exits. The Stop UI is GLD-013's.

## Limits / non-goals

- **Not here:** remote connection — the ssh bridge is GLD-065 and the
  remote-machine window GLD-066; this task's protocol carries the generation
  and capabilities they rely on. Out of scope altogether: files, git, search
  and buffers on the server (language servers: GLD-098); a TUI editor;
  surviving a server crash; launch at login. Language servers stay with the
  Desktop window in both modes until GLD-098 moves them.
- Existing standalone harness behavior is unchanged. Managed server-mode
  features stay explicitly unavailable until their capability slice. GLD-015
  owns more than one observer and the handover UI.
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
