---
id: GLD-102
title: Resize, rearrange and copy from Git Log
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - crates/desktop/src/log_layout.rs
  - crates/desktop/src/root/log*
  - crates/desktop/src/view/log*
  - crates/desktop/src/view/menu/*
  - crates/desktop/src/root/panels.rs
  - crates/desktop/src/view/panels.rs
  - crates/desktop/src/view/console.rs
  - crates/desktop/src/theme/*
  - crates/desktop/src/i18n/*
  - crates/session/src/project_state.rs
  - docs/design-system.md
  - scripts/penpot-tokens.py
harness: any
reviews: {spec: 0, code: 1}
created: "2026-12-26"
---

## Goal

Make room for history, the changed files or the message without fighting an invisible saved width. Copy an exact passage without opening a diff or changing commits.

## Acceptance

- [x] With saved widths 200 and 320 in a 700-point Log, dragging the visible 140-point branch edge left by two immediately shows 138. At either limit reversing moves immediately. Scale and container changes, release outside and double-click reset work on all three edges. A 9-point target adds no space to its 1-point line.
- [x] When a project reopens it remembers sizes and four independent visibility choices. Legacy state opens. No selection reserves no details space, and changing scope or losing a selection cannot strand the user without history. The last available pane stays.
- [x] In the bottom dock one toolbar lines up the searches, three filters and Files count/tree actions. History starts with ancestry and ends with refs, date and author. The message has its own ground, full-width rule, hash copy action, subject, wrapped body and metadata. Narrow docks retain filters and the Panels menu. Keyboard navigation, folding, multi-selection and empty results still work.
- [x] Dragging across displayed branch, history, tree or message text selects a Unicode fragment; Cmd+C and Copy selection copy that fragment, including hard line breaks. Clicks and modifier clicks still select or open. Escape, focus, data and project changes cannot leave stale copy targets. Text fields own editing; file selection still copies paths when there is no fragment.
- [x] Git replies during a drag cannot activate a row. An unrelated file reply preserves selected history text; a changed date caption is no longer copyable. Closing Panels preserves file navigation and path copy, including when only Files and Branches are visible. At 160 points both tabs remain reachable alongside Copy and Panels in Russian, including with a long branch scope.

## Design

Use the approved [Git Log proposals](https://design.penpot.app/#/workspace?team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7): Selected commit, Before selection, Reading a long message, Branches and files, Narrow dock · Panels menu. Keep the existing dock head, menu engine and virtual history. Measure the Log itself, not the window; separate preferred visibility from available panes. Preserve window-wide dock and Push settings, with a project override only for Log. Use GPUI's shaped text and capture path rather than estimating glyph widths or mounting an editor per cell.

## Plan

- [x] Pin the stuck drag in a production Root fixture. Share the visible layout between drawing and dragging; store project sizes and visibility, with legacy fallback. The 700-point case uses a side dock: the window minimum prevents a 714-point frame from being a reliable test of a 700-point bottom dock.
- [x] Exercise visibility and filter access; implement the responsive dock, toolbars, history and details, including EN/RU strings and measures. Exercise all 15 nonempty configurations, the side dock and a changed font scale on a mounted Root.
- [x] Exercise fragment gestures, then implement selection, copy and invalidation. Compare isolated native fixtures with the approved views, update §6.13 and Unreleased, and run the workspace checks.
- [x] No new cross-project decision arose. The Log-specific measures and interaction rules are in §6.13.

## Checks

The isolated GPUI suite exercises actual down, move, release, click and key dispatch on Root. It covers all 15 nonempty pane combinations, project reload, scale, minimal dimensions, filter access, wrapping, Unicode and copy routing through the test clipboard. The native check used a hidden diagnostic window and a disposable project. Frames at 1440, 820 and 494 points were compared to the proposals; pointer dispatch moved the 700-point Log’s edges from 140 to 138, and the wide Log’s details from 442 to 462 and message from 144 to 164 and back. The native probe did not touch the system clipboard.

The first native frames exposed a 16-point branch search field and clipped metadata at the minimum dock width. The field fills the padded column; below 320 history points the chip yields, and below 240 only graph and subject remain. At the minimum dock height the details scroll instead of collapsing a pane to zero. Run `just check` with disposable state and global hooks disabled.

The review regressions dispatch a file reply between move and release over another commit and over a replaced file, then check the next click. They exercise Panels dismissal and branch toggling with selected files, and advance a commit's age from 90 to 150 seconds without waiting. At 160 points the mounted tests use the test clipboard and both tab buttons at default and maximum font sizes. The hidden native probe selected text, switched to Console and returned to Log with a long branch scope in Russian.

## Limits / non-goals

No new Git actions, dependencies, Console or Push behavior, publication or Penpot changes. Library promotion follows integration.

## Context

`view/log.rs`, `view/log_filters.rs`, `root/log.rs`, `root/panels.rs`, `session/src/project_state.rs`, `docs/design-system.md` §6.13.
