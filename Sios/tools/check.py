"""No device, network or real session needed."""
from pathlib import Path
import os, subprocess, json, tempfile
root=Path(__file__).resolve().parents[1]
os.chdir(root)
os.environ['CARGO_TARGET_DIR']=str(root/'target')
subprocess.run(['cargo','build','--locked'],check=True)
subprocess.run(['python3','tools/catalog.py','--check'],check=True)
with tempfile.TemporaryDirectory() as d:
    stub=Path(d)/'ubus'
    stub.write_text('''#!/bin/sh
case "$4.$5" in
 session.access) echo "{\\"access\\":$PERMIT}";;
 network.wireless.status) test "$RADIO" = 1 || exit 1
 echo '{"radio0":{"up":true,"config":{"band":"5g"},"interfaces":[{"section":"main","config":{"mode":"ap","ssid":"Example","key":"test-secret","encryption":"sae"}}]}}';;
 system.board) echo '{"model":"Test board"}';;
 system.info) echo '{"memory":{"total":100,"available":20},"uptime":480}';;
 session.destroy) echo '{}';;
 *) exit 1;;
esac
''')
    stub.chmod(0o755)
    def call(method,permit=True,token='a'*32,radio=False,**fields):
        req=json.dumps(dict(ubus_rpc_session=token,**fields))
        env=dict(os.environ,PATH=d+':'+os.environ['PATH'],RADIO=str(int(radio)),PERMIT=json.dumps(permit))
        return json.loads(subprocess.check_output(['target/debug/sios','call',method],input=req,text=True,env=env))
    assert call('overview')['data']['system']['memory']['usedPercent']==80
    assert call('overview',clients_only='1')['data']['wireless']==[]
    assert call('overview',False)['error']['code']=='session'
    assert call('overview',token='0'*32)['error']['code']=='session'
    assert call('overview',clients_only=True)['error']['code']=='invalid_input'
    assert call('overview',bad='x'*17000)['error']['code']=='invalid_input'
    assert set(call('capabilities')['data']['methods']) == {'overview','logout','capabilities','system_time','device_identity'}
    profile=call('capabilities',radio=True)['data']
    assert 'wireless' in profile['methods'] and profile['bands']==['5g']
    for method in ['wireless','overview']:
        reply=call(method,radio=True)
        assert reply['ok'] and 'Example' in str(reply) and 'test-secret' not in str(reply)
    assert call('logout')['ok']
    assert call('not_registered')['error']['code']=='unsupported'
    print('Port and API checks passed')
