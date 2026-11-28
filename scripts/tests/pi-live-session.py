"""Run with a debug binary directory and the qualified npm dist/bundle/cli.js.

On macOS the Guild app and descendants can access only localhost on IP.
"""
from concurrent.futures import ThreadPoolExecutor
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
root = Path(tempfile.mkdtemp(prefix='g091-', dir='/tmp')).resolve()
print(root, flush=True)
agent = root / 'pi-agent'
work = root / 'work'
bindir = root / 'bin'
state = root / 'state'
shell_dir = root / 'shell'
for directory in [agent, work, bindir, state, shell_dir, root / 'logs']:
    directory.mkdir()
target = Path(sys.argv[1]).resolve()
real_pi = Path(sys.argv[2]).resolve()
preloaded = '--preload' in sys.argv[3:]
restore = '--restore' in sys.argv[3:]
stopped = '--stopped' in sys.argv[3:]
metadata = '--metadata' in sys.argv[3:]
winctl = os.environ.get('GUILD_TEST_WINCTL')
if restore:
    assert winctl, 'GUILD_TEST_WINCTL must name the PID-targeted window tool'
    (state/'settings.json').write_text(json.dumps({'session_folds': {'settled_open': True}}))
prompts = []
contexts = []
class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers['content-length'])))
        contexts.append(data['messages'])
        prompts.append(''.join(part['text'] for part in data['messages'][-1]['content']))
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        try:
            for delta, finish in [({'role': 'assistant', 'content': 'FIXTURE_ANSWER'}, None),
                                  ({}, 'stop')]:
                chunk = {
                    'id': 'fixture', 'object': 'chat.completion.chunk',
                    'created': 1, 'model': 'guild-fixture',
                    'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}],
                }
                self.wfile.write(('data: ' + json.dumps(chunk) + '\n\n').encode())
            self.wfile.write(b'data: [DONE]\n\n')
        except OSError:
            pass

server=ThreadingHTTPServer(('127.0.0.1',0),Handler)
threading.Thread(target=server.serve_forever,daemon=True).start()
(agent/'models.json').write_text(json.dumps({'providers':{'fixture':{'api':'openai-completions','baseUrl':f'http://127.0.0.1:{server.server_port}/v1','apiKey':'local-fixture-key','models':[{'id':'guild-fixture','compat':{'supportsDeveloperRole':False}}]}}}))
(agent/'settings.json').write_text(json.dumps({
    'defaultProvider': 'fixture', 'defaultModel': 'guild-fixture',
    'quietStartup': True, 'retry': {'enabled': False},
    'compaction': {'enabled': False, 'keepRecentTokens': 1},
}))
(agent/'extensions').mkdir()
(agent/'extensions'/'fixture.js').write_text(r"""
import { appendFileSync } from "node:fs";
import { join } from "node:path";

export default function (pi) {
  pi.registerCommand("fixture-select-first", {
    description: "Select the first assistant reply in the fixture",
    handler: async (_args, ctx) => {
      const first = ctx.sessionManager.getEntries().find(
        (entry) => entry.type === "message" && entry.message.role === "assistant");
      await ctx.navigateTree(first.id, { summarize: false });
    },
  });
  pi.on("input", async (event) => {
    if (!["HANDLED_FIXTURE", "UNCERTAIN_FIXTURE"].includes(event.text)) return;
    appendFileSync(join(process.env.HOME, "attempts"), event.text + "\n");
    if (event.text === "UNCERTAIN_FIXTURE") {
      await new Promise((resolve) => setTimeout(resolve, 4500));
      return;
    }
    return { action: "handled" };
  });
}
""")
(work/'AGENTS.md').write_text('Local Pi delivery fixture\n')
git_env = {
    'HOME': str(root), 'PATH': '/usr/bin:/bin',
    'GIT_CONFIG_NOSYSTEM': '1', 'GIT_CONFIG_GLOBAL': '/dev/null',
}
subprocess.run(['/usr/bin/git', 'init', '--template=', '-q', work],
               env=git_env, check=True)
subprocess.run(['/usr/bin/git', '-C', work, '-c', 'user.name=Fixture',
                '-c', 'user.email=fixture@example.invalid',
                'commit', '--allow-empty', '-qm', 'Fixture root'], env=git_env, check=True)
