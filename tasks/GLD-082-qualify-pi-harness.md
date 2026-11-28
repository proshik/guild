---
id: GLD-082
title: Qualify Pi as a Guild terminal harness
kind: research
status: backlog
priority: 2
component: docs
depends_on: []
touches:
  - tasks/GLD-08[2-5]-*.md
  - docs/decisions.md
harness: any
reviews: {spec: 1, code: 0}
created: "2026-11-28"
---

## Goal

Establish the Pi CLI behavior Guild can rely on for native terminal tabs,
turn status and exact-session restore. Record results and revise the dependent
tasks before implementation starts. The design below is proposed pending
agreement and qualification.

## Acceptance

- [ ] Record the real Pi version tested and the supported version floor, with
      evidence for PTY startup, version detection, enhanced keys and paste,
      and loading a Guild-owned extension by absolute path in a disposable
      config and worktree. Record how Pi trust decisions affect launch and
      explicit extension loading.
- [ ] Verify how a startup prompt reaches Pi with multiline text, Unicode,
      leading dashes, leading at signs and slash commands. Identify which
      path preserves literal content without shell, file inclusion or
      command interpretation. Record when the first prompt is accepted and
      how launch failures are observed.
- [ ] Verify the existing Guild CLI discovery and caller provenance inside a
      Pi-launched process. Evaluate a scoped extension hook such as
      `before_agent_start` for adding Guild's `SESSION_PROMPT` while
      preserving Pi and project instructions. Record the safe injection
      path or the reason to defer it.
- [ ] Record the observed session identity and native OSC 7501 root events
      for startup, normal completion, retry, interruption, exit and any
      in-process session reload, switch or fork. Identify which evidence identifies a Guild
      launch and current turn, including with two terminals in one worktree.
      Verify that Guild already consumes the required status semantics.
      Inspect any OSC 7577 resume signal as evidence only and never execute
      a reported command. State which cases remain unverified.
- [ ] Identify how to find and reopen a session by exact ID and path, including
      a custom session or agent directory, a missing file, ambiguous ID prefixes,
      another worktree and Pi running outside Guild. Record what can reliably
      be checked for an existing writer before opening the same session.
- [ ] Record the go/no-go result for launch and status and for history and
      restore separately. Update the dependent tasks where evidence changes
      their acceptance, and resolve one independent spec review.

## Design

Start with Pi's interactive CLI in Guild's existing PTY and load a local
extension only for launches Guild owns. Qualify native OSC 7501 through
Guild's existing terminal observer as the source of turn status. Use the
extension for exact session binding and other launch evidence where needed.
Preserve Pi's native trust and input flows.
An isolated Pi CLI plus a local deterministic model endpoint, if supported,
can exercise the lifecycle without credentials or billable model calls.

## Plan

1. Run the real CLI with temporary config, session state and worktrees. Verify
   the launch, extension loading, trust and exact-resume behaviors first.
2. Capture sanitized lifecycle traces and a representative session file.
   Probe prompt edge cases and prove which signals distinguish a retry,
   a cancellation and completion.
3. Write the compatibility matrix here, including unsupported cases and the
   effect on GLD-083 to GLD-085. Resolve review feedback, then record any lasting
   rule in the decisions log or state here that none arose.

## Checks

Record the commands, Pi version and observed output. Use two PTYs in the same
worktree and a second disposable worktree. Include a missing or replaced
session file and a deliberately untrusted project.

## Limits / non-goals

Use isolated state and an offline fixture or local endpoint. Ask before any
paid model call. Keep throwaway probes outside the repository and use this
task file for evidence.

## Context

[Pi CLI](https://docs.pi.dev/latest/cli) ·
[Pi extensions](https://docs.pi.dev/latest/extensions) ·
[Pi sessions](https://docs.pi.dev/latest/sessions) ·
[Pi terminal integration](https://docs.pi.dev/latest/terminal-setup) ·
[Guild traps](../docs/traps.md)
