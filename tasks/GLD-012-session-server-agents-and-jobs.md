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

- [x] WHEN the window reloads while the server runs THEN every agent's
      status, kind, unread state, turn count and conversation identity are
      as before, and no completion is chimed twice or lost.
- [x] WHEN a supported managed harness starts or resumes THEN the server
      owns the exact session and conversation through the existing launch,
      permission and positive-quiescence guards. A retry after losing the
      reply inspects the original outcome; it cannot spawn a duplicate.
- [x] WHEN `GUILD_HOOK_SOCKET` is set on a managed launch THEN the hook
      reaches the server. Unknown, stale or misbound provenance is refused;
      the person's hook settings are not modified.
- [x] WHEN Desktop detaches or reloads THEN the Claude IDE adapter retains
      the exact port set at agent launch. With no eligible local window it
      refuses, including a parked diff from the old window lifetime. No
      remote IDE routing, no server TCP listener and no write by Guild.
- [x] WHEN managed live input is asked for THEN its gate reads the server's
      latch and the server's input epochs, and is never looser than today —
      the existing managed-input tests pass against it.
- [x] WHEN a terminal job runs THEN it belongs to the server, its receipts
      are the server's, and `guild` sees the same job from any client.
- [x] WHEN a session opens an overlay with `guild overlay open` and the
      window then reloads THEN the overlay is still there with its title,
      content and hidden or shown state, and a terminal overlay still shows
      its job's output.
- [x] The server holds one overlay board with session-scoped updates and
      shared visibility. Focus, geometry and scrolling stay local. A terminal
      overlay references its authorized job's stream, without copying it.
      Hiding does not cancel. The 64-surface and 1 MiB caps hold on the server.
- [x] `docs/runtime-ownership.md` and `docs/overlays.md` say what the server
      owns and what the window still owns.

**GLD-015 cross-check, not exercised here:** WHEN more than one client is
subscribed to a session THEN each sees its overlays and an update from the
session reaches all of them; showing or hiding in one is seen in the others.
Focus, geometry and scrolling are independent on the two clients.

### Corrections after `d3ad1f4`

The parent's native trial used a signed debug bundle from clean `d3ad1f4`.
Pi stayed Working across Cmd+Q on the same process, reached Done, printed
`pi-final-output` and returned exited (wait code 6). A further restart lost
that screen and reported unknown, not exited. See `pi-working.png`,
`pi-restored.png`, `pi-settled.png`, `pi-exit.png` and
`pi-reopen-after-exit.png` in `/private/tmp/gld012-checked.NAQPXCJV`.
These are reproduction evidence, not a native rerun of the fixes.

- **Exited screens (`303422d`).** The Desktop fixture reproduced the server's
  refusal to reconnect. The exact bound Pi generation now retains its final
  screen, unread completion and exited verdict across two replacements. Claude
  finished and exited after detach; the replacement delivered its one pending
  notification and the next did not repeat it. The fixture rejected stale
  generation, input, paste and resize, confirmed explicit close and refused
  reattachment afterwards. No restart or weaker stopped-resume proof is involved.
- **First Claude launch (`c02ab33`).** Another client saw a PTY before the
  controlled adapter had announced its port. It now sees none before either
  announcement or application of the current attachment, and can query the
  server throughout. The command received one `--ide` and the matching port;
  receipt lookup did not spawn again. A stale attachment or missing configured
  helper refused launch; an explicitly headless server still launched without
  IDE arguments. The bundled helper also ran with fresh and resumed stand-ins
  and the loopback IDE suite. One intermediate real-helper run timed out waiting
  for all four bindings; repeated isolated runs passed without establishing why.
- **Job presentation (`a685f8a`).** Both serialization and Desktop restore lost
  the only pane's ID. Native Show output now survives a real project save and
  restore, first shown with `public-job-output`, then hidden after another save
  and restore. The pane still belongs to the same session alongside other tabs,
  with one launch and unchanged owner and stream. A delayed native Show used
  to move the job again; it now checks the previous target before any change.
  The CLI's stale-target refusal still holds. Legacy `shows`-only records and
  Markdown presentation round trips remain covered. The full run on `d5152ac`
  caught eight Desktop regressions: seven background-launch cases and a group
  move wrote extra pane data in Standalone. Only Experimental server now keeps
  singleton IDs on disk, based on startup mode rather than the arrival of the
  first job inventory. The Standalone assertions are unchanged.

