#!/usr/bin/python3
import json
import os
import pathlib
import re
import socket
import sys
import time
import uuid

kind = pathlib.Path(sys.argv[0]).name
args = sys.argv[1:]
if args == ["--version"]:
    print(f"{kind} 99.0.0")
    sys.exit(0)

cwd = pathlib.Path.cwd()
assert (cwd / ".owned-gld-012-fixture").is_file()
if kind == "opencode" and args[:2] == ["session", "export"]:
    assert args[3:] == ["--standalone"]
    history = json.loads((cwd / ".fixture-opencode-history").read_text())
    assert history["info"]["id"] == args[2]
    print(json.dumps(history))
    sys.exit(0)

session = os.environ["GUILD_SESSION"]
runtime = os.environ["GUILD_RUNTIME"]
resuming = False


def option(name):
    return args[args.index(name) + 1]


def send(path, payload, http=False):
    body = json.dumps(payload).encode()
    if http:
        body = (b"POST /hook HTTP/1.1\r\nContent-Length: " + str(len(body)).encode()
                + b"\r\n\r\n" + body)
    else:
        body += b"\n"
    with socket.socket(socket.AF_UNIX) as link:
        link.settimeout(3)
        link.connect(path)
        link.sendall(body)
        return link.makefile("rb").readline().strip()


def hook(**fields):
    fields.update(guild_session=session, guild_runtime=runtime)
    response = send(os.environ["GUILD_HOOK_SOCKET"], fields, http=True)
    assert b" 204 " in response, response


if kind == "claude":
    assert args.count("--ide") == 1 and int(os.environ["CLAUDE_CODE_SSE_PORT"]) > 0
    resuming = "--resume" in args
    conversation = option("--resume" if resuming else "--session-id")
    assert pathlib.Path(option("--settings")).is_file()
    directory = pathlib.Path(os.environ["HOME"]) / ".claude" / "projects" / "fixture"
    history = directory / f"{conversation}.jsonl"
    if resuming:
        assert history.is_file()
    else:
        directory.mkdir(parents=True, exist_ok=True)
        history.write_text(json.dumps({"type": "user", "cwd": str(cwd), "sessionId": conversation,
                                      "message": {"role": "user", "content": "fixture"}}) + "\n")
    hook(session_id=conversation, hook_event_name="SessionStart")
elif kind == "codex":
    assert "--no-daemon" in args
    resuming = "resume" in args
    conversation = option("resume") if resuming else str(uuid.uuid4())
    directory = pathlib.Path(os.environ["CODEX_HOME"]) / "sessions" / "2026" / "12" / "25"
    directory.mkdir(parents=True, exist_ok=True)
    rollout = directory / f"rollout-fixture-{conversation}.jsonl"
    if resuming:
        assert rollout.is_file()
    else:
        rollout.write_text(json.dumps({"type": "session_meta", "payload": {
            "id": conversation, "cwd": str(cwd), "source": "cli",
        }}) + "\n")
    hook(session_id=session, hook_event_name="SessionStart", codex_session=conversation,
         transcript_path=str(rollout))
elif kind == "opencode":
    assert "--standalone" in args
    resuming = "--session" in args
    conversation = option("--session") if resuming else f"ses_{uuid.uuid4().hex}"
    history = cwd / ".fixture-opencode-history"
    if resuming:
        assert json.loads(history.read_text())["info"]["id"] == conversation
    else:
        history.write_text(json.dumps({"info": {"id": conversation, "directory": str(cwd)}, "messages": []}))
    hook(session_id=session, oc_session=conversation, opencode_event="session")
elif kind == "pi":
    extension = pathlib.Path(option("--extension")).read_text()
    config = json.loads(re.search(r"^const launch = (.*);$", extension, re.M)[1])
    conversation = option("--session-id")
    file = pathlib.Path(option("--session-dir")) / f"{conversation}.jsonl"
    report = {"generation": 1, "id": conversation, "cwd": str(cwd), "file": str(file)}
    receipt = str(uuid.uuid4())
    assert send(config["bindingSocket"], dict(report, event="bind", leaf="", receipt=receipt)) == receipt.encode()
    report.update(pid=os.getpid(), sequence=1, turn=0)
    hook(pi_event=dict(report, event="bind"))
else:
    raise AssertionError(kind)

