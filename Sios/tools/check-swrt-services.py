"""Build a throwaway native dispatcher with isolated device paths and fake ubus."""
from pathlib import Path
import tempfile,os,subprocess,shutil,json
root=Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory() as tmp:
    work=Path(tmp)
    for folder in ['core','adapters','api','router']:shutil.copytree(root/folder,work/folder)
    for name in ['Cargo.lock','Cargo.toml']:shutil.copy2(root/name,work/name)
    def substitute(name,old,new):
        p=work/'adapters/swrt'/name
        s=p.read_text()
        assert old in s
        p.write_text(s.replace(old,new))
    for name in ['mobile.rs','mod.rs']:
        substitute(name,'/etc/init.d/qmodem_network',tmp+'/qmodem_network')
    substitute('mobile.rs','/var/run/',tmp+'/')
    substitute('mobile.rs','/var/lock/',tmp+'/')
    substitute('mobile.rs','/dev/ttyUSB',tmp+'/ttyUSB')
    substitute('mod.rs','/usr/libexec/sios-engine',tmp+'/engine')
    substitute('mod.rs','fn usb() -> Option<Vec<Value>> {','fn usb() -> Option<Vec<Value>> {Some(vec![])} fn unused_usb() -> Option<Vec<Value>> {')
    (work/'engine').touch()
    (work/'ttyUSB2').symlink_to('/dev/null')
    (work/'qmodem/mock_dir').mkdir(parents=True)
    (work/'qmodem/mock_dir/generation').write_text('abc')
    (work/'cfun').write_text('1')
    disk='wwid-'+'a'*64
    (work/'disk').write_text(json.dumps(dict(ok=True,running=False,enabled=False,usb_awake=False,interval=60,devices=[dict(id=disk,selectable=True)],selected=[])))
    def tool(name,code):
        p=work/name
        p.write_text(code)
        p.chmod(0o700)
    tool('qmodem_network','''#!/bin/sh
[ "$2" = mock ] || exit 1
echo "$1" >> ops
case "$1" in
hang) rm -f qmodem/mock_dir/generation;;
reconfigure) echo ok >qmodem/mock_dir/generation;;
*) exit 1;;
esac
''')
    tool('ubus','''#!/usr/bin/env python3
import os,sys,json
from pathlib import Path
obj,op,raw=sys.argv[4:]
a=json.loads(raw)
port=str(Path.cwd()/'ttyUSB2')
cfg=Path('cfun')
if obj=='session':r=dict(access=True)
elif obj=='uci':r={'values':{'main':{'enable_dial':'1'},'mock':{'.type':'modem-device','state':'enabled','enable_dial':'0' if Path('off').exists() else '1','at_port':port,'name':'RM550V-GL'}}}
elif obj=='qmodem' and op=='get_at_cfg':r={'at_cfg':{'using_port':port}}
elif obj=='qmodem' and op=='send_at':
    req=json.loads(a['params'])
    assert req['port']==port and a['config_section']=='mock'
    cmd=req['at']
    if cmd in ['AT+CFUN=4','AT+CFUN=1']:
        cfg.write_text(cmd[-1])
        if Path('lost').exists():sys.exit(1)
    else:assert cmd=='AT+CFUN?'
    r=dict(at_cfg=dict(status='1',res='+CFUN: '+cfg.read_text()))
elif obj=='luci.swrt_disk_keepalive':
    r=json.loads(Path('disk').read_text())
    if op=='configure':
        r.update(enabled=a['enabled'],running=a['enabled'],selected=a['devices'],interval=a['interval'],usb_awake=a['usb_awake'])
        Path('disk').write_text(json.dumps(r))
    elif op=='test':assert a['id']==r['devices'][0]['id']
    else:assert op=='status'
else:sys.exit(1)
print(json.dumps(r))
''')
    env=dict(os.environ,PATH=tmp+':'+os.environ['PATH'],CARGO_TARGET_DIR=tmp+'/target')
    subprocess.run(['cargo','build','--quiet','--offline','--locked','--features','swrt'],env=env,cwd=work,check=True)
    def rpc(method,owner='a',**payload):
        return json.loads(subprocess.check_output(['target/debug/sios','call',method],cwd=work,env=env,input=json.dumps(dict(ubus_rpc_session=owner*32,**payload)),text=True))
    def status():return rpc('mobile_network_status')['data']['flight']
    def save(on,owner='a'):return rpc('mobile_network_save',owner,action='flight',flight=on)
    assert not save(True)['ok'] and status()==False and not save(True,'b')['ok']
    assert not rpc('mobile_network_save',action='flight',flight=True,apn='x')['ok']
    (work/'lost').touch()
    assert save(True)['data']['flight'] and status()
    assert save(False)['data']['reconnecting']
    (work/'off').touch()
    assert not status() and save(True)['ok'] and status() and not save(False)['data']['reconnecting']
    assert (work/'ops').read_text().splitlines()==['hang','reconfigure']
    print('PASS simulated QModem session binding, command reply loss, CFUN confirmation, hang and resume, manual off')
    rev=rpc('hardware_status')['data']['disk']['revision']
    def submit(action='Save',**values):
        edit=dict(section='disk',action=action,revision=rev,confirm=True,**values)
        return rpc('hardware_save',section='disk',payload=json.dumps(edit))
    assert not submit('Test',id='sda')['ok']
    assert submit('Test',id=disk)['ok']
    for ids in [[disk,disk],['serial-'+'b'*64],[]]:assert not submit(enabled=True,interval=10,usb_awake=False,devices=ids)['ok']
    assert submit(enabled=True,interval=100,usb_awake=True,devices=[disk])['data']['disk']['running']
    assert not submit('Test',id=disk)['ok']
    print('PASS simulated USB disk test, configuration, invalid ID, duplicate, stale version and daemon readback')