**Stopped OpenCode verified.** With the external holder gone, the parent ran
`isolated_server_resumes_stopped_opencode_without_other_holders` on clean
`d3ad1f4`: 1 passed, 0 ignored, in
`/private/tmp/g012-suite-diagnosis.IZ9OOxFf/opencode-stopped-complete.jr8TW2i3/test.log`.
This is a private stand-in with real PTY and holder checks, not a provider run.
The ordinary suite still exercises foreign-holder refusal and skips the opt-in.
The corrected paths were tested with sockets, PTYs, public CLI commands and
GPUI test windows, not a new signed native build. Decision 61 is unchanged.

### Corrections after `492c6d5`

All five review cases failed before their fixes and passed afterwards. These
checks used private sockets, real PTYs, stand-ins and, where noted, Desktop
`Root` and the `guild` executable. They did not exercise new native gestures,
actual speaker output, a newly signed bundle or live providers. The native
results below apply to the earlier production code only. Decision 61 stands.

1. **Pi (`b7595ea`).** A bound PTY's unpaired Done previously counted as a
   completion and `guild agent list` missed Pi's verdict. The shared tracker
   and server tests now distinguish an ordered bound turn from stale, duplicate,
   mismatched and incomplete events. `list` and `wait` observed cancellation,
   failure and success (wait exits 1, 1, 0). The replacement Desktop retained
   the conversation, three ended turns and one unread completion. Standalone
   uses the same tracker; this was not an installed-Pi trial.
2. **Process exit (`a9a0d9d`).** The open Pi tab previously missed independent
   exit. It now retains the last output, reports open and exited to `list`,
   returns 6 from `wait` and no longer keeps the project active. Disconnection,
   a different boot or generation, a missing row and a closing row did not
   mark it exited. No recovery guard changed.
3. **Overlay ownership (`5143f3b`).** The old owner previously kept `build`.
   At the 64-surface limit a verified explicit close freed the ID and slots,
   invalidated its pending upload and kept the neighbor's presentation and
   running and saved job output. Hide, detach and process exit are not close.
4. **Job capacity (`d1c1a16`).** One shell plus 31 completed jobs previously
   refused another shell. It now opens. At 32 job streams an exact retry still
   returns the original stream and a new job is refused before execution.
   Release freed one slot, preserved the exit receipt and left adjacent output
   readable. Active jobs reserve output capacity; unverified cleanup still
   occupies live capacity. No screen or snapshot budget was raised.
5. **Orderly quit (`6a5ecb7`).** The test paused a successful RPC after the
   server moved `notified`, before Desktop could publish the chime. Quit used
   to miss it. With new acknowledgements barred, both a delayed reply and a
   discarded reply followed by read-only receipt lookup produced one playback
   callback each. Reattachment preserved the cursor without a duplicate. The
   off-UI wait is bounded to six seconds; a timeout, expired receipt or crash
   is not an atomic playback guarantee.

The IDE startup probe reproduced `PermissionDenied` before chmod and
`ConnectionRefused` before listen. Both phases then delivered one `hello` on
one qualified stream within the original deadline (`dcf5129`). The real
loopback fixture passed with the IDE suite and five more isolated starts.
The old login shell selected Homebrew Codex and OpenCode. The revised trial
(`8f55026`) resolved all four stand-ins in Bash and Zsh and refused a missing
Pi before launch. Explicit test Desktop socket selection is not GLD-014.

The external OpenCode holder prevented the positive opt-in at this checkpoint;
it subsequently passed on `d3ad1f4`. An intermediate parallel Desktop run also reported
`Busy` in `standalone_retires_after_live_and_previously_closed_ptys`; the
isolated group passed, which does not establish the cause.

### Acceptance evidence at `aca33dc`

The parent ran an isolated native window in `/private/tmp/gld012-final.JmKiv0te`.
Claude Code, Codex, OpenCode and Pi stand-ins launched separately from the
native menu and answered `1`. After confirmed Cmd+Q and reopening, all four
retained their output and answered `2`. The same four PTY child PIDs and
server PID survived; the server boot, terminal generations and conversation
identities matched. Evidence: `identity-before.json`, `processes-on-detach.txt`
and `after-{claude,codex,opencode,pi}.png` in that directory. The isolated
window and fixture tabs were closed. No live provider calls were made on this
revision; the earlier real-CLI run below is evidence for `8bdfc9c` only.

