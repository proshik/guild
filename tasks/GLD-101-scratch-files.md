---
id: GLD-101
title: Scratch files and a shared Quick Note in the ordinary editor
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - crates/desktop/src/**
  - CHANGELOG.md
  - docs/decisions.md
  - tasks/GLD-101-scratch-files.md
harness: any
reviews: {spec: 1, code: 2}
needs_person: true
created: "2026-12-26"
---

## Goal

Keep a query, a payload or a thought across checkouts without adding a file to
any of them. Use IDEA as the behaviour reference and Guild's own editor, Diff,
Explorer and pickers as the interface.

**Approved for implementation:** the user accepted the v1 contract and the
Penpot boards **Proposals / GLD-101 — Scratch Files** (before, Explorer,
creation, actions, launcher and search). The private store and editor source
are the agreed direction. The engineering choices below are the implementer's,
not additional user requirements. The integration owner completed the single
specification review and owns branch review and post-merge Penpot promotion.

## Acceptance

- [x] When no folder is open in the current workspace, scratch actions are
  disabled and cannot create a tab. Opening any folder, including a non-Git
  project, gives access to Global and Quick Note.
- [x] When I invoke New Scratch File by shortcut, from the tab strip's `+` menu
  or through Search Everywhere, I get the same searchable language picker,
  with recent choices. Cancel creates nothing. New Plain Scratch opens a blank
  text editor immediately, without asking for a name, folder or language.
- [x] When I choose a language, Plain Text and every current `Language::ALL`
  entry are available. Creating three JSON scratches in an empty folder gives
  `scratch.json`, `scratch_1.json`, `scratch_2.json` without replacing a file.
- [x] When I edit, find, replace, indent, undo or redo, the usual editor works.
  Changing language changes highlighting and indentation without losing text,
  including unsaved changes. Reopening remembers the language.
- [x] When I switch project or workspace, a new scratch is available by default.
  When I bind it to a repository, all that repository's worktrees see it and
  other repositories do not, including in recents, search, comparisons and
  restored tabs. Removing a checkout does not delete the scratch.
- [x] When I expand Scratches in Explorer, I can open Quick Note, organise
  scratches in folders, pin and unpin, rename, duplicate and delete. Folding
  the section hides its rows. A duplicate starts with the current text but
  edits independently. A name collision or cancelled deletion loses nothing.
- [x] When I use the Quick Note shortcut repeatedly, including after switching
  workspaces or relaunching, it opens the same permanent global Plain Text
  note. Clearing it and closing the tab does not remove it.
- [x] When I type in one worktree and open the same scratch in another, I see
  the latest buffer. Editing there and closing the first tab cannot write an
  older copy over it. Autosave preserves the latest committed edits.
- [x] When I restart, open scratches return as separate tabs in their original
  workspace and project, in scratch order and in the same area where possible.
  If a scratch was active in an area that still exists, it is active there again.
  Even a scratch from a split gets its own tab: Guild neither recreates its
  inner split nor replaces an existing pane.
- [x] When I close the last view of a newly created untouched empty scratch,
  it disappears. A scratch cleared after use, a renamed, pinned, duplicated or
  restored scratch, whitespace, and an unreadable or unsaved buffer are never
  mistaken for a disposable blank.
- [x] When persistence fails or another version conflicts, Guild reports it,
  preserves my edits and does not silently overwrite, discard or claim to have
  saved them on close, workspace removal or quit.
- [x] When I invoke Show Scratch Files with no query I see recent scratches.
  Searching finds visible names and contents, including unsaved edits. Taking
  a content hit opens the right document at the match; stale results cannot
  open another document with the same name.
- [x] When I create from an editor, terminal or Diff selection, the new scratch
  contains the selected source text, not surrounding lines, decorations or an
  earlier clipboard value. Creating from clipboard recognises text locally;
  ambiguous text stays usable as Plain Text. Neither action edits the source.
- [x] When I save or export, uniform LF or CRLF input keeps its line ending.
  Mixed LF and CRLF follow the ordinary editor's policy: output uses CRLF,
  not a byte-for-byte reproduction of the original mixture.
- [x] When I choose Save to Project, the chosen project receives an independent
  copy of the current text. Cancel, an existing destination or a failed write
  cannot replace a file or change which document the scratch editor saves.
- [x] When I compare two visible scratches, Diff shows their current texts in
  the chosen order, including unsaved edits, without a Git base or Git actions.
- [x] When I explicitly choose JSON Format or Minify, only insignificant
  whitespace changes. Large numbers, duplicate keys, order and string escapes
  survive. JSON Validate reports success or a located error without editing.
  Invalid input, including comments in strict JSON, is never silently repaired.
- [x] When I explicitly choose SQL Format, supported queries gain clause breaks
  without changing literals, identifiers, operators, parameters or comments.
  Unsupported or ambiguous input is left intact with an explanation. One Undo
  reverses a successful format or minify; creation and save never format.
- [x] When using either English or Russian, the same commands, fields, errors
  and confirmations work by keyboard and pointer. Cancel returns focus to the
  caller; accepting an open focuses the editor. No picker input reaches the
  terminal or editor behind it.
- [x] When the store is outside Git, using scratches without exporting leaves
  `git status` unchanged and adds no private data to the project, project search,
  language servers or agent context. A different Guild state directory has a
  separate collection and Quick Note.
- [x] When I later create a Git repository around the store, the project still
  opens. Guild warns me, suspends scratch storage access and writes, leaves
  existing data untouched and keeps unsaved edits in memory. It does not change
  Git settings or ignore rules to hide files from `git status`.

## Design

Implementation choices are reversible. Source references are relative to
`crates/desktop/src/` unless stated otherwise.

### Identity, visibility and storage

- Use an opaque `ScratchId` independent of the display name, folder, language,
  seat and path. A private versioned catalog maps IDs to these attributes, pin,
  last use and scope; a reserved ID identifies Quick Note. Keep folders logical,
  with stable parent IDs, unique sibling names per scope and no cycles. Refuse
  empty, dot, separator and control names. Move within a scope; binding or
  unbinding moves the document to the target scope's root after checking names.
  Reject non-empty folder deletion rather than implicitly deleting children.
- Default to Global. Offer binding only for a resolved Git repository. Reuse
  `RepositoryIdentity.key` (canonical common Git directory, `repository_settings.rs:10`)
  via `root/repository_settings.rs:61`, not a branch, remote, checkout path or
  project group. Preserve non-UTF-8 identity bytes. Different clones are distinct;
  a moved common directory is not guessed from its name. Guard against a new
  repository reusing the path by checking directory identity as well. If unknown
  or failed, withhold bound items, never widen them to Global. Resolve again
  before a scoped mutation. Filter before ranking, reading content or restoring.
- Rebinding shows the destination, especially when making text global. Settle
  pending edits first. On success invalidate old results, comparisons, menus and
  disallowed views, including hidden seats; on failure keep the old scope. Check
  ID, scope and seat again when an asynchronous answer lands or an action runs.
- Use `integrations.state_dir()` (`root/isolation.rs:15`) plus a private
  `scratches/` directory, never a checkout's `.guild`, Git common directory or
  a system temporary directory. Reject the relative fallback in `paths.rs:32`,
  paths inside repositories and unsafe aliases; fail closed on uncertain storage.
  Check the resolved location before creation, pin directories, refuse symlinks,
  special files and unexpected hard links, and limit access to the owner
  (directories 0700, files 0600). Use generated IDs only as disk components.
- Recheck the store's location on project open and before storage operations,
  including queued saves and automatic removal. If an enclosing directory has
  become a Git repository, block scratch I/O, not project opening. Warn, cancel
  queued operations, retain dirty buffers under the close/quit guards and do not
  move, delete or rewrite stored data. Keep the store out of Guild's own project
  walks. External Git can now report those files; do not modify ignore rules,
  the index or Git configuration.
- Prefer one UTF-8 file per ID plus metadata over a monolithic text database:
  renaming never moves text, and typing need not rewrite every note. One Desktop
  owner serialises operations off GPUI; refuse a second writer for the same store
  with an OS lock, explicitly released on shutdown (`docs/traps.md:1435`). Create
  and sync the file exclusively before publishing its catalog entry. Commit removal
  from the catalog before unlinking the verified owned file. Interrupted orphans
  are not discoverable by directory scan; report cleanup failures. Never infer
  visibility from filenames, an old backup or an unreadable catalog.
- For content, verify the expected file identity and last saved bytes before
  replacing; write a private sibling, sync, rename and sync its directory. Treat
  the catalog as part of the document store: use that same owner's ordered,
  confirmed writes and direct replacement. Keep decision 17's ordering and flush
  guarantees, but not the settings writer's umask-dependent mode and two-rename
  backup gap (`crates/session/src/store.rs:539,554`, `docs/traps.md:1181`).
  Publish the initial directory with an empty catalog as a unit. A missing or
  invalid catalog thereafter blocks mutation. On uncertain publication stop and
  reconcile before another write. No claim of atomic exclusion against unrelated
  programs that ignore locks and race the final rename.
- Exclude both scratch bodies and private backing paths from IDE listings and
  path requests, project recents, search overlays, diagnostics, task discovery
  and logs. Never persist query snippets or clipboard contents as metadata.
  Guard generic path entry points as well as the Explorer: a direct open of a
  backing file must not bypass scope or create a second editable copy.

### One document, many seats

- Add `Body::Scratch` with an ID and an ordinary `FileTab` editor backed by a
  distinct source (`lib.rs:1120`, `file_tab.rs:305,592`). Keep path operations
  on the project-file side of the source boundary. Do not model a scratch as
  `Origin::Outside` (not restored), a pretend project path (would join the
  checkout), a session or a second editor. Share editor setup, local Find and
  editing, not `FileTab::save`'s path write, project autosave setting or reload.
  Audit all file-body dispatch, including focus, theme, dirty marks and close.
- A Root registry keyed only by ID shares one live buffer and write sequence
  across worktrees and workspaces. Focus the existing pane in the current seat
  on repeat open. Other seats may hold that same editor; never mount it twice
  in one visible arrangement. Adopt through `root/areas.rs:25,38`. Closing one
  holder cannot discard another's changes.
- Gate scratch actions on `active_seat()` (`root/workspaces.rs:157`), not Git
  detection. Without an open folder there is no seat for a tab, so disable the
  actions, including shortcuts. Any project supports Global and Quick Note;
  only repository scope needs Git. Quick Note is created once on first use;
  no rename, rebind, delete or language change. Its duplicate is an ordinary scratch.
- Debounce committed edits, flush on blur, explicit Save/Save All and before
  last-holder close or quit. Track edit generation, last confirmed snapshot and
  one in-flight save per ID; queue the latest edits behind it. An older completion
  advances the disk baseline only for its own write, never marks newer text clean.
  Coordinate with `root/files.rs:214,336,604` and `root/quit.rs:26`: suspend the
  close, await the actual result, recheck holders and generation, then resume
  once. Include pane, area, project and workspace closure. No spin or blocking
  disk calls in the window. Drain writes before releasing the owner.
- On failure retain dirty text and allow explicit retry. On external change or
  disappearance stop autosave; offer Duplicate to preserve local edits separately
  or confirmed discard/reload, never blind retry. Do not treat a pending read as
  empty. For automatic removal require a creation token from this run, last
  explicit close, still untouched, zero bytes in memory and on disk, original
  identity, no other holder, pending work or error. Revoke on first edit (even
  if undone), Save, metadata change or restoration. Never sweep blanks on startup
  or quit. Explicit delete confirms the target and affected holders; fence edits,
  revalidate before removal and invalidate pending saves so nothing resurrects it.
- Keep the existing ordinary tab projection (`root/tabs.rs:86,734,780`):
  `shows_of` returns `None` for scratches, so `Panes::map` drops those leaves
  and omits tabs with nothing left (`crates/session/src/panes.rs:222`). No new
  checkout `Shows` tag, placeholder or change to compact panes or job targets.
  Two independently saved layouts could disagree about which pane is empty.
- Save only the ordered open `ScratchId`s per `Seat` (workspace and project)
  and area, marking which scratch, if any, was in front. Keep this private;
  no `PaneId`, split tree or position among ordinary tabs. After ordinary restore
  (`root/tabs.rs:1181`), reopen each permitted ID once as a separate tab in its
  seat, in the saved area or that seat's focused area if missing. Restore the
  marked scratch front where possible; otherwise preserve the ordinary front.
  Never fill or replace a pane or replay a session. Preserve unvisited seats,
  migrate the list with committed seat moves and forget only placement on seat
  removal. Skip stale IDs and defer unresolved scopes without stealing focus.

### Commands, languages and discovery

- Route named actions through `actions/`, `root/everywhere.rs:188` and the same
  handlers as the menu. Use `cmd-alt-shift-n` for New Scratch File and
  `ctrl-cmd-n` for Quick Note, subject to keymap and native checks. Leave
  `cmd-shift-n` and `cmd-alt-n` alone (`actions/mod.rs:512,684`).
- **Approved menu layout.** In the tab strip's clicked `+`
  menu, add a separate unnumbered group after the numbered entries: New Scratch
  File…, New Plain Scratch, Scratch from Clipboard, Quick Note. Keep the default
  launch, harness order and momentary digit shortcuts unchanged
  (`view/menu/strip.rs:33`, `root/tab_launcher.rs:29`).
- The scratch file menu offers explicit JSON Format, JSON Minify,
  JSON Validate or SQL Format as applicable, Change Language, Save to Project,
  Compare With, bind to repository or return to Global, pin/unpin, move to folder,
  rename, duplicate and delete. Offer New Scratch from Selection on the source
  menu. Compare With uses the Show Scratch Files picker for the right side,
  excluding the left ID. Cover empty, loading, collision, confirmation, conflict
  and error states. Use `i18n/` for EN/RU, not translated IDs.
- Use the one picker slot (`root/picker.rs:67,223`) and real `TextField`s for
  single-line input. Match language names and suffixes; promote recent successful
  choices once, never on cancel. Arrows navigate, Enter accepts a valid row,
  Escape cancels, Tab traverses controls; respect IME composition and stop both
  raw keys and bound actions under a modal. Return focus before removing a field.
- Plain Text (`.txt`) plus `highlight.rs:175` is the whole list: 37 language
  rows today, including JSON and SQL. Persist `name`, not `grammar` (JSONC and
  JSON share one). Use the first suffix for generated names, `.txt` if absent;
  allocate the first free numbered name under the writer. Update generated names
  on language change, keep custom names. Apply the live highlighter and tab size
  as in `file_tab.rs:968` without path retargeting, reload or resetting undo.
  Use the editor's plain fallback for missing languages and highlighting limit.
- **Approved Explorer layout.** The collapsible Scratches header has an inline
  `+` for New Scratch File. Below it show Quick Note, Global, then a group named
  after the current repository only when it has bound scratches. Put pinned
  items first in each group. Use Guild's row, menu and picker tokens and a
  distinct row source (`view/tree.rs:82,97`), not project path selections,
  drag, transfer or Git operations.
- Show Scratch Files lists visible recents when the field is empty. With a
  query it ranks names via `fuzzy.rs:95` and searches literal content
  via `document_search.rs:23` on cancellable, bounded snapshots. Prefer live
  buffers, even empty, over saved bytes. Invalidate by query, scope and revision;
  report partial reads and limits, not a false empty list. Keep recents private.
- Capture the focused selection before changing focus: active editor range,
  terminal `selected_text` (`terminal/view/source.rs:279`, both backends), or
  Diff's original side and range (`diff_tab/interaction.rs:398`), never rendered
  rows or simulated Copy. Read clipboard once only on request. Inherit a known
  source language; otherwise suggest strict JSON objects/arrays, a recognised
  shebang or unambiguous parsed SQL, else Plain Text. Allow correction. Refuse
  empty, non-text or oversized imports with a reason, never truncate. Respect
  `file_tab.rs:33,36` size limits; if an edit exceeds the reopen limit retain
  the buffer and report the save refusal.
- Follow the ordinary editor's `Text::of` and `LineEnding::apply`
  (`highlight.rs:973,944`). For raw input remember CRLF if any CRLF occurs,
  otherwise LF, and normalise CRLF to LF in memory. For an already normalised
  editor selection carry its source ending. Save and export using the remembered
  ending throughout, including for mixed input. Keep the actual last saved bytes
  for conflict checks, not a reconstruction from normalised text.

### Export, comparison and explicit transformations

- Save to Project captures a text snapshot and a chosen root, folder and leaf.
  Recheck the destination identity on submission; reject traversal, symlink
  escapes, Git and private state paths. Stage beside the destination and publish
  with the existing descriptor-relative exclusive rename pattern
  (`file_operations.rs:565,592`), not `exists` followed by overwriting save.
  On collision ask for another name or cancel. Release owned staging on failure.
  Refresh the project only after success. Never stage in Git or retarget the editor.
- Compare two distinct IDs as labelled, immutable left/right snapshots. Give
  `DiffTab` a local pair source and a non-session comparison body, not a fake
  Git path, `Base::Proposal` or an IDE request. Reuse bounded background compute,
  navigation and source-backed copy (`diff_tab/compute.rs:47,151`); disable
  refetch, blame, hunks and proposal actions. Drop comparison snapshots on close;
  restore editable scratch tabs, not stale comparisons.
- For JSON, validate exactly one complete value with the existing `serde_json`
  raw-value support (`Cargo.toml:14`). Reflow only JSON whitespace outside
  strings, copying every token verbatim; never round-trip through `Value`, a map
  or floating point. Validate the output and compare raw tokens before applying.
  Example: `{"x":9007199254740993,"x":-0.00e+2,"s":"a  b"}` must round-trip
  through Format and Minify exactly. Keep JSONC distinct from strict JSON.
- For SQL, prefer a small layout pass over the **already linked** MIT-licensed
  `tree-sitter-sequel` 0.3.11 (`grammars.rs:310,442`, `Cargo.lock:7867`). It
  supplies clause boundaries, not a formatter or proof of dialect semantics.
  Start with ordinary SELECTs: for `select a, b from t where a = 'from x'`,
  break before `from` and `where`, not inside the literal. Only replace existing
  whitespace at recognised clause boundaries; preserve comments and line-comment
  terminators, quoted spans, hints and parameter spelling. Skip unsafe boundaries.
  Reject error recovery, missing nodes, uncertain quoting and unsupported dialect
  constructs. Reparse and require the same structure and ordered leaf kinds and
  bytes including comments. Refuse on mismatch. Regex splitting cannot tell a
  keyword from string content. A dedicated formatter such as `sqlformat` could
  cover more layouts but adds a tokenizer, dependency and dialect/round-trip
  checks; its compatibility, license and cost remain unverified. No new dependency
  or external process proposed for v1.
- Run transformations on a bounded captured document, not on each keystroke.
  Check ID, language, scope and generation before applying one undoable editor
  replacement (`local_search.rs:455`); stale work or errors leave text, selection
  and undo alone. Show a location for parse errors; distinguish unsupported input
  from invalid JSON. Refresh Find and dirty state explicitly where needed.

## Plan

Execute in order. For each code step run the named behaviour tests red first,
then green with `cargo test -p guild-desktop --lib scratch` in the isolated
environment below. Check affected neighbours, inspect the diff and commit each
step. Record departures here. No new dependencies or changes to checkout wire
formats. Private tests exercise real files and Root; no test-only public API.

### Review focus

1. A repository enclosing a previously safe store must stop queued writes (1).
2. Two seats and Undo while a save is pending must not lose text (2–3).
3. A mixed split and an unvisited seat must survive independent restores (3).
4. Rebinding during a search must revoke stale rows in every seat (4).
5. A destination replaced by a symlink, or a format result overtaken by typing,
   must not write to the wrong target (5–6).

### Task 1: Storage and scope

- [x] In `scratch.rs` and `scratch/store.rs` test then implement `Catalog`,
  `ScratchId`, repository identity and `Store::open`, `create`, `read`, `save`,
  `delete`. Require expected `Snapshot` on replacement/removal. Exercise actual
  linked worktrees, clone isolation, numbering, locks, modes and stale snapshots.

### Task 2: Editing and creation

- [x] Route `Named` actions, `view/menu/strip.rs` and `Holds::Scratch` through
  `root/scratches.rs`. Open `Body::Scratch` with `FileTab` from a `Snapshot`;
  share by ID. Connect ordered storage jobs, debounce, Save All, editor focus,
  EN/RU and `view/scratches.rs`. Verify no-seat refusal, Plain Text, language
  picker, Quick Note, cancellation, two seats, local Find and service isolation.

The untouched-blank guard and background identity capture land with creation:
otherwise the first usable editor would leave disposable files behind and the
scope key would require filesystem access on the UI thread. The store uses
`flock` through the existing libc dependency for the workspace Rust version.

### Task 3: Lifecycle

- [x] Await confirmed scratch saves in `root/files.rs` close walks and quit.
  Keep ordered seat/area lists apart from `root/tabs.rs` ordinary projection;
  restore after `root/workspaces.rs` switches. Exercise mixed panes, last close,
  untouched vs cleared, failed writes, Undo and a fresh Root after restart.

### Task 4: Explorer and discovery

- [x] Project visible catalog rows into `view/tree.rs`, `root/tree.rs` and
  `view/menu/`. Route ID-based folder, binding and file operations to the owner.
  Search live snapshots and closed files via the scratch picker. Exercise fold,
  navigation, naming, duplicate, delete, stale hits and hidden holders.

### Task 5: Capture, copy and Diff

- [x] Extract focused selections from editor, `terminal/view` and
  `diff_tab/interaction.rs`; recognise clipboard text locally. Add exclusive
  export in `file_operations.rs` and immutable pairs in `diff_tab.rs`. Verify
  CRLF, source ranges, collision and symlink races, dirty pairs and no Git deeds.

### Task 6: Formatting

- [x] In `scratch/format.rs` test then implement explicit JSON and SQL actions
  over captured text, guarded by editor revision before one replacement. Check
  duplicate keys, exponents, comments, ambiguous SQL, staleness and Undo.

### Task 7: Window and release evidence

- [x] Exercise the isolated background native Root and compare against the six
  approved exports. Check the scenarios below; record actual coverage. Add the
  Unreleased line to `CHANGELOG.md`. Penpot remains with the integration owner.

Implementation notes from the window and regression tests:

- Restore after the ordinary arrangement is known. The first implementation
  treated a visited seat as fully restored. A failed read or missing Git
  metadata made that assumption lose tabs. Instead, replace placements only
  for IDs mounted in that seat. Retry unresolved entries on reactivation,
  without moving an existing front. Save changed placements and drain at
  shutdown. Binding checks unvisited placements against the common directory;
  project IDs alone would discard a linked worktree's tabs.
- Each activation invalidates the previous scope, even a return to the same
  path. Keep inaccessible editors owned for close and quit, but do not mount
  them, their comparisons or their labels. Closing an inaccessible editor
  outright could lose an unconfirmed edit. A mixed tab can still show its
  other panes. Repository settings are not a second source of scratch scope.
- Filter the store in Git workers and directory discovery. Refuse an explicit
  folder pathspec containing the store as a whole; grouped selection expands
  to eligible leaves. This retains literal pathspecs and index safeguards.
- Pin the export root before accepting input. Reopening the path only at
  submission could silently choose a different checkout. A successful rename
  also changes the save guard independently of directory sync: retain the new
  inode and bytes for comparison, but acknowledge a clean editor only after
  sync succeeds.
- Tab and Shift+Tab switch Explorer sections. Arrow keys stop at the last
  project file as before; taking Down there broke Explorer speed search. In
  Scratches use the arrows, Enter and F10. Selection capture is on the editor
  tab's menu rather than replacing the component's own editing menu. The
  command follows focus, including a terminal in a dock.
- A list field synchronises the last edit before a host key: in a single input
  dispatch Enter could accept the previous results. While a search is pending
  there is no selectable row. A local Diff omits the workspace-source button,
  Git attribution and revision paths; a display name is not a workspace path.
- The background window was occluded. After checking Accessibility and Screen
  Recording, the trial used PID-guarded GPUI events and native scene capture
  in a temporary instrumented `tree-occurrences-preview`, not foreground
  activation. The preview source was restored before the checks.

### Task 8: Decisions

- [x] Recorded the lasting source, privacy and shared-buffer rules in decision
  62. Checked the task schema, links and diff and ran `just check`.

## Checks

- Contract phase only: check ID uniqueness, YAML against `task.schema.json`,
  component and paths, source references and the staged diff. No build, tests,
  window, Penpot work or review by the document author in this phase.
- Run targeted `cargo test -p guild-desktop scratch` and affected
  editor, picker, Explorer, Diff, restore and close suites, then `just check`.
  Use a disposable `GUILD_STATE_DIR` and `GUILD_NO_GLOBAL_HOOKS=1` throughout;
  isolate Root fixtures as in `docs/traps.md:1141`. Register public cases in
  `crates/desktop/tests/all/main.rs` under `scratch_files`, not the existing
  `scratch` fixture helper. Keep private state-machine checks beside their owner.
- Use real temporary directories and Git worktrees. With storage outside Git,
  verify unchanged `git status`, private permissions and no scratch data in
  checkout state, IDE listings, LSP or Git actions. Then initialise Git around
  an existing fixture store with a dirty buffer. Check that opening the project
  succeeds, a warning appears, reads and writes stop, stored bytes and unsaved
  edits survive, and Git settings and ignore files remain untouched. External
  `git status` need not be clean in this case.
- Restart with ordinary and scratch-only tabs, a mixed split, an empty pane,
  a missing area and an unvisited workspace. Verify separate scratch tabs, seat,
  area fallback, order and front, no split reconstruction or pane replacement,
  unchanged compact ordinary tabs and retained job targets. Check that the
  private reopen list contains no pane IDs and that only the last explicit
  close of a new untouched blank removes it, never closing after edit and Undo.
- Check LF, CRLF and mixed input through import, save, reopen and export. Compare
  bytes against the editor policy and rule out false conflicts after normalisation.
  Exercise read-only storage, missing files, symlink swaps, publication races,
  failed sync, corrupt catalog, stale generation, empty vs pending and removal of
  a hidden holder.
- In an isolated native window, try the first complete create/edit/reopen path
  early and all acceptance paths at the end. Check both palettes and languages,
  narrow and wide layouts, pointer press/move/release, keyboard overrides, IME,
  no results, errors, focus after cancellation and the next key over a terminal.
  Verify disabled commands without a folder, Global and Quick Note in a non-Git
  project, the Explorer `+` button, the tab strip's `+` menu and numbering,
  the scratch file menu, pin order and the repository group appearing on first
  binding and hiding on last unbinding.
  Include Cyrillic, unified Diff context, duplicate JSON keys, huge exponents,
  escaped quotes, SQL comments, dollar quotes and an edit during formatting.
  Compare actual output to the approved boards. Record failures and unverified
  cases separately; do not use the person's window, data or live providers.

### Evidence before code review (396e83b)

The acceptance boxes describe the implemented behaviours. The checks below
separate the evidence for them from what was not exercised end to end.

- `cargo test -p guild-desktop --lib scratch`: 16 passed. The tests live in
  `scratch/tests.rs` and `root/scratches/tests.rs`: the store, seat projection,
  focus and prompts are private. No public test hooks. A combined selection
  with speed search, close, picker, fields and Diff passed 40 tests. The
  earlier Explorer failure was a regression: Down cleared the file selection;
  both the original speed-search suite and the new section test now pass.
- Real files and Git: three generated names, exclusive writer, private modes,
  stale bytes, symlink substitution, Cyrillic export, no overwrite, linked
  worktree vs clone, unchanged `git status --porcelain` after ordinary Guild
  state initialisation and no scratch ID or name in checkout state. Initialising
  Git around the store stopped reads, saves and deletion. The isolated Root
  still opened the folder, refused quit and retained the edited text.
- GPUI: no-seat refusal, language count, focus and last-edit dispatch, local
  Find, shared buffer, Undo during a write, exact pane close, restoration from
  disk with missing area and unvisited seat, mixed pane projection, folders,
  rename, pin, duplicate, language change, multiple live hits and selection,
  binding, unbinding and cancelled/confirmed deletion. Captured editor, Diff
  and real local PTY selections, not the old clipboard or an unfocused editor.
  Compared mixed-ending export bytes, checked JSON and SQL token preservation,
  single Undo and rejection of a formatter answer after a newer edit.
- Background macOS trial: production Root under diagnostic isolation with a
  disposable Git fixture. Compared the six supplied boards with EN dark and
  RU light scenes at 1160 × 900, and checked the language card at 800 × 500.
  Exercised pointer and keyboard paths, both plus menus, empty results, Escape,
  Quick Note across processes, filtering, fold, context menu, Minify and Undo,
  Compare With, and Search Everywhere → New Scratch File → SQL → type, save,
  close and reopen from recents. This was a visual comparison, not a pixel diff.
- Final `just check` passed in one run: fmt, Clippy, dependency boundaries,
  workspace tests and doctests. Top-level results: 3,742 passed, 375 ignored,
  zero failed, no extra skips. `GUILD_STATE_DIR` and `ZDOTDIR` were disposable,
  `GUILD_NO_GLOBAL_HOOKS=1`, `GUILD_USER_STATUSLINE` and user sockets unset.
  With inherited zsh startup the login-shell boundary test failed on both
  `d3f3a38` and the task branch; both passed with an empty `ZDOTDIR`.
- Other intermittent failures in earlier runs, all passing in the final run:
  `isolated_real_harness_failure_and_retry`, `isolated_final_save_failure_live`,
  `isolated_final_save_failure_startup`, `isolated_literal_startup_handoff`,
  `isolated_public_cli_recovery_for_all_three_harnesses`,
  `isolated_managed_server_tabs_reattach_all_four_harnesses` (also reproduced
  on the base), `isolated_launch_writes_the_door_before_the_agent_starts`,
  `one_budget_is_shared_by_every_batch_of_a_refresh` and
  `an_arriving_server_cannot_enter_during_swap_or_failed_launch_rollback`.
  These tests and their timeouts were not changed.
- Not verified: system delivery of physical shortcuts or IME composition,
  native confirmation sheets outside the GPUI test backend, a full mixed-split
  application relaunch, injected fsync failures or a concurrent last-instant
  rename by another process. No live provider or language server was used to
  inspect private text. The preview creates a fresh desk on every launch.

### Corrections after code review (83b6d1f)

All seven failures were reproduced before correction. Ten regression tests
under `root/scratches/tests/` passed with the existing sixteen scratch tests.

- `boundaries.rs`: real Git initially staged the private files and exposed a
  Changes row. A collapsed untracked ancestor now yields only the ordinary
  `other/scratches/public` leaf for grouped staging. Direct writes covering
  the store fail without changing the index or external status. A private
  entry staged externally blocks commit preparation. A stale Changes click
  cannot open a project file or Diff.
- `ownership.rs`: a submitted form used to follow focus, and search snippets
  stayed on screen. Switching projects or workspaces now removes the picker.
  Swapping a parent for a symlink to another repository after the form opens
  writes neither copy; restoring it and reopening the form works under `/tmp`.
  A test-only I/O error at directory sync after a real rename reproduces Undo
  accepting the previous clean value. Close now writes the undone text and
  reopen reads it back; an intervening external edit instead blocks close.
- `reactivation.rs`: replacing `.git` previously left the old Diff visible.
  Switching away and back, rapid switches and selecting the same project again
  now require current identity. Global remains visible; the original editor
  retains its conflicted edit when the matching checkout returns. Broken Git
  metadata and a missing content file no longer lose placements when Quick
  Note opens. Restoring access and revisiting keeps Quick Note in front; a
  later visit does not resurrect a closed or deleted document.
- Both Diff pointer tests in `boundaries.rs` initially found no menu. Right
  press and release now open it immediately, consume the target and let a
  left click capture the selected source. The isolated macOS window also
  produced Rust and Markdown scratches from a working-tree Diff and a scratch
  pair respectively. Switching projects removed the search and export forms.
  Export inside state was refused; outside state the copy matched byte for
  byte and Git reported it as untracked.
- Fresh `just check` in the same isolated environment passed in one run:
  3,752 passed, 375 ignored, zero failed. No added skips. Native input was
  dispatched through GPUI in an inactive, PID-checked window. Physical input,
  IME, native confirmation sheets, full mixed-split relaunch, actual storage
  hardware failure and an external rename racing the final syscall remain
  unverified. No new lasting decision beyond decision 62.

## Limits / non-goals

No projectless mode or restoration of scratch splits. No automatic context
sharing, agent or CLI integration, code or SQL execution, version history,
converters, specialised viewers or other transforms. No network
formatter, project indexing of scratches, repository LSP, Run, Markdown remote
loads or automatic language-dependent actions. Save to Project is the explicit
boundary: the resulting copy is an ordinary project file. Scope is local visibility,
not encryption or a sandbox against other processes running as the same user.

## Context

- Baseline `d3f3a38` for the source line references above. The integration owner
  supplied the IDEA behaviour comparison and the approved proposal exports.
  The v1 behaviour and visual direction were approved, not individual Rust APIs.
- [Task format](README.md), [Penpot process](../docs/penpot.md),
  [design system](../docs/design-system.md), [isolated desktop](../docs/desktop-dev.md).
- [Decisions](../docs/decisions.md) 15, 17, 22, 23, 30, 43, 54, 61 and 62;
  [traps](../docs/traps.md) on unread seats, modal dispatch, Diff source ranges,
  pending reads, editor history and state isolation.
- [Ordinary editor](../crates/desktop/src/file_tab.rs),
  [language table](../crates/desktop/src/highlight.rs),
  [seat restoration](../crates/desktop/src/root/tabs.rs),
  [IDE exposure boundary](../crates/desktop/src/root/ide.rs) at line 215.
