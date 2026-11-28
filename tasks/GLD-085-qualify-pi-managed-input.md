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
task only if it qualifies.

## Acceptance

- [x] For a stopped task, either demonstrate that the exact conversation can
      receive one literal startup prompt after ownership and stopped-state
      checks, or record evidence that the capability remains unavailable.
      Distinguish process start, prompt submission and observed turn start,
      including when the reply to the caller is lost.
- [x] For live send, either demonstrate a structured Pi-side path that
      can submit to the exact current conversation and reject changed input,
      or record that the capability remains unavailable. Cover an existing
      draft, active turn, retry, permission or trust prompt, question,
      composer focus change and session replacement before delivery.
- [x] Document the error and recovery contract for caller authorization,
      request IDs, duplicate requests, cancel, exits and indeterminate
      delivery. A lost acknowledgement may leave delivery unknown and
      visible through the original receipt. Recovery does not replay text.
- [x] Resolve one independent spec review. Record unsupported cases as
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

## Findings

| Capability | Decision | Blocking evidence |
| --- | --- | --- |
| Prompt-bearing restore of a stopped task | No-go on Pi 1.7.0 | Exact reopen and literal input after session binding worked with a single controlled holder. A second independent Pi process simultaneously opened the same session file and ID. Guild cannot establish exclusive ownership with the available Pi interfaces. |
| Structured send to an open Pi TUI | No-go on Pi 1.7.0 | The extension admitted input while a native picker or an extension dialog had focus and after a user had started a new draft. The public API offers neither an atomic conditional submit nor a correlated acceptance receipt. |

### Real Pi probes

Ran Pi 1.7.0 on macOS arm64 in independent PTYs with disposable home,
agent directory, worktree and session storage. A local OpenAI-compatible
model fixture recorded request bodies and returned deterministic SSE. It
also provided a single transient 429 and a slow response for cancellation.
No external model, real credentials or persistent Pi configuration were used.

The TUI invocation used `--offline --no-mcp --model fixture/guild-fixture
--session-dir <scratch> --extension <absolute-fixture-extension>`, with
`--no-approve` for the normal probe and no trust override for the trust
probe. The extension polled a temporary request file. It checked the
expected session ID, `isIdle()`, `hasPendingMessages()`, `getEditorText()`
and whether a custom editor was installed, then called
`sendUserMessage(text, { expandPromptTemplates: false })`. PTY input was
used to reproduce human actions in Pi. The structured call carried the
test prompts.

| Scenario | Observed result |
| --- | --- |
| Default editor and literal input | The extension returned `undefined` before `before_agent_start`. The model received the exact multiline text `/probe-question\n@witness literal é` once, with no slash command dispatch or file attachment. |
| Existing draft and custom editor | The default editor reported the existing draft and the guard refused. The public API reported the fixture custom editor and the guard refused it as well. |
| Draft changes after the check | An asynchronous Pi input hook held the prompt in preflight for 550 ms. The user typed a new draft during the gap. The hook observed the new draft and Pi still started the requested turn. |
| Question, permission and focus | Pi's extension question and confirmation reported OSC 7501 Blocked. The built-in `/model` picker changed focus without a Blocked report in this run. In all three cases the guard saw idle, no pending messages, an empty editor and no custom editor. The model received the prompts while those surfaces were open. |
| Native trust | With an untrusted fixture project extension and no trust flag, Pi emitted `project_trust` and OSC Blocked before it bound a session. The candidate had no session authority. |
| Active turn and retry | The guard refused a second request while the turn retried a 429. The fixture received two model attempts for the original prompt, followed by one settled event. |
| Cancel and session replacement | Escape during a pending model response produced `agent_settled(aborted=true)`. The reservation prevented a retry of the same key. After `/new` bound a different session ID, the guard refused a request carrying the old ID. |
| Stopped restore | After normal exit, `--session <absolute-file>` rebound the original disposable session ID and file in the original worktree. One literal prompt sent after binding arrived and settled. A second independent PTY later bound the same file and ID while the first was still open. The test did not have both processes append. |
| Lost response and restart | A scratch file persisted the request key before dispatch. With no caller-visible acknowledgement, the fixture refused reuse of the same key with changed text both after the original turn and after reopening the exact session. A separate reservation simulated stopping before dispatch, then a normal process restart. Its key was refused even though no model request had been made. |

The stopped result depends on controlling all holders. GLD-082 also found
that Pi can replace a missing session file with a new conversation, reopen
the wrong one from a partial ID, or change to a transcript's original
worktree. An exact ID, existing canonical file and original worktree are
prerequisites. An external Pi process can open the same file despite a
Guild-local guard. A process census can report known holders, and the
macOS launcher can conceal the session arguments from that census.
[GLD-082](GLD-082-qualify-pi-harness.md)

### Public API and acknowledgement limits

