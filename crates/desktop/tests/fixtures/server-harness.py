#!/usr/bin/python3
import json
import os
import pathlib
import re
import socket
import sys
import threading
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


def claude_history(conversation):
    directory = pathlib.Path(os.environ["HOME"]) / ".claude" / "projects" / "fixture"
    return directory / f"{conversation}.jsonl"


def save_claude_history(conversation):
    history = claude_history(conversation)
    history.parent.mkdir(parents=True, exist_ok=True)
    history.write_text(json.dumps({"type": "user", "cwd": str(cwd), "sessionId": conversation,
                                  "message": {"role": "user", "content": "fixture"}}) + "\n")


if os.getenv("GLD105_LAYOUT"):
    if os.environ["GLD105_LAYOUT"] == "layout-close-pending":
        import signal
        signal.signal(signal.SIGHUP, signal.SIG_IGN)
    with (cwd / "layout-starts").open("a") as out:
        print(runtime, file=out)

retry = os.getenv("GLD103_RETRY")
if retry:
    attempts = cwd / "attempts.jsonl"
    first = not attempts.exists()
    captured = [a for a in args if not a.startswith('shell_environment_policy.set.')]
    if kind == "claude":
        captured[captured.index("--settings") + 1] = json.dumps(
            json.loads(pathlib.Path(option("--settings")).read_text()), sort_keys=True)
    with attempts.open("a") as out:
        print(json.dumps(dict(args=captured, session=session, runtime=runtime,
                              wrapper=os.getenv("GLD103_WRAPPED"))), file=out)
    if first and retry == "history":
        save_claude_history(option("--session-id"))
    if (first and retry in ("fresh", "history", "rename")) or (
        not first and retry == "bound" and not (cwd / "resume-failed").exists()
    ) or (not first and retry == "history" and not (cwd / "history-resume-failed").exists()):
        if not first and retry == "history":
            assert option("--resume") == session
            (cwd / "history-resume-failed").touch()
        (cwd / "resume-failed").touch()
        print("retry-final-output", flush=True)
        sys.exit(127)

if kind == "claude":
    assert args.count("--ide") == 1 and int(os.environ["CLAUDE_CODE_SSE_PORT"]) > 0
    resuming = "--resume" in args
    conversation = option("--resume" if resuming else "--session-id")
    assert pathlib.Path(option("--settings")).is_file()
    if resuming:
        assert claude_history(conversation).is_file()
    else:
        save_claude_history(conversation)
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
    resuming = "--session" in args
    if resuming:
        file = pathlib.Path(option("--session"))
        entries = [json.loads(line) for line in file.read_text().splitlines()]
        conversation, leaf = entries[0]["id"], entries[-1]["id"]
    else:
        conversation = option("--session-id")
        file = pathlib.Path(option("--session-dir")) / f"{conversation}.jsonl"
        leaf = ""
    report = {"generation": 1, "id": conversation, "cwd": str(cwd), "file": str(file)}
    receipt = str(uuid.uuid4())
    assert send(config["bindingSocket"], dict(report, event="bind", leaf=leaf, receipt=receipt)) == receipt.encode()
    native_pi = config["prompt"] is not None or resuming
    if native_pi:
        listener = socket.socket(socket.AF_UNIX)
        listener.bind(config["delivery"])
        listener.listen(4)
    report.update(pid=os.getpid(), sequence=1, turn=0)
    hook(pi_event=dict(report, event="bind", delivery=native_pi))
else:
    raise AssertionError(kind)

if retry:
    if first:
        print("retry-final-output", flush=True)
        sys.exit(127)
    (cwd / "replacement-ready").touch()
    for line in sys.stdin:
        with (cwd / "replacement-input").open("a") as out:
            out.write(line)
        print(line, flush=True)
    sys.exit(0)

prompt = option("--") if "--" in args else None
if kind == "pi" and native_pi and config["prompt"] is not None:
    prompt = pathlib.Path(config["prompt"]).read_text()
