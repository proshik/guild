---
id: GLD-089
title: Connect a qualified Pi runtime to Guild delivery
kind: feature
status: backlog
priority: 2
component: desktop
depends_on: [GLD-088]
touches:
  - Cargo.lock
  - crates/desktop/Cargo.toml
  - crates/desktop/assets/hooks/pi-guarded-runtime.mjs
  - crates/desktop/src/terminal/view/pi.rs
  - crates/desktop/src/terminal/view/pi/**
  - crates/desktop/assets/hooks/pi-delivery.mjs
  - scripts/tests/pi-guarded-input.py
  - tasks/GLD-089-pi-live-delivery.md
harness: codex
reviews: {spec: 0, code: 1}
created: "2026-11-28"
---

## Goal

Resolve the exact supported Pi from Guild's launch environment and carry
a guarded request to a bound native TUI over a launch-private socket.

## Acceptance

- [x] A direct npm launcher and the exact qualified managed launcher resolve
      to their own release. Unsupported launchers keep ordinary Pi.
- [x] Connect requests pin the runtime, extension generation, session ID,
      session file and current leaf. No prompt is sent after an identity
      mismatch. Closing a generation kills its private listener.
- [x] A request that passes inspection has at most one delivery in flight.
      Correlated admission and start are separate. I/O loss after submit is
      uncertain even when the admission response was lost.
- [x] A real deterministic local Pi turn accepts exactly the submitted
      multiline literal. Busy overlap and stale identities refuse.

## Design

Resolve the first executable from the real launch PATH, and follow only the
known module layout or the hash-checked managed launcher. Read the adjacent
release marker as bounded data. Qualify the selected Node and exact unbundled
CLI before opting in. Preserve the managed install root and the launcher's
Node preference where applicable. A custom launch prefix has its existing
program contract and uses ordinary Pi.

The process opens a socket with a short name in the existing per-launch
0700 directory. The window first inspects the bound conversation and provides
the observed leaf in the subsequent guarded request. Only the window may
compare this with its tracked binding and reserve an intent. The runtime
covers its side of that check at admission. The socket has a lifetime, byte,
and connection limit, and the request has one explicit framing boundary.
Use socket2 from the existing locked graph for a bounded Unix connect.'"

## Plan

1. Test resolution of each known PATH shape and refusal of unknown launchers.
2. Implement discovery, qualification, and opt-in command preparation.
3. Verify the transport with the real TUI, identity changes and ambiguous
   disconnects. Add no lasting decision beyond Decision 60.

## Checks

Seven focused Rust tests passed, including owned Unix disconnects after
submit with and without an admission reply. The opt-in test resolved the
installed managed launcher from PATH, checked its real unbundled Pi 1.7.0,
and preserved the original argv.

The real TUI fixture ran with disposable state and a localhost model. It
refused wrong-leaf submissions and stale generation and conversation IDs.
It also refused focus conflicts, overlapping delivery, and a draft typed
during the async input hook. The model got only the accepted literal text
and the first of two concurrent intents. The private socket was rebound
through native `/new` and `/reload` operations.

```sh
cargo test -p guild-desktop --lib 'terminal::view::pi::' -- --include-ignored --test-threads=1
python3 scripts/tests/pi-guarded-input.py /path/to/npm/pi-coding-agent/dist/cli.js --transport
```

## Limits / non-goals

Window event and receipt integration, user-facing command admission,
managed restore, and workflow recovery belong to their respective tasks.

## Context

[GLD-088](GLD-088-pi-guarded-input.md) · [Decision 60](../docs/decisions.md)
