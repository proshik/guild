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
  - crates/desktop/tests/all/**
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

**Agreed:** the v1 scope below and files outside repositories as a distinct
source in the ordinary editor. **Design and mockups: pending approval.** The
integration owner draws and presents **Proposals / GLD-101 — Scratch Files**
in Penpot and arranges the single independent specification review. The board
name is a target, not evidence of approval. No product code or tests until the
user approves both the design and the boards. Design details and the single
plan below are reversible proposals, not further decisions by the user.

## Acceptance

- [ ] When I invoke New Scratch File by shortcut, from the tab strip's `+` menu
  or through Search Everywhere, I get the same searchable language picker,
  with recent choices. Cancel creates nothing. New Plain Scratch opens a blank
  text editor immediately, without asking for a name, folder or language.
- [ ] When I choose a language, Plain Text and every current `Language::ALL`
  entry are available. Creating three JSON scratches in an empty folder gives
  `scratch.json`, `scratch_1.json`, `scratch_2.json` without replacing a file.
- [ ] When I edit, find, replace, indent, undo or redo, the usual editor works.
  Changing language changes highlighting and indentation without losing text,
  including unsaved changes. Reopening remembers the language.
- [ ] When I switch project or workspace, a new scratch is available by default.
  When I bind it to a repository, all that repository's worktrees see it and
  other repositories do not, including in recents, search, comparisons and
  restored tabs. Removing a checkout does not delete the scratch.
- [ ] When I expand Scratches in Explorer, I can open Quick Note, organise
  scratches in folders, pin and unpin, rename, duplicate and delete. Folding
  the section hides its rows. A duplicate starts with the current text but
  edits independently. A name collision or cancelled deletion loses nothing.
- [ ] When I use the Quick Note shortcut repeatedly, including after switching
  workspaces or relaunching, it opens the same permanent global Plain Text
  note. Clearing it and closing the tab does not remove it.
- [ ] When I type in one worktree and open the same scratch in another, I see
  the latest buffer. Editing there and closing the first tab cannot write an
  older copy over it. Autosave and restart restore the text and open scratch
  tabs in their owning workspaces without replacing ordinary tabs.
- [ ] When I close the last view of a newly created untouched empty scratch,
  it disappears. A scratch cleared after use, a renamed, pinned, duplicated or
  restored scratch, whitespace, and an unreadable or unsaved buffer are never
  mistaken for a disposable blank.
- [ ] When persistence fails or another version conflicts, Guild reports it,
  preserves my edits and does not silently overwrite, discard or claim to have
  saved them on close, workspace removal or quit.
- [ ] When I invoke Show Scratch Files with no query I see recent scratches.
  Searching finds visible names and contents, including unsaved edits. Taking
  a content hit opens the right document at the match; stale results cannot
  open another document with the same name.
- [ ] When I create from an editor, terminal or Diff selection, the new scratch
  contains the selected source text, not surrounding lines, decorations or an
  earlier clipboard value. Creating from clipboard recognises text locally;
  ambiguous text stays usable as Plain Text. Neither action edits the source.
- [ ] When I choose Save to Project, the chosen project receives an independent
  copy of the current text. Cancel, an existing destination or a failed write
  cannot replace a file or change which document the scratch editor saves.
- [ ] When I compare two visible scratches, Diff shows their current texts in
  the chosen order, including unsaved edits, without a Git base or Git actions.
- [ ] When I explicitly choose JSON Format or Minify, only insignificant
  whitespace changes. Large numbers, duplicate keys, order and string escapes
  survive. JSON Validate reports success or a located error without editing.
  Invalid input, including comments in strict JSON, is never silently repaired.
- [ ] When I explicitly choose SQL Format, supported queries gain clause breaks
  without changing literals, identifiers, operators, parameters or comments.
  Unsupported or ambiguous input is left intact with an explanation. One Undo
  reverses a successful format or minify; creation and save never format.
- [ ] When using either English or Russian, the same commands, fields, errors
  and confirmations work by keyboard and pointer. Cancel returns focus to the
  caller; accepting an open focuses the editor. No picker input reaches the
  terminal or editor behind it.
- [ ] When I use scratches without exporting, no scratch file or private data is
  added to a repository, Git, project search, language servers or agent context.
  A different Guild state directory has a separate collection and Quick Note.

## Design

All choices in this section are proposed. Source references are relative to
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
  Keep the store out of project walks even if a newly opened folder encloses it.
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
  in one visible arrangement. Adopt through `root/areas.rs:25,38`. Require a
  current seat for tab actions, not a Git project. Without one, disable them
  rather than inventing a project. Closing one holder cannot discard another's
  changes. Quick Note is created once on first use; no rename, rebind, delete
  or language change. Its duplicate is an ordinary scratch.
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
- Save placement privately by `Seat` (workspace and project), area, order, front
  and pane ID. Do not add a new `Shows` tag to checkout state or let a checkout
  supply a scratch ID (`root/tabs.rs:86,755,1181`, `crates/session/src/project_state.rs:96,168`).
  For mixed tabs preserve empty slots in the ordinary projection: `Panes::map`
  drops leaves, so use `emptied` and `fill` (`crates/session/src/panes.rs:222,254`).
  Reattach only to matching empty pane IDs. Keep scratch-only layouts privately;
  if placement no longer matches, reopen permitted documents as separate tabs in
  the same seat, never overwrite another pane or replay a session. Preserve lazy,
  unread seats, migrate placement with committed seat moves, forget placement
  rather than content on removal. Ignore stale IDs; defer unresolved scopes.
  Leave ordinary compact single panes and retained job targets unchanged.

### Commands, languages and discovery

- Route named actions through `actions/`, `root/everywhere.rs:188` and the same
  handlers as the menu. Propose `cmd-alt-shift-n` for New Scratch File and
  `ctrl-cmd-n` for Quick Note, subject to keymap and native checks. Leave
  `cmd-shift-n` and `cmd-alt-n` alone (`actions/mod.rs:512,684`). Add creation
  rows to the clicked `+` menu without changing the default launch, harness order
  or momentary digit shortcuts (`view/menu/strip.rs:33`, `root/tab_launcher.rs:29`).
- Propose Change Language from the editor language indicator, formatting and
  Save to Project from scratch actions, and New Scratch from Selection from the
  source menu. Offer New Scratch from Clipboard and Show Scratch Files as named
  actions. Compare With opens the same scratch picker for the right side, omitting
  the left ID. Include empty, loading, collision, confirmation, conflict and
  error states in the design review. Use `i18n/` for EN/RU, not translated IDs.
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
- Give Explorer a separate row source, not project path selections
  (`view/tree.rs:82,97`). Propose Quick Note first, then visible scopes, pinned
  items first within folders. Use Guild's existing row, menu and picker tokens.
  Keep scratch commands distinct from project drag, transfer and Git operations.
  Show Scratch Files ranks names via `fuzzy.rs:95` and searches literal content
  via `document_search.rs:23` on cancellable, bounded snapshots. Prefer live
  buffers, even empty, over saved bytes. Invalidate by query, scope and revision;
  report partial reads and limits, not a false empty list. Keep recents private.
- Capture the focused selection before changing focus: active editor range,
  terminal `selected_text` (`terminal/view/source.rs:279`, both backends), or
  Diff's original side and range (`diff_tab/interaction.rs:398`), never rendered
  rows or simulated Copy. Read clipboard once only on request. Inherit a known
  source language; otherwise suggest strict JSON objects/arrays, a recognised
  shebang or unambiguous parsed SQL, else Plain Text. Allow correction. Preserve
  source text and line endings; refuse empty, non-text or oversized imports with
  a reason, never truncate. Respect `file_tab.rs:33,36` size limits; if an edit
  exceeds the reopen limit retain the buffer and report the save refusal.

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

Draft, gated on design and Penpot approval. For each implementation step, first
observe the relevant failing behaviour in a test, implement, rerun the affected
checks to green and commit that step. Record any departure here before proceeding.

- [ ] **Storage and scope.** In `scratch.rs` and `scratch/store.rs`, prove real
  linked-worktree identity versus a separate clone, concurrent naming, private
  paths, atomic create/save/delete, lock contention and failed publication. Add
  the ID, catalog, scope checks and ordered file owner.
- [ ] **Editing and creation.** Exercise Plain Text, the full language table,
  cancelled picker, Quick Note and two seats editing one buffer. Connect `lib.rs`,
  `file_tab.rs`, `root/scratches.rs`, actions, `+`, picker and EN/RU strings;
  verify ordinary editing, autosave, Save All and project-service exclusion.
- [ ] **Lifecycle.** Force a delayed save, competing disk change, cancelled close,
  quit and restart with mixed panes and unvisited workspaces. Implement the
  last-holder rules and private placement alongside `root/files.rs`, `root/tabs.rs`,
  `root/workspaces.rs` and `root/quit.rs`. Check compact and retained panes.
- [ ] **Explorer and discovery.** Cover folding, folder operations, pinning,
  duplication, delete confirmation, rebinding with hidden holders and stale hits.
  Connect `view/tree.rs`, `root/tree.rs`, menus and Show Scratch Files to the
  filtered catalog and live search snapshots.
- [ ] **Capture, copy and Diff.** Prove selection fidelity across all sources,
  conservative clipboard detection, destination races and ordered dirty pairs.
  Wire source actions, exclusive export in `file_operations.rs` and local pairs
  in `diff_tab.rs` and `root/diff.rs`; check existing Git and IDE diffs.
- [ ] **Formatting.** Pin lossless JSON and guarded SQL examples, malformed and
  oversized input, stale completion and one-step Undo. Add `scratch/format.rs`
  and explicit editor actions with localised feedback.
- [ ] **Window and release evidence.** Repeat the checks below, compare the
  isolated window with approved boards, resolve differences and add the user
  line under Unreleased in `CHANGELOG.md`. The integration owner handles Penpot
  promotion, relinking and token checks per `docs/penpot.md:99`.
- [ ] **Decisions.** Record lasting source, privacy, persistence and shared-buffer
  rules in `docs/decisions.md` or state here that none arose. Check links and
  acceptance evidence, run the final checks and commit.

## Checks

- Contract phase only: check ID uniqueness, YAML against `task.schema.json`,
  component and paths, source references and the staged diff. No build, tests,
  window, Penpot work or review by the document author in this phase.
- After approval: run targeted `cargo test -p guild-desktop scratch` and affected
  editor, picker, Explorer, Diff, restore and close suites, then `just check`.
  Use a disposable `GUILD_STATE_DIR` and `GUILD_NO_GLOBAL_HOOKS=1` throughout;
  isolate Root fixtures as in `docs/traps.md:1141`. Register public cases in
  `crates/desktop/tests/all/main.rs` under `scratch_files`, not the existing
  `scratch` fixture helper. Keep private state-machine checks beside their owner.
- Use real temporary directories and Git worktrees. Inspect bytes after flush
  and restart, permissions, unchanged project status and project state for leaks.
  Exercise read-only storage, missing files, symlink swaps, publication races,
  failed sync, corrupt catalog, stale generation, empty vs pending and removal of
  a hidden holder. Verify no scratch traffic in IDE listings, LSP or Git actions.
- In an isolated native window, try the first complete create/edit/reopen path
  early and all acceptance paths at the end. Check both palettes and languages,
  narrow and wide layouts, pointer press/move/release, keyboard overrides, IME,
  no results, errors, focus after cancellation and the next key over a terminal.
  Include Cyrillic, CRLF, unified Diff context, duplicate JSON keys, huge exponents,
  escaped quotes, SQL comments, dollar quotes and an edit during formatting.
  Compare actual output to the approved boards. Record failures and unverified
  cases separately; do not use the person's window, data or live providers.

## Limits / non-goals

No automatic context sharing, agent or CLI integration, code or SQL execution,
version history, converters, specialised viewers or other transforms. No network
formatter, project indexing of scratches, repository LSP, Run, Markdown remote
loads or automatic language-dependent actions. Save to Project is the explicit
boundary: the resulting copy is an ordinary project file. Scope is local visibility,
not encryption or a sandbox against other processes running as the same user.

## Context

- Baseline `d3f3a38`; the feature scope was accepted, not these interaction or
  storage choices. The integration owner supplied the IDEA behaviour comparison.
- [Task format](README.md), [Penpot process](../docs/penpot.md),
  [design system](../docs/design-system.md), [isolated desktop](../docs/desktop-dev.md).
- [Decisions](../docs/decisions.md) 15, 17, 22, 23, 30, 43, 54 and 61;
  [traps](../docs/traps.md) on unread seats, modal dispatch, Diff source ranges,
  pending reads, editor history and state isolation.
- [Ordinary editor](../crates/desktop/src/file_tab.rs),
  [language table](../crates/desktop/src/highlight.rs),
  [seat restoration](../crates/desktop/src/root/tabs.rs),
  [IDE exposure boundary](../crates/desktop/src/root/ide.rs) at line 215.