For the native IDE, audio and Terminal Jobs checks, the parent built an
isolated, ad-hoc signed debug bundle with `scripts/bundle.sh`, ran
`codesign --verify --deep --strict` and verified the `guild-ide` signature.
Build info reported `01f9b3d` with the overlay test change still uncommitted.
The production code matched `aca33dc`; this was not a clean release build.
The IDE fixture was in `/private/tmp/gld012-ide.BTa8PKMY`; audio and job
artifacts are in `/private/tmp/gld012-panel.bDjbG6a5`. The managed Claude
stand-in used its own `GUILD_SESSION` and the explicit socket of the test
Desktop. Neither fixture called a provider. Both were closed after the checks.

1. **Status and chimes — verified across orderly reloads.** The socket/PTY
   fixture covered question kind, detached completion, turn count, unread
   state, explicit Seen and draining a confirmed chime at quit.
   `notification_reply_can_be_recovered_without_advancing_unread_state`
   recovered the original RPC receipt without advancing either cursor again.
   In the native window, Claude showed a question in the background with Codex
   in front, then finished its turn after Cmd+Q. `pmset` recorded one distinct
   `audio-out` assertion for the first replacement Desktop (PID 42788) and
   none for the second (PID 43712) after another Cmd+Q. The green unread mark
   remained on both restores. See `audio-first.txt`, `audio-second.txt`,
   `first-audio-restore.png` and `second-audio-restore.png`. This does not
   guarantee atomic playback across a crash or after receipt expiry.
2. **Managed launch and resume — partial.** The native run proved fresh menu
   launches and reattachment, not stopped resume. Socket/PTY and public CLI
   fixtures proved protected stopped Claude/Codex recovery, sealed Pi recovery,
   refusal without exact identity and positive quiescence, and original receipt
   lookup rather than another spawn. OpenCode foreign-holder refusal passed.
   Positive stopped OpenCode recovery was blocked at this revision and later
   verified on `d3ad1f4`. Its separate command, only without other holders, is
   `cargo test -p guild-desktop --lib isolated_server_resumes_stopped_opencode_without_other_holders -- --ignored`
   in a fresh private test environment.
3. **Hooks — verified.** Managed stand-ins exercised the server hook endpoint;
   control fixtures rejected unknown, stale and mismatched provenance. Launch
   uses Guild-owned settings under private state, not the person's hook files.
4. **Claude IDE — verified.** The parent connected a real WebSocket using the
   isolated IDE lock. Cmd+Q returned `DIFF_REJECTED` for the parked proposal.
   The replacement window used the same port, `57559`. Apply on a fresh
   proposal returned `FILE_SAVED`, while `project/original.txt` still contained
   `before` (see `parked.png` and `fresh.png`). The loopback test
   `server_ide_keeps_its_port_and_refuses_a_parked_diff_after_detach` also
   rejected an unqualified peer. Only the local adapter listens on TCP;
   `guild-server` uses Unix IPC and does not route IDE calls remotely.
5. **Managed live input — verified.** The guarded-input and socket fixtures
   covered stale epochs, unresolved permission despite OSC Done, foreign
   holders and overlay coverage. The public Codex CLI fixture verified exact
   bracketed paste bytes and no turn-start evidence until a fresh launch-bound
   hook and matching rollout record appeared. No real model was needed.
6. **Terminal jobs — verified through the APIs and native panel.** The private
   RPC and `guild` fixtures recovered one job ID, receipt and stream across
   detach. Workflow observed the completion once despite an older running
   reply. In Terminal Jobs the CLI-started job stayed Running while hidden.
   Show output restored `native-job-output`; the job reached `Exited (7)`.
   Open run launched only `fixture-viewer (archive)`, which exited with 0.
   The original launch count stayed at one. After two restarts, This worktree
   showed both exit codes and Show output returned the retained output.
   Delete saved output kept `Exited (7)` with `Saved output deleted`. See
   `panel.png`, `panel-exit.png`, `worktree-jobs.png`, `release-menu-all.png`
   and `released-final.png`.
7. **Overlay retention — verified with the follow-up fixture.** The public
   CLI opened a text overlay, hid it and opened a second one.
   `isolated_managed_server_tabs_reattach_all_four_harnesses` verified
   the distinct titles, exact text and both visibility flags before detach and
   on the replacement Desktop, without issuing another overlay command.
   The pre-existing job fixtures retained the same authorized PTY stream
   without cancelling it on hide. No production change was needed. Targeted
   log: `/tmp/g012-suite-diagnosis.IZ9OOxFf/gld012-visible-overlay.QXRx6EhA/test.log` (0).
