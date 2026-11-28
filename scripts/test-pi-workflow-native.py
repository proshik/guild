"""Run the native Pi workflow acceptance fixture with a loopback-only model.

Usage: python3 scripts/test-pi-workflow-native.py BUILD_BIN_DIR PI_BINARY origin|child|legacy|recover|origin-recover|origin-refusal|correction|correction-unknown [REVUST_PACKAGE_OR_WINCTL]
"""

import hashlib
import json
import os
import signal
import shlex
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

root = Path(tempfile.mkdtemp(prefix="gld093-live-", dir="/tmp")).resolve()
print(root, flush=True)
agent = root / "pi-agent"
work = root / "work"
bindir = root / "bin"
state = root / "state"
shell_dir = root / "shell"
for directory in (agent, work, bindir, state, shell_dir):
    directory.mkdir(mode=0o700)
target = Path(sys.argv[1]).resolve(strict=True)
case = sys.argv[3]
assert case in {
    "origin",
    "child",
    "legacy",
    "recover",
    "origin-recover",
    "origin-refusal",
    "correction",
    "correction-unknown",
}
pi_origin = case not in {"child", "legacy"}
correction_case = case in {"correction", "correction-unknown"}
calls = []


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["content-length"])))
        calls.append(data)
        (root / "calls.json").write_text(json.dumps(calls))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        try:
            for delta, finish in [
                ({"role": "assistant", "content": "FIXTURE_ANSWER"}, None),
                ({}, "stop"),
            ]:
                chunk = {
                    "id": "fixture",
                    "object": "chat.completion.chunk",
                    "created": 1,
                    "model": "guild-fixture",
                    "choices": [{"index": 0, "delta": delta, "finish_reason": finish}],
                }
                self.wfile.write(("data: " + json.dumps(chunk) + "\n\n").encode())
            self.wfile.write(b"data: [DONE]\n\n")
        except OSError:
            pass


server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
threading.Thread(target=server.serve_forever, daemon=True).start()
(agent / "models.json").write_text(
    json.dumps(
        {
            "providers": {
                "fixture": {
                    "api": "openai-completions",
                    "baseUrl": f"http://127.0.0.1:{server.server_port}/v1",
                    "apiKey": "local-fixture-key",
                    "models": [
                        {
                            "id": "guild-fixture",
                            "compat": {"supportsDeveloperRole": False},
                        }
                    ],
                }
            }
        }
    )
)
(agent / "extensions").mkdir()
fixture_extension = agent / "extensions" / "fixture-provenance.js"
fixture_extension.write_text(
    """
import {appendFileSync, existsSync, unlinkSync} from "node:fs";
import {join} from "node:path";
export default function(pi) {
  pi.on("input", async ({text}) => {
    const witness = join(process.env.HOME, "hold-correction");
    if (!text.startsWith("Correction for existing workflow") || !existsSync(witness)) return;
    appendFileSync(witness, "attempt\\n");
    await new Promise((resolve) => setTimeout(resolve, 4500));
    return { action: "handled" };
  });
  pi.on("session_start", () => {
    if (!process.env.GUILD_SESSION) return;
    appendFileSync(join(process.env.HOME, "provenance.jsonl"), JSON.stringify({
      session: process.env.GUILD_SESSION, pid: process.pid, argv: process.argv
    }) + "\n");
    const kickoff = join(process.env.HOME, "origin-" + process.env.GUILD_SESSION);
    const deadline = Date.now() + 15_000;
    const timer = setInterval(() => {
      if (Date.now() > deadline) clearInterval(timer);
      if (!existsSync(kickoff)) return;
      clearInterval(timer);
      unlinkSync(kickoff);
      pi.sendUserMessage("Workflow origin fixture");
    }, 100);
    timer.unref();
  });
}
""".replace('+ "\n"', '+ "\\n"')
)
(agent / "settings.json").write_text(
    json.dumps(
        {
            "defaultProvider": "fixture",
            "defaultModel": "guild-fixture",
            "retry": {"enabled": False},
            "quietStartup": True,
        }
    )
)
(work / "AGENTS.md").write_text("GLD093_PROJECT_MARKER\n")
(work / "witness").write_text("GLD093_FILE_CONTENT\n")
git_env = {
    "HOME": str(root),
    "PATH": "/usr/bin:/bin",
    "GIT_CONFIG_NOSYSTEM": "1",
    "GIT_CONFIG_GLOBAL": "/dev/null",
}
subprocess.run(["/usr/bin/git", "init", "--template=", "-q", work], env=git_env, check=True)
real_pi = Path(sys.argv[2]).resolve(strict=True)
(bindir / "pi").symlink_to(real_pi)
path = f"{bindir}:{target}:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"
for name in [".zshenv", ".zprofile", ".zshrc", ".zlogin"]:
    (shell_dir / name).write_text(f"export PATH={shlex.quote(path)}\n")
