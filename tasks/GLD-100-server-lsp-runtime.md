---
id: GLD-100
title: Host and share local language-server processes in session-server mode
kind: feature
status: backlog
priority: 4
component: server
depends_on: [GLD-011, GLD-013, GLD-110]
touches:
  - crates/server/**
  - crates/session/src/**
  - crates/desktop/src/lsp.rs
  - crates/desktop/src/lsp/**
  - crates/desktop/src/root/lsp.rs
  - crates/desktop/src/root/projects.rs
  - docs/runtime-ownership.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-11-29"
---

## Goal

Keep a language server's index through ordinary local Desktop reattach and
share it between windows of the same state directory. Implement the [LSP
contract](GLD-010-session-server-design.md#domain-routing): the session server
owns a bounded process and a mediated LSP connection; Desktop owns buffers,
configuration, disk writes and providers. Use the working Desktop-owned
local LSP path immediately before this migration as the baseline, with
matched projects, servers and builds for the comparison. Desktop still
owns LSP after terminal backend retirement; this task comes last and
blocks neither the local default change nor that retirement.

## Acceptance

- [ ] WHEN eligible local document demand opens a project/language THEN
      one `ProcessGroup` starts and sends one `initialize`. Canonical root
      aliases share it; a conflicting launch description is refused rather
      than starting another process or changing an existing one implicitly.
      Show starting/indexing, missing/unprepared and failure distinctly.
- [ ] WHEN two Desktop windows hold a project THEN their request and cancel
      IDs cannot collide and progress reaches both. WHEN one closes THEN
      cancel only its leases; the remaining window keeps the same process.
      WHEN the last leaves THEN a reattach before 60 seconds keeps the index;
      after expiry the group is stopped and reaped, even with keep-running on.
- [ ] WHEN both windows display identical content at one URI THEN both can
      qualify results for the active version. WHEN they diverge THEN only
      the source may drive `didChange`; the other window can edit but cannot
      display another buffer's diagnostics or act on its positions. Taking
      a new lease uses full current text, a new version and reply fencing.
      Do not advertise remote LSP or apply filesystem edits server-side.
- [ ] WHEN a save succeeds THEN the Desktop's normal save path precedes
      `didSave`. WHEN a connection, request or process is lost THEN settle
      only its active leases; old diagnostics and late answers cannot affect
      the new generation. Reopen current documents once after a new
      initialize; never replay expired or disconnected requests.
- [ ] WHEN a pushed diagnostic has no version, or a version other than
      the current source's, THEN it cannot mark that buffer. Use a
      qualified versioned push or request-scoped pull path; otherwise
      report diagnostics unavailable for that server. Do not count this as
      parity if the Desktop-owned baseline supplies diagnostics.
- [ ] WHEN the same supported project and language server are exercised before
      and after the move THEN document sync, diagnostics, navigation, progress,
      cancellation and cleanup retain the Desktop-owned behavior in addition
      to the new sharing and reattach guarantees.

## Checks

- Tests first: real stand-in LSP through owned pipes, two local clients,
  aliases and conflicting launch descriptors, concurrent cancellation,
  matching and differing buffers, completed/failed saves, restart and idle
  cleanup. Assert exact initialize/open/change/save/close and cancel counts;
  put late versioned and unversioned diagnostics on the same process's
  pipe after a document handover and reopen, then send one with the current
  version. Test any qualified pull path with a superseding edit in flight.
- `just check`; compare the same local project in isolated builds before and
  after the migration and verify reconnect with the stand-in. Keep
  notices/status in the existing surface; if a visible design changes,
  follow the Penpot approval process before coding. Add the Unreleased line.

## Limits / non-goals

- No server editor, persistent document copies, remote LSP or plug-in host.
  Launch descriptors come from the trusted built-in source, not project code.
- No browser/phone transport, provider use or server crash survival.

## Context

- [GLD-010 Design](GLD-010-session-server-design.md#domain-routing).
- [Desktop LSP owner](../crates/desktop/src/root/lsp.rs#L64) and
  [bounded LSP client](../crates/desktop/src/lsp/client.rs) *(code)*.