8. **Shared overlay model — verified for GLD-012.** Server control fixtures
   verified the 64-surface and 1 MiB limits, session ownership, retained
   visibility and job stream identity. `guild_session::overlay::Overlay`
   carries text or a job ID, not focus, geometry or scroll state. Those belong
   to the Desktop view. Replacement attachments test the same board in
   sequence, not the simultaneous observers in GLD-015.
9. **Ownership documentation — verified.** `docs/runtime-ownership.md` and
   `docs/overlays.md` describe the server and Desktop split. Unreleased records
   the user-visible behavior change. No new lasting decision beyond decision
   61 or visual design change arose.

The full isolated `just check` on clean
`aca33dc05b17c4b9d3758f8b6e57174f59e39645` exited 0: formatting, Clippy,
crate boundaries and all workspace suites. Desktop library: 1,129 passed;
Desktop integration: 1,563; server control: 44; session integration: 672;
terminal: 110. Log:
`/tmp/g012-suite-diagnosis.IZ9OOxFf/gld012-final-head.GpwhiNGf/test.log`.
The isolated full suite also passed on clean `43c84f7` with the expanded
public overlay fixture (`/tmp/g012-suite-diagnosis.IZ9OOxFf/gld012-visible-overlay-head.zFeuBKZ4/test.log`, exit 0).
These runs do not explain the earlier full-suite timing failures.

## Design

Extend the local runtime from GLD-011 rather than launching a second,
window-owned agent in server mode. The server owns process admission,
identity, input authorization, jobs and overlay state. Desktop projects
that state and keeps the existing launch gestures, workflow queue, Git
operations and CLI entry point. Keep Standalone independent and unchanged.

Reuse the present managed launch, continuation and recovery contracts.
Associate each admission receipt with the exact request and server boot;
reconcile lost replies rather than replaying. Publish a bounded snapshot and
ordered changes so a reconnect restores both current state and notification
position. Accept hooks only for a proven session, and check managed input
against the server's current owner and epoch at the point of writing bytes.
Do not infer permission or quiescence from terminal text.

Keep the Claude IDE loopback endpoint in a bundled local adapter whose
lifetime is tied to the server boot, not a window. It routes to a qualified
local Desktop only, invalidates parked requests when that Desktop detaches,
and does not give the server a TCP listener or write user files. Keep overlay
visibility shared, presentation local, and terminal output on its job stream.

## Plan

- [x] **Managed launch and resume.** In `crates/server`, its typed protocol in
      `crates/session/src/server`, and `root/body.rs`, `root/command.rs` and
      `root/resume_handoff.rs`, pin exact fresh/resumed identity, refusal when
      quiescence is unproven, and one process after a lost reply with real
      disposable sockets and PTYs. Run the new cases red before implementing;
      rerun GLD-011 terminal and existing managed-launch tests, then commit.
- [x] **Hooks, status and managed input.** Move admission from `hooks/` and
      status ownership from `root/status.rs` to the server; Desktop consumes
      the projection. First pin stale/misbound hook rejection, status/turn and
      unread restoration, no lost or duplicate chime, and an input epoch
      changing before a queued write. Run red, implement, run the existing
      status and guarded-input fixtures against the server, then commit.
- [x] **IDE adapter.** Use `ide/`, the bundle tooling and a headless adapter to
      preserve the Claude port across Desktop reload. First demonstrate a
      parked diff refusing after detach and unqualified clients failing; then
      implement and verify with a real loopback connection, the same port and
      a replacement Desktop. Check that Guild does not write the file; commit.
- [x] **Terminal jobs and overlays.** Route the existing Desktop entry points
      in `root/terminal_jobs.rs` and `root/overlay.rs` to server-owned records.
      First pin receipt recovery, hide without cancel, shared visibility,
      per-client presentation and both overlay limits. Implement, rerun these
      cases and the job/workflow fixtures, then commit.
- [x] **Integration and lasting decisions.** Update `docs/runtime-ownership.md`,
      `docs/overlays.md` and the Unreleased changelog. Follow the Penpot approval
      requirement before changing any visible presentation. Run `just check`
      with a private `GUILD_STATE_DIR` and verify reattach with stand-ins in an
      isolated dev window. Record any change to decision 61 in
      `docs/decisions.md`, or record that none arose. Commit the verified result.

### Historical implementation checkpoints

Open items below describe the revision at that checkpoint. The acceptance
record above reflects the later checks.

