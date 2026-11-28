"""Run with a debug binary directory and the qualified npm dist/bundle/cli.js.

On macOS the Guild app and descendants can access only localhost on IP.
"""
import json
import shlex
import subprocess
import sys
import tempfile
import threading
import time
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
prompts = []
class Handler(BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers['content-length'])))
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
}))
(agent/'extensions').mkdir()
(agent/'extensions'/'fixture.js').write_text(r"""
import { appendFileSync } from "node:fs";
import { join } from "node:path";

export default function (pi) {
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
app=subprocess.Popen(['/usr/bin/sandbox-exec','-f',str(sandbox),str(target/'guild-desktop')],cwd=work,env=env,stdout=log,stderr=log)
sock = root / f'guild-hooks-{app.pid}.sock'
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
