---
id: GLD-090
title: Retain and attest the owner of a managed Pi runtime
kind: feature
status: backlog
priority: 1
component: desktop
depends_on: [GLD-087]
touches:
  - crates/desktop/src/main.rs
  - crates/desktop/src/system.rs
  - crates/desktop/src/system/pi_runtime/**
  - crates/desktop/tests/all/main.rs
  - crates/desktop/tests/all/pi_runtime.rs
harness: codex
reviews: {spec: 1, code: 2}
created: "2026-11-28"
---

## Goal

Give the desktop a private durable owner for the managed Pi runtime. A
reserved replacement can only load its staged conversation after the window
has stored its actual child identity. A new binding becomes current only
after it passes the exact compare-and-swap and durable write.

## Acceptance

- [x] A private launch would not execute with a missing, cancelled, delayed
      or wrong grant. Its real process gets the lifetime lock after the PTY
      library closes extra descriptors. Exec and Pi reload keep the claim.
- [x] Save a launch reservation and exact child identity before granting
      execution. Serialize admission through one stable lock per Guild session.
- [x] Keep the previous binding until an owned first observation matches the
      staged session and the replacement is saved. Bind returns the save
      result, which is the only proof the window may acknowledge.
- [x] Recovery refuses a held or ambiguous owner. A disproven owner can
      retire its pending reservation without modifying either transcript.

## Design

A private runnable form of the desktop binary starts in the PTY, before
native application initialization. It acquires a lock in the managed session,
connects to a one-use Unix socket, and waits for the window's grant. The
window compares kernel peer PID and monotonic birth with the owner it
launched, saves the pending association, and replies. Socket EOF or timeout
without a grant leaves Pi unstarted. The child intentionally retains the
lifetime lock across exec. Other descriptors retain close-on-exec.

Admission and journaling use a separate, stable per-session claim. The first use initializes its journal under the claim. Missing journal state
alongside surviving lock files fails admission. The window can verify the
previous owner stopped before allocating a snapshot; reservation repeats that
check before mutating the journal. Journal writes are synchronized and renamed in the same private directory, off the
window thread. The exact current and pending identities are compared before
mutation. Failed or ambiguous transitions preserve both copies. Recovery uses
the lifetime lock and an exact process birth witness, including the OS boot
identity. It does not infer a new binding or replay a prompt.

## Plan

1. Pin durable admission, binding and early child behaviour with caller-level
   tests through a real PTY.
2. Implement the private wrapper, journal and lifetime claim.
3. Exercise actual native Pi on an isolated disposable fixture and record
   checks. The desktop integration updates decision 60 after exercising the
   composed entry points and binds.

## Checks

Five focused desktop checks passed. They use the real desktop helper through a
native PTY. They cover delayed exec until grant, cancellation without exec,
contention, missing or invalid ownership records, journal reattachment, and an exact
restored binding after a stale generation was refused.

The product helper also started installed Pi 1.7.0 in an isolated PTY using a
disposable transcript, settings, and a deterministic localhost provider. It
held its lease before grant and across exec and native reload. The kernel
released the lease after Pi exited. A separate native probe saw the same
release after forced termination while a Bash tool subprocess had been active.

## Limits / non-goals

The follow-up wires the private gate into window entry points, the native
extension and keyboard admission. The current normal harness launch paths
still use their existing entry points.
