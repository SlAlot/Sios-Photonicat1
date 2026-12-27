"""Run the native SWRT dispatcher against a simulated rpcd and QModem."""
from pathlib import Path
import json, os, subprocess, tempfile

root=Path(__file__).resolve().parents[1]
overlay=root/'adapters/swrt/overlay'
os.chdir(root)
env=dict(os.environ,CARGO_TARGET_DIR=str(root/'target'))
subprocess.run(['cargo','build','--locked','--features','swrt'],env=env,check=True)
with tempfile.TemporaryDirectory() as tmp:
    d=Path(tmp)
    env.update(PATH=tmp+':'+env['PATH'],DATA=tmp)
    def tool(name,script):
        f=d/name
        f.write_text(script)
        f.chmod(0o755)
    tool('ubus','''#!/usr/bin/env python3
import os,sys,json
from pathlib import Path
obj,op,raw=sys.argv[4:]
a=json.loads(raw)
p=Path(os.environ['DATA'])/'power'
if obj=='session':
    print(json.dumps({'access':a['function'] not in os.getenv('DENY','').split(',')}))
elif obj=='luci.swrt_power' and p.exists():
    x=json.loads(p.read_text())
    if op=='configure':
        assert a['revision']==x['revision'] and a['confirm']==1
        x['car'].update(state=int(a['mode']=='ups'),timeout=60*a['minutes'])
        x['events']=[]
        if a['mode']=='daily':
            for k in ['start','stop']:
                h,m=map(int,a[k].split(':'))
                x['events'].append({'hour':h,'minute':m,'enabled':1,'enable-bits':56,'dow-bits':127,'action':int(k=='start')})
    elif op=='set_battery_capacity':x['capacity_mah']=a['capacity_mah']
    elif op in ['reset_battery_calibration','record_battery_full']:
        x['full_reference']=x['battery']['full_reference']=0 if op.startswith('reset') else 97
    elif op not in ['status','battery_capacity']:sys.exit(1)
    if not os.getenv('LOST'):p.write_text(json.dumps(x))
    print(json.dumps(x))
else:sys.exit(1)
''')
    def call(method,deny='',lost='',**a):
        req=dict(ubus_rpc_session='d'*32,**a)
        return json.loads(subprocess.check_output(['target/debug/sios','call',method],input=json.dumps(req),env=dict(env,DENY=deny,LOST=lost or env.get('LOST','')),text=True))
    def save(action,**a):
        base=dict(section='power',capacity=6800,reference=0,confirm=True,revision='a'*64,action=action)
        return call('hardware_save',section='power',payload=json.dumps({**base,**a}))
    def state():
        return call('hardware_status')['data']['power']
    def features():
        return call('capabilities')['data']['features']
    assert 'photonicat' not in features()
    assert not save('Manual')['ok']
    assert not call('config_submit',kind='port')['ok']
    assert not call('hardware_status',deny='hardware_status')['ok']
    assert not call('signaling_status')['ok']
    assert not call('mobile_network_save',action='flight',flight=True,deny='modem_action')['ok']
    assert not call('modem_at',section='slot1',command='AT',deny='panel_control')['ok']
    for kind in ['access_point','iptv','lan_vlan']:
        assert not call('config_submit',kind=kind,payload='{}',revision='r1',deny='config_status')['ok']
    assert not call('hardware_save',section='disk',payload='{}',deny='hardware_status')['ok']
    result=subprocess.check_output(['target/debug/sios','swrt-upload'],env=dict(env,REQUEST_METHOD='POST',HTTP_AUTHORIZATION=''),text=True)
    assert not json.loads(result.splitlines()[-1])['ok']
    p=d/'power'
    initial=dict(ok=True,capacity_mah=6800,full_reference=0,revision='a'*64,events=[],car=dict(state=0,timeout=0),
        battery=dict(full_reference=0,battery_mv=4100,supply_mv=5000,percentage=97,display_percentage=97,temperature=42,external_power=True))
    p.write_text(json.dumps(initial))
    assert 'photonicat' in features() and state()['mode']=='manual'
    assert 'hardware_save' not in call('capabilities',deny='hardware_status')['data']['methods']
    assert not call('hardware_save',deny='hardware_status',section='power',payload='{}')['ok']
    assert not call('hardware_save',section='power')['ok']
    assert not save('Daily',start='12:01',stop='12:01')['ok']
    assert not save('Manual',revision='b'*64)['ok']
    assert not save('Full',confirm=False)['ok']
    assert not save('Capacity',mah=999)['ok']
    assert not save('Ups',minutes=601)['ok']
    assert save('Ups',minutes=8)['ok'] and state()['minutes']==8
    assert save('Daily',start='06:05',stop='22:15')['ok'] and state()['start']=='06:05'
    assert save('Manual')['ok'] and state()['mode']=='manual'
    assert save('Full')['ok'] and state()['reference']==97
    assert save('Reset',reference=97)['ok'] and state()['reference']==0
    assert save('Capacity',mah=8100)['ok'] and state()['capacity']==8100
    p.write_text(json.dumps(initial))
    env['LOST']='1'
    assert not save('Capacity',mah=9000)['ok']
    initial['battery'].pop('battery_mv');p.write_text(json.dumps(initial))
    assert 'photonicat' not in features()
    print('PASS simulated power, fresh readback, missing hardware/keys, limits, denied ACL, lost write and stale revision')
    tool('uci','''#!/usr/bin/env python3
import sys,os,json
from pathlib import Path
p=Path(os.environ["DATA"])/'db'
db=json.loads(p.read_text())
a=[s for s in sys.argv[1:] if s!='-q']
if a[0]=='get':
    if a[1] not in db:sys.exit(1)
    print(db[a[1]])
elif a[0]=='set':
    k,v=a[1].split('=',1)
    db[k]=v
    p.write_text(json.dumps(db))
elif a[0] not in ['changes','commit']:sys.exit(1)
''')
    tool('ip','#!/bin/sh\necho "$@" >>"$DATA/ipcalls"\n')
    script=(overlay/'usr/libexec/sios-rm550-init').read_text().replace('. /usr/share/qmodem/instance.sh','qmodem_valid_instance() { return 0; }\nqmodem_config_lock() { return 0; }')
    tool('provision',script)
    tool('raw',(overlay/'usr/libexec/sios-rm550-raw').read_text().replace('/sys/class/net/','$DATA/'))
    db=d/'db'
    def check(slot,model,enabled,manual=False):
        data={'qmodem.main.enable_dial':'1','qmodem.main.sios_initial_apn':'example','qmodem.'+slot+'.name':model,'qmodem.'+slot+'.state':'enabled','qmodem.'+slot+'.enable_dial':enabled}
        if manual:
            data['qmodem.'+slot+'.apn']='private.example'
            data['qmodem.'+slot+'.force_set_apn']='1'
        db.write_text(json.dumps(data))
        subprocess.run([d/'provision',slot],env=env,check=True)
        return json.loads(db.read_text())
    assert check('other','rm551e-gl','0')['qmodem.other.enable_dial']=='0'
    manual=check('slotA','RM550V-GL','0',True)
    assert manual['qmodem.slotA.apn']=='private.example' and manual['qmodem.slotA.force_set_apn']=='1'
    result=check('slotB','RM550V-GL','0')
    assert result['qmodem.slotB.enable_dial']=='1' and result['qmodem.slotB.pdp_type']=='ipv4v6'
    assert 'qmodem.slotB.apn' not in result and result['qmodem.slotB.force_set_apn']=='0'
    result['qmodem.slotB.enable_dial']='0';db.write_text(json.dumps(result))
    subprocess.run([d/'provision','slotB'],env=env,check=True)
    assert json.loads(db.read_text())==result
    raw=d/'netB/qmi/raw_ip'
    raw.parent.mkdir(parents=True)
    raw.write_text('N')
    for _ in range(2):subprocess.run([d/'raw','slotB','netB'],env=env,check=True)
    assert raw.read_text().strip()=='Y' and (d/'ipcalls').read_text().splitlines()==['link set dev netB down']
    print('PASS simulated QModem slot discovery, first provisioning, preserved user disable, other model isolation and raw-IP readback')
