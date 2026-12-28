---
id: GLD-010
title: Decide the session server's shape and protocol, the ssh bridge to other machines included
kind: design
status: backlog
priority: 3
component: docs
depends_on: []
touches:
  - tasks/GLD-010-session-server-design.md
  - tasks/GLD-011-session-server-terminals.md
  - tasks/GLD-012-session-server-agents-and-jobs.md
  - tasks/GLD-013-session-server-keep-running.md
  - tasks/GLD-014-common-api-gui-and-cli.md
  - tasks/GLD-015-terminal-observers-input-rights.md
  - tasks/GLD-016-tui-client.md
  - tasks/GLD-065-ssh-bridge.md
  - tasks/GLD-066-remote-machine-window.md
  - tasks/GLD-067-shared-waiting-list.md
  - tasks/GLD-018-acp-agent-chat-scope.md
  - tasks/GLD-100-server-lsp-runtime.md
  - tasks/GLD-099-server-acp-runtime.md
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 0}
created: "2026-11-07"
---

## Goal

Guild becomes a client of a local session server that runs terminals,
harnesses, terminal jobs, ACP agents and the language servers' processes, and
keeps their statuses; the window, `guild`, a
TUI and the windows of other machines attach to it — locally through a Unix
socket, from another machine through ssh. Before any server code, decide its
shape and protocol and record them in this file's Design and Plan
sections. The output is the decision and the protocol outline,
not code; GLD-011–016 are edited to match, and GLD-065–067 (the remote
layer) are brought to the same decision.

**Decided by the person** (2026-11-22, recorded here as decided, not to be
asked again):

- **The server owns terminals and agents**: statuses, hooks, terminal
  jobs, input. Files, git, the editor and search stay in the window and
  never move to the server.
- **(2026-11-27) The language servers' processes move to the server too**,
  revising the 2026-11-22 line that kept LSP in the window. A language
  server's index then outlives a window restart and is shared by every
  window of the state directory. Files, buffers, the editor and git stay in
  the window. How a window speaks LSP through the server is decided in the
  Design below.
- **(2026-11-27) An ACP agent is the server's agent.** A conversation over
  the Agent Client Protocol (GLD-018) is a kind of session beside a terminal.
  The server runs the agent's process and is its ACP client. The window, the
  TUI and `guild` see the conversation through Guild's own protocol. ACP is
  not that protocol: it joins one client to one agent, with no snapshot, no
  sequence numbers and no second observer. GLD-018 designs the Chat surface
  on top of this.
- **(2026-11-27) A session's overlays are the server's.** The overlay board
  (`guild_session::overlay::Board`, window-local today, `docs/overlays.md`)
  moves to the server with the terminal jobs its terminal overlays show
  (GLD-012). `guild overlay` from a session reaches its own machine's
  server, and every client, a remote-machine window included, draws that
  session's overlays. This narrows "only through the terminal emulator":
  an overlay is text or a job's terminal, not files or git.
- **Remote is ssh only.** The server has no TCP listener. Locally it is a
  0600 Unix socket; remotely the same byte stream goes through `ssh host
  guild server bridge`. A dropped connection is *disconnected*, never
  *ended*.
- **The first extra client is the TUI** (GLD-016), before the remote window,
  because it is simpler and checks the protocol without GPUI.
- **Input is handed over explicitly** (GLD-015).
- **A remote machine is fully separate from local sessions**: one window per
  remote machine (GLD-066), working only through the terminal emulator.
- **One shared "who is waiting" list** in the local window gathers the
  Waiting sessions of this machine and every connected one (GLD-067).
- **The phone layer waits for a separate task tool's first version** and is
  not planned here.

### Desktop rollout (agreed)

- **One Guild.app, one desktop UI, one terminal core** ([GLD-009](GLD-009-terminal-core-crate.md)).
  During rollout there are two process ownership modes: standalone (the
  existing embedded backend) and server mode. Standalone is the default for
  existing and new installs; an absent setting means standalone. It neither
  starts nor requires `guild-server`. Ordinary updates keep the selected mode
  and the existing standalone path working. Server mode is an explicit,
  experimental opt-in. It identifies unavailable features rather than
  silently falling back or sending their operations to the other backend.
- **Switches take effect only on the next desktop launch, in either direction.**
  No live PTY or screen is handed to the other owner, and a switch does not
  promise to carry a running process over. If switching would interrupt work,
  name the affected live sessions and ask for confirmation; cancelling keeps
  the current mode and owners. If the server still owns live sessions after
  the window leaves, returning to standalone must not silently end them or
  restore duplicates. Server launch, handshake and attach failures must be
  clear and leave an explicit way back to standalone even without a server
  connection; none of those failures starts the embedded backend. Settings,
  projects, layout and saved conversations must still be readable after a
  round trip; no irreversible change to shared state may break rollback.
- **Ownership and lifetime are separate.** The mode selects the owner;
  keep-running ([GLD-013](GLD-013-session-server-keep-running.md)) changes only
  the selected server's lifetime. GLD-013 still owns the menu bar item and
  its Open Guild and Stop behavior, including showing the running server
  regardless of whether keep-running is on or a window is open.
- **Default change requires parity and a proven rollback.** Verify parity
  in real use and across ordinary updates: terminal input, resize and
  scrollback; agent conversation launch and resume, identity,
  status and permission handling; the CLI; terminal jobs and receipts;
  overlays; workflows; local LSP; state persistence; and release-build
  responsiveness and throughput. Verify the return to standalone as well.
  Only then make server mode the default, keeping standalone as a working
  fallback. Remove the mode flag and embedded backend in a separate later
  step, after stable updates with the new default. There is no date
  commitment; TUI, SSH and ACP Chat are not required for parity with the
  current build.

[GLD-011](GLD-011-session-server-terminals.md) is the terminal-only opt-in
slice, not the default change or removal. Settings format, routing and UX
remain design work; this agreed requirement does not close the design or
consume its spec review.

#### Local parity follow-up (2026-12-26)

