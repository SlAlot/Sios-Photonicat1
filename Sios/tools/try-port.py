"""Build a disposable port. Use the host executable against a local test double."""
import argparse
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
from threading import Thread
from demo import Device

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument('example', choices=('wireless','ddns'))
parser.add_argument('--target', default='aarch64-unknown-linux-musl')
args = parser.parse_args()
with tempfile.TemporaryDirectory(prefix='sios-port-') as tmp:
    work = Path(tmp)
    for folder in ('core','web','router','adapters','api','tools'):
        shutil.copytree(root/folder,work/folder,ignore=shutil.ignore_patterns('__pycache__'))
    for file in ('Cargo.toml','Cargo.lock'):
        shutil.copy2(root/file,work/file)
    os.chdir(work)
    os.environ.pop('CARGO_TARGET_DIR',None)
    os.environ.pop('SIOS_PROVIDER_SOCKET',None)
    if args.target=='aarch64-unknown-linux-musl':
        os.environ.setdefault('CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER','rust-lld')
    if args.example=='wireless':
        src=Path('core/main.rs')
        original=src.read_text()
        if '../adapters/openwrt/mod.rs' not in original:
            sys.exit('Start this example in a stock checkout')
        src.write_text(original.replace('../adapters/openwrt/mod.rs','../adapters/example/mod.rs'))
        Path('adapters/provider.json').write_text('{}')
    else:
        shutil.copyfile('adapters/example/ddns.json','adapters/provider.json')
        os.environ['SIOS_PROVIDER_SOCKET']=str(work/'demo.sock')
    subprocess.run([sys.executable,'tools/stage.py',args.target,'out/example'],check=True)
    subprocess.run([sys.executable,'tools/check-profile.py','out/example'],check=True)
    # Only the host-side test RPC sees this stub. Never ship it.
    stub=work/'ubus'
    stub.write_text("""#!/bin/sh
test "$4.$5" = session.access || exit 1
printf '{"access":%s}' "$PERMIT"
""")
    stub.chmod(0o700)
    def rpc(name, fields=None, owner='a', permit=True):
        req=dict(fields or {},ubus_rpc_session=owner*32)
        env=dict(os.environ,PATH=tmp+':'+os.environ['PATH'],PERMIT=json.dumps(permit))
        return json.loads(subprocess.check_output(['target/debug/sios','call',name],
                          input=json.dumps(req),text=True,env=env,timeout=10))
    caps=rpc('capabilities')['data']
    assert rpc(args.example,permit=False)['error']['code']=='session'
    if args.example=='wireless':
        assert caps['bands']==['5g'] and 'wireless' in caps['methods']
        assert rpc('wireless')['data']==rpc('overview')['data']['lan']['wireless']
        assert rpc('config_submit')['error']['code']=='unsupported'
        print('Native wireless read, overview, denied access and unsupported write passed')
    else:
        device=Device()
        def serve(listener):
            while True:
                conn,_=listener.accept()
                with conn:
                    with conn.makefile('rb') as stream:
                        line=stream.readline(131072)
                    if not line:
                        return
                    msg=json.loads(line)
                    reply=device.request(msg['owner'],msg['method'],msg['args'])
                    conn.sendall(json.dumps(reply).encode()+b'\n')
        assert caps['kinds']==['ddns']
        with socket.socket(socket.AF_UNIX) as listener:
            path=os.environ['SIOS_PROVIDER_SOCKET']
            listener.bind(path)
            listener.listen()
            thread=Thread(target=serve,args=(listener,),daemon=True)
            thread.start()
            current=rpc('ddns')['data']
            fields=json.loads(Path('api/config.json').read_text())['ddns']
            job=dict(kind='ddns',id='1'*32,revision=current['revision'],payload=json.dumps(fields))
            assert rpc('config_submit',job,permit=False)['error']['code']=='session'
            assert rpc('config_submit',job)['data']['state']=='applying'
            assert rpc('config_status')['data']['id']==job['id']
            assert rpc('config_status',{'id':job['id']},owner='b')['error']['code']=='not_found'
            assert rpc('config_submit',job)['data']['state']=='applied'
            assert rpc('config_submit',dict(job,id='2'*32))['error']['code']=='conflict'
            after=rpc('ddns')['data']
            assert after['label']==fields['label'] and after['revision']!=current['revision'] and 'token' not in after
            with socket.socket(socket.AF_UNIX) as stop:
                stop.connect(path)
            thread.join(timeout=2)
            print('DDNS provider readback, task recovery, isolation and stale revision passed')