- After `0db6db6`, a public `guild terminal start` initially refused the
  experimental backend (`desktop-job-red.Rgbj4Zqs`, 101). The same fixture
  then proved one literal launch and one job ID across a repeated public start,
  hiding without cancellation, and the original stream and exit code after
  replacing Desktop (`desktop-job-wired.fdw5ZLhn`, 0). The cwd is outside the
  calling checkout, as an authorized workflow review configuration can be.
- The local control fixture verifies that the qualified Desktop can release
  verified, completed output without deleting the receipt and can open only
  the saved archive viewer with literal arguments. Unqualified native access
  is refused, and an exact archive operation can be inspected without
  starting it again. The viewer is a local shell fixture, not a provider.
  `job-native-red.3cLone5U`, `archive-job-red.uq3a6Tpa` (101), and
  `archive-job-targeted.6M22gzQl` (0, also server/session/Desktop Clippy).
- Workflow consumes the same server job completion as Terminal Jobs. A late
  running reply previously hid a newer exit before observation; the regression
  now requires exactly one observation of the original job and exit code.
  `workflow-late-job-red.TOigOIEO` (101) and
  `workflow-late-job-green.ydCVKSPi` (0). The journal, review decision, caller
  checks and Git still belong to Desktop. This regression does not qualify a
  new provider run or native UI gesture. No change to decision 61 is needed.
- The qualified Desktop can move a retained job to its chosen pane. A public
  show validated before that move now refuses rather than opening the job on
  the new pane: `stale-job-pane-red` (101) and `stale-job-pane-green.Fkg7ePba`
  (0). An older server that does not advertise the retained job endpoints
  cannot admit a public job through this Desktop.
- Full `just check` on `0db6db6` with the job and workflow diff passed fmt,
  Clippy, dependency boundaries, Desktop and server tests, and exited 101 at
  `history::opencode_s_own_exit_does_not_wait_for_what_it_left_running`
  (4.41 s against the existing 3 s assertion; `guild-session` integration:
  671 passed, 6 ignored). `merge_requests_glab::an_abort_ends_the_child_in_flight`
  passed on this run. Log: `jobs-workflow-full.bl9UZIOy/test.log`.
  No timeout or production change was made in either path. The same OpenCode
  test passed by itself in `jobs-opencode-timing.jCJdXTyy/test.log` (0,
  0.86 s for the test binary); that does not explain the full-run failures.
  The last targeted pass before the checkpoint was
  `jobs-final-targeted.xCDuo7mF/test.log` (0: fmt check, Clippy, the
  workflow receipt regression and the public CLI fixture).

- At `b84ea3f`, the next server change gives a completion notification its
  own writer-bound operation receipt. A socket fixture leaves the mutator's
  reply unread, reattaches the same qualified writer and recovers the
  original notification decision; a changed descriptor conflicts and a
  new notification does not advance the cursor again. The unread cursor is
  unchanged. Desktop otherwise inspects that same receipt after transport
  loss; it does not submit the notification a second time. This is not
  atomic playback across a process crash. Targeted server log:
  `/tmp/g012-suite-diagnosis.IZ9OOxFf/notification-receipt-green.2kGSfbha/test.log` (0).
  Clippy and the Desktop isolated socket/PTY and chime fixture:
  `/tmp/g012-suite-diagnosis.IZ9OOxFf/notification-desktop.XfXfNmKK/test.log` (0).

- The bundled loopback IDE adapter kept its port across replacement Desktop
  attachments in a real WebSocket fixture. The old parked diff was rejected,
  an unqualified peer could not poll, and accepting a fresh diff did not write
  the file. Adapter, server and Desktop lint, IDE tests and dependency bounds
  passed in `ide-adapter-ready.duFPzgw9/test.log` (0) under the same scratch
  directory as the notification logs. This did not build a signed app bundle
  or exercise native window gestures.
- The private job RPC fixture leaves the start reply unread, reattaches the
  same writer, inspects the exact receipt without a second spawn, and reads
  the same PTY after hiding, detach and exit. A long launch context first
  overflowed the operation's reply budget (`server-job-large-red.cDMCOKS4`,
  101); recording the stable job ID instead keeps receipt recovery bounded.
  The server waits for durable reservation before spawn without waiting on
  disk in its control loop. Its overlay limits test retains exactly 1 MiB of
  UTF-8 text and 64 surfaces across attachment replacement. Server control
  tests and server/session Clippy: `job-overlay-verified.jkWdx7TC/test.log`
  (0; 44 passed, 1 opt-in ignored). The initial set found an older assertion
  missing `started_epoch: null` in the managed-input snapshot; both changed
  assertions still require no observed turn start. These are private endpoint
  checks, not yet public terminal-job or workflow parity.