The [Plan](#plan) gives the one recommended local work order, from lifetime
and managed CLI discovery through the remaining parity work, qualification,
the default change and retirement. `depends_on` records hard prerequisites,
not every sequencing recommendation. Do not run slices with overlapping
`touches` in parallel. The new cards describe proposed checks and gates, not
approvals to change the default, retire an owner, publish or run paid tests.

**Board preflight.** GLD-012 was in `main` by `d3f3a38` and first shipped in
`nightly-2026-12-28`. A later commit records the missing `Task: GLD-012`
trailer. Before auto-starting dependants, check the [board](README.md#status)
on `main`: `merged` satisfies the dependency; `done` waits for a nightly
that includes the accounting commit.

Desktop-owned LSP must keep working throughout the transition. Moving the
LSP processes is last, after embedded terminal retirement; it is not a gate
for the default change or retirement. The extra-client/remote and ACP lines
in the Plan do not block the local switch.

## Design questions

The dated answers and choices intentionally left to later slices are in the
Design below. The scratch probe resolves the terminal wire choice before
any server code is written.

## Acceptance

- [x] WHEN the design is written THEN the Design section presents both shapes and
      both wire formats with their costs against Guild's code and the
      recommendations, and the person's choices are recorded with
      their dates in the Decision record — each asked separately, not assumed.
- [x] WHEN the probe has run THEN the Design section records whether a restored
      grid snapshot gives the same screen, OSC 133 marks and hyperlinks, and
      the wire format is confirmed or changed accordingly.
- [x] The protocol outline: one ordered stream of frames over a Unix socket;
      a handshake in which the client learns which server (machine, state
      directory, version) it is attached to, with a protocol generation and
      capabilities and the stable-endpoint rules below; snapshot +
      sequence-numbered change stream for reattach; request ids for retries;
      no fd passing or shared memory — so the same stream goes through the
      ssh bridge unchanged.
- [x] The remote layer: the bridge, the client's ssh transport, the
      remote-machine window's boundaries, the shared waiting list and the
      version-skew rules are described, each with the task that builds it
      (GLD-065–067).
- [x] The conversation (ACP) session and the language servers' hosting are
      in the protocol outline, each with the task that builds it (created or
      re-scoped if none fits), and GLD-018 is edited to match.
- [x] Overlays are in the protocol outline: the board's snapshot and
      changes, how a terminal overlay reaches its job's stream, and whether
      visibility is shared or each client's own.
- [x] The design and the slice boundaries follow the agreed
      [desktop rollout](#desktop-rollout-agreed), including explicit rollback
      and the parity gate before any change of default.
- [x] Lifetime: in server mode the server owns the sessions moved to it; by
      default it ends when the last client leaves (after the decided grace).
      Outliving the window is a separate server lifetime setting (GLD-013).
- [x] Each open point has a dated answer or is named with the task that
      will decide it.
- [x] GLD-011–016 are edited in the same branch to match the decision
      (split, merged or re-scoped), each still one merge, and GLD-065–067
      are created or edited to match.
- [x] This file's Design and Plan sections are written and agreed with the
      person.

## Design

### Decision record

The choices below were confirmed by the person, each separately, on
2026-11-29; the one dated row on 2026-11-30. The
[desktop rollout](#desktop-rollout-agreed) and the earlier dated decisions
remain in force. This is the contract for the slices, not an implementation.

| Question | Answer |
| --- | --- |
| Runtime shape | One headless server per state directory. |
| Terminal transport | Authoritative render snapshot and row deltas; no client-side PTY replay. |
| Encoding | JSON-RPC 2.0 with `Content-Length`; compact JSON terminal frames first. Add a negotiated binary codec only if release measurements warrant it. |
| IDE | A separate, local-only Claude adapter lasts as long as its server; the server itself has no TCP listener. |
| Menu bar | A macOS accessory helper inside the same Guild.app, with no session ownership. |
| Last client | 60 seconds after the last interactive client detaches, unless keep-running is on. |
| LSP | One mediated LSP connection per project root and language. Buffers and providers belong to the window; a URI has one authoritative document stream. |
| Last project window | Keep its LSP process for 60 seconds, independent of terminal keep-running. |
| Language servers before GLD-100 | With the Desktop window in both modes, as today (2026-11-30). |
| ACP `fs/*` | Not advertised; the agent uses its normal filesystem access. |
| ACP client events | Translate supported ACP events to Guild's own session types. |
| Overlays | Show/hide is shared session state; focus and scrolling are local. |
| Workflow and Git | Commands require the qualified local desktop; keep existing runtime work alive, but no headless workflow coordinator or Git. |
| SSH transport | One system SSH connection per remote endpoint, no Guild-managed `ControlMaster` required. |
| Updating a live server install | Stage an update, then defer installation or explicitly stop the running server. No hot replacement in this rollout. |

Remote Desktop remains terminal-only (2026-11-22). A remote conversation may
appear in the waiting list, but cannot be opened as a Chat surface from that
window. Revisiting this belongs to GLD-018 or a later remote Chat task; it is
not necessary for parity. The visual design, final multi-observer resize
policy, TUI library and whether the TUI is shipped inside Guild.app are for
GLD-013, GLD-015 and GLD-016 respectively, not new decisions here.

### Ownership, packaging and mode transitions

- One `guild-server` process owns live resources for a canonical state
  directory. Each terminal still owns its own PTY, child group, parser, input
  queue and bounded cleanup. A per-session host plus a coordinator would
  isolate host failures and might allow a coordinator upgrade without ending
  PTYs. It would also need another protocol for input, status, liveness and
  orphan cleanup. A per-session host does not by itself lose terminal metadata;
  that is a question about reattach. A shared server suits the cross-session
  state already represented by the [status board](../crates/session/src/status.rs#L245),
  [job book](../crates/session/src/terminal_job.rs#L392) and
  [overlay board](../crates/session/src/overlay.rs#L47) *(code)*. A server
  failure affects its sessions. No adoption or crash survival is promised.
- `crates/terminal` (GLD-009) supplies the terminal core, without GPUI.
  `crates/server` runs it. Put shared wire types and the blocking, bounded
  framing primitives in a headless layer available through `guild-session`.
  PTY and LSP IO keep one bounded transport and its [ownership
  contract](../docs/runtime-ownership.md#bounded-transport-ownership),
  moved once to that layer rather than copied per owner *(code)*. The
  Desktop owns views, settings, workspaces, tabs and panes, file contents,
  buffers, search, git and editor providers. The server owns runtime identity
  and process facts, never `TabId` or a window's layout. Desktop is the first
  client, then the small `guild` CLI and then the first new interactive client,
  `guild-tui`. CLI and server do not link the desktop or GPUI. No relay, web,
  phone, or application-level TCP transport is introduced.
- One Guild.app ships the main executable, `guild` and the headless server as
  signed, architecture-verified bundle siblings. Locate the server relative
  to the owning bundle, never by ambient PATH. The current assembler already
  packages sibling executables ([script](../scripts/bundle.sh#L35)) *(code)*;
  GLD-011 owns its build, signing and updated-bundle verification work. No
  separate install, login service or permanent background launch is needed.
  Standalone never starts a server. Opted-in Desktop starts one only if no
  owner answers and startup can claim the namespace; otherwise it attaches.
  `guild` outside a managed session, a TUI, and an SSH bridge do not start one.
- Reuse the existing state directory resolution
  ([paths](../crates/desktop/src/paths.rs#L22)) *(code)*, then resolve aliases
  before claiming ownership. Use a non-inheritable OS-backed exclusive
  runtime lease for the state directory across both backends, and an owner-
  only Unix endpoint (`0700` endpoint parent, `0600` socket, same-UID peer).
  A short derived socket location must not trust a symlink, lend an endpoint
  to a second directory, or truncate a long `sun_path`. One owner claims,
  publishes and removes the endpoint. Probe under the lease; a timeout,
  incompatible peer, old PID, or a single failed connect is not permission
  to unlink an answering or unverified endpoint. A startup race attaches to
  the winner or fails boundedly; the loser does not spawn sessions. Release
  the lease after owner cleanup; keep it through draining and reaping.
- Keep `experimental-server` in a small Desktop-owned, atomically written
  sidecar; absent means standalone, an unreadable or unknown selection is
  reported and never launches an owner blindly. Do not rewrite the existing
  mode/enum, project, conversation or layout formats for this switch. Use
  separate records for new server-only state. One Desktop process per
  canonical state directory holds an exclusive Desktop writer lease, separate
  from the runtime lease. Its windows share the ordered state writer and
  workflow queue (decision 17). A second launch raises the owning Desktop
  or reports it busy; it cannot restore or save from a second copy of state.
  Acquire before loading writable state, flush and settle guarded writes
  before release, and reload from disk on taking ownership. If the writer is
  unavailable, a recovery surface cannot change the mode sidecar. A server
  can remain alive without a Desktop writer; it never takes that lease or
  writes these files. It owns only its runtime identity and receipts.
  Reconcile only by exact session and conversation identity. A detached
  view is not a closed conversation and its persisted `open` flag is not
  proof that no process holds it ([records](../crates/session/src/desk.rs#L148),
  [retiring PTYs](../docs/traps.md#a-closed-tabs-conversation-is-still-held-for-a-second-2026-11-22))
  *(code)*. Reattach a live runtime by ID; never send startup text, resume a
  harness or synthesize a second terminal because a view or response was lost.
- A mode change is pending until the next Desktop launch. Confirm an
  interruption by naming the affected live work; cancellation changes
  neither selection nor owner. Closing a server-mode window is not Stop.
  With a live server or unknown owner after a switch to standalone, open the
  desktop's recovery surface but do not admit an embedded runtime for that
  directory until exclusivity and safe restoration are proved. Do not stop a
  live server implicitly. Explain how to reconnect or explicitly stop it, or
  wait for it to finish. If no server is reachable and no owner holds the
  lease, the UI can select standalone without a handshake, then open on the
  next launch. After an unclean end, an unproven conversation stays stopped
  or unavailable until the existing positive quiescence checks pass; never
  kill a PID from a saved record or replay a launch out of uncertainty. An
  older binary that predates the lease is not a supported concurrent owner;
  stop the live server before using such a downgrade. Shared archives remain
  readable; server-only state must not require the old build to parse it.
- With keep-running off, only a live interactive Desktop, TUI, or remote
  interactive attachment pins the server, not one-shot RPCs, hook traffic,
  background jobs or an idle raw bridge. Start a monotonic 60-second timer
  on entering the state with no interactive client and keep-running off:
  at endpoint publication before the first attachment, after the last
  interactive detach, or when keep-running is turned off in an empty server.
  A qualified attach or enabling keep-running before quiescing cancels it.
  Grace expiry or confirmed Stop closes mutation admission,
  revokes input and connections, stops owned groups, settles and flushes
  receipts, reaps and releases the endpoint. No client implicitly becomes
  the new input owner. A lost link is not evidence of session exit. Do not
  promise an unrelated child that escaped its group can be recalled (current
  [ownership contract](../docs/runtime-ownership.md#process-lifetime) *(code)*).
- GLD-013 adds a bundled macOS accessory helper, independent of keep-running
  and of open windows. The server supervises the helper only in a graphical
  user session; it gets no PTY authority. Bind it to the exact server boot.
  The helper exits on verified server loss and can be restarted without
  touching sessions. Open Guild raises a window attached to that boot, or
  launches Desktop with a connect-only ticket for it; if the boot is gone,
  do not create a replacement under that action. Stop requires a fresh
  inventory and confirmation; working agents first. Bind the confirmation
  to the boot and a revision of the affected-work inventory, including
  admitted launches. Compare both and close admission in the same server
  transition. If the inventory changes, leave the server running and ask
  again with the new list. The server owns the no-idle-sleep assertion
  only while a working agent needs it, not the menu process. AppKit stays
  outside the headless core. Running without an active graphical login is
  not a promise of displaying a macOS status item.
- Update preparation may run while a server lives. A swap or rollback of an
  installed bundle must defer or stop every live server from that bundle
  with explicit confirmation for the work each would end. A state-directory
  lease or the Desktop's exit is not evidence about the whole installation
  (the [installation gate](../crates/session/src/update/installation.rs#L105)
  checks live holders and clean-stop witnesses *(code)*). Coordinate starts
  and swaps by canonical installation, across state directories and accounts
  using it. Use a gate outside the replaced bundle: each server holds a
  shared launch lease through cleanup and exit; the installer needs the
  exclusive side through revalidation, swap and any recovery. A delayed
  launch must revalidate the installation before taking ownership. If
  another user or an untracked instance cannot be accounted for, defer;
  do not treat a partial census as quiescence. An ordinary compatible
  Desktop relaunch is not a swap and can attach to
  the live server. Preserve the mode sidecar and standalone install path.
  Version skew is not a reason to stop an owner or use the other backend.
  No rolling helper upgrades or handoff of live processes; the parity and
  rollback gates still apply before changing the default.

### Terminal projection and probe

**Reproduction.** The scratch crate at `gld010-terminal-probe.5FkkgkiN` under
this machine's temporary directory is not a dependency or a repository file.
From the assigned worktree, run `/bin/bash <scratch>/reproduce.sh`; it uses
rustup `stable`, a private target and state directory, no global hooks or
user status line, and `cargo run --locked --offline -j 2`. The scratch lock
was seeded from base `4735410cedf73d58acffe2f42ce4166f2504306c`. The inputs
are synthetic, parsed by the actual `ShellProcessor` and `ShellState` copied
verbatim from that base, with pinned `alacritty_terminal 0.25.1` and
`vte 0.15.0`. `src/main.rs`, `output.txt` and the reproduction notes are in
scratch. The lines that say `DIVERGED` are asserted counterexamples. The four
copied files and both Cargo manifests are byte-identical at `c34c4e9`, the
base this design is written against.

- **Grid data round trip:** restore serde `Grid<Cell>` into a new `Term` at
  the same geometry. All 24 × 5 visible cells and three real history rows
  match, including sizes, characters, wide and combining cells, attributes,
  and OSC 8 IDs and URIs in both history and viewport. Crate serde encodes
  spare storage, too: 2,192,028 bytes in this fixture; 18,565 bytes after
  truncating spare rows on a clone. These are not proposed wire sizes.
- **Guild state:** the restored grid has no OSC 133 marks, OSC 7 cwd or OSC
  7501 root record; they live in
  [ShellState](../crates/terminal/src/terminal/shell_state.rs#L27) and its
  [ordered normalizer](../crates/terminal/src/terminal/semantic.rs#L76)
  *(code)*. An explicit sidecar projection of prompt/input/output/end and
  exit status round-tripped exactly in 33 bytes for one command in history.
  That is a rendered view of the marks, not restoration of `ShellState`.
- **Continuation:** serde skips the current and saved cursors. Copying both
  cursor objects through public fields makes plain text continue correctly
  in this fixture, not arbitrary VT. Identical suffixes diverge after split
  UTF-8, CSI, OSC 8 and OSC 133; after changed tab stops and scroll region;
  after leaving the alternate screen even with its active mode and grid;
  and inside synchronized output (including mark placement). Identical cells
  and cursor position can still have different palettes and cursor shapes.
  `Term` does not expose a lossless runtime checkpoint: active charset,
  tabs, scrolling margins, inactive screen, and keyboard/title stacks
  are private. VTE does not export/import its parser and sync buffer; the
  Guild wrapper also holds incomplete OSC and pending semantic callbacks.
  Replaying the test input from clean launch reconstructs the buffered
  fixture with the same chunk order and no intervening timeout. It does not
  prove bounded history replay or exact live continuation at an arbitrary cut.
- **Not checked:** production attach, real PTY IO or replies, images, resize
  and reflow, pixel rendering, slow clients or release throughput. These
  are not implied by the fixture. Do not serialize upstream `Grid` as a
  stable input schema or reparse VT on a client to reconstruct authoritative
  semantics.

**Selected path.** In server mode only the owner reads and parses PTY output,
handles sync timeouts and terminal replies, and updates both cells and Guild
semantics. Desktop draws a read-only terminal surface adapter beside its
existing embedded adapter. The terminal core and terminal view are not two
independent implementations. Terminal selection, find, copy, scroll position
and UI focus are local over the received surface; no client executes shell
output. Input encoding needs negotiated keyboard, mouse, cursor and paste
modes, not a full VTE parser. Client-dependent effects (such as clipboard
or a bell) use explicitly scoped live events, never replayed merely by
applying a snapshot. Only the server sends PTY replies. No client display
queue controls the PTY reader; the reader currently waits for event capacity
([reader](../crates/terminal/src/terminal/emulator.rs#L948)) *(code)*, so
GLD-011 separates local owner processing from remote delivery.

`terminal.screen.v1` is a validated Guild projection of the active surface
and bounded retained history. It describes geometry and a surface epoch,
row coordinates within that epoch, wrapping and cell widths, cell text and
attributes, indexed/direct colors and overrides, OSC 8 link references,
cursor and effective input modes, title, and terminal metadata. Carry OSC
133 marks, qualified path/cwd spans and OSC 7501 records in the same capture
revision as their cells; an unqualified path does not acquire authority from
a later cwd. Screen switches, reflow or row-identity changes use a new
surface epoch and a replacement view; the server keeps both native screens
and its parser state. An observer never rewrites the real PTY geometry. The
first slice supports one interactive local attachment at a time; the owner
validates input and resize at dequeue with the attachment generation. The
user-facing handover, more than one observer and final resize policy are
GLD-015. Do not add support for new image protocols merely because another
terminal has them.

Start with ordered row replacement spans, contiguous attribute runs and
explicit history append/evict ranges, not a general cell-edit language.
Encode bounds, then rows and semantics; prepare bounded chunks off the UI
and PTY lanes. Snapshot/stream equivalence includes scrollback, wrapping,
links, location spans and marks, synchronized-update publication, geometry
and alt-screen return. If a client falls behind, discard only its unsent
view backlog, not completed owner work or partial frame bytes. Finish the
in-flight frame or disconnect it, then send a fresh snapshot at a consistent
revision. Measure clean attach, local interactive latency, `cat` and build
throughput and bounded memory before/after in release on the same fixtures.
A fast but lossy view cannot pass. If compact JSON misses the throughput gate,
measure encoding, copying and framing before proposing a negotiated binary
row codec. Full checkpoint/raw bytes would require public or maintained
engine export/import and parser-version coupling. Generated VT replay like
zmx avoids private serialization but cannot promise Guild's exact attach
contract with the current engine; unbounded clean-origin replay is not a
fallback. The fallback for a missing baseline is a new rendered snapshot.

### Wire and error contract

- One duplex stream, ordered per direction. The local Unix socket and SSH
  bridge carry the same bytes. Default frames are `Content-Length: <decimal>`
  plus CRLF/blank line and exactly one UTF-8 JSON-RPC 2.0 message. Handshake
  precedes all other operations, including any optional new media type.
  No raw unframed bytes, fd passing, shared memory or transport-specific
  methods. Borrow the defensive framing from
  [LSP](../crates/desktop/src/lsp.rs#L34) *(code)*, not its message vocabulary.
  MessagePack everywhere is smaller in many cases, but adds a dependency
  and tooling before evidence of need. JSON plus a binary lane from day one
  burdens every implementation with two codecs; `terminal.screen.v1` starts
  in JSON. Small byte-bearing fields such as an admitted PTY input operation
  have explicit bounded base64, not a binary terminal-output channel. ACP
  and LSP have their own transports; JSON-RPC familiarity is not compatibility.
- `hello` carries supported protocol generations, client build, desired
  capabilities and endpoint expectation when reconnecting. `welcome` gives
  the negotiated generation, supported capability/method names and bounds,
  machine label and stable machine/state-directory identity, server build,
  and fresh random server boot ID. An attach ticket or prior cursor binds to
  that identity, not a path from the peer, PID or SSH alias. A trusted SSH
  host key and the local peer check establish the transport identity;
  handshake metadata is descriptive, not authentication. No compatible
  generation means refuse before any session action and report which side
  needs an update. Same generation is not same feature set: unknown optional
  fields are ignored; unknown enum values have a non-actionable `Unknown`;
  missing method/capability disables only its feature. An unknown required
  semantic cannot be applied as if it were a known one. Keep frozen
  fixtures for old/new hello, capabilities, unknown values and base frames.
- Initial methods, named here by responsibility: `hello`, `session.list`,
  `terminal.open`, `terminal.attach`, `terminal.detach`, `terminal.input`,
  `terminal.resize`, with owner-checked `terminal.stop`; later slices add
  status, jobs, overlay, workflow routing and input-rights capabilities.
  Separate persistent `SessionId` and server-scoped runtime generation from
  per-connection IDs. A subscription cursor names boot, topic/resource,
  revision and terminal surface epoch when applicable. Capture at revision
  R while establishing the subscription; stage an immutable snapshot in
  bounded begin/chunk/end frames, then send only changes after R. Commit the
  snapshot on a complete validated end, never show a half-snapshot as
  live. Deltas carry base and new revision. Maintain independent sequences
  for separately filtered topics; no false gap from a different topic.
  A valid retained cursor catches up; a gap, epoch change or loss of retained
  history forces `ResyncRequired` and a new baseline. A new boot invalidates
  every old lease and cursor. A connected snapshot, not transport EOF, says
  a previous runtime ended or no longer exists.
- Bound header length (at most 8 KiB) and generic bodies (at most 16 MiB,
  tighter limits for terminal frames, input, dimensions, retained history,
  allocated bytes and messages). Reserve aggregate byte/item permits before
  allocation or admission; charge active frames, chunk assembly and
  retained deltas. Reject inconsistent sizes, integer overflow and malformed
  frames. Idle peers may exist while attached; incomplete frames and writes
  have deadlines. Bound each client, each subscription and total memory so
  many observers do not multiply live grid copies. Stop/owner control uses
  reserved bounded capacity; one client cannot starve another or its own
  small RPCs behind unbounded screen data. Cancel joins and reads locally,
  not just by hoping the subprocess closes its end. Do not splice a partially
  sent frame during recovery. Prove bounds with small budget fixtures and
  real partial IO, as in the existing
  [transport contract](../docs/runtime-ownership.md#bounded-transport-ownership)
  *(code)*.
- JSON-RPC ID correlates one in-flight reply. Mutations also use a stable
  operation ID scoped to the resolved caller and endpoint, bound to method,
  target and unchanged arguments. Validate before reservation. Same key
  and exact request reuses pending state or the original result; reused key
  with changed intent is a conflict. Include a server-issued, boot-scoped
  admission epoch in each ephemeral operation ID. Commit a bounded receipt
  slot before admission, keep it through the advertised retry interval, and
  refuse new admissions when there is no slot. Never re-admit an expired
  epoch: an expired retry reports unknown, not a new operation. A new
  boot or changed owner yields unknown outcome unless a matching durable
  receipt proves it. Terminal jobs and managed continuation keep their
  existing durable reservations and stricter recovery; generic dedup does
  not turn them into exactly-once execution across crashes. A PTY input
  operation either refuses before admission or may have written a prefix
  after an IO failure. Do not retry bytes on uncertain delivery. Program
  turn-start and process exit are observations, not write acknowledgements.
- In the first slice use a private endpoint for the new wire, keeping the
  existing CLI and hook wire contracts until GLD-012/014. Commands in server
  mode must be gated by the local window's selected backend and its negotiated
  features even when the old door is still the entry point. GLD-012 moves
  hook admission and named runtime authority; GLD-014 moves `GUILD_SOCKET`
  and `guild` routing, keeping its CLI and `--json` contract. Supply a new
  process's own hook/command addresses at launch, not a rewrite of the
  person's configuration. Resolve `GUILD_SESSION` and any launch-specific
  provenance against server ownership, workspace, conversation and current
  generation. A named unknown or stale caller never becomes a human caller;
  absence remains the existing external-operator namespace, not permission
  to act for an agent. Authority on a same-UID socket is not an OS sandbox.
  A remote bridge cannot claim a local desktop or the IDE role. Privileged
  window/helper registration is tied to the launching local instance, not
  a self-declared role. Keep managed-input epochs at the actual queue/writer
  boundary, full-operation admission, and revoke old leases before admitting
  a new holder, including disconnect, queued writes and semantic input.
- Failure states are distinct: startup/ownership failure, incompatible
  handshake, connected but capability missing, attach conflict/not found,
  disconnected with last view visibly stale and input disabled, fresh
  resync, stopping, confirmed ended, and unknown mutation outcome. No
  unbounded auto-restart, automatic input ownership on reconnect, hidden
  cross-backend routing, or process restart on an attach miss. An error
  explains the next valid action without echoing shell text, env, buffers
  or other payloads. Log endpoint/build/boot and transition, not private
  request bodies. GLD-011 requires a local Desktop failure path and explicit
  rollback with the server unavailable, not mock success.

### Domain routing

- **Workflow and Git.** Keep the single Desktop workflow queue, its durable
  journal and guarded git deeds in Desktop
  ([queue](../crates/desktop/src/root/workflow.rs#L1),
  [assignment](../crates/desktop/src/root/workflow/native.rs#L159),
  [commands](../crates/desktop/src/root/command.rs#L64)) *(code)*. In server
  mode the server can answer session and terminal-job queries without a
  window; it cannot inspect git, repositories, or a workflow journal. Where
  an operation is a window deed (`worktree list/open/create/remove`, workspace
  operations, showing tabs, workflow commands), route only to the live local
  window qualified for the caller's workspace and root. No fallback to an
  arbitrary or remote window. First resolve any existing admission for
  the exact operation ID; `WindowRequired` is only for a fresh request,
  before reservation or effect. For a new mutation, the server reserves the
  bounded receipt slot and binds the dispatch to one qualified Desktop
  writer generation. Desktop reserves the same operation before entering
  its guarded queue and records its terminal result before reporting it.
  Keep the result through the advertised retry interval, including control
  link detach, and reconcile it with the same writer on reattach by exact
  identity. While it can still settle, return pending; if the executor is
  lost and neither a recorded result nor a matching existing durable
  receipt proves the outcome, return unknown. Never re-dispatch the action
  to a replacement window or make the server read the workflow journal.
  Closure must wait or settle through the existing guards. An existing job
  may continue; that is not a new workflow step or permission to write its
  worktree. Desktop keeps the workflow's existing user confirmations,
  provider permissions, review budgets and strict receipt handling. A
  capability moves to the server with its slice. Until GLD-012 and GLD-014,
  a step requiring a feature not yet on the server (a managed harness, a
  terminal job, an external review) is reported unavailable in server mode,
  not run by a hidden embedded runtime. Those slices qualify the native
  controls before surfacing it.
  Verify end-to-end workflow parity while the appropriate window is
  attached before changing the default.
- **Local IDE.** `CLAUDE_CODE_SSE_PORT` is a launch env value
  ([server launch](../crates/server/src/terminals.rs#L462)) and the
  [adapter](../crates/ide/src/server.rs#L80) binds `127.0.0.1`
  *(code)*.
  Keep that protocol in a private, bundled adapter run with the local server,
  not inside `guild-server` or the macOS menu helper. It is the only legacy
  local loopback endpoint, not a Guild server listener or an SSH feature.
  Preserve existing IDE token/path checks and route via Unix IPC to the
  qualified local Desktop lifetime only. No qualified IDE means an explicit
  unavailable/refused answer, not a parked request forever. Fence responses
  on detach or root/pane change; only the original active request can be
  answered. Desktop's `openDiff` still proposes; Claude, not Guild, writes
  the file (decision 27). If the adapter fails, report IDE unavailable to
  those sessions, do not claim a replacement port served their old env.
  GLD-012 verifies a pinned stable port across Desktop restart, loss of a
  parked call, and no remote routing. Standalone unchanged.
- **Overlays and waiting.** Server board retains overlay IDs, owners,
  target, title, visible flag, and content or authorized terminal-job
  reference. Snapshot/updates are scoped to the session; a job's linked
  terminal has its own stream and is not copied to the overlay. Retain the
  existing board limits and source checks. Show/hide changes the record;
  a client minimizing or detaching its tab does not gain input or cancel a
  job. Local focus, geometry and scrolling are not replicated. Waiting
  projection is independent of terminal or ACP rendering; qualify rows by
  endpoint and session and deduplicate notifications by that identity and
  wait episode. Remote rows no longer claim live status on disconnect;
  reconnect snapshot is not a second wait chime. Click only raises the
  appropriate machine window on the session or its available listing, never
  answers a request. Visual placement and stale-row presentation are GLD-067.
- **ACP.** A separate server-owned session kind has a lifecycle, bounded
  conversation projection and snapshot/sequence stream. A server-side adapter
  owns agent process, ACP handshake/capabilities, cancellation, and
  translations of messages/tool calls/plans/permission state into Guild
  events. Keep a canonical assembled conversation, not unbounded transient
  chunks; if limits are reached, keep history available in explicitly
  bounded pages or report a retention boundary. Snapshot the whole bounded
  set of pending permissions, with exact request IDs; refuse an excess
  request with an ACP error before admitting it, never evict a live one.
  No opaque ACP request is accepted from a Guild client. An answer requires
  the exact pending permission, agent runtime, right and input epoch.
  Disconnect releases input but does not answer; a stale or duplicate
  response cannot affect a new request. On `session/cancel`, settle every
  pending permission with `cancelled` and refuse to admit new permissions
  for the cancelling turn ([ACP cancellation](https://agentclientprotocol.com/protocol/v1/prompt-turn#cancellation)
  *(ext)*). On agent/link exit release every pending record without claiming
  a reply was delivered. `terminal/*` creates authorized server-owned
  terminals with the agent session's scope; no `fs/*` client capability or
  access to window buffers. The agent has its ordinary OS permissions.
  GLD-018 owns Chat and adapter/provider selection, and defines the local
  Desktop, TUI and `guild` client follow-ups. Each client slice waits for
  GLD-099; Desktop owns Chat presentation, TUI its conversation view, and
  `guild` its explicit command access. Only an authorized current input
  holder may answer a permission, regardless of client. No remote Chat and
  no conversion between terminal and ACP liveness or history is inferred.
- **LSP.** One lazy server-side process group and one LSP connection per
  canonical local project root and language, with a frozen launch descriptor
  and generation. Today the [Desktop](../crates/desktop/src/root/lsp.rs#L64)
  launches and initializes it; the [client](../crates/desktop/src/lsp/client.rs)
  owns bounded pipes and request leases *(code)*. A blind relay works for one
  window but two would conflict on initialization, RPC IDs, cancellation and
  document text for one URI. The facade therefore initializes once; maps
  `(local window instance, lease, request ID)` to a process-scoped request;
  fans progress and authorized diagnostics to relevant subscribers; and
  answers only supported server requests. No server-side `workspace/applyEdit`
  file write or blind broadcast of reverse requests. Starting/indexing,
  missing/unprepared, incompatible launch policy, conflict and offline are
  distinct; providers stay optional. Reuse current bounds, cancellation,
  diagnostics invalidation and restart limit. Start with the first eligible
  document demand; a registered open local project pins an existing process.
  Drop document membership on explicit close/disconnect; stop and reap 60
  seconds after the last project window leaves (earlier on server shutdown).
  Reattachment before expiry keeps the index, re-registers current documents
  and never replays expired outstanding requests. Until
  [GLD-100](GLD-100-server-lsp-runtime.md) lands, language servers stay with
  the Desktop window in both modes, as today: they do not depend on which
  backend owns the terminal, so nothing about them is reported unavailable.
- **LSP documents.** Only local Desktop sends typed open/change/save/close
  intents. One source holds the per-URI document lease and monotonic LSP
  version; equal snapshots may subscribe, competing unsaved content is not
  silently substituted. A follower must establish content/revision equality
  and loses that qualification on a differing edit or owner change. Typing
  is not blocked; affected LSP actions/diagnostics are suspended until the
  window matches or obtains a new lease with a full current text and fresh
  version. Forward saved notifications only after the existing disk save
  path succeeds. Close an LSP document when its lease is revoked or no
  compatible viewer remains. Keep versions monotonic across reopen for a
  URI within the same process. Fence replies by process, document, window
  and request generation. Qualify pushed diagnostics only with a matching
  source version; [LSP permits omitting it](https://raw.githubusercontent.com/microsoft/language-server-protocol/gh-pages/_specifications/lsp/3.17/language/publishDiagnostics.md)
  *(ext)* and the receiver cannot substitute its current version. Clear
  previously shown diagnostics when their text is superseded. GLD-100
  qualifies each shipped language server for versioned push or a supported
  pull path tied to the document lease and version; otherwise report
  diagnostics unavailable, not guessed. Missing coverage relative to the
  Desktop-owned baseline blocks that LSP migration. No persistent server editor
  buffer, filesystem service, remote LSP or competing launch for the same
  key. Command discovery can use a typed launch description from the current
  [language table](../crates/desktop/src/highlight.rs#L21) *(code)*, separate
  from multiplexing. This leaves room for a later trusted language registry
  without a public extension API, arbitrary project commands, an extension
  host, or native Rust plugin ABI in scope.
  [GLD-100](GLD-100-server-lsp-runtime.md) implements LSP hosting and tests
  the shared-document contract.
- **SSH.** `guild server bridge` connects to the selected remote local 0600
  socket, does bounded bidirectional byte copies over stdio, ends with the
  stream, logs to stderr only, never starts or stops a server. GLD-065 runs
  system `ssh -T` with `BatchMode=yes`, host key checking, connection deadline
  and keepalive, using the person's SSH config and agent. No mandatory master,
  no configured forwards on this channel, no agent forwarding, no rewriting
  of user configuration, no password prompt or private transport. Fix the
  command to the agreed bundle `guild` path (or an explicitly configured
  alternate executable) with literal argument/path handling. A saved
  endpoint may also specify one absolute remote state directory, passed
  as one literal `--state-dir` argument value to the bridge. Omission uses
  the remote process's normal state-directory resolution. Resolve the
  selected directory on the remote host and never fall back to another
  socket on a miss; manual isolated checks use the explicit selection.
  Preserve errors for missing remote executable, unreachable host,
  key/host-key setup and no server running. Back off after a dropped link,
  re-handshake and resume from a valid sequence or take a new snapshot.
  GLD-066 groups sessions by optional reported project/worktree metadata
  in one window per machine; no moving tabs to or from local windows.
  The window never exposes the remote
  filesystem, links into files, IDE, git, Run, LSP or editor. `guild` in a
  remote terminal uses only that machine's server. GLD-067 aggregates only
  waiting state. Never infer a replacement process from a matching SSH alias.

### Checked prior art

Public source was read, not built or run. These are comparisons, not adopted
libraries or claims that their terminals implement Guild's features.

- **agterm + zmx** *(ext)*: [agterm attach](https://github.com/umputun/agterm/blob/523efccfc901de627829505ce99400e7118f0b64/agtermCore/Sources/agtermCore/RemoteSession.swift#L138-L172)
  runs the remote per-session zmx attach through a PTY, separately from
  catalog/presentation. At its pinned zmx revision, a Ghostty VT daemon
  [serializes history and active screen as a VT program](https://github.com/neurosnap/zmx/blob/a35f00a2118b15a5e9d522a43035c8d7487df9b7/src/terminal.zig#L132-L258),
  then [broadcasts live output](https://github.com/neurosnap/zmx/blob/a35f00a2118b15a5e9d522a43035c8d7487df9b7/src/loop.zig#L367-L427).
  The snapshot deliberately omits the in-progress synchronized-update mode
  and does not restore tab stops. agterm's
  [patches](https://github.com/umputun/agterm/blob/523efccfc901de627829505ce99400e7118f0b64/scripts/zmx-patches/README.md)
  cover single DA replies, preserving an in-flight frame at attach, and
  explicit leadership. Useful lessons; not evidence of a lossless Alacritty
  checkpoint or a reason to bring in zmx.
- **Herdr** *(ext)*: [direct terminal attach](https://github.com/herdrdev/herdr/blob/e8d7d9705a7a2c89cef4dd42079379f05685af87/docs/next/website/src/content/docs/persistence-remote.mdx#L113-L150)
  sends rendered state followed by live ANSI frames. Its separate
  [workspace surface path](https://github.com/herdrdev/herdr/blob/e8d7d9705a7a2c89cef4dd42079379f05685af87/src/server/render_stream.rs#L202-L240)
  uses a full surface or a [delta with a base revision](https://github.com/herdrdev/herdr/blob/e8d7d9705a7a2c89cef4dd42079379f05685af87/src/protocol/surface_delta.rs#L113-L176).
  Its [endpoint rules](https://github.com/herdrdev/herdr/blob/e8d7d9705a7a2c89cef4dd42079379f05685af87/src/protocol/endpoint.rs#L1-L22)
  separate stable generations from a private binary protocol. Guild borrows
  explicit baselines, full fallback and stable compatibility, not the ABI.
- **WezTerm mux** *(ext)*: its [codec](https://github.com/wezterm/wezterm/blob/55770be5a95c7fc2ec08babb0574501e7da8f9ab/codec/src/lib.rs#L915-L1009)
  sends cursor, dimensions, sequence and dirty stable-row ranges, with
  separate hyperlink/image attributes and a `GetLines` request. The
  [server sends visible changed rows immediately](https://github.com/wezterm/wezterm/blob/55770be5a95c7fc2ec08babb0574501e7da8f9ab/wezterm-mux-server-impl/src/sessionhandler.rs#L89-L149).
  The closest model here for a terminal surface and local scrollback, not
  an interoperable protocol specification. The exact `wezterm cli proxy`
  setup was not verified for this decision.
- **tmux control mode** *(ext)*: [manual](https://github.com/tmux/tmux/blob/a228d95d7031543ed277e9cf9b3d0453056aca85/tmux.1#L9370-L9374)
  documents escaped `%output`; the checked [capture implementation](https://github.com/tmux/tmux/blob/a228d95d7031543ed277e9cf9b3d0453056aca85/cmd-capture-pane.c#L97-L162)
  separately exports cells, links and OSC 133 data. Neither fact supplies a
  lossless parser checkpoint or the agent/ownership contract Guild needs.
- **Neovim** *(ext)*: its [API contract](https://neovim.io/doc/user/api.html#api)
  uses MessagePack-RPC and capability discovery; its redraw API is a useful
  analogy for server-owned state and frontend rendering, not a PTY protocol.
  **Jupyter** *(ext)*: its [messaging spec](https://jupyter-client.readthedocs.io/en/latest/messaging.html)
  separates request/reply and kernel broadcast (IOPub) across sockets. That
  separation is useful for conversation changes but would not fit Guild's
  one ordered SSH byte stream unchanged. **JetBrains Rd** *(ext)*: the
  [public library](https://github.com/JetBrains/rd) is a reactive distributed
  model library. Its exact use and wire traffic in Rider/Gateway were not
  verified; there is no reason here to introduce its model runtime.

Rollout follow-up (2026-12-26; source and contract comparison, not runtime
verification):

- **Herdr** *(ext)*: [bounded controls, pending state and one render slot](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/src/server/client_transport.rs#L396-L465)
  and [boot/projection/base checks](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/src/server/render_stream.rs#L244-L266)
  inform Guild's slow-subscriber and resync tests. Do not adopt its
  [live handoff](https://github.com/herdrdev/herdr/blob/fc0f99a5c54e40e60270c4f91c20ebaef03bb924/src/server/handoff.rs#L183-L227).
- **agterm** *(ext)*: the [pending-close journal](https://github.com/umputun/agterm/blob/1740d4c448711c2e7247af22f68b219385bf8c84/agtermCore/Sources/AgtermServerKit/PendingCloseJournal.swift#L60-L74)
  suggests testing interrupted closes, not adopting undo or kill behavior.
  The [spawn pacer](https://github.com/umputun/agterm/blob/1740d4c448711c2e7247af22f68b219385bf8c84/agtermCore/Sources/agtermCore/SpawnPacer.swift)
  and patches for [soft wraps](https://github.com/umputun/agterm/blob/1740d4c448711c2e7247af22f68b219385bf8c84/scripts/zmx-patches/0014-keep-soft-wraps.patch),
  [wrap edges on partial erase](https://github.com/umputun/agterm/blob/1740d4c448711c2e7247af22f68b219385bf8c84/scripts/zmx-patches/0015-soft-wrap-edges.patch#L37-L56)
  and [output drain on exit](https://github.com/umputun/agterm/blob/1740d4c448711c2e7247af22f68b219385bf8c84/scripts/zmx-patches/0007-drain-output-on-exit.patch)
  point to cold-start pressure and final-screen regressions to check in Guild.
- **Superlogical Rex** *(ext)*: public server source was not found; compare
  only the official contracts for [session restore](https://superlogical.com/rex/docs/features/session-restore),
  [program resume](https://superlogical.com/rex/docs/build/program-resume)
  and the [server API](https://superlogical.com/rex/docs/automate/server-api).
  A resume hint is not launch authority. For Guild, distinguish a live
  attachment from a saved screen or qualified stopped continuation; do not
  copy automatic respawn or add network endpoints.

## Plan

These are ordered implementation slices, not changes to make in this
architecture-only worktree. Each implementation slice starts with a failing
test against its Acceptance, runs targeted checks and `just check` to green,
and is a separate local commit and merge. The terminal core and initial
rollout were agreed on 2026-11-30; the local parity follow-up below is dated
2026-12-26. Keep the terminal owner independent of GPUI and use isolated
runtime state for live checks. Get Penpot approval before coding visible
changes and add an Unreleased changelog line for user-visible changes.
Agree changes to the plan rather than coding around the contract.

- [ ] **GLD-008 → GLD-009: portable terminal core.** Untangle then move the
      existing core without behavior changes. Keep current PTY ownership,
      OSC semantics and bounded IO tests green. Guard the headless boundary.
- [ ] **[GLD-011](GLD-011-session-server-terminals.md): local Desktop terminal
      slice.** In `crates/session`, implement generation/capability framing,
      cursors and ephemeral admission receipts. In `crates/server` and
      `crates/terminal`, implement exclusive runtime ownership, validated
      `terminal.screen.v1`, bounded capture/deltas and leased input. With
      disposable real sockets and PTYs, prove split input/partial frame,
      slow-observer isolation, alt-screen/sync transitions, marks/links,
      lost response and stale boot, and group reap. In the Desktop adapter
      and bundle paths, prove no default server, safe opt-in and cross-mode
      restart, exact reattach, rollback with no endpoint, a single Desktop
      writer, expiry before the first attach, and the installation-wide swap
      fence. GLD-011 can always defer the swap; GLD-013 adds confirmed Stop.
      Compare release throughput, latency and memory to
      the embedded owner before proceeding. The GLD-011 card names the
      entry points and checks; it ships no new TUI, SSH, ACP or LSP client.
- [ ] **[GLD-012](GLD-012-session-server-agents-and-jobs.md): managed runtime.**
      Move managed harness/identity, hook admission, status, job receipts and
      overlays to the owner, with the separate local IDE adapter. Prove no
      repeated managed launch or lost/repeated notification across reattach.
- [ ] **Local rollout work order (2026-12-26).** After the board preflight
      above, take these cards in order. The order is a recommendation where
      a card does not declare the preceding slice as a hard dependency.
    1. [GLD-013](GLD-013-session-server-keep-running.md): keep-running and
       the same-bundle accessory. Verify same-boot reopen, expiry/Stop,
       signed bundle and idle-sleep assertion.
    2. [GLD-014](GLD-014-common-api-gui-and-cli.md): common API and endpoint
       discovery inside a managed agent. Verify attached deeds and workflow,
       fresh headless refusals and lost replies without replay. GLD-013 and
       GLD-014 both depend on GLD-012; GLD-013 first is the work order.
    3. [GLD-103](GLD-103-server-managed-launch-parity.md): managed Desktop
       launch, submit and recovery parity.
    4. [GLD-104](GLD-104-server-dock-shells-and-run.md): Terminal dock and Run.
    5. [GLD-105](GLD-105-server-layout-reconciliation.md): reconcile runtime
       inventory and saved layout across interrupted launch, close and reopen.
    6. [GLD-106](GLD-106-server-native-terminal-fidelity.md): prove native
       terminal fidelity on reattach.
    7. [GLD-107](GLD-107-server-release-performance.md): close the release
       performance and capacity gaps.
    8. [GLD-111](GLD-111-server-cold-restoration.md): restore saved local
       sessions after a clean end without pretending the prior boot lives.
    9. [GLD-112](GLD-112-installation-gate-qualification.md): qualify the
       installation-wide gate across accounts and permission boundaries.
    10. [GLD-108](GLD-108-local-server-parity-qualification.md): qualify in
        real work, across ordinary updates and rollback, with Desktop LSP
        working throughout. A PASS is evidence, not permission to switch.
    11. [GLD-109](GLD-109-local-server-default.md): separately approve changing
        the default; keep standalone as a working explicit rollback.
    12. [GLD-110](GLD-110-retire-embedded-terminal-backend.md): separately
        approve retirement after stable updates with the new default.
- [ ] **Extra clients and ACP, separate from the local rollout.**
    - GLD-015 adds several observers and explicit handover; fence the old
      writer generation, including in-flight paste and disconnect.
      GLD-016 ships a local TUI first; GLD-065 → GLD-066 → GLD-067 add SSH
      stdio bridging, the separate machine window and the waiting list.
      Test version skew, dropped streams and aliases without auto-relaunch,
      input transfer, double counting or local routing of remote deeds.
    - Once GLD-018 qualifies an adapter and GLD-015 defines input rights,
      GLD-099 proves ACP projection, reconnect and permission settlement
      with a stand-in. GLD-018 must file the local Desktop, TUI and `guild`
      client slices, dependent on GLD-099 and their respective client bases.
      They consume Guild events and use the same input fence, not ACP.
- [ ] **[GLD-100](GLD-100-server-lsp-runtime.md): move local LSP last.** After
      GLD-110, prove process reuse across reattach, one initialize, 60-second
      last-project expiry independent of keep-running and isolation of
      conflicting document versions. Compare with the existing Desktop-owned
      LSP path; the migration is not a gate for the local switch or retirement.
- [ ] **Lasting decisions.** The lasting rules of this design are already in
      [decision 61](../docs/decisions.md), written with it. A slice that finds
      a rule wrong reports the revision here rather than coding around it.

## Checks

- One spec review round, `codex-only` profile, architectural lens.
- Facts about today's code cited with paths and marked *(code)*; external
  facts marked *(ext)* with sources.
- The probe's code and output kept in scratch and summarised in
  the Design section; it is not committed as production code.

## Limits / non-goals

- Design only: no production code, no Cargo change.
- **Out of scope, recorded as such:** files, git, search, the editor and
  buffers on the server (they stay in the window, decided 2026-11-22; the
  language servers' processes are in scope since 2026-11-27); a TUI editor;
  surviving a server crash; launch at login; the phone layer (a web inbox or
  Telegram, a VDS with Caddy and passkeys, `ssh -R` from the Mac) — it waits
  for a separate task tool's first version and gets a plan of its own, so
  nothing in GLD-011–016 or GLD-065–067 is built for it ahead of time.
- From the former `docs/backlog/2026-10-17-product-improvements.md`
  ("Local process service", later and conditional): keeping commands and
  agents alive across a UI restart must preserve session identity, status
  and the `guild` CLI's contracts. That note deferred remote hosts until a
  concrete need existed; the person's decision of 2026-11-22 is that need,
  and it is bounded the same way — remote access is to terminals and agents
  through ssh, not a split of the whole backend.

## Context

- `docs/runtime-ownership.md` — process lifetime, terminal jobs, managed
  terminal recovery, bounded transport ownership.
- `crates/session/src/status.rs` — `Status::Waiting(Why)`, `Why` =
  `Permission | Question | Auth | Unstated` *(code)*, what GLD-067 lists.
- `crates/desktop/src/lsp/client.rs` (a server in a process, a group to
  kill), `lsp/providers.rs`, `root/lsp.rs` — today's language servers, owned
  by the window *(code)*.
- GLD-018 (ACP Chat) and the protocol: https://agentclientprotocol.com/protocol/v1/overview
  *(ext)*.
- GLD-009 (the terminal core the server and its clients will share) —
  useful, not required, to read first.
