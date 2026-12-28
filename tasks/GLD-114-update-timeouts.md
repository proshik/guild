---
id: GLD-114
title: Keep Remote updates alive on slow connections and show progress, outcomes and Local setup
kind: fix
status: backlog
priority: 2
component: desktop
depends_on: []
touches:
  - Cargo.toml
  - Cargo.lock
  - docs/design-system.md
  - crates/desktop/Cargo.toml
  - crates/desktop/src/update.rs
  - crates/desktop/src/update/**
  - crates/desktop/src/root/update.rs
  - crates/desktop/src/root/update/**
  - crates/desktop/src/view/settings/**
  - crates/desktop/src/view/titlebar.rs
  - crates/desktop/src/view/release_notes.rs
  - crates/desktop/src/i18n/**
  - crates/desktop/src/native_preview/updater.rs
  - crates/desktop/examples/update-card-preview.rs
  - crates/desktop/tests/all/update.rs
  - crates/session/src/update/bundle.rs
  - crates/session/src/update/bundle/macho.rs
  - crates/session/tests/all/update.rs
  - justfile
  - docs/updates/owner-guide.md
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 2}
created: "2026-12-28"
needs_person: true
---

## Goal

Make the default Remote updater usable behind a slow proxy. Tell the person what Guild is doing, what actually completed and what they can do next, consistently in Settings, the title bar and its card. Explain how to supply a Local build without confusing staging with installation.

## Acceptance

- [x] When a proxy, redirect, response header, partial TLS record or body goes quiet for over a second, the same transfer can continue. Cancellation interrupts silent reads promptly. A real stall, expired deadline, malformed or oversized response still fails. Existing authentication, signature, proxy, redirect and cleanup rules apply to HTTP and the authorized `gh` fallback.
- [ ] When the preference file is absent, both the empty-window and project-tab Settings pages visibly select **Remote / Nightly** after loading. An explicit Local choice, channel and folder survive reopening and switching sources. A failed check, missing provider, empty channel or unreadable preference file never selects another source or overwrites saved choices.
- [ ] When Updates is opened, the main card shows Current version / Installed, Update source, the source-specific rows, one status with its action, Release notes when present and independent Build details. Remote alone shows Release channel. Retain search, history selection, provenance, explicit replacement/reinstallation, preference retry/conflict resolution and transaction recovery. No work before durable acknowledgement and journal clearance.
- [ ] When checking GitHub, show the chosen channel and Cancel. A proven newer release offers Download update with version and signed size. Distinguish an exact installed build, no newer release, no releases on this channel, an incomparable or historical selection, and unverified releases. A failed, incomplete or unverified-only check is not an empty list or proof of currency. Stable never silently falls back to Nightly.
- [ ] When Download is accepted, immediately show preparation and Cancel, including cache lookup, signature request and waiting for the first archive byte. No fabricated percentage. Positive bytes show the version, whole percent, proportional bar, one-decimal MiB received/total and Cancel. Only the exact signed length permits 100%; it never authorizes installation.
- [ ] When bytes finish, show verification separately. Only an authenticated, extracted and validated app for the selected identity can become ready. A freshly revalidated matching cache can skip transfer. If saving the verified app for later fails, explain that it remains installable now but may need downloading again. A failed restore is not that warning or a ready build.
- [ ] When a check, download, verification or installation fails, show the failed stage, a sanitized reason and the real next action. Distinguish access/setup, throttling, storage/space, integrity and recovery from connectivity. Only a proven timeout gets timeout copy. Retry check and Check again start a fresh check, never a silent download or installation. Preserve automatic retry restrictions.
- [ ] When cancelling uncommitted work, stop it, discard its authority and partial output, keep saved preferences and show the cancelled outcome, not success or no releases. Switching source/channel/folder or choosing history invalidates obsolete actions, progress, results, cache permits and confirmations. A declined prompt leaves the verified offer usable; no confirmation is not success. Preserve unsaved-work checks, exact replacement consent and the irreversible handoff boundary.
- [ ] When a person uses the title button, its card, Settings or the Update Guild action, one operation is admitted at most once. During transfer/verification or after failure, activating the title button shows current information instead of starting over. The card follows progress without losing focus, category or scroll. Quiet background checks do not flash errors in the title bar. All surfaces work with pointer and keyboard, narrow widths, both themes and both languages.
- [ ] When Local is selected, show the effective folder, Choose…, edit/clear-to-default and the approved instructions. From the **Guild source root**, `just build-stage` stages `Guild.app` and `guild-local-ready.json` together in that folder, not a GitHub ZIP. Guild reads that folder, not the checkout; only a separately confirmed installation replaces the running app bundle. No download or channel control for Local.
- [ ] When Local has no build, an incomplete pair, an unreadable folder, a proven incompatible build, or invalid/changed contents, the reason and remedy differ. Polling notices removal and recovery without restoring stale authority. Keep supported legacy nightlies and their warning; never suggest manufacturing a marker.
- [ ] When Copy command is used, the displayed command is copied, never executed. Its one destination is the current acknowledged effective path, never a draft, abbreviated display path or failed save. Spaces, Unicode, quotes, dollar signs and shell metacharacters survive the shell and both recipes literally, without side effects.

## Design

### One operation, three presentations

Keep `update/control.rs:88–164` (Gate, Ticket, Identity, Permit) authoritative. `root/update/sources.rs:209–328` drains before scheduling; retain the single worker, latest progress slot and completion ordering in `update/runtime.rs:222–312`. Do not add a timer, worker per transfer, network probe, filesystem read in paint or redraw per chunk. Preserve the Local three-second poll and Remote thirty-minute cadence, rate-limit reset and manual-only access/setup retry.

Add a small `update/presentation.rs` model, fed by `Root::update_presentation(&self)` from `root/update/sources.rs`. Return semantic phase, title/detail arguments, severity, optional transfer, primary action and title visibility, not three sets of translated strings. Compute comparison evidence at result/selection changes, not by rescanning history in title-bar paint. Track explicit versus automatic work, operation kind and terminal outcome in the existing update owner. Preference/recovery blocks outrank ordinary status; an active phase outranks an old offer. Keep explicit cancellation until superseded, not merely until the next paint. Do not treat an unchanged Local poll as a new user action.

Carry `manifest.bytes` as `Option<u64>` on `runtime::View` (None for Local); update all constructors and fixtures. `transfer(bytes: u64, total: u64) -> Option<Transfer>` uses the signed total, integer division with widened multiplication and the unrounded fraction for fill. Zero bytes, including a legitimate transport restart, return to preparation. Neither missing nor inconsistent size authorizes progress or readiness. Use `remote/download.rs:24–74` boundaries: signature precedes the initial zero event; distinguish requesting it from waiting for payload. A coalesced frame may skip phases. Classify terminal failures from the operation and typed result, not the last painted percentage. Cache verification during Check must not claim a new download or name the wrong historical candidate.

`Downloaded` currently makes the exact verified app usable before `Cached` (`root/update/sources.rs:429–458`). Keep that distinction: pending publication is not durable success. Publish only under the matching permit; a matching cache-write failure preserves in-memory readiness with the amber warning. Do not conflate that with a cache-read warning, a bad archive or an obsolete cache reply. `Checked` restores readiness only for the matching identity. Keep the existing prepare, journal, handoff and acknowledgement protocol. Do not infer an installed version from a completed download, prompt or helper launch.

Bind rendered actions to the selection, **operation** ticket, expected action/phase and artifact when applicable. Revalidate on dispatch and after asynchronous prompts; same selection alone is insufficient. Use a shared Root admission path for Settings, `apply_update` (also `root/settings.rs:529`), title and popover. An in-flight click cannot enqueue a second job, replace a completion slot or open a second prompt. A stale cancel must not cancel newer work. During a prompt or committed handoff suppress conflicting actions. Preserve the separate legacy path when source updates are disabled.

### Approved surfaces

Guild — Screens `42288968-6e5e-808d-8008-fc91921f4a36`, Proposals `f8703b5a-600a-8013-8008-faa7b6c797d7`, GLD-114 — Updates (14 boards). `current.png` and the top-left of `comparison.png` are the **before** state. Follow `download.png`, `error.png`, `local.png`, `states.png`, `titlebar.png` and the other comparison panels. Use their English copy with dynamic values and corresponding Russian copy in `i18n/{mod,english,russian}.rs`. Examples are not hard-coded builds or paths.

- At 940 × 660 the existing 180 navigation and 24 content padding leave a 712-wide card. Reuse `theme/settings.rs` and `theme/mod.rs`: 32 controls, 13 card padding, 10 inner gap, 8 text gap, 14 radius, hairlines and secondary `META` text. Use measured width, not fixed screenshot geometry. Progress sits under the title and trailing accent percent, above MiB; `theme::space::PROGRESS_HEIGHT` is 3. Keep Cancel beside the text column, wrap when necessary. Use semantic error/warning inks, not colour alone.
- Match the state sheet: “Checking GitHub for Nightly releases…”, available, “Preparing to download …”, “Downloading …”, “Verifying …”, “Ready to install …”, “Download cancelled”, “Couldn't check for updates” / Retry check, “Download interrupted” and “Update couldn't be verified” / Check again, “You're up to date”, “No Stable releases yet”, “Ready to install, but not saved for later” and the Local remedies. `remote::Error::Network` alone cannot establish a timeout; use neutral connection/proxy copy there. Keep raw diagnostics, credentials, headers and URLs out of UI and logs.
- The title uses the existing quiet 24-high pill with 7 side padding: Update, Update 64%, Verifying…, Update failed, Install and restart…. Compute reserved width, accessibility label, hitbox and rendered text from the same localized label. Preserve normal offers for newer Remote and eligible Local builds; do not promote historical replacements. Show explicit operation feedback even without a staged offer; routine automatic failures stay in Settings. Use the existing notes card for live status and its explicit action, including when notes are absent. Keep the card keyed by selection and artifact, not by ticket or bytes; refresh contents in place and revalidate the exact operation and action on every activation. Retain hover continuity, Escape, focus return, Tab context and the separate What's New modal.

### Local input and command

`state/update` means the running instance's state directory plus `update`, including overrides. Use the existing single-line field and picker. Display the effective default without persisting its shortened placeholder. Enter/blur commit a valid absolute path; Escape discards; clearing restores None. Reject stale picker results. Hide/disable copying while editing an unresolved draft, saving, recovering or after a failed save. Recheck source, epoch and effective path at click time.

Build one shell-safe command for display and clipboard. Always quote the literal absolute path, including the default, so a terminal with a different HOME stages the same folder. Check resolved destinations, aliases and existing ancestors away from the UI before offering a command. Do not stage inside or over the running app, including outside Applications. Never substitute user text into an expandable template or silently copy a lossy path. In `justfile:223–240` pass parameters as positional arguments with recipe-local `[positional-arguments]` and quoted shell variables at **both** `build-stage` and `_stage`, including the bundle argument. Preserve omitted destinations, environment precedence, `check bundle` dependencies and other callers. Outer quoting alone cannot protect a second interpolation.

Classify Local failures off-thread in `update/preparation.rs:49–88,148–175` and the existing session bundle validators. Neither app nor marker is absence; a marker alone or modern app missing completion is incomplete. Do not count `cache/` or `work/` as builds. Preserve permission/I/O evidence, distinguish confirmed OS/architecture mismatch from corruption, and keep unknown validation failures neutral. Carry typed reasons from the deciding checks, not string matching, duplicate probes or weakened validation. Keep marker/build agreement, seal, native validation, legacy eligibility and final copy revalidation.

### Independent specification review (1/1)

Confirmed at `0f7276f`: `remote.rs:506,556,648` collapses timeouts; `runtime.rs:310` clears progress on completion. Preserve typed timeout evidence and return the producing stage even without a progress frame. `enqueue` drops completed data while `idle` deliberately ignores it: admit background work only with no undelivered, active or pending job, without changing `idle`. `sources.rs:406,960` substitutes the first candidate and promotes older selections. Require explicit reselection on disappearance and complete comparison evidence, including the unverified count. Preserve the same popover entity across phases of one build, but bind actions to each live ticket and phase. `sources.rs:471–510` can leave a pending journal even on failure: after starting Journal, revoke actions on cancellation, source change or failed arm until worker retirement and destination reinspection. A remaining receipt uses Recovery; successful arm stays irreversible. `bundle.rs:490–518` guards Applications and producer overlap, not an arbitrary running app. Check resolved Local paths separately and never expand HOME in a copied command. Keep the approved layout, update the design system and declare scoped-tls at workspace level.

## Plan

Each open step starts with the named behavioral regression, observed red for the stated reason, then minimal production changes, targeted green checks and isolated `just check` before a named-file local commit. Record deviations here. The integration owner reviews this plan before further implementation.

- [x] **Transport — `0f7276f`.** Loopback and `gh` fixtures reproduced the one-second failure. Poll below CONNECT/rustls without replaying requests. Preserve 60 s per page/small asset across redirects and fallback, 180 s discovery, 20 min archive including its signature, 60 s input idle, 500 ms TCP read polls, 10 ms `gh` polls and 10 s caps on DNS, TCP connect and writes. Keep `Provider` signatures and bounded metadata workers. Transport checks and Fixed entry landed together.
- [x] **Operation and result model.** In `update/remote/tests/download.rs`, `root/update/tests.rs` and model tests, drive delayed first byte, 0/1/last-minus-one/last byte, interrupted transfer, invalid payload, cache restore/miss/write failure, late completion and cancellation. Prove 99% for 38,904,950 of 38,904,951 bytes and no install authority at 100%. Implement the projection, signed size, result precedence and admission guards in `update.rs`, `update/{presentation,runtime,control}.rs` and `root/update{.rs,/sources.rs}`. Exercise fresh checks, unknown comparison, mixed unverified history, background versus explicit failures and double activation. Commit the tested owner changes.
- [ ] **Local evidence and safe staging.** In `crates/session/tests/all/update.rs`, desktop update tests and existing private fixture tests, distinguish missing, one-sided, inaccessible, invalid, incompatible, changed and legacy builds, including disappearance during polling. Run the emitted command through real `just` in an isolated fixture with the actual two recipe bodies, inert build prerequisites and an argv recorder instead of the publisher. Verify exact arguments and no extra command for spaces, Cyrillic, both quotes, `$`, backticks, substitutions, semicolons, backslashes, omitted and explicit destinations. Fix only the two recipes, command formatter and typed validation path. Commit after both suites pass.
- [ ] **Settings.** Extend `root/update/tests.rs` through the isolated Root harness: start without a preference file, inspect actual controls in both hosts, reopen persisted Local/Stable/custom paths, switch back, exercise edit/clear/picker/copy, failed saves and recovery. Replace obsolete hidden-source expectations without dropping disclosure, history, focus or comparison checks. Implement the approved layout and localized copy in `view/settings/{mod,sections,updates,choices,catalog}.rs` as needed, including the source-dependent intro and search results. Check every state row, wrapping and actions; commit.
- [ ] **Title and card.** First reproduce repeated click/keyboard activation, stale same-artifact callbacks across tickets, hidden busy/error card and label-width mismatch in real Root tests. Wire `view/{titlebar,release_notes}.rs` to the shared projection and action guard. Exercise update action dispatch, cancel, explicit retry, prompt refusal, stale permits, pointer travel, notes/category continuity, focus and narrow translations. Commit with green tests.
- [ ] **Native evidence and documentation.** First demonstrate any missing fixture states or focus hazards without activating a window. Adapt only the marked diagnostic `examples/update-card-preview.rs`, `native_preview/updater.rs` and its seed in `root/update/sources.rs` for non-activating, provider-free scenarios with coherent tickets. Compare the running controls to the approved exports as below. Update `docs/updates/owner-guide.md` (especially the obsolete disclosure description at line 226) and Unreleased for the visible changes. Record evidence, exceptions and checked acceptance here; commit.
- [ ] **Decisions.** Record any lasting new rule in `docs/decisions.md`, or state here that none arose beyond existing update authority, design and responsiveness rules. Verify the final diff and checks and include this disposition in the final local commit.

## Checks

- Already verified on `0f7276f`: isolated `just check`, loopback delays before headers, across a redirect, split headers/body and proxy TLS cancellation, true idle and short deadlines, delayed `gh`, signed discovery with three 21 s pauses, archive validation and cleanup. The integration owner's separate live proxy probe reported 4 verified, 0 unverified in 17.6 s; Nightly `aeade43`, 38,904,951 bytes, 100% at 56.96 s, validated app at 61.27 s, 2,394 progress events. This is transport evidence, not evidence of the proposed UI.
- For every run use fresh private `GUILD_STATE_DIR`, `XDG_CONFIG_HOME`, `ZDOTDIR`, `GUILD_NO_GLOBAL_HOOKS=1`, `CARGO_TARGET_DIR` in this worktree only; unset `GUILD_SOCKET`, `GUILD_SESSION`, `GUILD_HOOK_SOCKET`, `GUILD_USER_STATUSLINE`. No real sessions. Use `just test-crate guild-desktop --lib update::`, `cargo test -p guild-session --test all update::`, `cargo test -p guild-desktop --test all update::` and the isolated Root wrapper `root::update::sources::tests::isolated_root_update_preferences`, not its ignored child directly. Require `just check` and `git diff --check`; report failures and skipped coverage separately.
- Drive a burst of progress events through the real worker/Root drain; check bounded pending state, terminal result precedence, no per-chunk render or notes rebuild, and no lost completion before a due Local poll. Test invalidation during download, verification, cache publication, history/source change and pending confirmation. Never use a real installation as a test.
- Build `cargo build -p guild-desktop --features native-preview --example update-card-preview`. Use only task-owned marked state, a diagnostic Root without provider or installation destination, `focus: false` and no activation. Compare both Settings hosts, title and open card at reference and narrow widths in Light/Dark and English/Russian. Check pointer, Tab/Shift+Tab, Enter, full Space down/up, Escape, focus after redraw, scrolling and long paths. Verify actual delivery; if native input or capture needs foreground access, stop that probe, report it unverified and distinguish GPUI tests. Keep captures, logs and comparisons in a private temporary directory outside git.

### Implementation evidence

The first four regressions reproduced indistinguishable deadlines (stall and absolute expiry), a dropped completion and a silently substituted history choice. After the correction the updater subset passed (64 passed, one isolated child run by its wrapper). Signed loopback failures before the first byte and during verification returned the correct stage with no progress consumed. The Root exercised cancellation with a still-pending native receipt and reinspection before new work. The first workspace runs passed lint and boundaries but exposed intermittent unrelated fixtures: `isolated_managed_server_tabs_reattach_all_four_harnesses` (adapter not ready, passed separately and on repeat), `stop_rechecks_a_new_job_and_saves_its_final_receipt` (empty PID), then `a_hidden_job_survives_reattach_and_recovers_its_original_receipt`, `first_claude_waits_for_the_adapter_to_apply_this_attachment_once` and `signed_bundled_processes_hold_the_same_installation_until_both_exit` (fixture deadlines). The complete server control binary passed serially, 53 passed / 2 ignored; no server code or test deadlines changed.

## Limits / non-goals

Only the assigned worktree and local commits after plan review. No other agents, provider calls, real credentials, user state, installed app, focus changes, installation, restart, publication, integration or cleanup. No redesign, new update service, automatic source switching, automatic install, change to trust policy or unrelated client/recipe changes. The integration owner handles independent reviews, Penpot changes and integration.

## Context

Base `aeade43`; retain `0f7276f` on `gld-114-update-timeouts`. Defaults already live in `crates/session/src/update/mod.rs:9–77` and `preferences.rs:57–67`; test the full load-to-render path rather than adding another default. Desktop paths above are relative to `crates/desktop/src` unless qualified. See `docs/traps.md:747,1213,1617–1650,1732`, `docs/penpot.md` and `docs/updates/owner-guide.md`. The approved exports are private review inputs, not repository assets.