The installed 1.7.0 extension implementation reads editor text from the
core editor. The follow-up probe below sampled TUI focus through a
widget. `isIdle()` and
`hasPendingMessages()` cover agent and queue activity. Before dispatch,
Pi awaits input hooks and auth in `AgentSession.prompt()`. A check at the
extension boundary cannot guard changes through that interval. OSC and
turn settlement supply separate observations of activity. A structured
operation in Pi would need to validate the current runtime, conversation
and active branch, focused composer, draft revision and interactions at
the point of admission. It would also need to correlate its result and
turn start to the request ID.
[Pi extensions](https://docs.pi.dev/latest/extensions)

RPC exposes agent state and a correlated prompt response with a
disposition. It runs as a separate Pi mode without the native TUI focus
and editor. An isolated Pi 1.7.0 RPC run used
`--mode rpc --no-session --offline --no-mcp --no-extensions` with its own
local fixture. Sending the same ID and literal prompt twice, once after
each preceding turn settled, returned `started` twice and made two model
requests. The RPC request ID correlates responses.
[Pi RPC commands](https://docs.pi.dev/latest/rpc-commands)

Process creation, the extension's `session_start` binding, the structured
call returning, the `before_agent_start` event, the local model request
and settlement were distinct observations. The scratch run attributed
lifecycle events to a prompt using controlled timing and unique text.
The extension call did not return a request-bound acceptance token. A
visible turn start alone cannot prove which request ran in a live TUI
where a person can submit too.

### Focus sampling and abort probe

A second Pi 1.7.0 PTY run used disposable state and the same localhost
model fixture. A `ctx.ui.setWidget` factory received the public TUI object.
The fixture captured `getFocusedComponent()` while the default composer
was known to be focused, then compared object identity before submitting
and in its `before_agent_start` handler. The handler called `ctx.abort()`
if it detected a changed draft or focus. This identified the default
composer in the fixture. The sample itself did not establish composer
identity across arbitrary extensions or editor replacements.
[Pi extension widgets](https://docs.pi.dev/latest/extensions#widgets-status-and-footer)

| Scenario | Observed result |
| --- | --- |
| Picker open before submission | The focused component differed from the sampled composer. The initial guard refused and Pi made no model request. |
| Draft changes during an input hook | The guard saw new draft text in `before_agent_start` and called `ctx.abort()`. Pi emitted `agent_start`, persisted the submitted text in the transcript and settled with `aborted=true`. It made no model request for that turn. |
| Draft changes after the guard passes | A separately loaded extension awaited inside a later `before_agent_start` handler. The user typed a draft during that wait. Pi sent the prompt anyway and settled normally. The single model request also included the previously aborted prompt as history. |

Focus sampling improves the initial check. Pi had already accepted the
prompt into history when the startup abort suppressed the immediate
model request. The later hook shows that focus or draft can still change
after the final check. Live send requires atomic admission and a
request-bound receipt.

### Error and recovery contract

Any later candidate has to go through Guild's continuation authorization
and receipt store. An external operator or an authorized open non-task
session can act as controller. The window resolves the caller and owns
the target task and runtime check. Stopped delivery requires no live holder,
including outside Guild. Live delivery requires the exact runtime
generation and admission by Pi. The workflow-owned path has its own
authority.

Bind the durable receipt to the controller, target, request ID and immutable
delivery descriptor. Persist the reservation before any side effect. An
identical retry returns the original receipt, while a changed descriptor
under the same ID is a conflict. Record process creation, submission and
observed turn start separately. A proven failure to create a process can
be recorded as such. Cancellation after a start and ordinary exit
preserve the delivery evidence already recorded. An exit or storage
failure before conclusive evidence leaves the outcome uncertain.

After a lost reply, the authorized caller looks up the original receipt
using the same ID. An unresolved reservation or unobserved delivery blocks
overlapping attempts for the task or conversation, even after restart.
The user can inspect the Pi tab or transcript. No recovery path resends
the text. The temporary key journal demonstrated one-way reservation only.
The full Guild authorization and receipt flow, concurrent journal writers,
abrupt crash, power-loss durability and exact cause attribution for a
concurrent human turn were outside the probe.
[Guild continuation ledger](../crates/session/src/resume_handoff.rs) ·
[Window admission](../crates/desktop/src/root/resume_handoff.rs)

The existing generic Guild ledger tests passed with
`cargo test -p guild-session --test all 'resume_handoff::' -- --test-threads=1`
(12 passed, 1 ignored fixture whose wrapper passed). They cover durable
reservation, duplicates, restart after uncertain delivery, corrupt storage,
caller-scoped lookup and replay refusal. The Pi probes used a separate journal.

### Follow-up

One independent spec review confirmed both no-go decisions. It clarified
that the stopped probe submitted after binding and that the reply-loss
probe reused a key with different text.

Neither path qualified for an implementation task. Revisit stopped restore
when Pi exposes an enforceable session writer lease or an equivalent
ownership mechanism. Revisit live send when Pi exposes conditional native
TUI submission with request-bound acceptance. Decision 60 already requires
separate qualification. This research adds no lasting rule.
[Decision 60](../docs/decisions.md)

## Limits / non-goals

Keep `guild agent send` and prompt-bearing continuation unavailable for Pi
until a qualified implementation ships. A generic PTY key injection, an RPC or
ACP UI and workflow automation are outside this research.

## Context

[Pi extensions](https://docs.pi.dev/latest/extensions) ·
[Pi RPC](https://docs.pi.dev/latest/rpc) · [Guild traps](../docs/traps.md) ·
[GLD-083](GLD-083-launch-and-track-pi.md) ·
[GLD-084](GLD-084-pi-history-and-restore.md)
