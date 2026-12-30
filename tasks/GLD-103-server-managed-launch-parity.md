---
id: GLD-103
title: Match Standalone managed agent launch, submit and recovery in Desktop
kind: feature
status: backlog
priority: 3
component: desktop
depends_on: [GLD-014]
touches:
  - crates/desktop/src/root/server.rs
  - crates/desktop/src/root/harness_retry*
  - crates/desktop/src/root/agent_submit.rs
  - crates/desktop/src/root/command*
  - crates/desktop/src/root/pi_managed*
  - crates/server/src/terminals.rs
  - crates/session/src/server/**
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-26"
---

## Goal

A person can start, submit to, retry and continue an agent in Server mode
as in Standalone, with the same launch policy and input guards.

## Acceptance

- [x] WHEN a supported managed launch or retry uses model, effort, a launch
      prefix or other configured launch options THEN one qualified child runs
      with that exact applicable policy. Exercise Pi as well as Claude,
      Codex and OpenCode. Implicit defaults and explicit overrides agree
      with Standalone; a failed retry does not replace another runtime.
- [x] WHEN a GUI gesture or a programmatic Desktop caller submits text THEN
      the same eligible target receives it once, and a busy, blocked,
      closed or stale target gets the same guarded outcome as in Standalone.
- [x] WHEN recovering THEN a live reconnect attaches to that runtime, an
      exited runtime's saved final screen is read-only, and a stopped
      conversation can continue only with qualified identity, quiescence and
      a fresh policy check. No startup prompt or submit is replayed.
- [x] WHEN the executable, wrapper, policy or recovery authority cannot be
      proved THEN return a specific refusal without starting a child or
      dropping the wrapper/sandbox. A refusal for a supported Standalone
      scenario is a gap, not parity.

## Design

### Baseline at `df622c4`

| Scenario | Standalone | Server |
| --- | --- | --- |
| Fresh GUI and Desktop command launches | `root/tabs.rs:530` leads to `root/body.rs:292` and `terminal/view/mod.rs:1899`. Codex policy flags are filtered before composing the command, explicit model/effort is applied to the launch copy, and the wrapper receives literal argv. Managed Pi accepts only its validated literal `env` prefix and native options, then uses its gate and sealed journal. | `root/server.rs:346` and `root/command.rs:335` refuse configured prefixes or arguments before the PTY. `terminal/view/mod.rs:2260` transports argv but refuses OpenCode's inline selection. `server/src/terminals.rs:613` retains the Pi gate but doesn't receive Pi's configured options. |
| Retry after failure | `root/harness_retry.rs:180` pins the old view, record and conversation, keeps captured launch settings, refreshes the Codex permission flags and replaces the body only if launch succeeds. It explicitly refuses Pi Retry. | Retry requires the embedded backend. `view/body.rs:140` uses exit facts for the existing Retry control; server inventory projects exit separately. A retained final screen alone is not a retry permit. |
| Manual and requested input | Terminal keyboard/IME and paste use `terminal/view/{input,platform_input}.rs`. CLI and workflow callers converge at `root/agent_submit.rs:138`; ordinary task send and strict continuation are distinct. Pi uses its native bound delivery transport, not a speculative paste. | Manual input has a server-owned screen grant. Ordinary non-Pi task send uses `server/src/terminals.rs:243`, which requires the exact bound target, eligible status and an unchanged input epoch; Pi branches to the local-only delivery helper before the remote path. Strict live continuation still uses the stronger Codex rollout/foreground proof. |
| Reattach and final screen | The original live PTY remains in the view while its Desktop lives. | `root/server.rs:1736` attaches only an exact admitted or bound generation, including an exited final screen. Disconnect is not exit, and neither kind of reattachment authorizes a new process or replay. GLD-012 has positive all-four and stale/input/resize refusal fixtures; retain these rather than relying on screenshots alone. |
| Explicit stopped recovery | Simple reopen and checked continuation are separate; checked continuation rechecks exact history and process ownership, and Pi restores the sealed conversation before guarded delivery. | Simple reopen keeps the exact prior server identity; it is not a history-only fallback. The checked startup path in `root/resume_handoff.rs:731` only admits closed Claude/Codex. `server/src/recovery.rs:133` probes OpenCode without a selectable wrapped launch policy and conservatively refuses other holders. No change to the server-boot authority is implied by restoring a Desktop window. |

### Proposed implementation boundaries

Reuse the qualified local Desktop writer and the server's launch receipt, not
an executable or shell string supplied by a CLI caller. Share policy composition
where the modes agree (literal arguments, selection precedence, Codex permission
filter, Pi restrictions), while preserving server-owned hooks, the Claude IDE
adapter, the Pi gate and launch-local CLI provenance. Finalize the wrapper only
after argv and the owner environment have been assembled. Explicitly negotiate
any new launch data so a peer cannot silently discard policy. Do not use an
unwrapped harness invocation as proof of recovery for a wrapped launch.
The configured prefix may name a function in the selected shell's startup
files. The user approved running a Guild-owned qualification shell (2026-12-29):
check the prefix in the initialized shell before invoking the wrapper or harness;
a failed qualification never selects the bare harness as a fallback.

The single architecture review (`codex-only`, `architecture`, one reported
source, verification disabled) identified that an unbound failed generation
needs its own retry proof; a transcript is not required for a qualified fresh
retry. Keep the old screen available even if child creation fails after its
leader is released. Compare Retry policy with the server's generation-owned
snapshot after Desktop reattachment. For automatic send, check that the
foreground still belongs to the bound harness, not merely to its wrapper.
Test the configured command entry independently of menu launch.

For Retry, the previous generation must stay identifiable through admission;
keep its final screen until the replacement is proven. Pending or ambiguous
outcomes only inspect the original receipt. A refusal leaves unrelated owners
and the old body in place; no first prompt, draft or past submit enters a
replacement command. Keep manual input, ordinary task send and durable
continuation separate; a read-only attachment never gains send authority.

**Retry policy (agreed 2026-12-29):** If Settings now names a different
prefix, Server Retry refuses and retains the final screen. It does not choose
between the captured and current prefixes. With an unchanged prefix, recheck
executable and wrapper qualification and apply current sandbox policy before
launch. This is a deliberate Server refusal, not an implicit unwrapped retry.

## Plan

Each implementation step starts with a confirmed regression, runs the affected
neighbors and ends with a local commit. Run one architecture review before
implementation and the configured code review after; the configured review
budget and the prohibition on paid checks still apply.

- [x] **Launch.** Exercise the menu/selected launch and programmatic task launch
      with real stand-ins on both backends. Assert literal argv, effective
      Codex permission flags, inherited OpenCode inline fields, Pi model and
      effort precedence, and one wrapper/child. Pin missing executable, malformed
      settings, unprovable wrapper and unsupported protocol refusals before
      spawn. Then share launch preparation and keep server ownership at spawn.
- [x] **Retry and recovery.** Pin failed and stale Retry in the exact original
      pane, unchanged/changed wrapper policy, no startup prompt replay, and
      positive and negative live reattach, read-only final screen and stopped
      continuation cases. Retain the existing identity/quiescence/Pi seal and
      receipt checks; only publish a replacement after qualification. Recheck
      OpenCode after PTY readiness and pin the Claude descriptor shared by the
      directory and holder checks. Use the existing visual controls; get
      Penpot approval first if presentation changes.
- [x] **Input.** Exercise native entry and paste separately from the Desktop
      command. Pin one observed start, busy/blocked/closed/stale refusal, and an
      interrupted send with no second input. For a wrapped runtime, inspect the
      actual foreground program off the control loop; the same terminal ID,
      launch, input epoch and qualified foreground must still own the first byte.
      A shell waiting after its harness exits is not a prompt reader. Keep the
      ordinary send path and durable continuation independent; exercise Pi's
      exact native binding. Manual keyboard/paste is intentional input to its
      current view, including permission answers; automated task readiness
      gates must not disable that manual path.
- [x] **Verification and lasting rules.** Run the isolated Desktop scenarios and
      `just check`, record pass/fail/unverified evidence, and add an Unreleased
      line for restored behavior. Record any enduring changes in decision 61,
      or state why its existing rules suffice.

## Evidence

- `isolated_managed_launch_preserves_configured_options`: the original code
  refused the configured launch before starting a PTY. The revised launch
  reached four owned stand-ins with their selected model/effort, literal
  prefix setting and native identity. The Codex witness retained the UI's
  sandbox and approval flags; OpenCode retained the unrelated inline field;
  Pi filtered overridden defaults and bound through the same gate.
- `managed_launch_cannot_drop_unnegotiated_policy`: the original server
  started a PTY without reading the policy field. The revised server
  refused before admission and retained an empty inventory.
- `stopped_managed_claude_requires_the_exact_owner_and_history_without_replaying`:
  after a verified predecessor exited, a replacement with a missing
  executable removed the old server inventory row before returning an error.
  The revised server retains that exact exited row, then accepts a qualified
  replacement once. The neighboring stopped Claude/Codex startup cases passed.
- `managed_launch_refuses_a_missing_wrapper_before_admitting_its_pty`: the
  original launch returned a terminal when the wrapper was missing. The
  initialized qualification shell now refuses before PTY admission and invokes
  neither wrapper nor harness. The same operation retains that refusal; a new
  operation after installing the wrapper starts it and the harness once. A
  second regression exposed expansion of literal `$HOME` and a trailing line
  break splitting the wrapper from the harness. The Server passes parsed
  prefix words as literal arguments; Standalone's prefix behavior is unchanged.
- `managed_retry_replaces_only_the_exact_failed_generation_with_its_wrapper`:
  before the change the wire rejected the retry field. The Server now rejects
  a running or stale generation and a changed launch prefix. A fresh Retry
  of an unbound, non-task Codex fixture retains its exact server session and
  wrapper, starts a new PTY generation without an original prompt, and can
  recover the same launch receipt.
- `failed_managed_retry_replaces_only_the_admitted_pane_after_reattach`:
  after shutting down the first Desktop and restoring the failed screen, the
  original behavior lost the failure code (no banner for Claude exit 127).
  Fresh Claude, Codex and OpenCode and bound Claude and Codex now exercise
  a changed prefix refusal and a double press on the unchanged prefix.
  The replacement is in the original pane, with the original custom arguments,
  current Codex permissions and no repeated task prompt. A second regression
  reproduced a failed resume before the binding hook: this still needs the
  exact previously admitted conversation and verified history, not fresh input.
  Both interrupted resumes now keep their original conversation arguments with
  distinct runtime identities. The new Claude PTY receives exactly `manual λ`
  and a newline from GPUI's test clipboard and Enter after replacement.
- Two isolated native `session-server-preview` windows, each with its own
  Claude stand-in: the Retry banner above exit 127 matched between modes
  (no different pixels in the 760 by 36 banner). An accessibility press in
  each window removed the banner and started one distinct child in the same
  session with the original literal wrapper value, model and effort. The
  production Standalone button is lighter than the proposal and says
  "Claude Code" in its message; the same control is used in both modes.
- The configured Desktop fixture first reproduced blanket refusal of stopped
  wrapped Claude. It now refuses a missing predecessor prefix and admits an
  exact history through the unchanged, freshly verified wrapper. The real
  fixture sees one new generation, literal wrapper data and no startup prompt;
  the same operation receipt names that generation. Stopped Claude/Codex
  server controls also passed.
- OpenCode's stopped history check and bound Retry now run their export with
  the requested wrapper, inline configuration and agent network policy. A
  local export regression verifies literal wrapper data, exact JSON identity
  and the absence of inherited authority and proxy variables. The full
  positive workflow cannot be witnessed on this host while another OpenCode
  holder is running. The existing holder guard has not been relaxed.
- One spec review completed with six findings.
- `managed_direct_route_reaches_the_wrapped_child_without_proxy_variables`:
  before the change the server rejected the Direct field. The qualified
  launch now delivers the exact shared Set/Remove policy: a real wrapped
  child saw none of the eight inherited proxy/bypass variables. The shell
  initialization regression also passed. The missing-wrapper fixture warms
  both scripts with the same side-effect-free `--warm` helper as main; its
  deadline and launch assertions are unchanged. It passed in the parallel
  managed-scenario run, which had a separate Retry fixture timeout.
- `wrapped_task_prompt_and_observed_send_are_each_delivered_once`: before the
  fix the configured PTY was admitted but ordinary send refused the wrapper.
  The server now inspects the actual foreground off its control loop and
  rechecks the current attachment, generation, binding, epoch and foreground
  before queueing. The writer also checks the foreground process birth and
  executable image before its first write. The real PTY fixture observes one
  startup prompt and one later input, including a duplicate call and receipt
  lookup. After a manual key sequence changes the foreground to a shell, an
  automatic send refuses even though the retained PTY still reports Done.
  The wrapped and unwrapped fixtures passed with zsh and sh; targeted Clippy
  passed for `guild-server` and `guild-terminal`.
- `managed_pi_publishes_only_the_binding_accepted_from_its_pty_process`:
  ordinary send originally refused a qualified Pi target. The real PTY and
  private Unix socket now see one native request; stale and busy targets get
  no input. A stale predecessor leaves the retained terminal in place.
  Restoring the exact stopped source starts a new generation without a prompt;
  its later native submission refuses a changed leaf. Admission without a start leaves
  an uncertain receipt; another lookup or submit of that operation returns
  the same result, and a new operation cannot send to that unresolved runtime.
- `isolated_common_api_launch_and_guarded_send`: the built `guild` CLI and
  isolated GPUI Desktop use the production Server and local Pi stand-in.
  Ordinary send, live continuation and continuation of a retained stopped
  task each deliver one literal Unicode prompt. The live receipt is reused,
  and the stopped receipt records both the launch and the native start in
  a new generation of the same conversation. The server and both shared
  client tests also passed.
- `session-server-preview` (`native-policy-probe`): Clippy and build passed.
  In two isolated native windows, Standalone and Experimental Server each
  started exactly one Claude stand-in with the selected model/effort and the
  same literal wrapper value. This trial did not drive Retry or keyboard input.
- The first complete attempt at `just check` stopped at server control:
  `a_hidden_job_survives_reattach_and_recovers_its_original_receipt` and
  `stop_rechecks_a_new_job_and_saves_its_final_receipt` observed empty fixture
  files after the files appeared. Both passed when run separately without an
  intervening code change; neither fixture was changed for this task.
- After the server Retry and exit-code projection changes (`adfd2ae`), the
  isolated `just check` finished with status 0. Desktop library: 1174 passed,
  369 ignored; Desktop integration: 1566 passed, nine ignored; server
  control: 67 passed, two ignored. The latter includes the Retry fixture's
  exact exit code 23 and both Terminal Jobs tests from the earlier attempt.
  Ignored scenarios are not included in the verification claim.
- Desktop Retry `just check`: fmt, Clippy, boundaries and both Desktop suites
  (1175 and 1566 passed) passed. Server control had two failures:
  `managed_launch_refuses_a_missing_wrapper_before_admitting_its_pty` timed
  out waiting for the scripts' marker, and
  `stopped_managed_codex_startup_uses_the_same_exact_admission` read an empty
  file. Both passed on the same binary when run separately; a repeat of the
  control suite passed 67 tests. Running the remaining suites separately,
  `an_abort_ends_the_child_in_flight`, `open_plain_terminal_background_holder_is_not_closing_ownership`
  and `orphaned_holder_retains_only_active_cleanup_ownership` failed, then
  passed in isolation. This was not one green workspace run.
- The Penpot proposal `GLD-103 — Experimental Server — failed agent Retry`
  (board `fb05f654-0be3-804f-8009-2c092f6140f7`) was exported, checked
  visually and approved by the user on 2026-12-29: reuse the Standalone
  Retry banner above the retained output in the same pane. The integration
  owner reported promotion to the Guild Screens board
  `fb05f654-0be3-804f-8009-2ca308bdae9c`; the implementation did not revise
  the approved appearance.
- The first code review covered `df622c4..76c5485` with `codex-only` in the
  visible review terminal. It reported 17 findings; the verifier did not
  complete. Its saved diagnostics record a model discovery timeout and
  `workspace routing discovery failed` after the WebSocket-to-HTTPS fallback.
  These are unverified findings, not a passing review. The second round is
  not a connectivity probe.
- The wrapped replacement regression reproduced a lookup that succeeded in
  a separate shell but failed in the actual launch shell after admission. The
  actual initialized PTY now parks before invoking the wrapper. A failed
  lookup returns the original refusal receipt and retains the old inventory
  generation. The PTY fixture also checks a TTY-only function and a quoted
  relative executable after startup files change the working directory.
- Claude's selected `--settings` used to be shadowed by a second flag. The
  configured Desktop fixture now observes one settings source with the
  original permission denial, original hooks and the appended Guild hooks.
  Retry resumes exact Claude history written before `SessionStart`, keeps a
  name changed during launch, and never replays the original prompt. The
  server fixtures admit a signalled failure, replace one slot at capacity,
  refuse an otherwise valid unnegotiated launch, and observe all eight proxy
  variables with Inherit and none with Direct. An asynchronous session launch
  refusal still reports the worktree and branch already created.
- The Pi server fixture rejects an unavailable guarded adapter before
  replacing the old screen, retains the verified identity on clean unbind,
  and observes no input on disconnect before submit or after the original
  deadline. The isolated Desktop test closes the retained pane after the
  new Pi starts but before adopting it; the exact replacement leaves the
  server inventory without getting the prompt. The integration owner also
  ran the shipped JS adapter with Pi 1.7.0, a real PTY, local HTTP stand-in and
  `--offline`: transport passed. The qualification check refused installed
  Pi 1.8.0. That external fixture does not verify an installed-Pi launch
  through the production server or extend supported Pi layouts.
- The native launch trial was repeated after the PTY admission and Claude
  settings corrections. The Standalone and Experimental Server windows each
  started exactly one local Claude stand-in with the same model, effort and
  wrapper value; this trial does not cover native keyboard input or Retry.
- The first workspace check after the review corrections passed formatting,
  Clippy and dependency boundaries. The all-four reattach test waited for the
  fresh Codex marker after a resumed launch; the fixture publishes a distinct
  marker for that case. The assertion now reads the resumed marker and still
  checks the exact native conversation, prompt and replayed receipt. The
  subsequent reopen waits for the prior fixture Desktop's writer to finish
  draining instead of assuming the asynchronous save released it already;
  any qualification error other than a still-held writer fails the test.
  Both Desktop suites then passed. The workspace run exposed the previously
  observed Codex input witness race in server control: publish the accumulated
  input atomically, without changing the input assertion or timeout.
- At `efd732e`, the parallel `just check` passed formatting, Clippy,
  dependency boundaries and both Desktop suites (1174 and 1566 passed).
  Server control reported timeouts in the first Claude IDE and managed Pi
  fixtures; another four-thread control run timed out in the wrapped send
  fixture. A sequential run of the remaining Server, Session and Terminal
  suites passed without changing any deadline (server control: 70 passed,
  two ignored). The integration owner also reports a single green `just
  check` for the isolated combined tree `83a57dc35b3d8aa115e7efe862e53b93deb1c65c`
  (`efd732e` with `028fe42`): 3864 passed, zero failed and 394 ignored. That
  preliminary integration check does not cover subsequent changes.
- Code review 2 covered `df622c4..efd732e` using the same `codex-only` profile
  in the visible terminal. All four sources and verification completed; it
  returned findings (15 active and two pre-existing), not a clean review.
  An offline regression now repeats Retry after two Claude failures before
  `SessionStart`; an admitted resume still requires exact history even if
  the Desktop has not received the conversation binding. The original
  continuation deadline is also checked before queuing and at the server's
  stopped PTY admission, separately from Pi's native submission deadline.
- Final review corrections: the isolated Desktop fixture closes a retained
  Claude pane before the launch grant and a live Pi pane during native Inspect.
  Neither operation sends its prompt. During a separate held Pi Inspect, the
  manual key and paste each reach the PTY once; a separate short Desktop
  deadline expires during Inspect without a submit. The real server socket
  fixture retrieves the same cancellation receipt and submits a different
  operation on the original connection.
- A wrapper receives the short CLI name even in a directory with spaces.
  Resolving that name to a different executable is refused. The guarded send
  reaches the wrapped harness exactly once and refuses the shell left after it
  exits. A parked replacement answers the cursor query before admission; a
  revoked grant retains the old generation and produces no startup prompt.
- The OpenCode export fixture initializes a wrapper function with a real
  controlling TTY and keeps its startup banner out of the captured JSON. The
  post-readiness check runs a real local export with a controlled process
  snapshot: an unchanged conversation passes, missing history and a late
  holder refuse. The shared service qualifier passes the idle registration
  fixture and refuses unknown, active, changed or input-blocked holders;
  local HTTP authentication and refused status handling are pinned separately.
  An end-to-end stopped recovery against the installed registered OpenCode
  service is unverified. No foreign process was changed or excluded to run it.
- The read deadline and cancellation cover pipes inherited by a process that
  outlives the inspected leader. The pinned transcript fixture excludes only
  the exact open descriptor and rejects inode replacement or a second holder.
- The full isolated `just check` passed on snapshot
  `02eb40fb20add06aec5c7cc3bbb7fa8486099d7b` combined with main at
  `028fe4207be83134267607f62db41bf500256dcc` (combined tree
  `019711514f06d8786a112cd842a0596df77d1f32`). It exited 0 in 316.8 seconds:
  29 test suites, 3,866 passed, zero failed and 394 ignored, with no file
  changes during the check. The preceding Desktop failure exposed a diagnostic
  regression: timeout again reports `Process inspection timed out`, separately
  from cancellation, with no change to the deadline. The final snapshot has
  no new native-window keyboard smoke test.

## Checks

Capture actual argv, wrapper and child counts with stand-ins. Include changed
or unverifiable wrappers, interrupted submit and Pi runtime qualification.
Run `just check`; use separate permission for any paid harness run. Get
Penpot approval before visible changes; add an Unreleased line for changes a
person notices.

## Limits / non-goals

[GLD-014](GLD-014-common-api-gui-and-cli.md) owns CLI discovery and routing;
[GLD-012](GLD-012-session-server-agents-and-jobs.md) owns managed runtime
identity. No weakened sandbox or new cross-mode PTY handoff.

Acceptance is verified within the supported configurations and the isolated
fixtures above. The real Pi 1.7.0 offline check verified the adapter transport,
not an installed-Pi launch through the production server; the installed Pi
1.8.0 layout was refused. End-to-end stopped recovery with the installed
registered OpenCode service remains unverified; the isolated checks do not
establish that result.

## Context

[Server launch guard](../crates/desktop/src/root/server.rs#L290),
[retry](../crates/desktop/src/root/harness_retry.rs#L310),
[submit](../crates/desktop/src/root/agent_submit.rs#L151), and
[programmatic Desktop callers](../crates/desktop/src/root/command.rs).
