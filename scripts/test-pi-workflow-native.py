"""Run the native Pi workflow acceptance fixture with a loopback-only model.

Usage: python3 scripts/test-pi-workflow-native.py BUILD_BIN_DIR PI_BINARY origin|child|recover
"""

import hashlib
import json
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
assert case in {"origin", "child", "recover"}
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
        "pi" if case == "origin" else "claude",
        "--worktree",
        work,
        "--json",
    )["session"]
    if case == "origin":
        (root / f"origin-{parent}").touch()
        wait_for(lambda: listing()[parent].get("conversation"))
        assert ok("agent", "wait", parent, "--timeout", "10", "--json")["status"] == "done"
        assert len(calls) == 1
    previous_calls = len(calls)

    def workflow(*args, body=None, caller=parent):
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
        assert p.returncode == 0, (args, p.stdout, p.stderr)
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
    if case == "recover":
        control = {
            "version": 1,
            "request_id": "pi-recover",
            "expected_revision": reported["revision"],
        }
        recovered = workflow("recover", run, body=control, caller=child)
        assert recovered["run"] == run, recovered
        assert len(calls) == previous_calls + 1
        print("Pi child recovered its existing workflow without replay", flush=True)
        raise SystemExit(0)
    before = listing()[child]
    saved = before["conversation"]
    ok("agent", "stop", child, "--json")
    wait_for(lambda: not listing()[child]["tab"])
    app.terminate()
    app.wait(8)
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