- The public CLI opens and hides a text overlay through Desktop. A new
  qualified attachment reads the same text, title and hidden state from the
  running server. Before wiring the route the same fixture found zero retained
  overlays: `desktop-overlay-red.gahLYqra/test.log` (101). It passed with the
  route connected: `desktop-overlay-green.H7f8a9Bi/test.log` (0).
  The subsequent isolated `just check` on `b84ea3f` plus this checkpoint's
  diff passed formatting, lint, boundaries and Desktop, and exited 101 in
  `guild-session` integration tests (670 passed, 6 ignored). The failures were
  `history::opencode_s_own_exit_does_not_wait_for_what_it_left_running` and
  `merge_requests_glab::an_abort_ends_the_child_in_flight`. Neither timing
  failure is classified yet. Log: `overlay-checkpoint-full.kaPJu5uv/test.log`.

- Public `guild session resume` now uses the experimental server's live Codex
  route for an exact managed task. It reserves before delivery and reconciles
  uncertain replies by the original read-only receipt. `Submitted` confirms
  PTY bytes, not a turn start; the Desktop ledger records a start only after
  the server projects a matching rollout start for that physical epoch.
  The local fixture checked the original PTY, one bracketed-paste payload and
  identical receipt on retry, with no model calls or claimed native UI pass.
  Log: `/tmp/g012-suite-diagnosis.IZ9OOxFf/desktop-live-public-receipt.EGAknnXm/test.log` (0).
- The same-file regression now retires completion if a newer unowned turn
  starts; admission compares the reconciled turn and complete byte boundary
  again after holder inspection. The server fixture checks human permission
  requests, exact correlation, a covering server text overlay, and delivery
  after hiding it. At that checkpoint the bounded server text records were
  retained across a Desktop attachment; the Desktop text projection, job
  ownership, IDE adapter and lost-notification reply reconciliation still had
  to be wired.
- The first full run of this slice stopped at Clippy because an existing
  `Client` fixture lacked the new capability field; the public CLI run above
  did not build that test target. Full log:
  `/tmp/g012-suite-diagnosis.IZ9OOxFf/managed-live-full.L2Zj0Tom/test.log` (101).
  After fixing the initializer, formatting, Clippy and dependency boundaries
  passed. The Desktop suite's sole failure (1,127 passed) was the previously
  observed `the_clock_refreshes_the_picture_and_an_older_answer_loses` timeout;
  the public live fixture passed in that suite. Repeat:
  `/tmp/g012-suite-diagnosis.IZ9OOxFf/managed-live-full-repeat.PEZCZE31/test.log` (101).
  The same failure appears in `stopped-full.N4waP5f1/test.log`; 240 isolated
  trials with clock-order instrumentation did not reproduce it. The exact
  cause remains unknown and no changes to availability were kept. The
  extended server regression withheld input after OSC Done and a confirmed
  rollout start with a permission still pending, then refused an unrelated
  holder. Log: `/tmp/g012-suite-diagnosis.IZ9OOxFf/managed-live-control-wait.ZEQMT02b/test.log` (0).

- The PTY writer can refuse a managed operation whose expected epoch is stale
  at the first syscall. Real PTY fixtures distinguish zero-byte refusal from
  revocation after a prefix, which leaves delivery uncertain and does not undo
  the first-byte epoch. Codex lifecycle hooks reach the server's private latch
  only after the live launch and exact root rollout file have been bound;
  another conversation, a stale nonce, and an in-place file replacement are
  refused. A hook does not change the OSC activity board or prove a completed
  turn. The rollout reader now has a bounded descriptor-pinned read that
  refuses a renamed or replaced source before applying evidence; its
  regression also confirms a genuine start and completion on the same file.
  This does not enable automatic submission: correlated rollout/foreground
  evidence and the Desktop delivery routes are still open.