pi=bindir/'pi'
pi.symlink_to(real_pi)
path=f'{bindir}:{target}:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin'
for name in ['.zshenv','.zprofile','.zshrc','.zlogin']:
    (shell_dir/name).write_text(f'export PATH={shlex.quote(path)}\n')
sandbox=root/'sandbox.sb'
sandbox.write_text('(version 1)\n(allow default)\n(deny network-outbound (remote ip))\n(allow network-outbound (remote ip "localhost:*"))\n(deny process-exec (literal "/usr/bin/security"))\n')
env = {
    **git_env,
    'PATH': path,
    'SHELL': '/bin/zsh',
    'ZDOTDIR': str(shell_dir),
    'TMPDIR': str(root),
    'GUILD_STATE_DIR': str(state),
    'GUILD_NO_GLOBAL_HOOKS': '1',
    'PI_CODING_AGENT_DIR': str(agent),
    'CODEX_HOME': str(root / 'empty-codex'),
    'CLAUDE_CONFIG_DIR': str(root / 'empty-claude'),
    'XDG_CONFIG_HOME': str(root / 'conf'),
    'XDG_DATA_HOME': str(root / 'share'),
    'RUST_LOG': 'warn',
}
if preloaded:
    preload = root/'preload.cjs'
    preload.write_text("require('node:fs').writeFileSync(process.env.HOME + '/preloaded', 'yes');")
    env['NODE_OPTIONS'] = '--require=' + str(preload)
log=(root/'desktop.log').open('w')
def start_app():
    process = subprocess.Popen(
        ['/usr/bin/sandbox-exec', '-f', str(sandbox), str(target/'guild-desktop')],
        cwd=work, env=env, stdout=log, stderr=log)
    return process, root / f'guild-hooks-{process.pid}.sock'


app, sock = start_app()
sessions = []
def command(*args,text=None,timeout=12):
    return subprocess.run([str(target/'guild'),*map(str,args)],cwd=work,env={**env,'GUILD_SOCKET':str(sock)},input=text,text=True,capture_output=True,timeout=timeout)
def ok(*args,text=None):
    p=command(*args,text=text)
    assert p.returncode==0,(args,p.returncode,p.stdout,p.stderr)
    return json.loads(p.stdout)
def session(prompt):
    sid = ok('session', 'new', '--harness', 'pi', '--worktree', work,
             '--from-file', '-', '--json', text=prompt)['session']
    sessions.append(sid)
    return sid
def listing():
    return {a['session']:a for a in ok('agent','list','--json')['agents']}
def wait_for(pred,secs=10):
    end=time.monotonic()+secs
    while time.monotonic()<end:
        if result:=pred(): return result
        time.sleep(.15)
    raise AssertionError('timed out')

def window_key(code, *mods):
    subprocess.run([winctl, 'key', str(app.pid), str(code), *mods], check=True, timeout=10)


def window_click(x, y):
    subprocess.run([winctl, 'click', str(app.pid), str(x), str(y)], check=True, timeout=10)


def window_shot(name):
    subprocess.run([winctl, 'shot', str(app.pid), str(root/name)], check=True, timeout=10)


def native(text):
    window_key(53)
    subprocess.run([winctl, 'type', str(app.pid), text], check=True, timeout=10)
    window_key(36)


def owner(sid):
    journal = state / 'pi-ownership' / sid / 'owner.json'
    return json.loads(journal.read_text()) if journal.exists() else {}


def bound(sid):
    return (owner(sid).get('committed') or {}).get('binding')


def new_path(sid, before, generation=1):
    def ready():
        current = listing().get(sid, {})
        candidate = current.get('pi_session_file')
        journal = bound(sid)
        if (candidate and candidate != str(before) and journal
                and journal['generation'] == generation and journal['path'] == candidate):
            return Path(candidate)
    return wait_for(ready, 15)


