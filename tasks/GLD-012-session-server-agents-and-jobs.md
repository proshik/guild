---
id: GLD-012
title: Session server keeps agent statuses, hooks and terminal jobs
kind: feature
status: backlog
priority: 3
component: server
depends_on: [GLD-011]
touches:
  - crates/server/**
  - crates/session/src/**
  - crates/desktop/src/root/status.rs
  - crates/desktop/src/root/terminal_jobs.rs
  - crates/desktop/src/root/resume_handoff.rs
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/hooks.rs
  - crates/desktop/src/hooks/**
  - crates/desktop/src/ide.rs
  - crates/desktop/src/ide/**
  - scripts/bundle.sh
  - justfile
  - crates/desktop/src/terminal_job.rs
  - crates/desktop/src/root/overlay.rs
  - docs/overlays.md
  - docs/runtime-ownership.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-11-07"
---

## Goal

With terminals on the server (GLD-011), the bookkeeping about the programs in
them moves there too, so it outlives a window reload and every client sees
the same thing: the status board fed by OSC 7501 root records, the hook
socket and identity (conversation binding, Codex durable identity), the
managed-input latch and its epochs counted where bytes are written, and
terminal jobs with their receipts, and the overlay board, whose terminal
overlays show those jobs (decided 2026-11-27, GLD-010). The window reads all
of it from the server.

GLD-010 selects a separate bundled local IDE adapter. Its existing loopback
protocol lasts with the runtime, not the window; `guild-server` itself has
only Unix IPC. The adapter delivers tools only to a qualified local Desktop.

## Acceptance

- [ ] WHEN the window reloads while the server runs THEN every agent's
      status, kind, unread state, turn count and conversation identity are
      as before, and no completion is chimed twice or lost.
- [ ] WHEN a supported managed harness starts or resumes THEN the server
      owns the exact session and conversation through the existing launch,
      permission and positive-quiescence guards. A retry after losing the
      reply inspects the original outcome; it cannot spawn a duplicate.
- [ ] WHEN `GUILD_HOOK_SOCKET` is set on a managed launch THEN the hook
      reaches the server. Unknown, stale or misbound provenance is refused;
      the person's hook settings are not modified.
- [ ] WHEN Desktop detaches or reloads THEN the Claude IDE adapter retains
      the exact port set at agent launch. With no eligible local window it
      refuses, including a parked diff from the old window lifetime. No
      remote IDE routing, no server TCP listener and no write by Guild.
- [ ] WHEN managed live input is asked for THEN its gate reads the server's
      latch and the server's input epochs, and is never looser than today —
      the existing managed-input tests pass against it.
- [ ] WHEN a terminal job runs THEN it belongs to the server, its receipts
      are the server's, and `guild` sees the same job from any client.
- [ ] WHEN a session opens an overlay with `guild overlay open` and the
      window then reloads THEN the overlay is still there with its title,
      content and hidden or shown state, and a terminal overlay still shows
      its job's output. Today the board is window-local and such an overlay
      is lost (`docs/overlays.md`).
- [ ] WHEN more than one client is subscribed to a session THEN each sees
      its overlays and an update from the session reaches all of them;
      showing or hiding in one is seen in the others. Focus, geometry and
      scrolling are per client. A terminal overlay references its
      authorized job's stream, without copying it. Hiding does not cancel.
      The 64-surface and 1 MiB caps hold on the server. Several observers
      of one terminal arrive in GLD-015; this is the model they draw.
- [ ] `docs/runtime-ownership.md` and `docs/overlays.md` say what the server
      owns and what the
      window still owns.

### Implementation checkpoint

- The private `agent.runtime.v1` capability has a fresh-launch reservation and
  an exact, read-only receipt lookup under the admitting Desktop writer and
  server boot. The socket/PTY test drops the launch reply, reconnects and
  recovers one process; altered intent and a missing receipt do not admit work.
- Resume still refuses: the existing positive quiescence and history checks
  have not yet moved to the server. Desktop still gates managed launches in
  server mode; this checkpoint does not enable an incomplete runtime path.
- Implemented the headless part of the next step without enabling managed
  Desktop launch. The server drains root OSC 7501 reports into its board;
  snapshots include turn count, unread status and separate read and notified
  positions. Its owner-only hook socket is distinct from framed RPC. Exact
  Claude identity and a single OpenCode binding are checked against a private
  launch nonce; these admissions cannot send terminal input. Codex identity
  is published durably after a matching root `SessionStart` and refused for
  a subagent or stale launch. The managed-input latch and Desktop consumers
  remain open.
- The first `just check` run inherited the development shell's environment.
  It reached the Desktop suite and failed in four tests:
  `isolated_configured_prefix_body_launches`, `isolated_launch_descriptor_scope`,
  `isolated_live_harness_limitations_name_the_actual_adapter`, and
  `authenticated_restart_uses_original_deadline_and_cancellation`. The initial
  server control suite also reproduced the base's login-shell boundary failure.
  A repeat with a private `HOME`, `ZDOTDIR` and `GUILD_STATE_DIR`, no inherited
  Guild sockets and no global hooks passed the whole workspace suite before the
  Codex identity checkpoint. The next full run passed fmt, Clippy and
  dependency boundaries but did not repeat that success: the configured
  prefix fixture timed out and the Sessions page fixture observed a different
  working-session order. No changes to decision 61 were needed.

## Checks

- Tests first; the existing status, chime, managed-input, workflow and
  terminal-job tests moved or pointed at the server and green.
- `just check`; a dev-window check with stand-ins (no provider) across a
  window reload.

## Limits / non-goals

- **Not here:** remote connection — GLD-065 (the ssh bridge) and GLD-066
  (the remote-machine window). Out of scope altogether: files, git, search
  and buffers on the server (language servers: GLD-100); a TUI editor;
  surviving a server crash; launch at login.
- The `guild` CLI keeps talking to the window in this task; the common API
  is GLD-014.
- Keep the workflow queue and its Git effects in Desktop. The moved
  runtime exposes only guarded process operations and receipts; GLD-014
  qualifies window-dependent routing and verifies attached workflow parity.
- GLD-015 owns multiple interactive observers, not the shared overlay model.

## Context

- GLD-010, GLD-011.
- `docs/runtime-ownership.md` — "Terminal jobs", "Managed terminal
  recovery".
- `AGENTS.md` — "The hooks reach only what Guild starts"; "`guild` is a
  door".
