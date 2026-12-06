---
id: GLD-011
title: Session server owns terminals; the window attaches to them
kind: feature
status: backlog
priority: 3
component: server
depends_on: [GLD-009, GLD-010]
touches:
  - CHANGELOG.md
  - Cargo.lock
  - Cargo.toml
  - crates/cli/src/main.rs
  - crates/cli/tests/cli.rs
  - crates/desktop/Cargo.toml
  - crates/desktop/examples/session-server-preview.rs
  - crates/desktop/src/i18n/**
  - crates/desktop/src/lib.rs
  - crates/desktop/src/main.rs
  - crates/desktop/src/native_preview.rs
  - crates/desktop/src/native_preview/resource_probe.rs
  - crates/desktop/src/native_preview/session_server.rs
  - crates/desktop/src/root/body.rs
  - crates/desktop/src/root/command.rs
  - crates/desktop/src/root/harness_retry.rs
  - crates/desktop/src/root/mod.rs
  - crates/desktop/src/root/pi_managed.rs
  - crates/desktop/src/root/quit.rs
  - crates/desktop/src/root/render.rs
  - crates/desktop/src/root/resume_handoff.rs
  - crates/desktop/src/root/run.rs
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/tabs.rs
  - crates/desktop/src/root/terminal_panel.rs
  - crates/desktop/src/root/update/sources.rs
  - crates/desktop/src/system.rs
  - crates/desktop/src/terminal/**
  - crates/desktop/src/terminal_job.rs
  - crates/desktop/src/theme/mod.rs
  - crates/desktop/src/update/**
  - crates/desktop/src/view/body.rs
  - crates/desktop/src/view/menu/mod.rs
  - crates/desktop/src/view/mod.rs
  - crates/desktop/src/view/session_server.rs
  - crates/desktop/src/view/settings/**
  - crates/desktop/src/view/titlebar.rs
  - crates/desktop/tests/all/**
  - crates/server/**
  - crates/session/Cargo.toml
  - crates/session/src/action_bar.rs
  - crates/session/src/command.rs
  - crates/session/src/lib.rs
  - crates/session/src/server.rs
  - crates/session/src/server/**
  - crates/session/src/transport.rs
  - crates/session/src/update/**
  - crates/session/tests/**
  - crates/terminal/Cargo.toml
  - crates/terminal/src/lib.rs
  - crates/terminal/src/terminal/**
  - crates/terminal/src/transport.rs
  - docs/desktop-dev.md
  - justfile
  - scripts/bundle.sh
  - scripts/check-boundaries.sh
  - scripts/swap-guild.sh
  - tasks/GLD-011-session-server-terminals.md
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

- [ ] WHEN the connection drops THEN the last complete terminal screen is
      visibly stale, with typing, paste and mouse reporting disabled. A fresh
      complete baseline and current input grant are both required to resume
      input; bell and clipboard effects are not replayed.
- [ ] WHEN editing Settings → Appearance → Action Bar → Items and order THEN
      Session Server is an ordinary item, last by default after Usage, Open
      In and Terminal Jobs. Dragging, Tab focus, Option+Left/Right, Remove,
      Add item at the end and Restore defaults behave like the other items.
      Standalone hides the title-bar item, not its settings entry. Order
      and exclusion persist across mode changes.
- [ ] WHEN the Session Server item is visible THEN its tooltip and menu
      identify Connecting, Running or Connection not verified in text.
      Running offers Restart server… for the qualified local boot; an
      unverified connection offers Open recovery, with no stop request.
- [ ] WHEN Restart is requested with live work THEN confirmation lists the
      affected terminals and warns their processes will end and will not
      restart. Cancel changes nothing. A confirmation is valid only for the
      boot and inventory revision shown, including admitted launches. WHEN
      that inventory changes THEN the old confirmation stops nothing and
      the person sees the fresh list. No stop is attempted through an
      unverified connection. An empty inventory still needs the same guard.
- [ ] WHEN an authorized Restart succeeds THEN the replacement starts only
      after the old boot has exited, its groups have been cleaned up and
      the lease has been released. Terminal processes from the old boot are
      not relaunched. This action never stops another state directory's
      server or authorizes an update swap.

## Design

- [GLD-010](GLD-010-session-server-design.md#design) and decision 61 are the
  base contract. `guild_session::server` carries the private wire and local
  qualification; `guild_session::transport` owns the shared bounded IO.
  `guild-server` serializes admission and inventory changes. A request ID
  is for reply correlation; a boot-scoped operation ID is for retry receipts.
  The connected peer's UID and Desktop qualification, not hello metadata,
  determine local authority. One-shot traffic never extends idle grace.
- Respond to VT queries in the GLD-009 runtime. Expose a consistent render
  cut from `crates/terminal/src/terminal` and a typed projection shared by
  the server and Desktop. Keep selection, search and scroll on the client.
  A multipart baseline is staged until complete; publish rows and metadata
  together at the synchronized VT boundary. Do not send raw PTY output,
  serialize upstream parser state or maintain a second emulator. Start
  with bounded JSON and consider a different codec only with measurements
  and a negotiated change.
- Desktop startup qualifies the canonical state directory and the writer
  before loading settings or desk; standalone also needs the runtime
  lease before restores. The sidecar is held apart from the existing
  settings formats. A missing connection or a free lock after an unclean
  end is not by itself proof that old work is gone. Keep the last complete
  view stale until reproven. Use one terminal view with an embedded or
  server-backed source; a missing capability is a refusal at the existing
  Desktop entry points, not an alternate owner.
- The [approved Penpot proposals](https://design.penpot.app/#/workspace?team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7)
  cover mode selection, confirmation, recovery, stale screen, update
  deferral, three status states, Restart and five Action Bar arrangements.
  Append `Item::SessionServer` to the existing catalogue in
  `crates/session/src/action_bar.rs`; filter it only in the title-bar render
  path for Standalone. Settings use the normal order/exclusion store and
  focus behavior. Do not add a fixed control, a second preference order or
  a navigation destination.
- Restart is Desktop orchestration around the same guarded stop transition
  needed by [GLD-013](GLD-013-session-server-keep-running.md#acceptance).
  Capture `{boot, inventory_revision, affected_work}`; compare boot and
  revision while closing admission, not in a preliminary RPC. Revoke input,
  drain owned work and keep the lease through cleanup. Desktop may start a
  replacement only on positive proof of exit and cleanup. No timeout,
  saved PID, or subsequent connection to a different boot substitutes for
  that proof. No independent Stop UI, no force restart, no replay.
- Bundle replacement is a different boundary from local Restart.
  `crates/session/src/update` and the bundle scripts coordinate using a gate
  outside the canonical installation; server launch and confirmed exit
  bracket its shared side. Update and rollback hold exclusivity through
  replacement and recovery. Do not infer bundle quiescence from one state
  directory or the exiting window.

## Plan

Work inline in this task's worktree. For each code step, add the named
behavior tests first, run the step's command and see the missing behavior
fail, then implement and rerun expecting zero failures. Record actual
results and diff/HEAD at each checkpoint; stage or commit only when separately
requested. Use a dedicated target directory and disposable state, with
`GUILD_NO_GLOBAL_HOOKS=1` and no `GUILD_USER_STATUSLINE`, for all checks.

1. [ ] **Headless wire and ownership.** In `crates/session/src/server/wire.rs`,
   add `read_frame(&mut impl BufRead) -> io::Result<Option<Vec<u8>>>` and
   `write_frame(&mut impl Write, &[u8]) -> io::Result<()>`; malformed length,
   8 KiB/16 MiB bounds, strict CRLF, truncated frame and back-to-back frames
   are the first fixtures. Move `transport.rs` from the terminal crate to
   `guild-session` with a terminal re-export; keep LSP framing unchanged.
   Wrap partial reads and writes in the existing interruptible transport;
   use a deadline for the whole started frame, not each read. In
   `crates/session/src/server/local.rs` put the canonical state key, separate
   runtime/writer leases and private, length-checked peer-UID socket. The
   new `crates/server` listener owns connection and admission lifetimes;
   negotiate `hello`/welcome before admitting requests and reserve bounded
   receipts before effects. Test incompatible/unknown fields, changed
   arguments, expired/foreign boot retries, cancellation and real partial
   IO, aliased start races, writer reload after flush, and monotonic grace
   at publication and detach. Green: `rustup run stable cargo test -p
   guild-session -p guild-terminal -p guild-server --locked` using the
   repository-pinned toolchain if it differs from stable.
2. [ ] **PTY, projection and guarded stop.** Add real disposable PTY tests
   in `crates/server/tests` for equal client/server views across resize,
   detach and recovery; one VT reply; history, wrap, wide cells, OSC 8,
   133/7501, alternate screen, synchronized output and fresh-only effects.
   Extend the core's parser/grid cut and writer admission in
   `crates/terminal/src/terminal`; use typed snapshot parts and row/metadata
   deltas under `crates/session/src/server`. Enforce attachment generation
   at the actual writer, not just at RPC dispatch. Test slow readers and
   control progress, admission after inventory capture, stale confirmation,
   and process-group cleanup before lease release. Implement the single
   guarded stop used by Restart, and use the same drain for grace expiry.
   Green: the headless command from step 1 plus `just boundaries`.
3. [ ] **Desktop and approved states.** Qualify mode and writer before
   state loads in `crates/desktop/src/main.rs`; own asynchronous attach and
   reconnect in `root/server.rs`. Route view input and paint through the
   selected terminal source, and gate restores, new tabs, dock shells, Run,
   jobs, managed launch/resume and the existing CLI window door at their
   owning paths. Reconcile only qualified runtime IDs from inventory; do
   not replay old opens. In `view/titlebar.rs`, `view/server.rs`,
   `view/settings` and `i18n`, implement the agreed states and one Action
   Bar catalogue. Add Desktop integration tests for default and failed
   startup, stale screens, mode persistence, ineligible launch paths,
   Action Bar order and exclusion, Cancel, stale Restart and a new boot
   without relaunched work. Green: targeted `guild-desktop` tests; open an
   isolated native window as soon as a shell can attach. Add the user-facing
   Unreleased changelog line.
4. [ ] **Bundle and update.** Test wrong/missing sibling and architecture,
   two state directories on one installation, a delayed launch racing the
   swap, an unverified owner, and failure recovery with the exclusive gate
   still held. Build, sign and verify the bundled sibling in `scripts/bundle.sh`
   and `crates/session/src/update/bundle.rs`. Put swap and rollback behind
   the same gate in native transaction entry points, helpers and the
   legacy swap script; expose deferral in the Desktop update surface.
   Extend the no-GPUI and headless CI checks. Green: isolated transaction
   tests, `just boundaries`, signed test bundle under temporary storage;
   no changes to `/Applications`.
5. [ ] **Evidence and handoff.** Run `just check` with isolated state.
   Exercise both backends in a visible dev window using a shell and a
   provider-free agent-shaped stand-in. Check gestures, keyboard focus,
   reload, denied input, guarded Restart, recovery and update deferral
   against the approved exports. Record release A/B for the same large
   `cat` and build output: throughput, input and attach latency, memory.
   Record any inaccessible window check as unverified with reproduction
   steps. Prepare the spec/code review inputs when ready; external calls
   need separate approval, within the `codex-only` limits.
6. [ ] **Lasting decisions.** Review the final diff against decision 61.
   Amend `docs/decisions.md` only for a new lasting rule, or record here
   that none arose. Penpot promotion and Taskmoor/integration are outside
   this worktree's implementation handoff.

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

### Desktop checkpoint (base `74653f0`, working diff)

- Locked/offline: `guild-session --lib guarded_stop_requires_positive_acknowledgment`
  reproduced accepting `stopping: false`, then passed with typed validation.
  `guild-session --test all action_bar` passed 4/4; the seven targeted
  server/session integration binaries passed 42/42. The Desktop
  `root::server::tests` passed 3/3 and `isolated_action_bar_gestures`
  passed all eight window-model scenarios.
- In a visible unfocused macOS window, the Terminal mode control listed the
  live standalone shell. Return on Cancel left the mode unchanged; explicit
  confirmation saved only the next mode. Quitting cleared the standalone
  runtime witness, and reopening the disposable state connected to the server.
  With a missing server executable the menu offered only Open recovery; the
  recovery button saved Standalone without starting an embedded process.
- In that server-mode window, Restart initially listed two PTYs. One exited
  while the prompt was open; the first confirmation retained the old boot,
  showed the fresh single-entry list and focused Cancel. The second
  confirmation retired the old process and started a different boot with no
  live entries. The old view kept its screen and refused new input. Dragging
  Session Server moved the real title-bar item; removal, Add item,
  Option+Left and Restore defaults updated the saved order.
- Evidence: isolated `session-server-preview` with actual Root and window
  event dispatch, after Screen Recording/Accessibility and visibility checks.
  It does not prove physical gestures, production workspace reload,
  `Check again` against a live former owner, or signed-bundle behavior.

### Bundle and performance checkpoint (base `74653f0`, working diff)

- Locked/offline Desktop + server `cargo check --all-targets` passed before
  the bundle changes. The replacement regressions first failed on two state
  directory owners, a late shared launch between moves, manual recovery and
  a free gate without clean-stop evidence; then the updater tests passed
  47/47 (two subprocess entries are intentionally ignored). The legacy
  entry initially replaced the fixture with a shared holder, then all nine
  legacy tests passed under the common guard.
- One persistent inode outside the bundle fences launch, replacement and
  rollback. Desktop passes a shared file description through exec; the
  server retains it and records durable ownership before it can create a
  PTY. Only verified cleanup removes its own witness. The native helper
  reserves the exclusive side before reporting readiness to the window, so
  deferral does not need to close Desktop. The same reservation survives
  parent exit, swap, first-layout acknowledgement and failure recovery.
- `guild-server --test control` passed 20/20. A signed fixture launched two
  genuine server processes from one installation against different state
  directories. A late start was refused while replacement held the guard;
  stopping one process did not permit replacement. The guard reopened after
  both clean exits and stayed closed after an unclean exit without a holder.
  Signed fixtures rejected a missing, x86_64, or unsigned declared sibling.
  `scripts/bundle.sh` also assembled the release binaries into
  `target/gld011-bundle.FHDzXjkh/Guild.app`; arm64 and individual and deep
  strict codesign checks passed. This assembly predates the subsequent screen
  optimizations. No installed bundle was touched.
- In the isolated non-key window, the current Restart menu drew without an
  overlapping tooltip and the dialog named `terminal 1` and `terminal 2`.
  Clicking **Cancel** restored input to the second tab; after switching tabs
  both before/after stamps matched their original, distinct shell PIDs and
  geometry, and every receipt retained the original server boot. Screens and
  stamps: `survey.ghd4zv8p/restart-two-current.png`,
  `restart-cancel-shell.png`, `restart-menu-current.png` and `fixture/*-before`
  / `*-after` under the same scratch root as the earlier checkpoint.
- `guild status` now identifies the answering window's backend and its
  qualified boot, without a new CLI route. Its real-binary/socket regression
  failed before the change and passed afterwards. A separate PTY projection
  test checked wrapped Find, wide and combining text, OSC 8 links, command
  navigation and selection output. This is not a window-gesture result.
- Release A/B, same shell, geometry and input files: 8,250,000 bytes of raw
  text and 8,380,764 bytes of captured build output. First run, standalone
  140/138 ms versus server 618/987 ms, input-to-title ~1.26/0.24 ms. A borrowed
  JSON result without an intermediate `Value` tree reduced server times to
  544/650 ms. After encoding plain single-width cells as a string, while
  retaining explicit wide/combining cells, the last run measured 129/157 ms
  standalone versus 250/239 ms server. That is 61.1/51.0 MiB/s standalone
  versus 31.5/33.4 MiB/s server. Standalone shell ready 6.07 ms; cold server
  connect 327.5 ms and first empty baseline/ack 0.57 ms; input-to-title
  1.26/0.19 ms. Standalone RSS rose about 28 MiB; server RSS at the sample
  was about 147 MiB and the reused benchmark client about 115 MiB total.
  The RSS observations are not independent peak measurements. This measures
  time to a terminal title in the emulator or complete client projection,
  not native paint. Release throughput parity is still not met.
- Decision 61 already covers the installation-wide lifetime and fail-closed
  rule; no new policy is introduced by the lock or witness representation.

### Verification follow-up (base `74653f0`, working diff)

- The frame guard and settings inventory passed both targeted and workspace
  checks. Mode confirmation uses the published terminal-exit fact; it does
  not read the terminal entity. `terminal_mode` is unique, belongs to Terminal,
  and is searchable by its English and Russian titles. The isolated workspace
  check recorded 1,122 Desktop unit and 1,562 Desktop integration passes.
- Check again: the owned standalone window loaded both saved terminals. The
  first press while the former runtime held its lease left the same tab and
  pane blocked; the second press after clean retirement restored a working
  shell in that slot. See `survey.i01c0cn7/check-again-*.png`. Experimental
  Server → Standalone listed both live terminals, Cancel left the setting
  alone, and confirmation left both PIDs and the boot unchanged until quit.
  The next launch restored the strip and ran an embedded shell after the old
  owner retired. See `survey.wggvfmfk/`.
- The client decodes the two row-heavy JSON replies directly into typed rows,
  without buffering an intermediate tagged-enum tree. A replacement baseline
  reuses immutable history from the previous cut. A rejected transfer cannot
  be acknowledged: a new transfer still needs a complete baseline and a new
  grant. The history reuse regression failed before the change and passed
  afterwards. The wire, metadata, limits and acceptance criterion are unchanged.
- Three clean release A/B runs on the same 8,250,000 and 8,380,764-byte files:
  median 125.1/139.7 ms standalone versus 192.4/184.9 ms server. Parity still
  fails. The profile saw four full baselines per stream and roughly 12/15 MB
  of replies. A stage breakdown of the instrumented final run (cat/build,
  overlapping thread totals in ms): parser 103/132, capture 85/75 including
  14/8 holding the grid, JSON encoding and chunk sizing 39/48, socket reads
  after framing 25/36, client JSON decode 51/55, and projection assembly 6/5.
  Per-process high-water RSS on independent runs: 46 MiB standalone, 109 MiB
  client, and 147 MiB server child. Compare `bkah9tmrz.output` (unmodified
  release) and `bnq0skfuv.output` (instrumented copy), not their wall times.
- The next isolated workspace check still passed all 1,122 Desktop unit and
  1,562 Desktop integration tests. Its only failure was the unchanged
  `merge_requests_glab::an_abort_ends_the_child_in_flight` at its ten-second
  assertion (`b89tkmmq3.output`); the same test passed in isolation in 0.36 s
  (`brieppykk.output`). This is an observed timing-sensitive failure outside
  the modified files, not a reproduced regression; no glab code or test was changed.
- `target/gld011-final.0YQacGaR/Guild.app` passed strict outer and sibling
  signature checks and arm64 verification. macOS identified the signed
  sibling as the isolated trial Desktop's child, with a qualified boot.
  The local updater returned `Transaction(ServerInUse)` and displayed its
  deferral notice with the window still open. The destination build record
  and server PID/boot stayed unchanged, and a shell subsequently ran a command
  in the same window. The fixture provided approval; the native approval dialog
  itself was not exercised. See `bb28lp7hx.output` and `survey.knbrv34k/`.
- The isolated windows exercised Find, scroll, OSC 133 navigation and a local
  provider-free stand-in, not managed agent launch. Drag selection and the Copy
  menu were visible, and Cmd-click on an OSC 8 link opened the fixture file
  (`survey.3w77tvkr/`). System Copy remains unverified; showing the menu did not
  write the system clipboard. A controlled disconnect left the last screen
  visible with typing disabled; reconnect restored the same PTY and accepted
  a fresh command without replaying the rejected one. See `survey._vy_o62a/` and
  `survey.nqg1f4k4/` under the same scratch root.
- The initial native release paint run saw the end marker after paint at
  269.9/299.5 ms standalone versus 406.6/398.0 ms server (cat/build, one run,
  not hardware presentation). See `bb28lp7hx.output`, `survey.d_zk1s3s/` and
  `survey.32fo5zrw/`.

### Atomic continuation of a large delta

- Keep the generation-1 `Delta` response when it fits. Only peers negotiating
  `terminal.delta.parts.v1` receive a `DeltaBegin` with base/new revision and
  changed-row count. The existing typed chunk/fragment/end and ack exchange
  carries that immutable cut. The same small frame and item bounds apply;
  the continuation shares the existing whole-transfer deadline and stays
  within the generic JSON byte bound in total. No transport, codec, geometry
  or history limit changes. A legacy peer still receives `ResyncRequired` on
  overflow. Wrong base, epoch change or incomplete transfer requires a new
  full baseline or, on a broken stream, reconnect and baseline.
- The server defers new input and effect delivery until a complete acknowledged
  cut with the current lease. Already admitted work and bounded live effects
  stay with that lease; detach or invalidation cannot replay them. Desktop
  rejects input queued against the superseded basis, keeps the last complete
  screen during assembly and only publishes the new one after acknowledgment.
- Real PTY tests first failed with `ResyncRequired` on the large burst
  (`byhe2hena.output`) and then passed (`bgw556avt.output`): exact rows and
  metadata versus a fresh capture with retained history reused; no half-view
  or grant on reset/disconnect; control replies and PTY progress while a
  screen reply remains partially read. A legacy hello still gets the original
  overflow fallback. No new decision beyond the GLD-010 handshake contract.
- Initial release A/B after multipart, before removing duplicate chunk sizing:
  123.2/142.2 ms standalone versus 210.2/197.7 ms server (three-run medians,
  same fixtures; `bnqpnkx3j.output`). Multipart on its own did not improve
  throughput, and the acceptance criterion still fails.
- The one-pass chunk encoder writes each accepted row directly into the bounded
  JSON buffer. A row that would overflow rolls back to the boundary; the next
  part retries it or uses the existing oversized-item fragments. Final clean
  headless A/B on the same inputs (`bqwp1a7ae.output`, three paired runs):
  124.7/146.3 ms standalone versus 191.0/216.0 ms server. The server used five
  multipart updates for cat and six for build in every paired run, with zero
  resync baselines. The remaining throughput gap is not caused by repeated
  full baselines. Cold connect was 239–352 ms and initial baseline/ack
  0.43–0.98 ms. A short input-to-title check, including the input RPC, took
  0.20–1.58 ms. Separate fresh processes measured peak RSS of 45.8 MiB
  standalone, 93.0 MiB client and 146.5 MiB for the largest reaped child
  (the server). Throughput parity remains unmet.
- Native release paint, one successful run per mode on the same fixtures:
  273.4/296.3 ms standalone versus 346.4/397.5 ms server to the final painted
  marker (cat/build, not hardware present). The signed trial launched the
  bundled server as its own child. See `survey.v7pmn52h/` and
  `survey.8yea_gfr/`; both end markers are visible in the captures.
- Stale Paste and mouse reporting passed in the isolated signed trial
  `survey.zx7jlr31/`. The real PTY had bracketed paste and SGR mouse reporting
  enabled. The window's ordinary Paste action read only fixture text, and
  click press/release and wheel sent their reports before and after the break.
  The captured PTY input was byte-for-byte unchanged during disconnect and
  reattach, and no refused gesture was replayed. The shell PID, geometry and
  server boot were unchanged. System Copy is still unverified; neither read
  nor write of the user's clipboard was needed.
- Final isolated `just check` passed (`bl5499kg5.output`, exit 0): format,
  Clippy, dependency boundaries and the full workspace suite. Desktop had
  1,122 unit and 1,562 integration passes; server control had 24 passes.
  The unchanged glab cancellation test also passed in this full run.

### Final handoff

- Verified in the isolated window: next-launch mode changes and cancellation,
  recovery without an embedded fallback, Check again restoring the same slot,
  guarded Restart (including Cancel and rejection of a stale inventory), and
  reattachment to the same PTY. Paste and mouse reporting did not reach the
  disconnected PTY or replay on reattach. The signed sibling started as the
  trial Desktop's child, and `ServerInUse` deferred replacement without closing
  the window. The updater's native approval dialog was not exercised.
- Copy's text source is covered by
  `retained_projection_keeps_wrap_wide_glyph_links_and_command_positions`:
  it extracts wrapped, wide and combining text and selected command output
  from a real PTY's projection. `a_terminal_s_menu_offers_copy_only_with_a_selection`
  covers availability, not action execution. The context menu and the keyboard
  action both call `TerminalTab::copy`, which reads that projection in server
  mode. Writing to the native clipboard remains **UNVERIFIED**.
- **Open functional defect, found by inspection:** the server terminal's context
  menu offers Clear Terminal, but `terminal/view/source.rs` implements clearing
  only for `Embedded`. In server mode the action does not clear the screen or
  scrollback. No code was changed in this handoff.
- Foreground response: one completed Standalone trial and two completed Server
  trials, same release binary, 97×31 grid, six seconds per condition. The
  steady log ran at 160 lines/s (about 6.67 kB/s); the burst schedule delivered
  the same 960 lines in three 320-line bursts. Times are GPUI dispatch to the
  first renderer pass containing the PTY's acknowledgment, not hardware
  presentation. p95 uses nearest rank.

  | Condition | Standalone: median / p95 / max (ms), n | Server: median / p95 / max (ms), n |
  | --- | --- | --- |
  | Idle | 4.54 / 8.79 / 8.79, 10 | 8.63 / 43.19 / 44.57, 20 |
  | Steady | 4.34 / 8.60 / 8.60, 10 | 5.12 / 39.30 / 44.73, 20 |
  | Burst schedule, all events | 2.51 / 6.13 / 6.13, 6 | 4.91 / 40.96 / 40.96, 12 |
  | Dispatch and acknowledgment within one burst | 2.63 / 5.86 / 5.86, 3 | 3.82 / 9.04 / 9.04, 6 |

  No lost or duplicate input and no PTY acknowledgment missing from the paint
  probe among the 78 accepted events. Server spikes also occurred at idle, so
  these results do not attribute them to log output. Focus-guard aborts were
  excluded; the adjacent-tab scenario was not run. Raw journals are in
  `response-run.dYkF3Vwl` and the corresponding trial directories; the proof
  captures are `survey.p8yuxs72/foreground-response.png` and
  `survey.fff4afpf/foreground-response.png`, all outside the worktree.
- Output throughput parity remains **FAIL**: 124.7/146.3 ms Standalone versus
  191.0/216.0 ms Server for cat/build. The foreground response test does not
  replace that acceptance check. Acceptance and lifecycle status are unchanged.

### Corrections from saved code review 1

The archived round was used as input; no new review or benchmark was run.
The dispositions below refer to this working diff, not to the acceptance
checkboxes above.

| Finding | Disposition and evidence |
| --- | --- |
| `bugs+impl-1` | fixed — native AppKit Quit without a confirmation sheet now retires the Standalone runtime witness. RED `bh0lt2f1u.output`; GREEN `bqme6ry3s.output`, including opening a new embedded shell with the same isolated state. |
| `bugs+impl-2` | fixed — the last view enqueues an identity-checked Close independently of input. RED `b3k495rht.output`; GREEN `bsfe5h0r3.output`: Cmd+W closed precisely the selected PTY, and normal Desktop exit detached the other PTY. New server dock shells are still out of scope. |
| `bugs+impl-3` | fixed — verified server shutdown checks the session ID before reaping its leader. RED `bc4qw4ut1.output`; both orderly shutdown scenarios passed in `bw43laqpg.output`. |
| `bugs+impl-4` | fixed — attach and refresh announce the remaining admission lifetime; the client renews ahead of expiry. Attach RED `b4nwpv6pt.output`; client timing, receipt epoch rotation and real socket check GREEN `bd8iw65r4.output`. |
| `bugs+impl-5` | fixed — the parser bounds marks on the target cell, including the wide glyph at a pending wrap. A real PTY retained 65 marks before the fix and 64 afterwards, preserving the wide continuation and the following glyph (`bspgh8r7p.output`, `bgzze40ax.output`). |
| `bugs+impl-6` | fixed — the server holds the same shell integration materials as Standalone. An actual login zsh failed to report the first prompt, then reported cwd and a status-1 command boundary without fixture OSC (`bgzze40ax.output`, `b8q35ea3u.output`). |
| `bugs+impl-7` | fixed — an opted-in peer stages a bounded Paste on the current grant and submits it once. Native Cmd+V through the fixture clipboard failed to reach the PTY before the fix, then delivered exactly one bracketed 20 KiB paste (`b1fkt21cq.output`, `bxyyctcp7.output`). No system clipboard write was tested. |
| `bugs+impl-8` | fixed — scrolling anchors the top row to its surface epoch. The native fixture appended 20 lines: the old offset stayed at 14 and moved the contents, while the corrected offset grew by 20 and retained the same top row (`bptpl33qa.output`, `b5s8imef8.output`). |
| `bugs+impl-9` | fixed — Ubuntu remains on the portable session and CLI crates; the Darwin terminal and server crates stay in macOS workspace checks. The resulting workflow matches the base file. Local `just test-headless` passed (`bajul0lka.output`); no remote Ubuntu run was requested. |
| `arch+quality-4` | fixed — Close and guarded Stop have reserved receipt entries and bytes within the original total. The small-budget receipt suite checks admission and exact-intent replay (`bd8iw65r4.output`). |
| `arch+quality-5` | fixed — shared per-process admission covers retained screens and transfer assembly; a reader keeps its reservation until dropping the screen. `server_screen` verifies refusal and release with a small shared budget and preservation of the last complete frame. The accounting is not an RSS measurement. |
| `arch+quality-8` | fixed — the negotiated Terminal proxy policy is resolved at each launch; unsupported peers refuse rather than launching on a different route. A disposable real PTY observed the six expected set variables and both inherited `ALL_PROXY` spellings removed, with synthetic test values and no network request (`bbcadqar4.output`). |
| `adversarial-3` | fixed — the producer shares OSC 8 values across separately styled runs; the receiver interns links across rows. Real PTY and projection pointer-identity checks passed (`bgzze40ax.output`). |
| `adversarial-4` | fixed — unattached peers have an absolute negotiation deadline; slots reserved for the writer do not grant attachment. One idle greeted socket observed EOF while the existing Desktop remained connected to the same boot (`bbcadqar4.output`). The quota was not tested by saturating the server. |
| `adversarial-7` | fixed — an ambiguous Open stays bound to the original boot and session, and inventory reconciles that exact runtime without replay. The Desktop test covers wrong boot, wrong session and a closing inventory entry. Lost-response recovery was not exercised end to end in a native window. |
| `docs+tests-1` | fixed — bundle assembly and verification take place before lock-aware publication. Under a real shared flock the old script replaced the disposable app; the corrected script refused, kept it and installed a signature-valid replacement after release (`bqe9t3t10.output`, `bp5k2ngtr.output`). |
| `docs+tests-4` | fixed — `docs/desktop-dev.md` uses the current helper with a separately built or verified older bundle. The same helper path was exercised with the disposable app; `/Applications` was not touched. |
| `docs+tests-6` | fixed — live owners, current-boot witnesses and unverified evidence are separate errors. A signed server fixture that exited uncleanly returned `RestartMac` (`bbcadqar4.output`); the transaction fixture with unverifiable evidence refused replacement and retained its witness (`bajul0lka.output`). No OS restart was performed. |
| `docs+tests-7` | fixed — the advertised ordinary request limit is enforced locally before any write; the client socket check preserves the next normal request (`b4nwpv6pt.output` → `bd8iw65r4.output`). |
| `docs+tests-8` | fixed — the VT query test captures the entire raw exchange through the trailing DSR and compares exact bytes (`b5s8imef8.output`); an extra reply is not truncated away by the test. |

Final isolated `just check` passed (`bj5coaplg.output`): rustup's pinned
toolchain, format, Clippy, dependency boundaries and workspace tests, including
1,123 Desktop unit tests, 1,562 Desktop integration tests and 29 server control
tests. The unchanged glab cancellation test passed. Targeted `just test-headless`
and the server control suite with synthetic inherited proxy values also passed.
On the final native preview build, exact 20 KiB bracketed Paste passed again
(`be38fj0ja.output`), as did Cmd+W and AppKit Quit (`bsb2ll31b.output`). All
three used disposable state; no system clipboard or foreground changes.

Throughput parity is still **FAIL** and native Copy remains **UNVERIFIED**.
Clear Terminal is unchanged and outside these review corrections. No lasting
rule beyond the existing rollout and replacement contracts was added.

### Baseline diagnostics for saved code review 2

Baseline `f6b75243e98a9a390258c3e909dbe56b180dfeba`. The original sources
and the archived review remained unchanged through this stage. The exact dev
build produced Desktop, CLI, helper and server; the scratch signed app passed
strict signature and arm64 sibling checks. Native tests used non-key GPUI
windows, disposable state, visibility and foreground guards, and a private
Paste fixture. Timing and fault seams were compiled only in a scratch copy.
The `.output` files are local harness logs; the `survey.*` directories are
under the task-owned `guild-gld011.qPVw1ddj` scratch root. A RED assertion in a
small-budget test is not an RSS measurement or an attack reproduction.

| Finding | Baseline input, expectation and observation | Evidence |
| --- | --- | --- |
| `arch+quality-1` | **FAIL, reproduced.** The exact `74653f0` helper core moved a signed new app and wrote a v1 receipt. New native verification returned `InvalidAck` with the right build and path; the old helper entered `RecoveryRequired`; both new recovery choices returned `Changed`. Only the launch step used a non-activating reader instead of LaunchServices; the physical first frame is unverified. | `bbgls7pha.output` |
| `bugs+impl-3` | **FAIL, reproduced.** Open two shells; close one project by its shortcut or remove its workspace through the real post-confirmation handler. The other shell accepted input with the same PID, but both exact terminal IDs remained after five seconds instead of one. The workspace confirmation click itself was not tested. | `b0myoi1im.output`, `survey.1x4wn1cl`, `survey.9ky1rees` |
| `bugs+impl-4` | **FAIL, reproduced.** Restore one shell from saved state, pause reconciliation, close with Cmd+W, then release reconciliation. The tab count fell to zero but the exact old terminal ID persisted. | `b0myoi1im.output`, `survey.qfswcqkh` |
| `adversarial-3` | **FAIL, reproduced with a barrier.** Quit after Check Again acquires the runtime and before Desktop adopts it. The witness should retire; it remained and the new Standalone window showed a blocked shell. | `bdu049sf6.output`, `survey.8ygxd7gw` |
| `arch+quality-6` | **FAIL, reproduced with one injected local cleanup failure.** Closing the selected shell reported unverified cleanup; the independent shell PID ended instead of staying live. | `bdu049sf6.output`, `survey.2_kvy5ld` |
| `bugs+impl-1` | **FAIL, confirmation contract.** The real Restart sheet omitted a retained entry with `running=false, closing=false` and no verified cleanup. These inventory flags were injected on an owned shell; natural surviving background work and stopping it were not tested. | `bdu049sf6.output`, `survey.2g2kxcy_/restart-unverified.png` |
| `adversarial-1` | **UNVERIFIED.** The existing isolated shell-exits-first cleanup test passed. That is not the claimed case of a background group's own leader being gone. Source inspection distinguished PID lookup from group census; no cleanup bypass was reproduced. | `bprfgeep7.output`, `terminal/emulator.rs` |
| `adversarial-8` | **UNVERIFIED.** The existing injected reader-setup error correctly cleaned up the lone owned process. No test created work outside its original group during partial launch; the session-wide proof claim remains unverified. | `bprfgeep7.output`, `terminal/emulator.rs` |
| `bugs+impl-6` | **FAIL, reproduced.** An absolute `guild status` against the real Desktop receiver succeeded from outside the shell. The same binary inside the same PTY returned exit 3, `GUILD_SOCKET is not set`, before and after reconnect to the same boot. No fake receiver and no provisioned endpoint inside the PTY. | `bnxpo8nk1.output`, `survey.7qq_l8d7` |
| `bugs+impl-7` | **FAIL, reproduced.** Native Cmd+V consumed the in-view clipboard while the Paste slot was busy; the notices list stayed empty instead of showing the refusal. No system clipboard access. | `bdu049sf6.output`, `survey.tu4gt96_/after-paste-refusal.png` |
| `bugs+impl-5` | **FAIL, small accounting invariant.** One settled Input in a one-slot ordinary book refused both Resize and Open; both reserved control admissions passed. Current dispatch puts all three ordinary verbs in that book. No event-rate or real saturation test. | `bvpgw9tls.output` |
| `adversarial-5` | **FAIL, small allocation invariant.** Searching an ordinary wrapped match returned the expected span but constructed one OSC 8 hyperlink object, where regex search needs none. No memory or throughput measurement. | `bvpgw9tls.output` |
| `arch+quality-5` | **FAIL, small budget invariant.** With an old two-row screen retained, 1,864 budget bytes could fit its metadata and one new row but not another full screen; the one-row delta and the recovery baseline both returned `Resync`. | `bquwgxdq3.output` |
| `bugs+impl-2` | **PASS, ordinary reattach:** 13 rows of 80 columns reattached unchanged to the same runtime. **FAIL, small workspace invariant:** a 35,993-byte completed screen plus 6,488 budget bytes for three raw rows and bookkeeping did not suffice for a full cut. Maximum admitted history was not run. | `bvpgw9tls.output`, `bprfgeep7.output` |
| `adversarial-6` | **PASS, ordinary title** persisted through reattach. **FAIL, small retention/encoding invariant:** a normal quoted 180-byte label was retained in full and required 206 JSON string bytes, exceeding the test-only 192-byte allowance. Pinned VTE `std` has no fixed raw OSC buffer; production item-limit failure was not reproduced. | `bvpgw9tls.output`, `bprfgeep7.output` |
| `docs+tests-3` | **FAIL, tooling contract.** The wrapper chose the actual pre-GLD-011 release binary and refused the disposable swap, leaving the old app; with that disposable build output moved aside it used the current binary and the replacement verified. No `just install` run. | `b5o0nc72z.output` |
| `docs+tests-4` | **FAIL, rollout contract:** a disposable gate was `0600` and caller-owned; GLD-010 requires coordination across accounts. **UNVERIFIED:** an actual second user's launch and a non-writable app parent. No other account or permissions changed. This needs a separate decision before any dependent change. | `b5o0nc72z.output`, GLD-010 installation contract |
| `docs+tests-5` | **FAIL, dev recipe.** Running `just desktop-dev` from an empty target produced Desktop but not its `guild-server` sibling at the guarded exec boundary. The process stopped before window activation. | `bit7rc3oo.output` |
| `docs+tests-6` | **FAIL, coverage contract:** the original test passed with both variables absent before launch. **PASS, real PTY:** distinct synthetic `ALL_PROXY` and `all_proxy` values were inherited without an override and removed with it. No network call or real proxy was used. | `bvpgw9tls.output` |

### Corrections from saved code review 2

- `arch+quality-1`: the v1 seal again has its original inputs. Signed
  sibling architecture and signature verification remain mandatory. The exact
  old helper reached `Acknowledged`, and the corrected reader completed both
  `Keep Current` and `Restore Previous` on separate old v1 journals
  (`bwgvabram.output`, `b5sbsoz60.output`, `ba5425o1n.output`). This trial
  used a non-activating reader, not a LaunchServices first frame.
- `bugs+impl-3`, `bugs+impl-4`, `adversarial-3`, `arch+quality-6`,
  `bugs+impl-1`: project and workspace teardown share last-view Close;
  queued restore retains explicit close intent; Quit waits for an in-flight
  acquisition; an unverified close retains that entry without ending other
  shells; Restart lists every retained terminal that Stop would touch.
  Native scenarios passed in `btvrna4sp.output`; the isolated cleanup-failure
  test was RED then GREEN (`blo0700y4.output`, `bz7p1s315.output`).
- `bugs+impl-7`: the existing refusal notice is delivered by the server shell
  view (`bdu049sf6.output` to `b6wertal2.output`).
- `bugs+impl-5`: Input has its own bounded receipt pool without changing
  operation identity, replay or reserved Close/Stop capacity. The one-slot
  account isolated Resize, Open and controls; real PTY input and reconnect
  passed (`bvpgw9tls.output` to `b2609b82e.output`). No throughput claim.
- `adversarial-5`, `arch+quality-5`, `bugs+impl-2`, `adversarial-6`: text-only
  search skips hyperlink metadata; link lookup shares one object for an
  interned link. Received rows and links keep their own charge, matching
  baseline rows are reused, raw row workspace is released after conversion,
  and queued titles are bounded at UTF-8 boundaries. The retained-screen and
  raw-workspace tests passed (`bvt4y50yd.output`, `bprfgeep7.output` to
  `bd8d5emvk.output`); the title test went RED to GREEN
  (`bd8d5emvk.output`, `bpxvqs79a.output`). An entirely distinct baseline at
  an exhausted shared budget was not tested. These are allocation invariants,
  not whole-process memory measurements.
- `docs+tests-3`, `docs+tests-5`, `docs+tests-6`: the swap tests use the
  current test binary in a disposable checkout layout; `desktop-dev` builds
  its server sibling; the proxy test installs two distinct inherited values
  in an isolated test process. Swap and development launch checks passed
  (`b34seynhl.output`, `bm01wzikb.output`). The original proxy test passed
  with removal disabled in scratch; the new test failed there and passed
  against the real behavior (`bqidmyex4.output`, `bx21cnvch.output`).

`bugs+impl-6` is confirmed but unchanged: giving a normal server shell the
existing command socket would expose more than Status, and a durable route
across window replacement needs agreement at the existing GLD-014 boundary.
`docs+tests-4` remains open: the second account and non-writable parent were
not exercised, and no gate permissions or installation contract were changed.
`adversarial-1` and `adversarial-8` remain unverified beyond the listed
positive cleanup checks. No new lasting rule was introduced; the GLD-010
rollout and routing contract remains in force.

The final non-key preview confirmed the workspace close, restored-tab Close,
Check Again/Quit, isolated cleanup refusal, Restart inventory, busy Paste and
Find before and after reconnect (`bt0yay6fd.output`). The same PTY accepted
input after reconnect, and Find showed one highlighted match in both captures.
Close Project passed in the owner-block build (`btvrna4sp.output`); two final
replays were **UNVERIFIED** because the foreground guard stopped them before
completion (`bt0yay6fd.output`, `b05mq2h5a.output`). The ordinary 80-column
scrollback and title reattached unchanged in the real socket trial
(`bbalgf5ii.output`).

Final automated verification on the task worktree: `just check`,
`just test-headless`, and `git diff --check` all passed with Rust 1.98.0.
The two suites used disposable home and state directories, without global
hooks; the code diff was unchanged across the run (`bn6bsljw4.output`).
The saved review files still match their baseline SHA-256 digests.

Throughput parity remains **FAIL**, system Copy remains **UNVERIFIED** and
Clear Terminal is out of scope. No new benchmark, review, staging or
publication took place.

### Follow-up: two process-cleanup corrections

Baseline `cfacd442fb041c62e204c88b5f3bf8b685b5228f`. The original Close
Project trial on this commit passed; its receipt and screenshots remain in
`cfacd44-check.upMLFHUg/native-state`.

| Finding | Baseline and corrected evidence |
| --- | --- |
| `adversarial-1` | **RED → GREEN, simulated census.** With the same confirmed member and no child-group leader record, cleanup previously skipped the group. It now selects the group from a fresh session census while the PTY leader is still reserved. Old, absent and unconfirmed groups grant no signal authority. No synthetic process IDs reached OS calls (`cfacd44-check.upMLFHUg/census.log`, `cleanup-fix.Q6MUv9y3/census-green.log`, `targeted.log`). A real group with its own leader already reaped was not recreated: **UNVERIFIED**. |
| `adversarial-8` | **RED → GREEN, real disposable PTY and simulated cleanup evidence.** Before the correction the server closed cleanly without checking the modeled outstanding work. Now the failed launch has a receipt registered before spawn. The reaper checks the owned session, and both runtime and installation witnesses remain after Stop or grace expiry if verification fails. Suppressing just the receipt after the real child was reaped also retained both witnesses at the shutdown deadline. The neighboring shell answered before shutdown. With real verified cleanup, and separately with a refusal before spawn, Stop retired both witnesses. An actual extra group during partial startup was not created: **UNVERIFIED** (`cfacd44-check.upMLFHUg/witness.log`, `cleanup-fix.Q6MUv9y3/witness-green.log`, `missing-receipt-green.log`). |

The short Close Project check after the corrections also **PASS**: the
signed non-key preview removed the exact project, tab and PTY; the other
shell accepted input at the same PID and boot. See `close-project.log` and
`native-state/` in `cleanup-fix.Q6MUv9y3`. All fault seams were confined to
scratch. The isolated `just check`, separate `just test-headless`, and
`git diff --check` passed with the rustup-selected Rust 1.98.0. The first
attempt used a temporary path longer than Darwin's Unix socket limit; the
successful runs used private short paths (`just-check-short.log`,
`just-test-headless-short.log`). This follow-up does not change the rollout
or close GLD-011.
