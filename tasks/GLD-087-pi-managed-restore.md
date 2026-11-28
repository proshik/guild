---
id: GLD-087
title: Stage private same-conversation Pi restoration
kind: feature
status: backlog
priority: 1
component: session
depends_on: [GLD-084]
touches:
  - crates/session/src/history/pi.rs
  - crates/session/src/history/pi/managed.rs
  - crates/session/tests/all/main.rs
  - crates/session/tests/all/pi_managed_restore.rs
harness: codex
reviews: {spec: 1, code: 2}
created: "2026-11-28"
---

## Goal

Preserve the exact conversation, selected branch and complete Pi tree when
Guild reopens a conversation already owned by its private session store.

## Acceptance

- [x] Validate the old private path, exact UUID, canonical worktree, and
      durable last leaf and byte/identity seal before staging. Reject ambiguous, invalid,
      replaced and incomplete input or a snapshot over 64 MiB.
- [x] Stage byte-for-byte in an exclusive new generation, with private
      permissions. Preserve the previous file. Discard unreserved stages.
- [x] A reserved stage survives abandonment. Before changing the current
      binding require an exact first binding from the intended new runtime,
      byte-for-byte staged contents, and unchanged source/staged identities.
- [x] Prove native Pi 1.7.0 reopens the selected context and retains every
      branch while an independent writer on the previous path stays isolated.

## Design

The desktop supplies the stopped runtime's durable identity and last leaf,
and holds its own lifecycle lease while staging, launching and binding.
The native extension must durably mark non-appending tree changes with a plain
`custom` entry before it can record eligibility. Pi's standard loader selects
the final append. For a branch already containing later appends, the observed
leaf names the latest append. If the durable evidence and final entry disagree
after a crash, refuse the restore. Existing Pi stores provide read-only
history and no managed ownership or leaf evidence.

A managed checkpoint seals the file identity and bounded file contents
at the observed leaf. The transcript and its directory are synchronized
before the journal publishes that seal. A later checkpoint on that file must extend the same
inode's sealed bytes. A pre-staging rewrite, unlink, or unacknowledged append
does not become the saved state merely because the UUID and leaf still match.
Tree validation checks message and context-edit essentials used by Pi and
preserves extension-specific payload variants.

The session crate stages the entire JSONL tree beneath the Guild-managed
private store. Every prospective runtime gets a new directory. The old
snapshot is never the destination of a resumed writer. An unreserved stage
is removed on drop. The prospective runtime is not startable until the
directory and file have been synchronized and the transition descriptor
can be persisted by the caller. A candidate that may be in use after a crash
must be retained; cleanup is a desktop action after proving the child is
stopped and the candidate was never committed.

The desktop transaction keeps the previous binding authoritative until the
intended launch publishes its first attested binding. Before any input is
enabled, it compares the candidate's data and opened file identity, checks
the retired source stayed unchanged, and commits a compare-and-swap against
the old durable binding. A failed proof, a child that cannot be accounted for,
or an ambiguous commit preserves the candidate and blocks another activation
until recovery. No path replays a prompt. This task supplies the data and
checks for the transaction. The desktop owns the child.

An explicit native session directory scopes the normal Pi resume picker.
The storage boundary covers Guild and ordinary Pi launches. Another
same-account program with the active path can open the same file. Stock Pi even includes its directory in the resume command. Native
extensions allowed to switch files need a guard against leaving the runtime's
private directory. Do not expose its uncommitted directory as a resumable entry.

## Plan

1. Exercise selection and private generations in disposable, real Pi.
2. Test exact copy, source evidence, stage lifecycle and binding admission
   through the session crate, then implement them.
3. Review the foundation and verify project checks. The shipping desktop
   transaction can update decision 60 once its lease, binding and recovery
   are proven end to end.

## Checks

Real Pi 1.7.0 on macOS, independent PTYs, disposable state and a localhost
OpenAI-compatible fixture. Select an older reply after two turns, append a
plain leaf marker via `session_tree`, close, stage the full JSONL and open it
with native `--session` and `--session-dir`. Confirm the new process has the
same UUID and selected context, the complete tree survives, and a simultaneous
Pi writer to the old path cannot write to the new file. Passed using the
public session crate API with its reservation serialized and read back before
binding verification. The new model request contained the selected context
and the new prompt. The remaining branch stayed in the copied transcript and
neither writer's new turn appeared in the other writer's file.

The lifetime probe acquired a private lock in the spawned PTY child,
cleared close-on-exec on that descriptor, and executed the installed Pi
launcher. The running Pi and its `/reload` held the lock and the kernel
released it after exit. Guild's PTY library closes extra descriptors before
the first exec, so the desktop integration has to acquire the lock in a
wrapper after that cleanup.

The five public restoration tests and the existing Pi history tests passed.
Session crate Clippy with all targets and warnings denied passed. The full
desktop integration and GUI/CLI checks belong to the follow-up.

## Limits / non-goals

This task is a headless foundation. The desktop runtime lease, durable
transition journal, native extension changes, workflow selection and any
visual changes require their own integration and live checks. Existing
external files are never restored in place by this path. No global Pi
configuration, provider credentials or external publication.

## Context

[Pi extension API](https://docs.pi.dev/latest/extensions) ·
[Pi CLI](https://docs.pi.dev/latest/cli) ·
[GLD-084](GLD-084-pi-history-and-restore.md)
