"""Offline QModem / hotplug test. Real ARM64 UCI, mocked procd, modem and netifd.
Arguments: extracted Test2 root, qemu-aarch64-static, optional fixture output.
Use --final with a newly extracted firmware root to exercise the installed scripts.
"""
import os, subprocess as sp, sys, json, shlex, tempfile, shutil
from pathlib import Path
repo=Path(__file__).resolve().parents[1]
sys.path.insert(0,str(repo/'adapters/swrt'))
import qmodem
root,qemu=map(lambda p:Path(p).resolve(),sys.argv[1:3])
final='--final' in sys.argv
if final:
    for path in ['usr/share/qmodem/modem_dial.sh','etc/init.d/qmodem_network','usr/bin/quectel-CM-M','usr/libexec/sios-rm550-raw']:
        assert (root/path).stat().st_mode & 0o111 == 0o111,path
with tempfile.TemporaryDirectory() as tmp:
    home=Path(tmp)
    overlay=root if final else repo/'adapters/swrt/overlay'
    def tool(name,code):
        p=home/name
        p.write_text(code)
        p.chmod(0o700)
    for folder in ['cfg','deltas','overrides','sys/wwan7/qmi','run']: (home/folder).mkdir(parents=True)
    env=dict(os.environ,PATH=tmp+':/usr/bin:/bin',QMODEM_LOCK_DIR=tmp)
    def run(*args,**kw):
        return sp.check_output(args,cwd=home,text=True,env=env,timeout=20,**kw).strip()
    tool('uci',f'#!/bin/sh\nexec "{qemu}" -L "{root}" "{root}/sbin/uci" -c "{tmp}/cfg" -C "{tmp}/overrides" -t "{tmp}/deltas" "$@"\n')
    for cfg in ['mwan3','firewall','network','swrt_uplink']:
        shutil.copyfile(root/'etc/config'/cfg,home/'cfg'/cfg)
    if final:
        models=json.loads((root/'usr/share/qmodem/modem_support.json').read_text())['modem_support']
        for bus in ('usb','pcie'):
            assert models[bus]['rm550v-gl']==(models[bus].get('rm551-gl') or models[bus]['rm551e-gl'])
        for file in ['usr/bin/quectel-CM-M','usr/bin/modem_scand','etc/rc.d/S99qmodem_network','etc/rc.d/S96sios-multiwan','usr/bin/ping','usr/sbin/nft']:
            assert (root/file).is_file(),file
        for name in ['qmi_wwan','xt_statistic','xt_mark','nft_compat']:
            assert list(root.glob('lib/modules/*/'+name+'.ko')),name
    main=(root/'etc/config/qmodem').read_text() if final else """config main main
    option enable_dial '1'
"""
    (home/'cfg/qmodem').write_text(main+"""
config modem-device '6_1'
    option name 'RM550V-GL'
    option data_interface 'usb'
    option state 'enabled'
    option enable_dial '0'
""")
    (home/'cfg/dhcp').touch()
    def get(k):return run('uci','-q','get',k)
    def setval(k,v):
        run('uci','set',k+'='+v)
        run('uci','commit',k.split('.')[0])
    if final:
        assert all(get('qmodem.main.'+k)=='1' for k in ('enable_usb_scan','enable_pcie_scan','enable_dial'))
    for name in ['ip','logger','ifup','ifdown','reload']:
        tool(name,'#!/bin/sh\necho '+name+' "$@" >> events\n')
    tool('ubus','#!/bin/sh\ncat service.json\n')
    tool('quectel-CM-M','#!/bin/sh\nprintf "%s\\n" "$@" >args\nsleep 0.1\n')
    instance=root/'usr/share/qmodem/instance.sh'
    for name in ['sios-rm550-init','sios-rm550-raw']:
        tool(name,(overlay/'usr/libexec'/name).read_text().replace('/usr/share/qmodem/instance.sh',str(instance)).replace('/sys/class/net/',tmp+'/sys/'))
    svc=(root/'etc/init.d/qmodem_network').read_text()
    dial=(root/'usr/share/qmodem/modem_dial.sh').read_text()
    if not final:
        # Load pristine files alongside Test2 for generating Test5 changes.
        pristine=Path(os.environ['SWRT_PRISTINE'])
        svc=qmodem.network((pristine/'etc/init.d/qmodem_network').read_text())
        dial=qmodem.dial((pristine/'usr/share/qmodem/modem_dial.sh').read_text())
    body=svc[svc.index('start_service()'):svc.index('_hang()\n{')].replace('/usr/libexec/',tmp+'/')
    tool('boot', '''#!/bin/bash
. "'''+str(instance)+'''"
MODEM_RUNDIR="$PWD/run"
config_load() { :; }
config_get() { printf -v "$1" %s "$(uci -q get qmodem.$2.$3)"; }
config_foreach() { "$1" 6_1; }
procd_open_instance() { echo "instance $1" >>events; }
procd_set_param() { :; }
procd_close_instance() { :; }
rc_procd() { echo nested >>events; "$@"; }
_hang() { echo hang >>events; }
'''+body+'\n"$1"\n')
    (home/'service.json').write_text('{}')
    run('./boot','start_service')
    assert (home/'events').read_text().splitlines()[0]=='instance modem_6_1'
    assert 'nested' not in (home/'events').read_text()
    assert [get('qmodem.6_1.'+k) for k in ('enable_dial','force_set_apn','pdp_type')]==['1','0','ipv4v6']
    for key in ['main.sios_initial_apn','6_1.apn','6_1.apn2']:
        assert sp.run(['uci','-q','get','qmodem.'+key],cwd=tmp,env=env,stdout=sp.DEVNULL).returncode!=0
    for running in [False,True]:
        (home/'service.json').write_text(json.dumps({'qmodem_network':{'instances':{'modem_6_1':{'running':running}}}}))
        run('./boot','reload_service')
    assert (home/'events').read_text().count('instance modem_6_1')==2
    setval('qmodem.6_1.enable_dial','0')
    run('./boot','reload_service')
    assert get('qmodem.6_1.enable_dial')=='0' and (home/'events').read_text().splitlines()[-1]=='hang'
    setval('qmodem.6_1.enable_dial','1')
    raw=home/'sys/wwan7/qmi/raw_ip'
    raw.write_text('N')
    body=dial[dial.index('append_to_fw_zone()'):dial.index('flush_if()')]+dial[dial.index('\nqmi_dial()'):dial.index('\nat_dial()')]
    body=body.replace('/usr/libexec/sios-rm550-raw',tmp+'/sios-rm550-raw').replace('/usr/bin/quectel-CM-M',tmp+'/quectel-CM-M').replace('/etc/os-release',str(root/'etc/os-release'))
    for name in ['network','firewall','dhcp']:body=body.replace('/etc/init.d/'+name,tmp+'/reload')
    tool('connect', '''#!/bin/bash
. "'''+str(instance)+'''"
m_debug() { :; }
set_led() { :; }
handle_5gethernet() { :; }
cleanup_bridge_passthrough() { :; }
MODEM_RUNDIR="$PWD/run"
modem_config=6_1
interface_name=6_1
interface6_name=6_1v6
driver=qmi
modem_netcard=wwan7
manufacturer=quectel
platform=qualcomm
metric=30
pdp_type=$1
force_set_apn=$(uci get qmodem.6_1.force_set_apn)
apn=$(uci -q get qmodem.6_1.apn)
log_file="$PWD/log"
QMODEM_GENERATION=mock
auth=none
'''+body+'\nset_if || exit 1\n: >args\nqmi_dial || test -s args\n')
    run('./connect','ipv4v6')
    assert raw.read_text().strip()=='Y'
    args=(home/'args').read_text().splitlines()
    assert '-4' in args and '-6' in args and args[args.index('-i')+1]=='wwan7'
    assert '-F' not in args and '-s' not in args
    setval('qmodem.6_1.force_set_apn','1')
    run('./connect','ipv4v6')
    args=(home/'args').read_text().splitlines()
    assert '-F' not in args and '-s' not in args
    setval('qmodem.6_1.apn','private.example')
    run('./connect','ipv4v6')
    args=(home/'args').read_text().splitlines()
    assert '-F' in args and args[args.index('-s')+1]=='private.example'
    run('uci','delete','qmodem.6_1.apn')
    setval('qmodem.6_1.force_set_apn','0')
    run('./connect','ipv4v6')
    args=(home/'args').read_text().splitlines()
    assert '-F' not in args and '-s' not in args
    assert get('network.6_1.proto')=='dhcp' and get('network.6_1v6.proto')=='dhcpv6'
    assert get('network.6_1.device')=='wwan7' and get('network.6_1v6.device')=='@6_1'
    assert {'6_1','6_1v6'} <= set(get('firewall.@zone[1].network').split())
    hook=(root/'etc/hotplug.d/iface/95-swrt-qmodem-mwan').read_text().replace('/etc/init.d/sios-multiwan',tmp+'/reload').replace('/var/lock/',tmp+'/')
    tool('hook',hook)
    for interface in ['6_1v6','6_1','6_1']:
        run('env','ACTION=ifup','INTERFACE='+interface,'./hook')
    assert get('mwan3.swrt_failover.use_member').split()==['wired','swrt_6_1']
    assert get('mwan3.swrt_6_1.interface')=='6_1'
    outputs=[arg for arg in sys.argv[3:] if arg!='--final']
    if outputs:
        snapshot={}
        for pkg in ['mwan3','network','swrt_uplink']:
            rows=snapshot[pkg]={}
            for line in run('uci','-n','export',pkg).splitlines():
                tokens=shlex.split(line)
                if not tokens or tokens[0]=='package':continue
                op,k,v=tokens
                if op=='config':row=rows[v]={'.type':k}
                elif op=='list':row.setdefault(k,[]).append(v)
                else:row[k]=v
        with Path(outputs[0]).open('x') as dest: json.dump(snapshot,dest)
    run('./connect','ipv6')
    assert sp.run(['uci','-q','get','network.6_1'],cwd=tmp,env=env).returncode!=0
    assert get('network.6_1v6.device')=='wwan7'
    run('./connect','ipv4v6')
    assert get('network.6_1v6.device')=='@6_1'
    run('./connect','ip')
    assert sp.run(['uci','-q','get','network.6_1v6'],cwd=tmp,env=env).returncode!=0
    setval('network.6_1.modem_config','foreign')
    assert sp.run(['./connect','ip'],cwd=tmp,env=env).returncode!=0
    assert get('network.6_1.modem_config')=='foreign'
    print('PASS ARM64 UCI + QModem boot, crash, manual off, auto/manual/auto APN, CM args, raw-IP, DHCP, IPv6-only, ownership, repeated UCI member hotplug')
