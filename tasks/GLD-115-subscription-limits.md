---
id: GLD-115
title: Show available subscription limits together
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - CHANGELOG.md
  - crates/desktop/Cargo.toml
  - crates/desktop/examples/subscription-limits-preview.rs
  - crates/desktop/src/i18n
  - crates/desktop/src/lib.rs
  - crates/desktop/src/native_preview.rs
  - crates/desktop/src/root/usage.rs
  - crates/desktop/src/root/usage/preview.rs
  - crates/desktop/src/root/usage_layer_regression.rs
  - crates/desktop/src/theme/mod.rs
  - crates/desktop/src/usage.rs
  - crates/desktop/src/view/agents.rs
  - crates/desktop/src/view/menu/terminal_panel_tests.rs
  - crates/desktop/src/view/settings/action_bar.rs
  - crates/desktop/src/view/settings/action_bar_tests.rs
  - crates/desktop/src/view/usage.rs
  - crates/desktop/src/view/usage/tests/regression.rs
  - crates/desktop/tests/all/sizes.rs
  - crates/desktop/tests/all/usage.rs
  - docs/decisions.md
  - docs/design-system.md
  - docs/guide.md
  - docs/traps.md
  - scripts/penpot-tokens.py
harness: any
reviews: {spec: 0, code: 0}
created: "2026-12-31"
---

## Goal

Show the limits Guild actually knows, not the name of the client in the focused tab.

## Acceptance

- [x] When Codex alone reports 43% for its week, the title bar shows its existing colored mark and `43%`; its one card row says Week and shows the reset time. An unrelated Claude tab does not hide it or add a placeholder.
- [x] When both subscriptions are available, show Codex then Claude in the chip and card regardless of tab or pane. Mark a limiting five-hour window `5h` (localized in Russian); leave the week unmarked in the chip. Use the existing orange Claude mark, with no brand names or routes in the card.
- [x] When a reset passes or a reading ages out, keep it as last known in the card and do not advertise it as current. A different current window or provider remains current. A refresh in flight and a failed refresh are distinct; no answer is not a 0% balance.
- [x] When the card is opened, refreshed, dismissed, or reopened, keep the existing visibility settings, shortcut, input layering, scrolling and provider request rules. Preserve the focused Pi pane's local statistics separately from subscriptions.

## Design

[Approved Penpot proposals](https://design.penpot.app/?screen=workspace&team-id=7b7d55f9-965b-8000-8008-f839b2bb5db1&file-id=42288968-6e5e-808d-8008-fc91921f4a36&page-id=f8703b5a-600a-8013-8008-faa7b6c797d7), Subscription limits 01–05. Only Codex and Claude are in scope. `root/usage.rs` keeps both source records and polling; the view projects saved snapshots in a fixed order. Select the lowest unexpired share from a recent snapshot; if equal, prefer the five-hour window. An aged snapshot stales all of its rows, while a passed reset stales only its own row. A failed request does not invalidate a still-current sample. On mixed refresh outcomes show status by the affected visible reading and keep the footer for Refresh. Neither a client name nor a model proves a subscription. Reuse the existing marks, card anatomy, colors, localized reset text, and toggle layer rather than adding account discovery or a different menu.

## Plan

- [x] Extend the isolated production Usage regression to assert Codex-only and both in fixed order, live versus stale indicators, and unavailable recovery. Verify red with `cargo test -p guild-desktop --lib isolated_real_usage_layers` in the private test environment.
- [x] Project live and last-known readings from the existing provider snapshots; draw the chip and card in `view/usage.rs`, reuse the chip sample in Action Bar settings, retain focused Pi statistics. Run Usage and Action Bar regressions green.
- [x] Exercise the production UI in an isolated native preview at the default and minimum widths with local fixtures; verify open, Refresh, failure, stale, and Open In without provider processes.
- [x] Update decisions 46/47, the design system, user guide and Unreleased. Run `just check` in isolation; inspect and commit the named files locally.

## Checks

Use a task-owned target and state directory, clear inherited `GUILD_*`, set `GUILD_NO_GLOBAL_HOOKS=1`, private `ZDOTDIR`, and `CARGO_NET_OFFLINE=true`. No real providers, tokens, or personal transcripts are tested. No external review is needed for this projection over unchanged source and integration boundaries.

The isolated Root regression first failed because the Codex reading was hidden without a Codex tab. The final isolated `just check` and feature-gated native preview build passed. Native fixture checks at 1180 and 900 points covered Codex-only, both subscriptions, Refresh progress, rate-limit refusal and recovery, last-known data, no readings, the adjacent Open In menu, and Russian labels. Cua captured the exact test window; GPUI dispatched gestures inside that window because background Cua input did not reliably reach it. The token export resolves the chip gap and the two marks to 5, 14, and 18 points; remote tokens and shared boards are unchanged.

## Limits / non-goals

No CC Switch requests, account matching, new integrations, dependency, publication, or promotion of the proposal before merge.