suffix = "-resumed-startup" if resuming and prompt is not None else "-startup" if prompt is not None else "-resumed" if resuming else ""
marker = cwd / f".gld012-{kind}{suffix}.json"
if "GUILD_SERVER_ROUTE" in os.environ:
    assert "GUILD_SOCKET" not in os.environ
    if os.environ.get("GUILD_MANAGED_SERVER_FIXTURE"):
        (cwd / f".route-{session}").write_text(os.environ["GUILD_SERVER_ROUTE"])
with marker.open("x") as output:
    witness = dict(pid=os.getpid(), conversation=conversation, runtime=runtime, prompt=prompt)
    if os.environ.get("GLD103_CAPTURE_OPTIONS") == "1":
        witness.update(args=args, wrapper=os.environ.get("GLD103_WRAPPED"))
        if kind == "claude":
            effective = next(args[at + 1] for at in reversed(range(len(args))) if args[at] == "--settings")
            witness["settings"] = json.loads(pathlib.Path(effective).read_text())
        if kind == "opencode":
            config = json.loads(os.environ.get("OPENCODE_CONFIG_CONTENT", "{}"))
            witness.update(model=config.get("model"), share=config.get("share"))
    json.dump(witness, output)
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
if kind == "pi" and native_pi:
    if not resuming:
        leaf = "fixture-leaf"
        file.write_text(json.dumps(dict(type="session", version=3, id=conversation, cwd=str(cwd))) + "\n"
                        + json.dumps(dict(type="custom", customType="fixture", id=leaf, parentId=None)) + "\n")
        receipt = str(uuid.uuid4())
        assert send(config["bindingSocket"], dict(event="checkpoint", generation=1, id=conversation,
                    cwd=str(cwd), file=str(file), leaf=leaf, receipt=receipt)) == receipt.encode()

    def begin_pi(startup=False):
        report["turn"] += 1
        report["sequence"] += 1
        hook(pi_event=dict(report, event="begin", startup=startup))
        print("\033]7501;app=pi:state=working\007", end="", flush=True)

    def settle_pi():
        report["sequence"] += 1
        hook(pi_event=dict(report, event="settle", aborted=False))
        print("\033]7501;app=pi:state=done\007", end="", flush=True)

    if prompt is None:
        print("\033]7501;app=pi:state=idle\007", end="", flush=True)
    else:
        begin_pi(startup=True)
        settle_pi()

    def native_input():
        binding = dict(runtime=runtime, generation=1, sessionId=conversation, sessionFile=str(file))
        while True:
            link, _ = listener.accept()
            with link, link.makefile() as stream:
                line = stream.readline()
                if not line:
                    continue
                request = json.loads(line)
                assert request["binding"] == binding

                def reply(response):
                    link.sendall((json.dumps(response) + "\n").encode())

                if request["op"] == "inspect":
                    hold = cwd / ".hold-pi-inspect"
                    marker = cwd / ".pi-inspecting" if hold.exists() else None
                    if marker:
                        marker.touch()
                        while hold.exists():
                            time.sleep(.005)
                    try:
                        reply(dict(op="snapshot", binding=binding, leaf=leaf))
                    except BrokenPipeError:
                        pass
                    finally:
                        if marker:
                            marker.unlink()
                else:
                    assert request["op"] == "submit" and request["leaf"] == leaf
                    with (cwd / ".native-pi-input").open("a") as output:
                        print(request["text"], file=output)
                    reply(dict(op="delivery", id=request["id"], disposition="admitted"))
                    begin_pi()
                    reply(dict(op="delivery", id=request["id"], disposition="started"))
                    settle_pi()

    threading.Thread(target=native_input, daemon=True).start()

if kind == "claude" and resuming and os.environ.get("GUILD_MANAGED_SERVER_FIXTURE"):
    while not (cwd / ".fixture-detached-exit").exists():
        time.sleep(.01)
    print("\033]7501;state=working\007\033]7501;state=done\007claude-final-output", flush=True)
    sys.exit(7)
if kind == "claude" and prompt is not None:
    print("\033[?2004h\033]7501;state=working\007\033]7501;state=done\007", end="", flush=True)
for line in sys.stdin:
    if kind == "pi" and line.strip() in ("manual-key", "manual-paste"):
        with (cwd / ".manual-pi-input").open("a") as out:
            out.write(line)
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