def restore_scenario(sid, receipt, request, resumed):
    global app, sock
    current = listing()[sid]
    cid = current['conversation']
    source = Path(current['pi_session_file'])
    window_shot('before-selection.png')
    native('/fixture-select-first')
    window_shot('after-selection.png')
    marker = wait_for(lambda: (
        entry if entry.get('customType') == 'guild.managed-leaf-v1' else None
    ) if (entry := json.loads(source.read_text().splitlines()[-1])) else None)
    wait_for(lambda: (bound(sid) or {}).get('leaf') == marker['id'])

    # The normal CLI closes/reopens its task, including an idempotent
    # retry from the retired physical path.
    raw = source.read_bytes()
    ok('agent', 'stop', sid, '--json')
    with ThreadPoolExecutor(max_workers=2) as callers:
        replies = list(callers.map(
            lambda _: command('session', 'resume', sid, '--front', '--json'), range(2)))
    assert sorted(reply.returncode for reply in replies) == [0, 1], replies
    opened = new_path(sid, source)
    assert opened.read_bytes() == raw == source.read_bytes()
    assert listing()[sid]['conversation'] == cid
    assert ok(*request, text=resumed)['receipt'] == receipt

    # The same record also reopens by keyboard from the visible Recent row.
    ok('agent', 'stop', sid, '--json')
    time.sleep(1)
    window_key(125)
    window_shot('recent-resume.png')
    window_key(36)
    gui = new_path(sid, opened)
    assert gui.read_bytes() == raw and listing()[sid]['conversation'] == cid
    opened = gui

    # The closed row in Sessions resolves to the same journal record.
    ok('agent', 'stop', sid, '--json')
    window_key(1, 'cmd', 'shift')
    time.sleep(1)
    window_shot('sessions-closed.png')
    window_click(90, 680)
    opened = new_path(sid, opened)
    assert opened.read_bytes() == raw
    window_key(1, 'cmd', 'shift')

    # Kill the window while the fixture Pi is stopped and still owns the
    # runtime lease. A replacement window cannot stage or start over it.
    active = owner(sid)['committed']['owner']['pid']
    os.kill(active, signal.SIGSTOP)
    try:
        app.kill()
        app.wait(timeout=8)
        generations = set((state/'pi-transcripts').iterdir())
        # A pre-parity Pi record has a transcript and no ownership journal.
        project_state = work/'.guild/state.json'
        saved = json.loads(project_state.read_text())
        legacy = next(row.copy() for row in saved['sessions'] if row['id'] == sid)
        legacy_sid, legacy_cid = str(uuid.uuid4()), str(uuid.uuid4())
        external = root/'legacy.jsonl'
        header, entries = raw.split(b'\n', 1)
        external.write_bytes(json.dumps({**json.loads(header), 'id': legacy_cid}).encode()
                             + b'\n' + entries)
        legacy.update(id=legacy_sid, harness_session=legacy_cid,
                      pi_session_file=str(external), open=False)
        saved['sessions'].append(legacy)
        project_state.write_text(json.dumps(saved))
        app, sock = start_app()
        wait_for(lambda: sock.exists(), 12)
        time.sleep(1)
        assert set((state/'pi-transcripts').iterdir()) == generations
        assert bound(sid)['path'] == str(opened)
        refused = command('session', 'resume', legacy_sid, '--json')
        assert refused.returncode and 'no saved managed Pi conversation' in refused.stdout
        assert set((state/'pi-transcripts').iterdir()) == generations
    finally:
        try:
            os.kill(active, signal.SIGCONT)
            os.kill(active, signal.SIGTERM)
        except ProcessLookupError:
            pass

    # Close the failed desktop reopen and retry via the normal CLI.
    if listing().get(sid, {}).get('status') != 'closed':
        ok('agent', 'stop', sid, '--json')
    ok('session', 'resume', sid, '--front', '--json')
    retried = new_path(sid, opened)
    assert retried.read_bytes() == raw == opened.read_bytes()
    assert prompts == ['INITIAL_FIXTURE', '/literal\n@witness Привет', resumed], prompts

    ok('agent', 'send', sid, '--from-file', '-', '--json', text='RESTORED_FIXTURE')
    completed(sid)
    context = json.dumps(contexts[-1])
    assert 'INITIAL_FIXTURE' in context and 'CONTINUATION_FIXTURE' not in context
    assert retried.read_bytes().startswith(raw)

    # Native /new is a new binding on the same owner and inside its
    # reserved generation. Its previous tree remains available on disk.
    native('/new')
    window_shot('new.png')
    new = new_path(sid, retried, generation=2)
    assert new.parent == retried.parent and listing()[sid]['conversation'] != cid
    assert retried.read_bytes().startswith(raw)
    ok('agent', 'send', sid, '--from-file', '-', '--json', text='NEW_NATIVE_FIXTURE')
    completed(sid)

    workspace = json.loads((state/'workspace.json').read_text())['active_workspace']
    away = ok('workspace', 'create', 'Away', '--select', '--json')['id']
    last_pid = owner(sid)['committed']['owner']['pid']
    app.kill()
    app.wait(timeout=8)
    try:
        os.kill(last_pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    wait_for(lambda: not subprocess.run(
        ['/bin/ps', '-p', str(last_pid), '-o', 'pid='], capture_output=True).stdout)
    app, sock = start_app()
    wait_for(lambda: sock.exists(), 12)
    assert json.loads((state/'workspace.json').read_text())['active_workspace'] == away
    assert bound(sid)['path'] == str(new)
    ok('workspace', 'select', workspace, '--json')
    home = new_path(sid, new)
    assert home.read_bytes() == new.read_bytes()
    assert prompts[-2:] == ['RESTORED_FIXTURE', 'NEW_NATIVE_FIXTURE'], prompts
    # The same saved tab also reopens immediately when its workspace is
    # already selected on desktop startup.
    last_pid = owner(sid)['committed']['owner']['pid']
    app.kill()
    app.wait(timeout=8)
    try:
        os.kill(last_pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    wait_for(lambda: not subprocess.run(
        ['/bin/ps', '-p', str(last_pid), '-o', 'pid='], capture_output=True).stdout)
    app, sock = start_app()
    wait_for(lambda: sock.exists(), 12)
    startup = new_path(sid, home)
    assert startup.read_bytes() == home.read_bytes()
    assert prompts[-2:] == ['RESTORED_FIXTURE', 'NEW_NATIVE_FIXTURE'], prompts
    print('Pi CLI, Recent, Sessions, crash/retry, legacy refusal, /new and desktop/workspace reopen passed')


def stopped_scenario(sid):
    global app, sock
    initial = listing()[sid]
    cid = initial['conversation']
    source = Path(initial['pi_session_file'])
    raw = source.read_bytes()

    def continuation(key, text):
        request = ('session', 'resume', sid, '--request-id', key,
                   '--from-file', '-', '--front', '--json')
        receipt = ok(*request, text=text)['receipt']
        assert receipt['request']['path'] == 'startup', receipt
        assert receipt['pi_launched'] and receipt['turn_started'], receipt
        assert receipt['pi_delivery'] == 'started', receipt
        assert ok(*request, text=text)['receipt'] == receipt
        completed(sid)
        assert listing()[sid]['conversation'] == cid
        assert prompts.count(text) == 1, prompts
        return receipt

    ok('agent', 'stop', sid, '--json')
    def status():
        return ok('session', 'continuation-status', sid, '--json')['observation']

    closed = wait_for(lambda: row if (row := status())['runtime'] == 'stopped' else None)
    assert closed['reason'].startswith('pi_native_admission:'), closed
    literal = '/literal stopped\n@witness Привет'
    first = continuation('closed-fixture', literal)
    opened = new_path(sid, source)
    assert opened.read_bytes().startswith(raw)
    assert source.read_bytes() == raw

    if metadata:
        assert winctl, 'GUILD_TEST_WINCTL must name the PID-targeted window tool'
        for command_text, kind, values in [
            ('/name retained title', 'session_info', {'name': 'retained title'}),
            ('/model', 'model_change', {'modelId': 'guild-fixture'}),
            ('/compact', 'compaction', {}),
            ('!touch shell-started; while [ ! -f shell-release ]; do sleep .1; done; printf PERSISTED_BASH',
             'message', {}),
        ]:
            old_leaf = bound(sid)['leaf']
            time.sleep(.45)
            native(command_text)
            if kind == 'message':
                wait_for(lambda: (work / 'shell-started').exists())
                running_owner = owner(sid)['committed']['owner']
                before = list(prompts)
                try:
                    live = status()
                    assert live['runtime'] == 'live' and live['conversation'] == cid, live
                    assert live['reason'].startswith('pi_native_admission:'), live
                    assert owner(sid)['committed']['owner'] == running_owner
                    original = ok('session', 'continuation-status', sid, '--request-id',
                                  'closed-fixture', '--json')['receipt']
                    assert original == first
                    replay = ok('session', 'resume', sid, '--request-id', 'closed-fixture',
                                '--from-file', '-', '--front', '--json', text=literal)['receipt']
                    assert replay == first and owner(sid)['committed']['owner'] == running_owner
                finally:
                    (work / 'shell-release').touch()
            if kind == 'model_change':
                time.sleep(.4)
                window_key(36)
            def accepted():
                latest = json.loads(opened.read_text().splitlines()[-1])
                return (latest if latest.get('type') == kind
                        and latest.get('id') != old_leaf
                        and all(latest.get(k) == v for k, v in values.items())
                        and bound(sid)['leaf'] == latest['id'] else None)
            try:
                observed = wait_for(accepted)
            except AssertionError as error:
                window_shot(kind + '-timeout.png')
                raise AssertionError((command_text, listing()[sid], bound(sid))) from error
            if kind == 'message':
                message = observed['message']
                assert message['role'] == 'bashExecution' and message['output'] == 'PERSISTED_BASH'
                assert owner(sid)['committed']['owner'] == running_owner and prompts == before
            # Close on the first observed durable acknowledgement.
            ok('agent', 'stop', sid, '--json')
            snapshot = opened.read_bytes()
            ok('session', 'resume', sid, '--front', '--json')
            reopened = new_path(sid, opened)
            assert reopened.read_bytes() == snapshot
            assert bound(sid)['leaf'] == observed['id']
            opened = reopened

        tab = listing()[sid]['tab']
        time.sleep(.45)
        native('/quit')
        wait_for(lambda: listing()[sid]['exited'])
        continuation('retained-fixture', 'RETAINED_FIXTURE')
        assert listing()[sid]['tab'] == tab

    ok('agent', 'stop', sid, '--json')
    wait_for(lambda: any(row['id'] == sid and not row['open'] for row in
                        json.loads((work / '.guild/state.json').read_text())['sessions']))
    app.terminate()
    app.wait(timeout=8)
    app, sock = start_app()
    wait_for(lambda: sock.exists(), 12)
    lookup = ok('session', 'continuation-status', sid, '--request-id',
                'closed-fixture', '--json')['receipt']
    assert lookup == first
    if metadata:
        project_extension = work / '.pi' / 'extensions' / 'trust.js'
        project_extension.parent.mkdir(parents=True)
        project_extension.write_text('export default function (pi) {}')
        before = list(prompts)
        previous = Path(bound(sid)['path'])
        request = ('session', 'resume', sid, '--request-id', 'trust-expiry',
                   '--from-file', '-', '--front', '--json')
        receipt = ok(*request, text='EXPIRED_TRUST_FIXTURE')['receipt']
        assert receipt['state'] == 'launched' and receipt['pi_launched'], receipt
        assert receipt['pi_delivery'] == 'unavailable' and not receipt.get('turn_started')
        assert listing()[sid]['status'] == 'waiting'
        window_key(36)
        new_path(sid, previous)
        time.sleep(.6)
        assert prompts == before
        assert ok(*request, text='EXPIRED_TRUST_FIXTURE')['receipt'] == receipt
        ok('agent', 'send', sid, '--from-file', '-', '--json', text='AFTER_TRUST_FIXTURE')
        completed(sid)
        assert prompts == [*before, 'AFTER_TRUST_FIXTURE']

    print('Stopped Pi guarded continuation and restart lookup passed')


def completed(sid):
    result = ok('agent', 'wait', sid, '--timeout', '10', '--json')
    assert result['status'] == 'done', result


def refuses_live_input(sid):
    send = command('agent', 'send', sid, '--prompt', 'UNSAFE_FIXTURE')
    resume = command('session', 'resume', sid, '--request-id', 'unsupported',
                     '--from-file', '-', text='UNSAFE_FIXTURE')
    for reply in [send, resume]:
        assert reply.returncode and 'Pi live input' in reply.stderr, reply.stderr


try:
    wait_for(lambda: sock.exists() or app.poll() is not None)
    assert app.poll() is None, (app.returncode, (root/'desktop.log').read_text())
    ok('worktree', 'open', work, '--json')
    if restore:
        sid = ok('session', 'new', '--harness', 'pi', '--worktree', work, '--front',
                 '--from-file', '-', '--json', text='INITIAL_FIXTURE')['session']
        sessions.append(sid)
    else:
        sid = session('INITIAL_FIXTURE')
    completed(sid)
    if preloaded:
        assert (root/'preloaded').read_text() == 'yes'
        refuses_live_input(sid)
        assert prompts == ['INITIAL_FIXTURE'], prompts
        print('Node preload and Pi startup preserved with live input unavailable')
        raise SystemExit(0)
    original = listing()[sid]

    sent = '/literal\n@witness Привет'
    ok('agent', 'send', sid, '--from-file', '-', '--json', text=sent)
    completed(sid)

    resumed = 'CONTINUATION_FIXTURE'
    request = ('session', 'resume', sid, '--request-id', 'live-fixture',
               '--from-file', '-', '--json')
    first = ok(*request, text=resumed)['receipt']
    completed(sid)
    assert first['pi_delivery'] == 'started' and first['turn_started'], first
    assert first == ok(*request, text=resumed)['receipt']
    changed = command(*request, text='CHANGED_FIXTURE')
    assert changed.returncode and 'different descriptor' in changed.stdout, changed.stdout

    current = listing()[sid]
    for key in ['conversation', 'pi_session_file']:
        assert current[key] and current[key] == original[key], current
    assert prompts == ['INITIAL_FIXTURE', sent, resumed], prompts
    if restore:
        restore_scenario(sid, first, request, resumed)
        raise SystemExit(0)
    if stopped:
        stopped_scenario(sid)
        raise SystemExit(0)



    for name, state, expected in [
        ('HANDLED_FIXTURE', 'failed_to_start', 'handled'),
        ('UNCERTAIN_FIXTURE', 'delivery_unknown', {'uncertain': {'admitted': False}}),
    ]:
        request = ('session', 'resume', sid, '--request-id', name,
                   '--from-file', '-', '--json')
        receipt = ok(*request, text=name)['receipt']
        assert receipt['state'] == state and receipt['pi_delivery'] == expected, receipt
        assert not receipt.get('turn_started'), receipt
        assert ok(*request, text=name)['receipt'] == receipt
        assert ok('session', 'continuation-status', sid, '--request-id', name,
                  '--json')['receipt'] == receipt
    assert (root/'attempts').read_text().splitlines() == [
        'HANDLED_FIXTURE', 'UNCERTAIN_FIXTURE',
    ]
    observation = ok('session', 'continuation-status', sid, '--json')['observation']
    assert observation['runtime'] == 'live' and observation['reason'].startswith('delivery_unknown:'), observation
    blocked = command('session', 'resume', sid, '--request-id', 'next',
                      '--from-file', '-', '--json', text='NEVER_REPLAY')
    assert blocked.returncode and 'unobserved' in blocked.stdout, blocked.stdout
    # Let the original slow hook finish. Expiry must still prevent admission.
    time.sleep(0.6)
    assert prompts == ['INITIAL_FIXTURE', sent, resumed], prompts

    pi.unlink()
    pi.write_text(f'#!/bin/sh\nexec {shlex.quote(str(real_pi))} "$@"\n')
    pi.chmod(0o755)
    fallback = session('WRAPPER_FIXTURE')
    completed(fallback)
    refuses_live_input(fallback)
    assert prompts == ['INITIAL_FIXTURE', sent, resumed, 'WRAPPER_FIXTURE'], prompts
    history = command('agent', 'read', fallback, '--last', '8', '--json')
    assert history.returncode == 0 and 'FIXTURE_ANSWER' in history.stdout, history.stderr

    pi.unlink()
    pi.symlink_to(real_pi)
    project_extension = work/'.pi'/'extensions'/'trust.js'
    project_extension.parent.mkdir(parents=True)
    project_extension.write_text('export default function (pi) {}')
    pending = session('TRUST_FIXTURE')
    wait_for(lambda: listing()[pending]['status'] == 'waiting')
    assert listing()[pending]['conversation'] is None
    assert 'TRUST_FIXTURE' not in prompts, prompts
    print('Pi live send, durable started/handled/uncertain receipts, and wrapper fallback passed')
finally:
    if app.poll() is None:
        for sid in sessions:
            try:
                command('agent', 'stop', sid, '--json', timeout=4)
            except subprocess.TimeoutExpired:
                pass
        app.terminate()
        try:
            app.wait(timeout=8)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()
    server.shutdown()
    log.close()
