"""Run with a debug binary directory and the qualified npm dist/bundle/cli.js.

On macOS the Guild app and descendants can access only localhost on IP.
"""
import json, os, re, shlex, subprocess, sys, tempfile, threading, time
from pathlib import Path
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
root=Path(tempfile.mkdtemp(prefix='g091-',dir='/tmp')).resolve()
print(root,flush=True)
agent=root/'pi-agent'; agent.mkdir()
work=root/'work'; work.mkdir()
storage=root/'storage'; storage.mkdir()
bindir=root/'bin'; bindir.mkdir()
state=root/'state'; state.mkdir()
shell_dir=root/'shell'; shell_dir.mkdir()
(root/'logs').mkdir()
target=Path(sys.argv[1]).resolve()
real_pi=Path(sys.argv[2]).resolve()
calls=[]
class Handler(BaseHTTPRequestHandler):
    def log_message(self,*a): pass
    def do_POST(self):
        data=json.loads(self.rfile.read(int(self.headers['content-length'])))
        calls.append(data)
        (root/'calls.json').write_text(json.dumps(calls))
        self.send_response(200); self.send_header('Content-Type','text/event-stream'); self.end_headers()
        try:
            for delta,finish in [({'role':'assistant','content':'FIXTURE_ANSWER'},None),({},'stop')]:
                chunk={'id':'fixture','object':'chat.completion.chunk','created':1,'model':'guild-fixture','choices':[{'index':0,'delta':delta,'finish_reason':finish}]}
                self.wfile.write(('data: '+json.dumps(chunk)+'\n\n').encode())
            self.wfile.write(b'data: [DONE]\n\n')
        except OSError: pass
server=ThreadingHTTPServer(('127.0.0.1',0),Handler)
threading.Thread(target=server.serve_forever,daemon=True).start()
(agent/'models.json').write_text(json.dumps({'providers':{'fixture':{'api':'openai-completions','baseUrl':f'http://127.0.0.1:{server.server_port}/v1','apiKey':'local-fixture-key','models':[{'id':'guild-fixture','compat':{'supportsDeveloperRole':False}}]}}}))
(agent/'settings.json').write_text(json.dumps({
    'defaultProvider': 'fixture', 'defaultModel': 'guild-fixture',
    'quietStartup': True, 'retry': {'enabled': False},
}))
(work/'AGENTS.md').write_text('Local Pi delivery fixture\n')
subprocess.run(['/usr/bin/git', 'init', '-q', work], check=True)
subprocess.run(['/usr/bin/git', '-C', work, '-c', 'user.name=Fixture',
                '-c', 'user.email=fixture@example.invalid',
                'commit', '--allow-empty', '-qm', 'Fixture root'], check=True)
pi=bindir/'pi'
pi.symlink_to(real_pi)
path=f'{bindir}:{target}:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin'
for name in ['.zshenv','.zprofile','.zshrc','.zlogin']:
    (shell_dir/name).write_text(f'export PATH={shlex.quote(path)}\n')
sandbox=root/'sandbox.sb'
sandbox.write_text('(version 1)\n(allow default)\n(deny network-outbound (remote ip))\n(allow network-outbound (remote ip "localhost:*"))\n(deny process-exec (literal "/usr/bin/security"))\n')
env={'PATH':path,'HOME':str(root),'SHELL':'/bin/zsh','ZDOTDIR':str(shell_dir),'TMPDIR':str(root),'GUILD_STATE_DIR':str(state),'GUILD_NO_GLOBAL_HOOKS':'1','PI_CODING_AGENT_DIR':str(agent),'CODEX_HOME':str(root/'empty-codex'),'CLAUDE_CONFIG_DIR':str(root/'empty-claude'),'XDG_CONFIG_HOME':str(root/'conf'),'GIT_CONFIG_GLOBAL':'/dev/null','RUST_LOG':'warn','XDG_DATA_HOME':str(root/'share')}
log=(root/'desktop.log').open('w')
app=subprocess.Popen(['/usr/bin/sandbox-exec','-f',str(sandbox),str(target/'guild-desktop')],cwd=work,env=env,stdout=log,stderr=log)
sock=root/f'guild-hooks-{app.pid}.sock'
def command(*args,text=None,timeout=12):
    return subprocess.run([str(target/'guild'),*map(str,args)],cwd=work,env={**env,'GUILD_SOCKET':str(sock)},input=text,text=True,capture_output=True,timeout=timeout)
def ok(*args,text=None):
    p=command(*args,text=text)
    assert p.returncode==0,(args,p.returncode,p.stdout,p.stderr)
    return json.loads(p.stdout)
def session(prompt,front=False):
    return ok('session','new','--harness','pi','--worktree',work,'--from-file','-',*(['--front'] if front else []),'--json',text=prompt)['session']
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


try:
    wait_for(lambda: sock.exists() or app.poll() is not None)
    assert app.poll() is None, (app.returncode, (root/'desktop.log').read_text())
    ok('worktree', 'open', work, '--json')
    sid = session('INITIAL_FIXTURE')
    completed(sid)
    original = listing()[sid]['conversation']

    sent = '/literal\n@witness Привет'
    ok('agent', 'send', sid, '--from-file', '-', '--json', text=sent)
    completed(sid)

    resumed = 'CONTINUATION_FIXTURE'
    request = ('session', 'resume', sid, '--request-id', 'live-fixture',
               '--from-file', '-', '--json')
    first = ok(*request, text=resumed)
    completed(sid)
    assert first == ok(*request, text=resumed)
    changed = command(*request, text='CHANGED_FIXTURE')
    assert changed.returncode, changed.stdout

    assert listing()[sid]['conversation'] == original
    assert [call['messages'][-1]['content'] for call in calls] == [
        'INITIAL_FIXTURE', sent, resumed,
    ], calls

    pi.unlink()
    pi.write_text(f'#!/bin/sh\nexec {shlex.quote(str(real_pi))} "$@"\n')
    pi.chmod(0o755)
    fallback = session('WRAPPER_FIXTURE')
    completed(fallback)
    refusal = command('agent', 'send', fallback, '--prompt', 'UNSAFE_FIXTURE')
    assert refusal.returncode and 'Pi live input' in refusal.stderr, refusal.stderr
    assert len(calls) == 4, calls
    print('Pi live send, continuation replay protection, and wrapper fallback passed')
finally:
    if app.poll() is None:
        app.terminate()
        try:
            app.wait(timeout=8)
        except subprocess.TimeoutExpired:
            app.kill()
            app.wait()
    server.shutdown()
    log.close()
