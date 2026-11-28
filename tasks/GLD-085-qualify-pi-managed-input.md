---
id: GLD-085
title: Qualify managed continuation and live input for Pi
kind: research
status: backlog
priority: 3
component: docs
depends_on: [GLD-084]
touches:
  - tasks/GLD-085-qualify-pi-managed-input.md
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 0}
created: "2026-11-28"
---

## Goal

Decide, with evidence from the real Pi CLI, whether Guild can safely offer
prompt-bearing restore of a stopped task or send text to an already open
Pi TUI. Each capability gets its own go/no-go decision and implementation
task only if it qualifies. The candidate approaches below are proposed
pending agreement.

## Acceptance

- [ ] For a stopped task, either demonstrate that the exact conversation can
      receive one literal startup prompt after ownership and stopped-state
      checks, or record evidence that the capability remains unavailable.
      Distinguish process start, prompt submission and observed turn start,
      including when the reply to the caller is lost.
- [ ] For live send, either demonstrate a structured Pi-side path that
      can submit to the exact current conversation and reject changed input,
      or record that the capability remains unavailable. Cover an existing
      draft, active turn, retry, permission or trust prompt, question,
      composer focus change and session replacement before delivery.
- [ ] Document the error and recovery contract for caller authorization,
      request IDs, duplicate requests, cancel, exits and indeterminate
      delivery. A lost acknowledgement may leave delivery unknown and
      visible through the original receipt. Recovery does not replay text.
- [ ] Resolve one independent spec review. Record unsupported cases as
      such. Draft dependent implementation tasks only for paths that pass
      the stated checks, with acceptance and a distinct user-facing scope.

## Design

Reuse the managed continuation authorization, exact runtime ownership and
durable delivery receipts. Evaluate an extension-mediated structured submit
within the native Pi TUI if the documented API can establish readiness and
submit atomically. Pi's RPC is a reference for the primitives to look for.
The end of the current turn establishes neither the next prompt's acceptance
nor an empty composer.

## Plan

1. Verify the stopped path through a real isolated CLI and literal prompt
   probes. Record which steps offer durable evidence.
2. Compare Pi's extension and RPC interfaces. Prototype only the smallest
   unprivileged structured input check that could work in Guild-owned TUI
   sessions, using temporary files and an isolated CLI.
3. Test refusal and recovery cases. Document results, resolve review feedback
   and draft any qualified follow-on. Record lasting rules in the decisions
   log or state here that none arose.

## Checks

Run with disposable state and a local deterministic model endpoint if
supported. Test repeated request IDs, lost replies, restart after uncertain
delivery, a user typing concurrently and a replaced session. Record the
observed real Pi behavior and mark any scenario that could not be verified.

## Limits / non-goals

Keep `guild agent send` and prompt-bearing continuation unavailable for Pi
until a qualified implementation ships. A generic PTY key injection, an RPC or
ACP UI and workflow automation are outside this research.

## Context

[Pi extensions](https://docs.pi.dev/latest/extensions) ·
[Pi RPC](https://docs.pi.dev/latest/rpc) · [Guild traps](../docs/traps.md)