- The private stopped-startup route passes a literal argv prompt only after
  the exact stopped Claude or Codex source is qualified. Receipt lookup
  remains read-only and its intent includes the prompt fingerprint. The
  retained rollout descriptor is released at exit, so it does not make the
  server itself a foreign holder during stopped recovery. Socket/PTY tests
  distinguish it from an unrelated holder, exercise leading hyphens and
  Unicode in the prompt, and recover the original launch after a lost reply.
  Desktop's public stopped-task continuation reserves in its existing ledger,
  then asks the server. The worker reconciles a lost response through the
  original receipt; Desktop only records `Launched` after confirmation.
  The isolated CLI/Desktop/Unix-socket/PTY fixture checks literal argv and a
  repeated request after launch. Live-input admission is still closed.
  Codex stopped-history inspection keeps the exact file from metadata through
  the holder check: only that descriptor is excluded, not the whole server
  process. A second descriptor in the same process and a replaced path
  both refuse in the holder regression.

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
- The protected PTY writer now reports the live-input epoch and pending count.
  A real PTY fixture blocked the writer, disconnected the client and reattached
  to the original runtime: the abandoned operation did not advance the epoch
  or reach the PTY, and the new client's input advanced it once. The read-only
  projection does not grant managed submission. Menu launch and the Cmd+Q
  milestone still require verified launch and resume admission, the server-side
  adapter for Pi's sealed binding, and the source-bound live-input checks.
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
  working-session order. Both passed on isolated repeats.
- The full run with writer progress failed in `isolated_real_harness_failure_and_retry`
  (fixture deadline) and `authenticated_restart_uses_original_deadline_and_cancellation`
  (the fake executable did not write its start marker). The former passed on its
  isolated rerun. The latter first failed again on the branch, then passed on
  two alternated isolated runs each on clean `64f73a5` and on the branch; an
  initial clean-base run also passed. The cause is unclassified, not proven
  external to GLD-012. Neither Desktop test or its production code was changed.
- The private client now submits managed launch once and exposes only a
  read-only lookup for that admission receipt. A newly qualified Desktop writer
  can locate a running managed terminal by the saved boot, exact terminal
  generation, workspace, harness and conversation before subscribing. The
  socket/PTY fixture rejects stale or mismatched records without admitting any
  work. This is attachment to a surviving process, not harness resume or
  evidence of a menu launch. No changes to decision 61 were needed.
- Fresh Codex, OpenCode and Pi launch requests cannot supply a conversation ID:
  the server must learn it from the respective harness authority. The socket
  regression reproduced an accepted unverified Codex ID before the guard and
  now verifies the refusal for all three harnesses without opening a terminal.
- At the writer-progress checkpoint, native menu launch and reconnect after
  Cmd+Q were still unverified. Desktop did not yet admit managed launches and
  the isolated native driver lacked event posting and capture permissions.
- The next isolated `just check` passed formatting, Clippy and dependency
  boundaries, then stopped in the Desktop library suite (1,119 passed, 8
  failed, 352 ignored). The fixture deadline or observation timed out in
  `isolated_real_harness_failure_and_retry`, `isolated_final_save_failure_live`,
  `isolated_foreign_rollout_cannot_answer_local_permission`,
  `isolated_launch_descriptor_scope`,
  `isolated_live_harness_limitations_name_the_actual_adapter`,
  `isolated_missing_prompt_tool_before_disk_start`,
  `isolated_public_cli_recovery_for_all_three_harnesses` and
  `isolated_shared_disk_without_runtime_hook_is_unqualified`. The public CLI
  recovery fixture passed when rerun alone with fresh private state; the
  failures are unclassified. The separate server control suite passed (37
  tests, 1 opt-in ignored), as did all 4 server transport tests.
- Interactive Desktop launch and restoration now use the same server worker as
  the shell path without sharing shell reconciliation. The worker inspects an
  uncertain managed admission without resubmitting it, and Desktop persists an
  exact target only after the harness confirms the conversation. Restoration is
  attachment, not a new launch. Managed command input remains refused.
- Pi shares the existing exec gate, native binding socket and ownership journal
  between Standalone and the server. A real server-process fixture takes a Pi
  stand-in through binding, Desktop reattachment, refusal to replace the live
  owner, refusal of a different conversation, cleanup and sealed stopped
  recovery. The server accepts the binding only from the exact owned PTY PID.
- The Desktop socket/PTY fixture calls the production tab launch path for four
  stand-ins and replaces the Desktop writer. Native menu and Cmd+Q remain
  unverified; use the isolated manual procedure in `docs/desktop-dev.md`.
  Stopped recovery for Claude Code, Codex and OpenCode, automatic managed
  submission, Desktop status/chime parity, the IDE adapter, jobs and overlays
  are still open. This checkpoint introduces no change to decision 61.