prompt = option("--") if "--" in args else None
suffix = "-startup" if prompt is not None else "-resumed" if resuming else ""
marker = cwd / f".gld012-{kind}{suffix}.json"
if "GUILD_SERVER_ROUTE" in os.environ:
    assert "GUILD_SOCKET" not in os.environ
    if os.environ.get("GUILD_MANAGED_SERVER_FIXTURE"):
        (cwd / f".route-{session}").write_text(os.environ["GUILD_SERVER_ROUTE"])
with marker.open("x") as output:
    json.dump(dict(pid=os.getpid(), conversation=conversation, runtime=runtime, prompt=prompt), output)
print(f"GLD-012 {kind}: pid={os.getpid()} conversation={conversation}", flush=True)
if (kind == "opencode" and not resuming and prompt is None
        and os.environ.get("GUILD_MANAGED_SERVER_FIXTURE")
        and os.environ.get("GUILD_COMMON_FIXTURE") == "0"):
    import termios
    import tty

    saved = termios.tcgetattr(0)
    tty.setraw(0)
    try:
        os.write(1, b"\x1b[?2031h\x1b]11;?\x07")
        with (cwd / ".fixture-colours").open("xb", buffering=0) as answers:
            for sample in (b"\x1b]11;rgb:ffff/ffff/ffff\x07", b"\x1b[?997;1n", b"\x1b[?997;2n"):
                remaining = len(sample)
                while remaining:
                    chunk = os.read(0, remaining)
                    assert chunk
                    answers.write(chunk)
                    remaining -= len(chunk)
        os.write(1, b"\x1b[?2031l")
    finally:
        termios.tcsetattr(0, termios.TCSANOW, saved)
if kind == "codex" and prompt is not None:
    until = time.monotonic() + 10
    while not (cwd / ".fixture-startup-turn").exists():
        assert time.monotonic() < until
        time.sleep(.01)
    turn = str(uuid.uuid4())
    hook(session_id=session, hook_event_name="Stop", codex_session=conversation,
         transcript_path=str(rollout), turn_id=turn)
    with rollout.open("a") as output:
        for event in ("task_started", "task_complete"):
            output.write(json.dumps({"type": "event_msg", "payload": {
                "type": event, "turn_id": turn,
            }}) + "\n")
    os.execve("/bin/sh", ["codex", "-c", r"""
stty -echo
printf '\033[?2004h\033]7501;state=done\007'
while IFS= read -r line; do printf '%s\n' "$line" >> .gld012-codex-live; done
"""], os.environ)
if kind == "claude" and resuming and os.environ.get("GUILD_MANAGED_SERVER_FIXTURE"):
    while not (cwd / ".fixture-detached-exit").exists():
        time.sleep(.01)
    print("\033]7501;state=working\007\033]7501;state=done\007claude-final-output", flush=True)
    sys.exit(7)
if kind == "claude" and prompt is not None:
    print("\033[?2004h\033]7501;state=working\007\033]7501;state=done\007", end="", flush=True)
for line in sys.stdin:
    if kind == "claude" and prompt is not None:
        with (cwd / ".sent").open("a") as out:
            out.write(line)
        print("\033]7501;state=working\007", end="", flush=True)
        while not (cwd / ".ask-question").exists():
            time.sleep(.01)
        print("\033]7501;state=blocked:kind=question\007", end="", flush=True)
    if kind == "pi" and line.strip() == "exit":
        print("pi-final-output", flush=True)
        sys.exit(7)
    if kind == "pi" and line.strip() == "begin":
        report["turn"] += 1
        report["sequence"] += 1
        hook(pi_event=dict(report, event="begin"))
        print("\033]7501;app=pi:state=working\007", end="", flush=True)
    if kind == "pi" and line.strip() in ("finish", "abort"):
        print("\033]7501;app=pi:state=done\007", end="", flush=True)
        report["sequence"] += 1
        hook(pi_event=dict(report, event="settle", aborted=line.strip() == "abort"))
    if kind == "pi" and line.strip() == "fail":
        print("\033]7501;app=pi:state=error\007", end="", flush=True)
    if line.strip() == "fixture-status":
        print("\033]7501;state=working\007\033]7501;state=blocked:kind=question\007", end="", flush=True)
        (cwd / ".fixture-status-blocked").touch()
        while not (cwd / ".fixture-status-finish").exists():
            time.sleep(.01)
        print("\033]7501;state=done\007", end="", flush=True)
    print(f"GLD-012 {kind}: {line.strip()}", flush=True)
