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

## Design

**Contract.** Acceptance above, [GLD-010](GLD-010-session-server-design.md#design)
(lines 250–329, especially 285–312) and [decision 61](../docs/decisions.md#L879)
apply. The finite choices extend the original grace; **Never** is the old
keep-running-on case. This changes neither the owner nor the rollout. Closing
Desktop detaches, closing a tab still closes it, Stop ends this boot and only a
separately confirmed Desktop Restart may replace it. Keep the existing quit,
dirty-file, workspace and notification guards. No new CLI route, simultaneous
observers, input handover or Chat work (GLD-014/015/018).

**Proposal, not approval.** References are to `d3f3a38`, with crate paths
relative to `crates/` and Desktop modules to `crates/desktop/src/`. The
proposals below are unimplemented and unverified. The parent owns the
[Penpot process](../docs/penpot.md#L79). Stop
here until the person explicitly approves the settings, accessory and Stop
boards. The estimates in `touches` omit shared wire, startup, restore, update
and packaging paths below; coordinate those with the parent before coding.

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

**To settle with the boards.** Propose showing the row for active or next
Experimental server, editable only on a qualified supporting connection.
Confirm custom units/commit gesture and the finite-to-finite idle rule above.
One mode conflict needs a decision: if Standalone is saved for next launch
but the old boot survives without a window, should an explicit Open ticket
attach just this once, preserving the saved selection for ordinary launch?
Do not silently override the mode or start Standalone alongside that boot.
Also confirm how to distinguish concurrent local servers in the native menu.

## Plan

**Not started.** After explicit design and Penpot approval only, work in this
order. For each code step first run the named new cases against the old path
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

- [ ] **Policy and clock.** In `crates/session/tests/server_local.rs` and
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
- [ ] **Settings and quit.** Add isolated Desktop tests for the five choices,
      search, draft validation/paste, unit change, focus, cancellation, failed
      persistence and active versus next mode. Wire the approved row and both
      languages. Prove a changed duration applies on the same PID/boot and
      survives relaunch. Exercise Cmd+Q, close button and external Quit through
      `root/files.rs:615`, `root/quit.rs:26` and `root/server.rs:155`: cancel,
      dirty file, confirmed detach and notification drain; Standalone still
      asks and starts neither child. Run `just test-crate guild-desktop --lib`
      and compare the isolated row to the boards; commit.
- [ ] **One guarded drain.** In the control suite pause IDE/stopped checks and
      job persistence before spawn. Capture a list, admit a job, reject the
      stale Stop and prove old and new work still run. Repeat for status-only
      change, exit, same-name replacement, empty list and wrong boot. Implement
      the owner inventory, shared Stop/Restart and final settlement. Reconfirm
      and race input, hooks and late launch callbacks: no new spawn/write,
      no duplicate rows, groups reaped, durable receipts reload, failed cleanup
      still fences restart and swap. Rerun server control, Desktop Restart and
      GLD-012 job/restore fixtures; commit.
- [ ] **Power.** With real PTYs exercise two overlapping Working agents,
      blocked/idle/done/error, Pi binding loss, exit while Working, detach,
      expiry and explicit Stop. Implement the shared predicate and IOKit guard.
      Rerun server tests including assertion failure and repeated ticks. With
      a Pi stand-in (`begin`, `finish`), check `pmset -g assertions` for the
      **server PID** while working with and without Desktop and absence after
      last rest, even on Never. Commit.
- [ ] **Accessory and Open.** Pin wrong helper/boot, no PTY authority, peer
      saturation, helper death, headless operation, duplicate Open, busy writer,
      expired ticket and boot replacement between hello and attach. Implement
      supervision, private control, activation and connect-only startup, then
      the approved menu and sheet. Run `cargo test -p guild-server --test control`,
      session client and Desktop tests. Prove that a helper kept connected
      through expiry does not pin the server, that no launch follows a miss,
      and that Cancel and stale reconfirmation work. Check the saved mode
      conflict, quit before binding, and independent helper exit; commit.
- [ ] **Signed integration.** First reject missing, escaping, wrong-architecture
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
- [ ] **Integration and lasting decisions.** Update `docs/runtime-ownership.md`,
      `docs/desktop-dev.md` and one user-facing Unreleased changelog line. Run
      isolated `just check` in project order and repeat affected native checks
      on the final build. Record only verified Acceptance results here; parent
      handles Penpot promotion and integration. Amend decision 61 in
      `docs/decisions.md` for any lasting rule or state here that none arose.
      Commit the verified result.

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
