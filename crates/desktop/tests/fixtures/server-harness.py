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
session = os.environ["GUILD_SESSION"]
runtime = os.environ["GUILD_RUNTIME"]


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
    conversation = option("--session-id")
    assert pathlib.Path(option("--settings")).is_file()
    hook(session_id=conversation, hook_event_name="SessionStart")
elif kind == "codex":
    assert "--no-daemon" in args
    conversation = str(uuid.uuid4())
    directory = pathlib.Path(os.environ["CODEX_HOME"]) / "sessions"
    directory.mkdir(parents=True, exist_ok=True)
    rollout = directory / f"rollout-fixture-{conversation}.jsonl"
    rollout.write_text(json.dumps({"type": "session_meta", "payload": {
        "id": conversation, "cwd": str(cwd), "source": "cli",
    }}) + "\n")
    hook(session_id=session, hook_event_name="SessionStart", codex_session=conversation,
         transcript_path=str(rollout))
elif kind == "opencode":
    assert "--standalone" in args
    conversation = f"ses_{uuid.uuid4().hex}"
    hook(session_id=session, oc_session=conversation, opencode_event="session")
elif kind == "pi":
    extension = pathlib.Path(option("--extension")).read_text()
    config = json.loads(re.search(r"^const launch = (.*);$", extension, re.M)[1])
    conversation = option("--session-id")
    file = pathlib.Path(option("--session-dir")) / f"{conversation}.jsonl"
    report = {"generation": 1, "id": conversation, "cwd": str(cwd), "file": str(file)}
    receipt = str(uuid.uuid4())
    assert send(config["bindingSocket"], dict(report, event="bind", leaf="", receipt=receipt)) == receipt.encode()
    hook(pi_event=dict(report, event="bind", pid=os.getpid()))
else:
    raise AssertionError(kind)

marker = cwd / f".gld012-{kind}.json"
with marker.open("x") as output:
    json.dump(dict(pid=os.getpid(), conversation=conversation, runtime=runtime), output)
print(f"GLD-012 {kind}: pid={os.getpid()} conversation={conversation}", flush=True)
for line in sys.stdin:
    if line.strip() == "fixture-status":
        print("\033]7501;state=working\007\033]7501;state=blocked:kind=question\007", end="", flush=True)
        (cwd / ".fixture-status-blocked").touch()
        while not (cwd / ".fixture-status-finish").exists():
            time.sleep(.01)
        print("\033]7501;state=done\007", end="", flush=True)
    print(f"GLD-012 {kind}: {line.strip()}", flush=True)
