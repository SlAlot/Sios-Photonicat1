"""Compile an isolated full adapter and exercise rpcd -> local socket, never a router."""
from pathlib import Path
from demo import Device
import json, os, shutil, socket, subprocess, tempfile, threading

root = Path(__file__).resolve().parents[1]
examples = json.loads((root/'api/examples.json').read_text())
kinds = json.loads((root/'api/config.json').read_text())
methods = set(examples) - {'capabilities', 'logout'}
rows = [json.loads(row) for row in (root/'api/v1.jsonl').read_text().splitlines()]

with tempfile.TemporaryDirectory() as temp:
    work = Path(temp)
    for name in ['core','adapters']:
        shutil.copytree(root/name,work/name)
    for name in ['Cargo.toml','Cargo.lock']:
        shutil.copy2(root/name,work/name)
    profile = dict(methods=sorted(methods),kinds=sorted(kinds),bands=['5g'],features=['clients','lock_schedule'])
    (work/'adapters/provider.json').write_text(json.dumps(profile))
    path = str(work/'mock.sock')
    env = dict(os.environ, SIOS_PROVIDER_SOCKET=path, PATH=temp+':'+os.environ['PATH'])
    env.pop('CARGO_TARGET_DIR',None)
    subprocess.run(['cargo','build','--locked','--quiet'],cwd=work,env=env,check=True)
    binary = work/'target/debug/sios'
    assert set(json.loads(subprocess.check_output([binary,'list'])))==set(examples)
    ubus = work/'ubus'
    ubus.write_text('''#!/bin/sh
case "$4.$5" in
session.access) echo "{\\"access\\":$PERMIT}";;
session.destroy) echo '{}';;
*) exit 1;;
esac
''')
    ubus.chmod(0o755)
    seen=[]
    demo=Device()
    use_demo=False
    def serve(listener):
        while True:
            conn,_ = listener.accept()
            with conn:
                line = conn.makefile('rb').readline()
                if not line:
                    return
                msg = json.loads(line)
                seen.append(msg)
                data = examples[msg['method']][1]
                reply=demo.request(msg['owner'],msg['method'],msg['args']) if use_demo else {'ok':True,'data':data}
                conn.sendall((json.dumps(reply)+'\n').encode())

    def rpc(method,args=None,permit=True,user='a'):
        req = dict(args or {},ubus_rpc_session=user*32)
        result = subprocess.check_output([binary,'call',method],input=json.dumps(req),text=True,
                                         env=dict(env,PERMIT=json.dumps(permit)),timeout=10)
        return json.loads(result)

    with socket.socket(socket.AF_UNIX) as listener:
        listener.bind(path)
        listener.listen()
        thread = threading.Thread(target=serve,args=(listener,),daemon=True)
        thread.start()
        caps=rpc('capabilities')['data']
        assert set(caps['methods'])==set(examples) and set(caps['kinds'])==set(kinds)
        assert rpc('logout')['ok']
        assert 'battery' not in caps['features']
        assert rpc('hardware_save',dict(section='power',payload='{}'))['error']['code']=='unsupported'
        for name in sorted(methods):
            request,data=examples[name]
            reply=rpc(name,request)
            assert reply=={'ok':True,'data':data}, (name,reply)
            assert seen[-1]['method']==name and seen[-1]['args']==request
            assert 'ubus_rpc_session' not in seen[-1] and len(seen[-1]['owner'])==64
        for row in rows:
            if 'kind' in row:
                assert rpc('config_submit',row['request'])['ok']
                assert json.loads(seen[-1]['args']['payload'])==kinds[row['kind']]
        for row in rows:
            if row['method'] in ('panel_read','panel_control'):
                for op in row['rules']['operations']:
                    args=dict(method=op)
                    if row['method']=='panel_control':args['payload']='{}'
                    if op=='lock_schedule_save':
                        count=len(seen)
                        assert rpc('panel_control',args)['error']['code']=='invalid_input'
                        assert len(seen)==count
                        args['payload']=json.dumps(dict(modem='slot1',previous=[],rules=[]))
                    assert rpc(row['method'],args)['ok'],op
        assert rpc('panel_read',dict(method='host_execute'))['error']['code']=='invalid_input'
        assert rpc('panel_control',dict(method='at_execute',payload='[]'))['error']['code']=='invalid_input'
        assert rpc('panel_control',dict(method='settings',payload='{}'))['error']['code']=='invalid_input'
        owner=seen[-1]['owner']
        rpc('signaling_status',user='b')
        assert seen[-1]['owner']!=owner
        use_demo=True
        assert rpc('config_status')['data']=={'state':'idle'}
        job=dict(examples['config_submit'][0],kind='ddns',payload=json.dumps(kinds['ddns']))
        assert rpc('config_submit',job)['data']['state']=='applying'
        assert rpc('config_status')['data']['id']==job['id']
        assert rpc('config_status',{'id':job['id']})['data']['state']=='applied'
        assert rpc('config_status',user='b')['data']=={'state':'idle'}
        assert rpc('config_status',{'id':job['id']},user='b')['error']['code']=='not_found'
        assert rpc('config_submit',job)['data']['state']=='applied'
        assert rpc('config_submit',dict(job,id='e'*32))['error']['code']=='conflict'
        assert rpc('ddns')['data']['label']=='example' and 'token' not in rpc('ddns')['data']
        assert rpc('signaling_packets',dict(generation='old'))['error']['code']=='conflict'
        assert rpc('overview')['ok'] and 'cellular' in seen[-1]['grants']
        sent=rpc('sms_send',examples['sms_send'][0])['data']['id']
        assert rpc('sms_list',{'section':'slot0'})['data']['messages'][-1]['box']=='outbox'
        assert rpc('sms_delete',{'section':'slot0','ids':sent+',demo1'})['ok']
        assert not rpc('sms_list',{'section':'slot0'})['data']['messages']
        result=rpc('sms_forward_configure',dict(enabled=True,token='test-only-value',clearToken=False))
        assert result['data']['tokenSet'] and 'test-only-value' not in str(result)
        assert not rpc('sms_forward_configure',dict(enabled=False,clearToken=True))['data']['tokenSet']
        n=len(seen)
        assert rpc('config_submit',dict(job,payload='[]'))['error']['code']=='invalid_input'
        assert rpc('config_status',dict(id=''))['error']['code']=='invalid_input'
        assert rpc('signaling_start',examples['signaling_start'][0],False)['error']['code']=='session'
        assert rpc('signaling_start',{'filter':'standard','duration':'-1'})['error']['code']=='invalid_input'
        assert rpc('signaling_packets',{'limit':'201'})['error']['code']=='invalid_input'
        bad=dict(examples['config_submit'][0],kind='unlisted')
        assert rpc('config_submit',bad)['error']['code']=='unsupported'
        assert len(seen)==n
        # Rebuild only the disposable provider manifest, never the stock catalog.
        profile['features'] += ['battery','battery_policy']
        (work/'adapters/provider.json').write_text(json.dumps(profile))
        subprocess.run(['cargo','build','--locked','--quiet'],cwd=work,env=env,check=True)
        assert {'battery','battery_policy'} <= set(rpc('capabilities')['data']['features'])
        power=dict(section='power',action='Manual',revision='r1',confirm=True,capacity=6800,reference=0)
        def power_call(p):
            return rpc('hardware_save',dict(section='power',payload=json.dumps(p)))
        assert power_call(dict(power,confirm=False))['error']['code']=='invalid_input'
        assert power_call(dict(power,revision=''))['error']['code']=='invalid_input'
        assert power_call(power)['ok'] and 'hardware_status' in seen[-1]['grants']
        # Exercise the real dispatcher with a deliberately over-capable provider.
        policy = dict(version=1, wireless=False, wired=False, modem=False,
                      usb='off', battery='read')
        def rebuild():
            (work/'adapters/device.json').write_text(json.dumps(policy))
            subprocess.run(['cargo','build','--locked','--quiet'],cwd=work,env=env,check=True)
        rebuild()
        listed = json.loads(subprocess.check_output([binary,'list']))
        caps = rpc('capabilities')['data']
        assert {'overview','logout','capabilities'} <= listed.keys()
        assert not {'wired','wireless','cellular','panel_control','usb_tether'} & listed.keys()
        assert not set(caps['methods']) - listed.keys()
        assert not caps['bands'] and 'battery' in caps['features'] and 'battery_policy' not in caps['features']
        n = len(seen)
        for k in ['wifi','port','usb_tether','modem_profile']:
            assert k not in caps['kinds']
            assert rpc('config_submit',dict(job,kind=k))['error']['code']=='unsupported'
        assert rpc('usb_tether')['error']['code']=='unsupported'
        assert power_call(power)['error']['code']=='unsupported'
        assert len(seen)==n
        policy['battery']='off'
        rebuild()
        assert 'battery' not in rpc('capabilities')['data']['features']
        assert 'power' not in rpc('overview')['data']
        assert 'cellular' not in seen[-1]['grants']
        assert rpc('signaling_status')['error']['code']=='unsupported'
        policy = json.loads((root/'adapters/device.json').read_text())
        rebuild()
        with socket.socket(socket.AF_UNIX) as end:
            end.connect(path)
        thread.join(2)
    assert rpc('signaling_status')['error']['code']=='unavailable'
    print(f'{len(methods)} external methods, 2 core methods and {len(kinds)} configuration kinds passed (simulated)')