sandbox = root / "sandbox.sb"
sandbox.write_text(
    '(version 1)\n(allow default)\n(deny network-outbound (remote ip))\n(allow network-outbound (remote ip "localhost:*"))\n(deny process-exec (literal "/usr/bin/security"))\n'
)
env = {
    **git_env,
    "PATH": path,
    "SHELL": "/bin/zsh",
    "ZDOTDIR": str(shell_dir),
    "TMPDIR": str(root),
    "GUILD_STATE_DIR": str(state),
    "GUILD_NO_GLOBAL_HOOKS": "1",
    "PI_CODING_AGENT_DIR": str(agent),
    "CODEX_HOME": str(root / "empty-codex"),
    "CLAUDE_CONFIG_DIR": str(root / "empty-claude"),
    "XDG_CONFIG_HOME": str(root / "conf"),
    "XDG_DATA_HOME": str(root / "share"),
    "RUST_LOG": "warn",
}
(work / "task.md").write_text("Fixture contract\n")
subprocess.run(
    ["/usr/bin/git", "-C", work, "add", "task.md", "AGENTS.md", "witness"], env=git_env, check=True
)
subprocess.run(
    [
        "/usr/bin/git",
        "-C",
        work,
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "Fixture contract",
    ],
    env=git_env,
    check=True,
)
(state / "settings.json").write_text(json.dumps({"development_workflows": True}))
claude = bindir / "claude"
claude.write_text('#!/bin/sh\nif [ "$1" = --version ]; then echo 2.1.0; exit; fi\nexec /bin/sleep 180\n')
claude.chmod(0o755)
log = (root / "desktop.log").open("w")
app = subprocess.Popen(
    ["/usr/bin/sandbox-exec", "-f", str(sandbox), str(target / "guild-desktop")],
    cwd=work,
    env=env,
    stdout=log,
    stderr=log,
)
sock = root / f"guild-hooks-{app.pid}.sock"


def command(*args, text=None, timeout=12):
    return subprocess.run(
        [str(target / "guild"), *map(str, args)],
        cwd=work,
        env={**env, "GUILD_SOCKET": str(sock)},
        input=text,
        text=True,
        capture_output=True,
        timeout=timeout,
    )


def ok(*args, text=None):
    p = command(*args, text=text)
    assert p.returncode == 0, (args, p.returncode, p.stdout, p.stderr)
    return json.loads(p.stdout)


def listing():
    return {a["session"]: a for a in ok("agent", "list", "--json")["agents"]}


def wait_for(pred, secs=10):
    end = time.monotonic() + secs
    while time.monotonic() < end:
        if result := pred():
            return result
        time.sleep(0.15)
    raise AssertionError("timed out")