- The full isolated `just check` passed format, Clippy, dependency boundaries
  and the new four-harness Desktop fixture. It stopped in the Desktop library
  suite (1,125 passed, 3 failed, 353 ignored) on
  `a_header_s_indicator_change_notifies_the_root` (still checking),
  `isolated_live_harness_limitations_name_the_actual_adapter` (OpenCode version
  probe unavailable) and
  `authenticated_restart_uses_original_deadline_and_cancellation` (missing
  start marker). All three passed when rerun individually from the same
  Desktop test binary with fresh private state. The reason for the failures
  in the full run is unclassified; no unrelated repair was made.
- Native acceptance at `8bdfc9c`: the isolated `+` menu, input, Cmd+Q and
  relaunch passed for Claude Code, Codex, OpenCode and Pi (4/4 stand-ins and
  4/4 real CLIs). The original server and agent PIDs survived, the saved
  server boot, PTY generation, session and conversation matched, and the old
  output and a new reply were present. The real checks used Claude Code
  2.1.347 with the configured CCSwitch route, Codex 0.180.0, OpenCode 2.4.5
  and Pi 1.8.0. Evidence includes `witness-before.json`, screenshots before
  and after, `identities-before.json`, `identities-after.json`, process lists
  and the separate Claude round-two witnesses. This proves retained process
  attachment, not the remaining acceptance criteria.
- Before the next edits, the full isolated `just check` at `8bdfc9c` passed
  format, Clippy, dependency boundaries, Desktop (1,128 library and 1,562
  integration tests) and server (38 control tests). It exited 101 in the
  session integration suite (668 passed, 2 failed, 6 ignored):
  `an_opencode_without_its_data_directory_is_not_run` saw zero instead of one
  fallback result, and `an_abort_ends_the_child_in_flight` crossed its abort
  timing assertion. Both failures predate the next changes.
- Desktop now reads exact server status and projects it without feeding its
  standalone submission latch. The socket/PTY test covers the question kind,
  completion while detached, the saved turn, an unread notification emitted once,
  and explicit Seen on a focused front after another writer takes over. The
  same fixture reproduced a confirmed chime lost at orderly quit and verifies
  that Desktop drains it before leaving. It uses a sound callback, not AppKit.
  Notification acknowledgement and playback are separate effects: a lost RPC
  reply or an exit before an in-flight confirmation reaches Desktop can still
  lose the sound. The first Acceptance item remains open. Decision 61 is unchanged.
- The isolated status-slice `just check` (base `8bdfc9c`, with the status diff)
  passed formatting, Clippy, dependency boundaries and all 1,128 Desktop
  library tests, including the socket/PTY regression. It exited 101 at
  `corrections_fetch_timeout_stops_children_and_never_merges_stale_tip`
  (1,561 integration tests passed, 9 ignored). The Git test passed on an
  isolated repeat of the exact binary. Its full-suite failure is unclassified;
  no Git code or tests were changed. Separate server and terminal suites passed.
- The full isolated rerun after the quit fix passed formatting, Clippy,
  dependency boundaries and the expanded socket/PTY regression. It exited 101
  in the Desktop library suite (1,126 passed, 2 failed, 353 ignored):
  `isolated_live_harness_limitations_name_the_actual_adapter` did not qualify
  the fixture's OpenCode version and
  `authenticated_restart_uses_original_deadline_and_cancellation` missed its
  start marker. Both were observed before the status changes and passed on
  isolated repeats of the exact binary. Integration and later workspace suites
  did not run in this rerun.
- The full isolated baseline at `3f8f6bb` passed after the fixture-only
  cold-exec repair. Explicit interactive reopen now requires the stopped
  server generation, exact saved checkout and history, and no other process
  holder. The Claude socket/PTY fixture rejects a live owner, missing history,
  wrong generation and wrong checkout, then recovers one resumed process by
  receipt without replay. The Desktop fixture reopens Claude Code and Codex
  after confirmed close and verifies refusal with a foreign OpenCode holder.
  The opt-in positive OpenCode case was blocked at that checkpoint by a
  non-fixture OpenCode holder; no external process was changed. Automatic
  continuation and managed input remain fail-closed. The first full run found
  stale imports after the probe move; the next passed lint and dependency
  checks, then stopped on `the_clock_refreshes_the_picture_and_an_older_answer_loses`,
  which passed on the same binary in isolation. The final full isolated
  `just check` passed with the positive OpenCode fixture still opt-in. No
  Acceptance box or lasting decision was changed.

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
