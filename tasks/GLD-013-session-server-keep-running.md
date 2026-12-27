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
  - scripts/session-menu-assets.py
  - scripts/test-session-menu.py
  - crates/terminal/src/terminal/emulator/job.rs
  - crates/session/src/desk.rs
  - crates/session/src/server.rs
  - crates/session/src/server/client.rs
  - crates/session/src/server/lifetime.rs
  - crates/session/src/server/local.rs
  - crates/session/src/update/bundle.rs
  - crates/session/tests/server_local.rs
  - crates/desktop/examples/session-server-preview.rs
  - crates/desktop/src/lib.rs
  - crates/desktop/src/main.rs
  - crates/desktop/src/native_preview/session_server.rs
  - crates/desktop/src/root/files.rs
  - crates/desktop/src/root/quit.rs
  - crates/desktop/src/root/render.rs
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/settings.rs
  - crates/desktop/src/root/status.rs
  - crates/desktop/src/root/watch.rs
  - crates/desktop/src/system.rs
  - crates/desktop/src/view/menu/mod.rs
  - crates/desktop/src/view/session_server.rs
  - crates/desktop/src/view/settings/**
  - crates/desktop/src/system/session_menu.swift
  - crates/desktop/src/i18n/**
  - docs/decisions.md
  - docs/desktop-dev.md
  - docs/runtime-ownership.md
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
- [x] WHEN the last interactive client detaches and a finite timeout is
      selected THEN the server keeps its sessions running until the timeout
      expires, then shuts down through the existing guarded drain. A qualifying
      interactive reattach before expiry cancels the timer; the next last
      detach starts a full interval. A one-shot CLI, hook or job does not
      cancel or extend the timer.
- [x] WHEN **Never** is selected and the last interactive client detaches THEN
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
- [x] WHEN any agent is working THEN the server holds a no-idle-sleep power
      assertion (an `IOPMAssertion`, as `caffeinate -i` takes), and WHEN
      every agent rests THEN it is released; a closed lid on battery is not
      covered (*Limits*).
- [ ] The menu bar item is the signed macOS accessory helper inside the same
      Guild.app. WHEN it exits THEN the server is not stopped; WHEN the
      exact server boot ends THEN the helper removes its item and exits.
      Open Guild attaches to that boot or reports it gone, with no restart.
      AppKit stays in the helper's platform code, outside the core.
- [x] `CHANGELOG.md`; the settings row, the menu bar item and the stop sheet
      designed in Penpot and approved before they are coded (`docs/penpot.md`).

## Design

**Contract.** Acceptance above, [GLD-010](GLD-010-session-server-design.md#design)
(lines 250–329, especially 285–312) and [decision 61](../docs/decisions.md#L879)
apply. The finite choices extend the original grace; **Never** is the old
keep-running-on case. This changes neither the owner nor the rollout. Closing
Desktop detaches, closing a tab still closes it, Stop ends this boot and only a
separately confirmed Desktop Restart may replace it. Keep the existing quit,
dirty-file, workspace and notification guards. No new CLI route, simultaneous
observers, input handover or Chat work (GLD-014/015/018).

**Design approved 2026-12-26.** The parent owns Penpot promotion and the
native comparison. The approved boards are Before, Options, Custom hours,
Settings states, Menu bar, Stop, Changed and Stop states. Line references
below describe the original design against `d3f3a38`, with crate paths
relative to `crates/` and Desktop modules to `crates/desktop/src/`.
Implementation choices and departures are recorded with the plan below.

### One saved choice, one server clock

- Use a separate, versioned lifetime record per canonical state directory,
  not a second mode flag or an enum in shared `settings.json` (see
  [settings rollback](../docs/traps.md#L1829)). In `crates/session/src/server/`
  share validation and a bounded, no-follow read. Only `DesktopWriter` writes,
  like `local.rs:340–385` (private temporary file, sync, atomic rename, directory
  sync). The server reads before publication; it never takes the Desktop
  lease. Absence means 60 seconds. Report malformed or inaccessible data,
  keep the last applied value (60 seconds on a fresh boot) and do not overwrite
  the record on read. Keep offline mode recovery independent. Do not consult
  lifetime to start Standalone.
- Keep the choice, not just seconds: 1 minute, 1 hour, 1 day, Custom with a
  positive whole count and minutes/hours/days, or Never. Preserve `24 hours`
  as entered. Check decimal parsing, multiplication by 60/3,600/86,400 and
  representability on both sides. Never is not zero or a very large timeout.
- `root/settings.rs:350` saves ordinary preferences, and `root/server.rs:628`
  saves **next launch** mode. Neither updates a running owner. Propose a
  separate serialized save through the writer and the existing Desktop worker
  (`root/server.rs:663,2016`). After durable save, apply the same value and
  record generation over a negotiated private lifetime method, qualified by
  current writer, attachment and boot, with a control receipt. Acknowledge
  the effective generation and value. No disk or socket waits on the UI or
  server control loop. Serialize edits through acknowledgement; fence late
  replies by writer/boot/edit. Settle outstanding saves before orderly detach.
- Disk and RPC are not one transaction. On write failure do not send; after
  uncertain rename re-read. On lost reply inspect effective state/receipt,
  never replay an uncertain mutation. Reconcile the latest committed record
  on qualified attach and on writer loss (bounded off-loop read, discard stale
  results); do not depend on another window opening for a saved Never to take
  effect. Show saved but unconfirmed separately from applied. A stale boot,
  missing capability or failed save is not success or permission to restart.
- Replace `Owner.grace/deadline` with a monotonic idle interval and optional
  expiry in `server/src/lib.rs` (loop at 89 and 196, detach at 514, attach at
  1717). `server/src/main.rs:48–56` passes a fixed `GRACE_PERIOD` today. Start at
  `listener.published_at()` even with zero sessions, or at the last qualified
  detach (including peer death or writer loss). Only a successful interactive
  attach before expiry cancels it; the next detach gets the full current term.
  **Never** disarms the timer; leaving **Never** while empty starts a full
  interval then. For a finite edit while already empty, propose keeping the
  original idle start:
  shorten past elapsed time and drain now, lengthen from that same start.
  Equal values, reads, hello, CLI, hooks, IDE, helper, jobs and agent activity
  never move the start. Recheck expiry before dispatch/admission after waiting;
  neither attach nor a late policy result can reopen a quiescing owner.

### Affected work and the shutdown boundary

- Today's `session.list` and `Owner::stop` (`server/src/lib.rs:723,1427`)
  use `Terminals.revision`. It misses changes on the agent board,
  `PrepareLaunch` waiting in a peer (`peer.rs:160`) and `pending_job` waiting
  for durable reservation (`lib.rs:940–1066`). A join of three client polls
  cannot prove what was confirmed. Keep the screen inventory for reattach;
  add one bounded owner snapshot `{boot, inventory_revision, affected_work}`
  for the helper and Desktop Restart, with one monotonic revision per boot.
  Negotiate the richer pair of inventory/confirm methods in
  `session/src/server/{handshake,client}.rs`. Keep the existing framed Unix
  connection and control receipts. Refuse an incomplete or oversized list;
  neither `Root::running_sessions` (counts tab bodies) nor `job.list` (requires
  a Desktop attachment) can supply this confirmation.
- Track admitted launches by operation and attachment **before** releasing
  control for IDE readiness or stopped-source inspection. Settle on success,
  refusal, timeout, peer loss and cancellation even if no callback returns.
  Replace a reservation with its exact runtime generation, never two rows.
  Include live shells, managed agents (including starting/unbound), closing
  or unverified work labelled as such, and `Starting`, `Running`, `Cancelling`
  jobs, including hidden and archive jobs. Join `Jobs.book` to `streams` by
  job ID; do not count a job PTY again. Finished receipts and retained exited
  screens are not running work. Warn that in-memory screens end with the boot.
  Use bounded display names, kind, state and an identity discriminator, not
  argv, prompt, environment or output. Working agents first, stable ties.
- Advance the revision at each relevant admission, replacement, binding,
  activity/turn, cancellation, exit and cleanup transition, including a change
  back to the same visible list. Not on repaint, output, Seen, notification
  or polling. Refresh owner observations before snapshot and compare. In one
  owner turn validate caller, operation, boot and revision **and** close
  mutation admission. A stale list stops nothing: fetch a complete fresh cut
  on the same boot and require another explicit decision. Wrong boot means
  gone, not consent for its successor. Guard empty lists too. Do not let a
  legacy terminal-only confirmation authorize work it could not display.
- Share this transition between helper Stop and Desktop Restart; expiry uses
  the same drain without a question. Seal new and queued mutations, including
  hook continuations, prepared launches, job settlement and managed input.
  Revoke writer grants and staged paste before waiting for the bounded stop
  reply; cancel peers, stop owned groups and reap. Preserve job completions,
  settle unspawned reservations and confirm final receipt writes before clean
  retirement. `Jobs::tick` (`jobs.rs:580`) queues saves; `Terminals::stop`
  (`terminals.rs:1186`) clears entries. Neither alone proves that final flush.
  Unverified cleanup leaves the runtime and installation witnesses intact.
  A stop acknowledgement means stopping, not verified exit; never retry a
  lost Stop blindly. Keep Restart's positive exit and lease checks
  (`desktop/src/root/server.rs:2401`); the accessory has no replace action.

### The accessory and Open Guild

- Propose a signed `guild-menu` sibling binary in `crates/desktop`, reusing
  `desktop::system` for AppKit and Desktop's translations without opening a
  Root or a Dock window. Keep `guild-desktop` the default run target. A
  window-owned item would vanish on quit; adding AppKit to `guild-server` or
  giving the IDE adapter a second role would couple unrelated lifetimes.
  In a graphical macOS session only, the server supervises one child per boot
  independently of policy and attachment. Reap before bounded-backoff restart;
  no restart during drain. Helper failure never ends work. No login service.
- Follow the owned-child check in `server/src/ide_adapter.rs:31` and
  `lib.rs:748`: private same-UID socket, qualified peer PID against the live
  child, fresh helper generation, expected endpoint identity and boot. Reserve
  bounded control capacity without consuming Desktop/IDE slots. A persistent
  peer is not `Owner.interactive`. Restrict it to liveness, Open, inventory and
  guarded Stop, with its own operation epoch; no Desktop writer, PTY, hooks
  or IDE authority. Verify parent lifetime independently of a transient RPC
  failure. Disable actions while unverified; on exact parent exit or replaced
  boot dismiss any sheet, remove the item and exit. Join on normal shutdown.
- **Open Guild** asks that owner for the current qualified Desktop. Deliver a
  bounded activation request to that attachment via the Desktop worker's
  control poll. Check it again on the window thread in `root/watch.rs:38`,
  not in paint, and acknowledge after bringing the main window forward
  (`root/quit.rs:96`, including hidden/minimized). Do not activate by app
  name, cached PID or state path alone. A timeout is not proof of absence.
- With no attachment, have the helper launch only the verified sibling
  `guild-desktop` with a short-lived, single-use connect-only ticket for the
  canonical state, endpoint and boot. Pass it privately, not in session
  environments or logs. Resolve `paths::state_dir()` to that exact directory
  and handle the private entry before argument rejection and backend selection
  (`desktop/src/main.rs:31–69`, `root/server.rs:56–80`). Keep the sole writer
  lease; on contention recheck the qualified attachment or report busy. Never
  create a second writer. Coalesce simultaneous Open requests.
- `Client::connect` (`session/src/server/client.rs:361–407`) checks identity,
  not a specific boot, then immediately attaches. Validate boot **before**
  `desktop.attach` and consume the ticket with the writer proof. Carry the
  restriction through `Actor::run/connect` (`root/server.rs:1556,1758`),
  including retries: no `NotFound` spawn, automatic replacement, other boot
  or embedded fallback. Report gone/unavailable on failure. Only a later,
  separate confirmed Restart can authorize replacement.
- Restore the saved layout through `root/tabs.rs:564,1301` and the existing
  live projections, not launch or resume. Match shells on the expected boot
  and session, managed targets by exact generation, workspace, harness and
  conversation, jobs by stream and pane. Preserve final read-only screens,
  statuses, unread and notification positions, overlays and IDE port. A lost
  link is not an exit. GLD-012 only saves a managed binding once confirmed
  (`root/server.rs:1458`, `root/status.rs:243`, `desktop/src/lib.rs:1596`).
  Exercise quit before that first observation: reconcile only with exact
  admission evidence, never guess from a label or relaunch on a miss.
- Package and sign inside-out (`justfile:108`, `scripts/bundle.sh:41,62`).
  Extend `session/src/update/bundle.rs:266,357` with a separate sealed helper
  declaration and regular-file, in-bundle, architecture and signature checks.
  Keep the v1 server marker and seal compatible with older updates; reject
  incomplete declared pairs. Resolve siblings under the canonical installation
  fence, never PATH. Revalidate delayed launches. Keep the shared gate through
  helper cleanup; no inherited lease leaks to Desktop or PTYs. Staging remains
  possible; swap and rollback still defer for any live or unverified owner,
  across state directories. Stopping one server is not installation clearance.

### Activity and presentation

- Compute Working once on the server for ordering and power. Use live managed
  generations and the authoritative root report (`terminals.rs:709,1068`,
  `session/src/status.rs:299`), including the bound Pi tracker. Exclude exits
  even with a retained Working record, close, lost/unknown evidence, waiting,
  idle, done and failure. Neither an input latch, an active shell/job nor the
  Desktop's last projection proves work. Reconcile after reports, hooks and
  lifecycle changes without a window. Use `IOPMAssertionCreateWithName` and
  `IOPMAssertionRelease` in a macOS-only guard in `server/src/power.rs`.
  Hold one `PreventUserIdleSystemSleep` assertion from first worker to last
  rest, release on drain/error and report failed acquire/release without claiming
  success or accumulating assertions. No `caffeinate` subprocess, display
  assertion, energy setting change or exemption from the shutdown timer.
- Proposed boards: Settings → Terminal, a second row under Terminal mode before
  Typography (`view/settings/catalog.rs:252`, `sections.rs:169,530`). Reuse
  the wrapping card, `theme/settings.rs` controls, `choices.rs:127,189` and
  `TextField` for the custom number beside a unit choice. Distinguish active
  from next mode and live application from restart-only changes. Show presets,
  Never, valid/invalid drafts, saving, unavailable and unconfirmed states.
  Propose immediate preset selection, explicit Apply/Enter for valid custom
  input and Escape to discard. No writes while typing or changing units.
- The macOS status item is **not** the customizable Session Server title-bar
  item (`view/session_server.rs:68,133`). Keep that item's Restart and recovery.
  On the helper's main thread use accessory activation policy, an
  `NSStatusItem` with a native menu (Running, Open Guild, Stop…) and a
  helper-owned confirmation panel. Keep IPC off that thread; do not require
  a Desktop window to host the question. Use the existing Restart anatomy as a
  reference (`view/session_server.rs:466`, `theme/mod.rs:1099`): checking,
  empty/list, changed warning, stopping and unavailable; scroll long lists,
  focus Cancel initially and after changes, Escape cancels before submission,
  no default destructive Return. Use English and Russian throughout.

**Resolved with the boards.** Show the row for active or next Experimental
server, editable only on a qualified supporting connection. Apply presets
immediately, Custom on Apply/Enter only, Escape to discard. Keep the finite
idle start. For the two unillustrated cases the implementation uses one-time
Open with no mode write, and a short boot identifier in the item tooltip.

## Plan

**Execution order.** Approval preceded the implementation. Checked plan
items indicate implemented steps; the evidence below distinguishes exercised
checks from the native and fault-injection cases not run. For each code step
first run the named new cases against the old path
and verify the intended failure, then implement, rerun those and adjacent
regressions to green and commit by name. Record any deviation here. Spec
review budget is zero; the two code rounds are a ceiling, not authorization
for provider calls or external review.

**Isolation for every check.** Use disposable project and state roots, private
`HOME`, `ZDOTDIR`, `CODEX_HOME`, `GUILD_STATE_DIR`, `GUILD_NO_GLOBAL_HOOKS=1`,
no inherited Guild sockets/session, status line, credentials or provider
configuration. Verify actual paths, including on accessory reopen. Use the
[login-shell stand-in preflight](../docs/desktop-dev.md#L140) and fixture-only
sockets. Private HOME does **not** isolate Keychain: production Usage can run
`/usr/bin/security` (`root/usage.rs:395,514,610`). Use diagnostic isolation
for fixtures and a disposable offline macOS login with no personal Keychain
or external integrations for the signed trial; otherwise report it unverified.
No live providers, user config edits, global hooks, installed app or other
windows. Check native permissions first and target only verified fixture PIDs.

- [x] **Policy and clock.** In `crates/session/tests/server_local.rs` and
      `crates/server/tests/control.rs` cover missing, round-trip presets and
      custom units, zero/negative/fraction/overflow, bad files and failed save.
      Test monotonic boundaries with injected instants and real short-grace
      sockets: publication, detach, writer loss, just-before/at expiry, full
      reset, both Never transitions, finite edits and empty Never until Stop.
      Keep sending hello/list and hooks with a job running: expiry must stay
      at the original instant. Implement the shared record, server clock,
      negotiated apply/read and Desktop worker reconciliation. Test lost
      replies, stale generations, unsupported peers and quit during save. Run
      `cargo test -p guild-session --test server_local`, `cargo test -p guild-server`
      and `just test-crate guild-desktop --lib root::server`; commit.
- [x] **Settings and quit.** Add isolated Desktop tests for the five choices,
      search, draft validation/paste, unit change, focus, cancellation, failed
      persistence and active versus next mode. Wire the approved row and both
      languages. Prove a changed duration applies on the same PID/boot and
      survives relaunch. Exercise Cmd+Q, close button and external Quit through
      `root/files.rs:615`, `root/quit.rs:26` and `root/server.rs:155`: cancel,
      dirty file, confirmed detach and notification drain; Standalone still
      asks and starts neither child. Run `just test-crate guild-desktop --lib`
      and compare the isolated row to the boards; commit.
- [x] **One guarded drain.** In the control suite pause IDE/stopped checks and
      job persistence before spawn. Capture a list, admit a job, reject the
      stale Stop and prove old and new work still run. Repeat for status-only
      change, exit, same-name replacement, empty list and wrong boot. Implement
      the owner inventory, shared Stop/Restart and final settlement. Reconfirm
      and race input, hooks and late launch callbacks: no new spawn/write,
      no duplicate rows, groups reaped, durable receipts reload, failed cleanup
      still fences restart and swap. Rerun server control, Desktop Restart and
      GLD-012 job/restore fixtures; commit.
- [x] **Power.** With real PTYs exercise two overlapping Working agents,
      blocked/idle/done/error, Pi binding loss, exit while Working, detach,
      expiry and explicit Stop. Implement the shared predicate and IOKit guard.
      Rerun server tests including assertion failure and repeated ticks. With
      a Pi stand-in (`begin`, `finish`), check `pmset -g assertions` for the
      **server PID** while working with and without Desktop and absence after
      last rest, even on Never. Commit.
- [x] **Accessory and Open.** Pin wrong helper/boot, no PTY authority, peer
      saturation, helper death, headless operation, duplicate Open, busy writer,
      expired ticket and boot replacement between hello and attach. Implement
      supervision, private control, activation and connect-only startup, then
      the approved menu and sheet. Run `cargo test -p guild-server --test control`,
      session client and Desktop tests. Prove that a helper kept connected
      through expiry does not pin the server, that no launch follows a miss,
      and that Cancel and stale reconfirmation work. Check the saved mode
      conflict, quit before binding, and independent helper exit; commit.
- [x] **Signed integration.** First reject missing, escaping, wrong-architecture
      and unsigned declared helpers in update fixtures. Wire packaging and
      verification; run `cargo test -p guild-session update`, `just boundaries`
      and `just bundle` in the task checkout. Verify the sibling and outer app
      with `codesign --verify --deep --strict` and `lipo -verify_arch arm64`
      on the executable. Exercise old/new bundles, two disposable state roots,
      delayed launch during swap, deferral and rollback without installation.
      Run the native Checks below, including minimized Open, helper relaunch,
      default expiry, Never past 60 seconds, two restores, detached exit and
      Stop while attached and detached. Compare boot, server/child PIDs, PTY
      generations, conversations, screens, status, single-pane job targets,
      overlays, IDE port and one notification. Compare both languages, themes,
      narrow/large text, pointer and keyboard focus against approved boards.
      Record evidence and gaps; commit.
- [x] **Integration and lasting decisions.** Update `docs/runtime-ownership.md`,
      `docs/desktop-dev.md` and one user-facing Unreleased changelog line. Run
      isolated `just check` in project order and repeat affected native checks
      on the final build. Record only verified Acceptance results here; parent
      handles Penpot promotion and integration. Amend decision 61 in
      `docs/decisions.md` for any lasting rule or state here that none arose.
      Commit the verified result.

### Implementation and evidence

- **Policy (`1beb2af`) and settings (`aa36908`).** `server-lifetime.json` uses
  a strict, independently replaceable record with a UUID revision rather than
  a numeric schema version. Positive decimal `NonZeroU32` counts fit in `u64`
  seconds even in days. Reading the initial record happens during owner setup
  after bind, before dispatch; the interval still starts at publication. The
  clock unit test covers finite and Never transitions. `server_local` checks
  round trips and bad data; control tests exercise publication, reattach,
  one-shot traffic and saved Never. The settings catalog and the real Desktop
  fixture check the five choices, no save on unit edit and same-boot Hour ACK.
  Existing quit, dirty-file and Standalone ownership paths remain in force.
- **Drain (`ec2bce5`).** Extend the owner revision instead of maintaining
  parallel counters. `server.work` supplies the richer cut; `server.stop`
  retains its receipt and refuses terminal-only consent for a job or pending
  launch. The adapter fixture catches the old unchanged revision before spawn.
  `stop_rechecks_a_new_job_and_saves_its_final_receipt` checks the stale and
  legacy refusals, both PIDs still live, no duplicate row, cleanup and disk
  outcome. Integration found a second race (`6b2f9ce`): a submitted follow-up
  could be interrupted before its first Working report. The Codex fixture
  reproduced it and now requires refusal of the stale cut. Admission and
  settlement invalidate it; power still follows reports, not a pending input.
  The supervisor stops retrying launches when the owner seals admission.
- **Power (`7d41731`).** The opt-in `only_working_agents` test used the actual
  server executable, two shell stand-ins reporting OSC 7501 and Never. On
  PID 52590, `pmset -g assertions` counted 0 before, 1 for both, 1 detached
  with one waiting, 0 after the other exited while Working, 0 after Stop.
  A separate local trial on the release executable (PID 49476) used the
  production Rust client and the fixture Pi script with file-gated begin and
  finish. The owner kept one assertion for 62.4 seconds with no attachment
  or writer, then released it while detached. The same boot and generation
  returned with one turn and one completion; explicit Stop exited cleanly.
  IOKit failure injection was not performed.
- **Accessory (`2d28d17`).** A Swift/AppKit sibling in `desktop/src/system`,
  compiled by the existing bundle script like the renderer, avoids linking
  GPUI or adding another runtime to the owner. It has its own EN/RU text,
  light/dark palette and system symbols, not the Desktop translation tables
  or custom tints. A private inherited Unix socket pair replaces an extra
  listener role: one outstanding request, bounded frames, increasing sequence
  per child and no retry on uncertainty. This avoids competing for public
  peer slots. The child checks parent PID, watches exit and EOF and does not
  create an item outside a login session. It checks its signed sibling before
  passing boot and ticket by pipe. The window attaches before GPUI startup;
  retries remain pinned until explicit Restart. Socket tests cover a forged
  ticket, wrong boot, coalescing, activation acknowledgement, an outstanding
  Open through expiry and changed Stop. A prior positive launch receipt may
  persist just boot and terminal before first binding; restore must still
  qualify the generation and conversation. The four-harness fixture exercised
  this admission-only cut; another test catches a first binding after exit.
- **Signed integration (`543bb9b`).** `just bundle`, arm64 `lipo`, deep strict
  `codesign` on app and siblings, `just boundaries` and session update tests
  passed. The new marker is `session-menu`; the server marker remains `1`.
  A signed disposable command-line accessory exited twice on each of two
  servers in the same installation; the test exposed the `/tmp` alias, now
  resolved before validating the sibling. Replacement stayed fenced until
  both retired and after an unverified crash. This is not an AppKit trial.
- **Integration.** Decision 61, runtime ownership, the isolated trial and
  Unreleased describe the new behavior. All checks used disposable state and
  homes with private stand-ins and no inherited Guild sockets or global hooks.
  The manual preview uses the diagnostic Root also after Open and never
  starts automated window probing. The parent owns the remaining native
  checks: gestures, focus, appearance, helper visibility, two native restores,
  Never beyond a minute in the native menu and shutdown with and without a
  window. No signed production window was opened. No independent review was
  run here. No deliberate disk stall during job reservation, every transport
  loss boundary or simultaneous paste/hook/Stop stress run was performed.
- **Final gate (`6b2f9ce`, documentation followed).** Isolated `just check`
  passed in project order: format, Clippy with warnings denied, boundaries,
  then the four-thread workspace suite (Desktop 1,125 unit and 1,563 public
  tests; server 5 unit, 50 control and 1 executable; zero failures).
  Earlier runs had intermittent worktree removal, configured harness launch,
  commit index lock, availability, forge and cold IDE readiness failures.
  Each passed separately and in the final full run. A separate remainder run
  saw an empty PID file in the HUP fixture and missing Go and Node in the
  private PATH. The PID test passed separately; linking just those installed
  tools into the temporary bin fixed the offline Go and plugin checks. No
  product or test timeout was raised and no system configuration was changed.

### First review corrections and evidence (2026-12-27)

- **Admission and Stop (`43f1f59`).** With the Desktop writer still held,
  the socket fixtures closed the peer during IDE preparation and during a
  FIFO-gated durable job reservation. Both previously spawned; now both
  return negative receipts, leaving the original shell alive. Qualification
  probes the socket without consuming a queued next frame; only finished
  workers are joined on the ordinary reap path. The agent-only Pi case
  previously accepted `session.list` alone. Require a current `server.work`
  cut on this attachment even for an empty server or shells alone: the
  shipped Restart path already requests it. The private menu retains its
  own cut. No compatibility exception for an incomplete Desktop list.
- **Terminal publication (`43f1f59`).** The synchronous observer test saw a
  missing result at cleanup. Publish the job result first and retain the
  independent process cleanup verdict, including when HUP fails. The Stop
  fixture also checks the final durable job receipt.
- **Early exit (`056b64c`).** A real managed PTY exited with code 7 before
  binding. Restore previously reported a different boot. Two fresh Desktop
  roots now read its exact final output with one launch, no active terminal,
  no bound conversation or resume target, and rejected input, paste and
  resize. Bound-exit and live reconnect checks remain separate.
- **Save and quit (`2ee69e2`).** Ruling: write on the background executor,
  not behind the RPC queue or a chime permit. Refuse orderly close immediately
  while writing; the person retries after it settles. No UI wait, automatic
  quit after failure, or second disk write. After publication, the actor
  applies the pending revision and confirms it by exact ACK or readback.
  Dropping a connection after ACK no longer resurrects Pending. GPUI runs
  the disk task with a parked actor, including Never, close before rename,
  failed publication and a lost acknowledgement. The separate socket trial
  discards a reply and disconnects again between rename and apply, then
  verifies the same boot and saved revision. The live worker fixture runs
  the disk task before subscribing the deterministic UI scheduler to OS
  thread events. It still requires the same-boot Hour ACK.
- **Keyboard and preview (`2ee69e2`).** The isolated Settings window caught
  lost focus after unit selection. It now exercises zero, Escape, unit change,
  Enter, Apply and persistence. Activation already preceded the diagnostic
  early return; quit did not. Start the manual watch at window creation and
  route quit without enabling production integrations. The first-tick test
  observes routing, not an actual macOS termination gesture.
- **Presentation (`49aa3ef`).** Compile local theme export values and Guild
  SVGs into the signed sibling. Use secondary text ink for the small Pi and
  shell strokes on raised rows. The windowless Swift check previously saw one
  mark and English on the first Russian opening. It now sees four distinct
  images per palette, three distinguishable same-name labels including a
  prefix collision, and EN/RU/EN on first preparation. The button now presents
  a native menu after the asynchronous preferences read; actual tracking,
  accessibility, focus and panel appearance still need a native trial.
- **Gate.** One isolated `just check` on `49aa3ef` passed: format, Clippy,
  boundaries and the four-thread workspace suite, including 1,127 Desktop
  unit and 1,563 integration tests, 51 server control and 116 terminal unit
  tests. A targeted hidden-job fixture timed out once, then passed alone,
  in the targeted group and in the full check without deadline changes.
  The opt-in power trial observed 0/1/1/0/0 assertions on server PID 5478.
  The integration owner observed the **earlier** signed diagnostic menu and
  IDE/menu/server exits at 60.05/60.21/60.24 s after SIGTERM of an empty
  trial Desktop. That was not Cmd+Q or a click. No locked-screen interaction,
  provider calls or independent review here. The integration owner retains
  native checks and the second review. No new durable decision beyond 61.

### Second review corrections and evidence (2026-12-27)

- **Late publication (`d4724c9`, `33f1ef8`).** Controlled clock tests first
  missed a Never published after the completed detach read and expired on a
  read begun before the deadline. Follow the disconnected writer off-loop,
  checking the lease before the read, and serialize the final deadline sample
  with publication using the existing file-lock primitive. No connection,
  network acknowledgement or second write is needed. Tests cover both
  directions, finite edits from the same idle start, superseded reads, a
  malformed record and a missing record after acknowledgement. The first
  workspace run exposed a writer acquisition returning Busy. A redundant
  lease probe at publication could race the first writer; now only detach
  starts follow-up reads. Startup still reads the policy before dispatch.
- **Manual input (`5c0ce8c`).** Both Desktop and the private menu previously
  accepted stale Stop after input. Invalidate their shared work revision
  on queue admission, including the last part of a staged paste. Socket and
  PTY tests check refusal, partial staging, Enter, short and large paste,
  replay and fresh consent. The macOS trials on server PIDs 79166 and 178 saw
  0/0/1/1/0/0 idle sleep assertions: none even after both PTYs acknowledged
  Enter, one only after Working, one while detached with one worker left,
  none after rest and exit or after shutdown.
- **Waiting before binding (`c47095f`).** The isolated Desktop timed out
  waiting for a live unbound screen. Two fresh roots now see the same
  approval prompt from one launch. Wrong boot, generation, harness and
  workspace are refused. A guessed conversation cannot reconnect or submit
  managed input. A manual PTY reply lets the stand-in post `SessionStart`
  to the server hook socket; the binding matches its Codex fixture rollout. The exited,
  unbound neighbor remains read-only on both opens.
- **Gate.** The first `just check` on `c47095f` also caught the hook fixture
  reading an empty `door` before its shell wrote the first line. Both failed
  cases passed separately and with four threads. The complete isolated
  `just check` on `33f1ef8` passed without timeout or fixture concessions:
  format, Clippy, boundaries and workspace tests, including 1,127 Desktop
  unit and 1,563 integration tests, 8 server unit and 53 control tests, and
  116 terminal unit tests. These are local protocol, PTY and GPUI checks,
  not native menu clicks, Cmd+Q, focus or appearance verification. The
  integration owner retains the native trial. Both code review rounds are
  accounted for; no additional review or new durable decision.

### Final native trial (2026-12-27)

The clean local bundle at `50e06f4` passed `codesign --verify --deep --strict`
and arm64 checks. A fresh, isolated, re-signed copy replaced only Desktop with
`session-server-preview` built with `native-policy-probe`. The other five
executables matched the local bundle byte for byte. The fixture was empty
and had no saved timeout.

`NSRunningApplication.terminate()` targeted the verified test Desktop.
`kqueue` confirmed its exit 0.122 s after the request. Accessibility reported
the same enabled Guild Server `AXMenuBarItem` with the same boot prefix before
and after Desktop exited. Measured from the request, the IDE exited at
60.161 s, the menu at 60.210 s and the server at 60.241 s — 60.119 s after
Desktop. The runtime witness was zero bytes and no test processes remained.

This was a termination request, not Cmd+Q or a click. The Mac was locked
(Cua reported `screen_locked`); no input was sent. That trial did not cover
live gestures, focus, Open Guild, Stop server or visual comparison.

The full `just check` on `33f1ef8` recorded 3,744 passed, 0 failed and
376 ignored across 28 suites.

### Native Open follow-up (2026-12-27)

After unlock, the first Open Guild through `AXExtrasMenuBar` activated the
existing window, but both actions were still disabled when the menu reopened
more than 200 s later. All 886 samples of the test helper's control queue
showed `request` blocked in the Foundation file read. The server had already
acted. On a persistent socket pair the unmodified Swift reader missed the
three-second test deadline for sending `check` after a short `activate` reply.

`776965e` reads available fragments with `recv` on the same serial queue.
Only LF completes a reply. The 256 KiB limit includes that delimiter. A frame
at the limit without LF also used to wait for another byte; it now fails immediately.
Only an interrupted read is retried, never the command. The private protocol,
server deadlines and Open polling interval are unchanged.

After `just bundle`, run `python3 -I scripts/test-session-menu.py` from the
checkout in the isolated environment above. Seven socket-pair trials passed:
short replies, fragments with a separate LF, the exact limit, overflow, EOF,
a Stop reply missing LF at EOF and a full unterminated frame without EOF.
The peer checked every command, sequence and token and saw no replay. In a
fresh signed copy the bundled Rust server launched the windowless Swift
probe, which obtained a launch ticket, checked its pending state, inspected
empty work and received Stop confirmation. The server retired cleanly.
No Desktop was launched in that protocol check.

### Continued native acceptance and diagnostic corrections (2026-12-27)

The integration owner observed the following in isolated signed trials:

- **Terminal settings (`45d7257`).** The default was 1 minute and the menu
  offered all five choices. Custom 0 showed validation, disabled Apply and
  wrote nothing on Enter. Escape restored 1 minute. Selecting Hours then
  pressing Enter saved 12 hours. Switching to Days did not write until Apply
  saved 12 days. Never persisted. At window width 1000 the controls wrapped.
  After the stalled test helper was terminated, the server replaced it on
  the same boot.
- **Repeated Open (`6462009`).** Only Desktop was replaced in a fresh signed
  diagnostic copy; the other five executables matched the bundle. After AX
  minimized the test window, Open Guild via `AXExtrasMenuBar` restored the
  same window ID and PID, cleared minimization and returned focus. The
  server, IDE and helper stayed in place. Both commands were available on
  reopening the menu. Stop with no work showed the 400 × 148 panel with
  Cancel focused. Escape closed it without stopping the server, and another
  Open worked. The invisible helper still held focus 10 s after Escape.
- **Detached work (`6462009`).** Never was selected in Terminal settings.
  The Pi stand-in failed its first version check for an undetermined reason;
  local `--version` reported `99.0.0` and the second launch succeeded without
  changes. No Pi timeout was adjusted. Fixture witnesses and the server
  showed Pi Working and Claude Waiting (Question), while the preview showed
  both idle and had not saved the bindings before quit.
- **Process and protocol evidence.** After the Mac locked again there was no
  further UI input. SIGTERM simulated loss of the test Desktop, not Cmd+Q.
  For over 60 s without Desktop or its writer, `kqueue` showed the same server,
  IDE, helper and two agents surviving; `pmset` showed one idle sleep assertion.
  A one-off local Rust `Client::connect_only` verified the peer and boot,
  original conversations, Working before Waiting and Never. A fixture file
  advanced Claude to Done. `guarded_stop` rejected revision 28 with both
  sessions alive, then accepted the fresh revision 29. `kqueue` confirmed
  all five exits, the assertion disappeared and the runtime witness was empty.
  This was neither a menu Stop with active work nor UI Open without a window.

**Corrections and checks.** `3bf8d51` limits the additional watch step to the
manual preview. A GPUI test first saw Idle instead of Working. With a parked
connection worker it now observes Working, Waiting (Question) and Done on
successive ticks and reloads the exact binding from disk before quit. It
checks that no completion acknowledgement is queued, no sound plays and the
Dock badge stays at zero with external integrations disabled. The production
status loop is unchanged.

`e83270a` retains the prior running application while the panel changes and
requests focus back only on explicit dismissal, when the helper is still
frontmost and the previous application has not terminated. Open discards the
target. The windowless `MENU_PREVIEW` dismissal check went from zero to one
activation request for cancellation and none for repeat dismissal, lost focus,
termination, programmatic discard or a submitted Stop. It uses a counter, not
OS activation. The seven socket-pair checks and signed Rust/Swift trial passed.

The isolated `just check` on `e83270a` passed: 3,745 passed, 0 failed and
376 ignored across 28 suites. A separate strict Clippy run with the optional
`native-policy-probe` feature reported two pre-existing lints in the automated
preview path (`let_unit_value` and `needless_update`); that path was not edited.

### Native reopen and retained Stop panel (2026-12-27)

In the isolated `0487801` trial the integration owner cancelled Cmd+Q, then
quit through the equivalent menu command. With Never selected, `kqueue`
confirmed 62.001 s without a Desktop or writer. Open Guild from the system
menu started a new Desktop on the same boot. The server PID, IDE process
and port, helper, Pi and Claude PIDs, both terminal generations and both
conversation identities were unchanged. Both terminal areas matched pixel
for pixel except for the cursors. Working and Waiting were visible and both
bindings were on disk before quit.

Stop listed working Pi first, then waiting Claude, with Cancel focused.
Escape closed the panel. Desktop was frontmost on the first observation,
but the helper was frontmost nine seconds later. The cause is unproven:
the helper schedules no reactivation on dismissal and discards stale work
replies. No change was made for that later observation.

Switching applications while Stop was open hid the panel without destroying
its window ID. AX and the on-screen window list no longer showed it. A new
Stop selection succeeded and closed the menu but did not reveal the panel.
The windowless Swift check reproduced one reveal for two explicit Stop
selections. It now observes two. Each selection captures the current return
target and requests fresh work. Asynchronous work and changed-list replies
neither raise the retained panel nor replace that target. The check uses
counters, not OS activation.

### Final native acceptance (2026-12-27)

The integration owner used isolated, signed diagnostic Desktop copies with
stand-in agents, not the installed application.

- **Two reopens and Stop without Desktop (`0487801`).** Twice, an orderly
  Quit followed by Open Guild from the system menu with no window running
  started a replacement Desktop. Pi and Claude kept their PIDs and start
  times. The server, menu helper, IDE and IDE port stayed the same. Both
  conversation bindings and PTY generations matched on disk. Working and
  Waiting were visible, and both terminal screens differed only in cursor
  blink. After the next Quit, confirming Stop from the menu without Desktop
  ended both agents, the IDE, helper and server. The runtime witness was
  empty and `pmset` no longer showed the server's sleep assertion.
- **Panel reopening and stale consent (`2affa16`).** In a fresh diagnostic
  copy the other five executables matched the bundle byte for byte. Switching
  to the test Desktop hid the Stop panel from both `AXWindows` and the
  on-screen `CGWindowList`. Selecting Stop again via `AXExtrasMenuBar` brought
  back the same panel. It showed Pi Working and Claude Waiting. Claude
  finished its turn while the panel was open. Pressing the old Stop showed
  “Review changes before stopping” with Working and Idle. Both agent PIDs
  remained live and Cancel had focus. Cancel closed the panel. After a direct
  `AXPress` on Cancel without Cua, the test Desktop was frontmost at every
  sample for 12.6 s. This does not resolve the earlier Escape observation.
- **Localization and Stop with Desktop attached (`2affa16`).** With Russian,
  the light theme and font size 13.5 selected in a 1000 × 640 window, Never
  appeared as “Никогда”. The first menu opening was already in Russian. The
  light Stop panel showed the expected Russian labels and statuses. After
  confirmation, `kqueue` observed both agents, the IDE, helper and server
  exit. The runtime witness was empty, the sleep assertion was released and
  no restart occurred. The timeout control became unavailable and Desktop
  reported an unconfirmed connection.

**Limits.** After that disconnect the diagnostic client retained the last
counts (one working, one unread) and Quit asked about sessions again. The
trial window was closed. This does not establish production Desktop behavior.
The trials did not cover every combination of jobs, long lists, wrapping
and notifications or a full visual comparison.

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