try:
    wait_for(lambda: sock.exists() or app.poll() is not None)
    assert app.poll() is None, (app.returncode, (root / "desktop.log").read_text())
    print("pid", app.pid, "socket", sock, flush=True)
    ok("worktree", "open", work, "--json")
    parent = ok(
        "session",
        "new",
        "--harness",
        "pi" if pi_origin else "claude",
        "--worktree",
        work,
        "--json",
    )["session"]
    if pi_origin:
        (root / f"origin-{parent}").touch()
        wait_for(lambda: listing()[parent].get("conversation"))
        assert ok("agent", "wait", parent, "--timeout", "10", "--json")["status"] == "done"
        assert len(calls) == 1
    previous_calls = len(calls)

    def workflow(*args, body=None, caller=parent, expect_gap=False):
        p = subprocess.run(
            [
                str(target / "guild"),
                "workflow",
                *args,
                "--json",
                *(["--from-file", "-"] if body else []),
            ],
            cwd=work,
            env={**env, "GUILD_SOCKET": str(sock), "GUILD_SESSION": caller},
            input=json.dumps(body) if body else None,
            text=True,
            capture_output=True,
            timeout=15,
        )
        if expect_gap is not None:
            assert (p.returncode != 0) == expect_gap, (args, p.stdout, p.stderr)
        return json.loads(p.stdout)["reply"]

    request = {
        "version": 1,
        "request_id": "pi-workflow",
        "expected_revision": 0,
        "origin": parent,
        "target": str(work),
        "selection": "task.md",
        "task": "@witness\nПривет $HOME `literal` /literal",
        "overrides": {
            "roles": {
                "designer": {
                    "label": "Designer",
                    "owner": "managed",
                    "harness": "pi",
                    "model": "fixture/guild-fixture",
                    "effort": "off",
                }
            },
            "steps": [
                {
                    "id": "contract",
                    "label": "Contract",
                    "action": "contract.prepare",
                    "role": "designer",
                    "depends_on": [],
                    "outcomes": ["contract"],
                }
            ],
            "outcomes": {"contract": {"validator": "contract", "required": True}},
            "skills": [],
            "corrections": [],
            "limits": {"review_calls": 0, "correction_rounds": 0},
        },
    }
    shipped = json.loads(
        (Path(__file__).resolve().parents[1] / "crates/session/assets/workflows/development.json").read_text()
    )
    for name in shipped["outcomes"]:
        if name != "contract":
            request["overrides"]["outcomes"][name] = {"required": False}
    if correction_case:
        overrides = request["overrides"]
        overrides["steps"].append(
            {
                "id": "plan-review",
                "label": "Review contract",
                "action": "review.request",
                "role": "reviewer",
                "depends_on": ["contract"],
                "outcomes": ["plan-review"],
            }
        )
        overrides["outcomes"]["plan-review"] = {"validator": "external_review", "required": True}
        overrides["corrections"] = [{"from": "plan-review", "to": "contract", "max_rounds": 1}]
        overrides["limits"] = {"review_calls": 1, "correction_rounds": 1}
    start = workflow("start", body=request)
    print("start", start.get("run"), flush=True)
    run = start["run"]

    def delivered():
        state = workflow("status", run)
        (root / "status.json").write_text(json.dumps(state, indent=2))
        return next(
            (
                r["observation"]
                for r in state["snapshot"]["events"]
                if (r.get("observation") or {}).get("operation") == "assignment_delivered"
            ),
            None,
        )

    event = wait_for(delivered, 20)
    child = event["session"]
    reply = ok("agent", "wait", child, "--timeout", "10", "--json")
    assert reply["status"] == "done", reply
    status = workflow("status", run, caller=child)
    runpath = work / ".guild" / "workflow-runs" / run
    prompt = (runpath / "artifacts" / "contract-assignment.md").read_text()
    assert len(calls) == previous_calls + 1 and calls[-1]["messages"][-1]["content"] == [
        {"type": "text", "text": prompt}
    ], len(calls)
    assert calls[-1]["model"] == "guild-fixture"
    argv = next(
        r["argv"]
        for r in map(json.loads, (root / "provenance.jsonl").read_text().splitlines())
        if r["session"] == child
    )
    assert argv[argv.index("--thinking") + 1] == "off"
    assert argv[argv.index("--model") + 1] == "fixture/guild-fixture"
    history = ok("agent", "read", child, "--json")
    assert "FIXTURE_ANSWER" in json.dumps(history), history
    print("Pi workflow delivery, selected model, status and history passed", flush=True)

    def digest(data):
        return hashlib.sha256(data).hexdigest()

    def compact(data):
        return json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode()

    checkout = Path(event["binding"]["cwd"])
    report = runpath / "artifacts" / "contract-report.md"
    report.write_text("Pi contract fixture inspected the retained note.\n")
    source = next(
        r["observation"]["checkout_source"]
        for r in status["snapshot"]["events"]
        if (r.get("observation") or {}).get("checkout_source")
    )
    contract = digest(
        compact(
            [
                "lightweight",
                "task.md",
                [
                    {
                        "path": "task.md",
                        "sha256": digest((checkout / "task.md").read_bytes()),
                    }
                ],
            ]
        )
    )
    proof = {
        "id": str(uuid.uuid4()),
        "producer": child,
        "contract": contract,
        "source": source,
        "scenario": "contract",
        "step": "contract",
        "tool": {
            "program": "/bin/test",
            "version": "macOS system test",
            "argv": ["test", "-s", "task.md"],
        },
        "observed_at_ms": int(time.time() * 1000),
        "artifacts": [{"path": str(report), "sha256": digest(report.read_bytes())}],
        "observation": {
            "kind": "contract",
            "exit_code": subprocess.run(["/bin/test", "-s", "task.md"], cwd=checkout).returncode,
            "schema": "lightweight-note",
        },
    }
    report_request = {
        "version": 1,
        "request_id": "pi-report",
        "expected_revision": status["revision"],
        "step": "contract",
        "outcome": "contract",
        "evidence": [proof],
    }
    reported = workflow("checkpoint", run, body=report_request, caller=child)
    assert any(
        (r.get("observation") or {}).get("operation") == "child_reported"
        for r in reported["snapshot"]["events"]
    )
    print("Pi child checkpoint persisted", flush=True)
    if correction_case:
        config = root / "review-config"
        profiles = config / "prompts" / "profiles"
        profiles.mkdir(parents=True)
        provider = config / "provider.py"
        provider.write_text(
            "#!/usr/bin/python3\n"
            "import json, sys\nsys.stdin.read()\n"
            "print(json.dumps({'findings': [{'file': 'task.md', 'line': 1, 'severity': 'major', "
            "'confidence': 100, 'title': 'Correct the fixture contract', 'body': 'Specify the local check.', "
            "'fix': 'Name the local check.', 'lenses': ['bugs']}]}))\n"
        )
        provider.chmod(0o700)
        (config / "config").write_text("profile = workflow-fixture\nstagger-delay = 0s\n")
        (profiles / "workflow-fixture.md").write_text(
            "---\ndescription: Deterministic findings\nmodel: codex/fixture:high\nagents:\n"
            "  - name: logic\n    lenses: [bugs]\n---\nInspect {{SCOPE}} with {{CONTEXT}} in {{WORKDIR}}.\n"
        )
        (config / "extensions.json").write_text(
            json.dumps(
                {
                    "version": 1,
                    "policy": {
                        "executors": {
                            name: {"executable": str(provider)} for name in ("claude", "codex", "opencode")
                        },
                        "budget": {"max_calls": 1},
                        "stages": {"synthesis": {"enabled": False}, "verify": {"enabled": False}},
                    },
                }
            )
        )
        accepted = workflow(
            "checkpoint",
            run,
            body={
                **report_request,
                "request_id": "parent-accept",
                "expected_revision": reported["revision"],
            },
        )
        review = workflow(
            "review",
            run,
            body={
                "version": 1,
                "request_id": "local-findings",
                "expected_revision": accepted["revision"],
                "step": "plan-review",
                "package": str(Path(sys.argv[4]).resolve(strict=True)),
                "config_dir": str(config),
                "profile": "workflow-fixture",
                "scope": "Inspect task.md",
                "allowance": 1,
            },
        )

        def findings():
            state = workflow("status", run)
            return (
                state
                if any(
                    (row.get("job") or {}).get("state") == "exited"
                    and (row.get("result") or {}).get("archive", {}).get("classification") == "findings"
                    for row in state["snapshot"]["reviews"]
                )
                else None
            )

        reviewed = wait_for(findings, 25)
        control = {
            "version": 1,
            "request_id": "pi-correction",
            "expected_revision": reviewed["revision"],
            "attempt": review["attempt"],
        }
        hold = root / "hold-correction"
        if case == "correction-unknown":
            hold.touch()

        def reserve_correction():
            control["expected_revision"] = workflow("status", run)["revision"]
            reply = workflow("retry", run, body=control, expect_gap=None)
            if reply["kind"] == "gap":
                assert reply["message"] == "workflow.correction: stale expected revision", reply
                return None
            return reply

        corrected = wait_for(reserve_correction)

        def delivered_correction():
            state = workflow("status", run)
            return any(
                (event.get("observation") or {}).get("stage")
                == ("unknown" if case == "correction-unknown" else "observed")
                and (event.get("observation") or {}).get("correction") == corrected["attempt"]
                for event in state["snapshot"]["events"]
            )

        wait_for(delivered_correction, 15)
        if case == "correction-unknown":
            assert workflow("retry", run, body=control)["attempt"] == corrected["attempt"]
            current = workflow("status", run)
            refusal = workflow(
                "retry",
                run,
                body={
                    **control,
                    "request_id": "pi-correction-again",
                    "expected_revision": current["revision"],
                },
                expect_gap=True,
            )
            assert "never replay" in refusal["message"], refusal
            assert hold.read_text() == "attempt\n"
            assert len(calls) == previous_calls + 1
            print("Pi correction with an unknown result stayed reserved and never replayed", flush=True)
            raise SystemExit(0)
        assert ok("agent", "wait", child, "--timeout", "10", "--json")["status"] == "done"
        repeated = workflow("retry", run, body=control)
        assert repeated["attempt"] == corrected["attempt"]
        assert len(calls) == previous_calls + 2
        assert "Correction for existing workflow" in str(calls[-1]["messages"][-1]["content"])
        assert listing()[child]["conversation"] == event["binding"]["conversation"]
        print("Pi correction reached the exact conversation once and replay returned its receipt", flush=True)
        raise SystemExit(0)
    if case in {"recover", "origin-recover", "origin-refusal"}:
        stopped_origin = case != "recover"
        if stopped_origin:
            original = listing()[parent]
            provenance = [json.loads(line) for line in (root / "provenance.jsonl").read_text().splitlines()]
            origin_pid = next(row["pid"] for row in provenance if row["session"] == parent)
            os.kill(origin_pid, signal.SIGTERM)
            wait_for(lambda: listing()[parent]["exited"])
            if case == "origin-refusal":
                journal = state / "pi-ownership" / parent / "owner.json"
                journal.rename(journal.with_suffix(".saved-fixture"))
        control = {
            "version": 1,
            "request_id": "pi-recover",
            "expected_revision": reported["revision"],
        }
        if stopped_origin:
            ok("worktree", "open", checkout, "--json")
            # The isolated standard-size window shows the assigned child's Process button here.
            winctl = str(Path(sys.argv[4]).resolve(strict=True))
            subprocess.run(
                [winctl, "shot", str(app.pid), str(root / "process-before-recovery.png")],
                check=True,
                timeout=12,
            )

            def recovery_requested():
                current = workflow("status", run, caller=child)
                return any(
                    ((event.get("request") or {}).get("context") or {}).get("operation") == "origin_recovery"
                    for event in current["snapshot"]["events"]
                )

            for _ in range(3):
                if recovery_requested():
                    break
                subprocess.run([winctl, "click", str(app.pid), "493", "53"], check=True, timeout=12)
                try:
                    wait_for(recovery_requested, 2)
                    break
                except AssertionError:
                    continue
            assert recovery_requested(), "the window did not admit the Process navigation gesture"
        else:
            recovered = workflow("recover", run, body=control)
            assert recovered["run"] == run, recovered

        def observed_recovery():
            view = workflow("status", run, caller=child)
            return next(
                (
                    event["observation"]["recovery"]
                    for event in view["snapshot"]["events"]
                    if (event.get("observation") or {}).get("operation") == "recovery_observed"
                ),
                None,
            )

        observation = wait_for(observed_recovery)
        if case == "origin-refusal":
            assert observation["phase"] == "recovery_gap" and not observation["resume_attempted"], observation
            assert "no sealed managed Pi conversation" in observation["reason"], observation
            retained = listing()[parent]
            assert retained["tab"] and retained["exited"]
            assert retained["conversation"] == original["conversation"]
            assert retained["pi_session_file"] == original["pi_session_file"]
            assert len(calls) == previous_calls + 1
            print("Pi restore refused an unqualified lease and preserved the stopped pane", flush=True)
            raise SystemExit(0)
        assert observation["phase"] == ("resume_launched" if stopped_origin else "origin_live_reused"), (
            observation
        )
        if stopped_origin:
            wait_for(lambda: listing()[parent]["pi_session_file"] != original["pi_session_file"])
            assert listing()[parent]["conversation"] == original["conversation"]
            assert observation["pi_owner"]["pid"] > 0
            current = workflow("status", run)
            inspection = workflow(
                "reconcile",
                run,
                body={
                    "version": 1,
                    "request_id": "inspect-pi-owner",
                    "expected_revision": current["revision"],
                    "assessment": None,
                },
            )
            assessment = inspection["snapshot"]["reconciliation"]
            assert assessment["clear"], assessment["blockers"]
            reconciled = workflow(
                "reconcile",
                run,
                body={
                    "version": 1,
                    "request_id": "acknowledge-pi-owner",
                    "expected_revision": inspection["revision"],
                    "assessment": assessment["fingerprint"],
                },
            )
            assert any(
                (row.get("observation") or {}).get("operation") == "parent_reconciled"
                for row in reconciled["snapshot"]["events"]
            )
        else:
            retried = workflow("recover", run, body=control)
            assert retried["attempt"] == recovered["attempt"]
        assert len(calls) == previous_calls + 1
        print("Pi child recovered its existing workflow without replay", flush=True)
        raise SystemExit(0)
    before = listing()[child]
    saved = before["conversation"]
    ok("agent", "stop", child, "--json")
    wait_for(lambda: not listing()[child]["tab"])
    if case == "legacy":
        app.kill()
    else:
        app.terminate()
    app.wait(8)
    if case == "legacy":
        journal = state / "pi-ownership" / child / "owner.json"
        journal.rename(journal.with_suffix(".saved-fixture"))
    app = subprocess.Popen(
        ["/usr/bin/sandbox-exec", "-f", str(sandbox), str(target / "guild-desktop")],
        cwd=work,
        env=env,
        stdout=log,
        stderr=log,
    )
    sock = root / f"guild-hooks-{app.pid}.sock"
    wait_for(lambda: sock.exists() or app.poll() is not None)
    assert listing()[child]["conversation"] == saved and not listing()[child]["tab"]
    assert "FIXTURE_ANSWER" in json.dumps(ok("agent", "read", child, "--json"))
    retry = command("session", "resume", child, "--json")
    if case == "legacy":
        assert retry.returncode and "Pi ownership journal is missing" in retry.stdout, retry.stdout
        assert listing()[child]["conversation"] == saved and not listing()[child]["tab"]
        assert workflow("status", run, caller=child)["revision"] == reported["revision"]
        assert len(calls) == previous_calls + 1
        print("Unqualified retained Pi file stayed readable and could not restart the workflow", flush=True)
        raise SystemExit(0)
    assert retry.returncode == 0, (retry.stdout, retry.stderr)

    def restored_generation():
        current = listing()[child]
        path = current.get("pi_session_file")
        return current if current["tab"] and path and path != before["pi_session_file"] else None

    restored = wait_for(restored_generation)
    assert restored["conversation"] == saved
    repeated = workflow("checkpoint", run, body=report_request, caller=child)
    assert repeated["attempt"] == reported["attempt"]
    kept = workflow("status", run, caller=child)
    assert any(
        (r.get("observation") or {}).get("operation") == "child_reported" for r in kept["snapshot"]["events"]
    )
    assert len(calls) == previous_calls + 1
    assert sum(a.get("conversation") == saved for a in listing().values()) == 1
    print(
        "Restart restored the same child conversation and report without replay",
        flush=True,
    )
finally:
    if app.poll() is None:
        app.terminate()
        app.wait(8)
    server.shutdown()
    server.server_close()
    log.close()
