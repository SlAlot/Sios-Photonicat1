"""Offline fixtures. The listener and port scripts see a fake network, UCI and sysfs."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
overlay = Path(__file__).resolve().parents[1]/'adapters/swrt/overlay/usr/sbin'
with tempfile.TemporaryDirectory() as td:
    root = Path(td)
    env = dict(os.environ, PATH=td+':'+os.environ['PATH'], MOCK=td)
    def tool(name, body):
        path=root/name
        path.write_text('#!/bin/sh\n'+body+'\n')
        path.chmod(0o755)
    tool('sleep',':')
    tool('jsonfilter', '''jq -er '.["ipv4-address"][0].address' ''')
    tool('uhttpd','echo restart >> "$MOCK/changes"')
    tool('curl','''case "$*" in
        *:8080/cgi-bin/luci/*)
            case "$BAD" in
                recovery) exit 1;;
                forbidden) echo 'HTTP/1.1 403 Forbidden';;
                login) printf 'HTTP/1.1 403 Forbidden\\r\\nX-LuCI-Login-Required: yes\\r\\n';;
                *) echo 'HTTP/1.1 200 OK';;
            esac;;
        *:80/*) [ "$BAD" != main ] && echo sios-methods;;
        *) exit 1;;
    esac''')
    tool('uci','''[ "$1" = -q ] && shift
    case "$1" in
        get) cat "$MOCK/$2" 2>/dev/null;;
        changes|commit) :;;
        delete) rm -f "$MOCK/$2";;
        add_list|set) printf %s "${2#*=}" > "$MOCK/${2%%=*}";;
        *) exit 1;;
    esac''')
    tool('ubus','''case "$2.$3" in
    network.interface.lan.status) if [ -f "$MOCK/lease" ];then cat "$MOCK/lease";exit;fi; echo '{"ipv4-address":[{"address":"192.0.2.9"}]}';;
    network.interface.wan.status)
        if [ -f "$MOCK/applied" ] && [ "$RESULT" = good ];then
            echo '{"up":false,"autostart":false}'
        else echo '{"up":false}'; fi;;
    uci.get) echo '{"values":{"br0":{"name":"bridge","type":"bridge","ports":["enB"]}}}';;
    session.create) echo '{"ubus_rpc_session":"abcdeabcdeabcdeabcdeabcdeabcdeab"}';;
    session.grant) :;;
    uci.set) echo "$4" | jq -c '[.section,.values]' >> "$MOCK/mutations";;
    uci.apply)
        mkdir "$MOCK/bridge/brif/enA"
        touch "$MOCK/applied";;
    uci.rollback|uci.confirm) echo "$3" > "$MOCK/result";;
    *) exit 1;;
    esac''')
    def write(**kw):
        for k,v in kw.items():(root/k).write_text(v)
    write(**{'network.lan.proto':'static','network.lan.ipaddr':'192.0.2.9/24',
        'uhttpd.sios.home':'/www-sios','uhttpd.main.listen_http':'192.0.2.9:8080',
        'uhttpd.sios.enabled':'0','network.wan.proto':'dhcp','network.wan6.proto':'dhcpv6',
        'network.lan.device':'bridge','network.br0.ports':'enB','network.wan.device':'enA',
        'network.wan6.device':'enA','swrt_uplink.main.port_mode':'auto'})
    script=(overlay/'sios-listeners').read_text().replace('/var/lock/',td+'/').replace('/etc/init.d/uhttpd','uhttpd')
    for fail in ['recovery','forbidden','main','login','']:
        success=fail in ('login','')
        write(**{'uhttpd.sios.enabled':'0'})
        result=subprocess.run(['sh','-c',script],env=dict(env,BAD=fail))
        assert (result.returncode==0)==success
        assert (root/'uhttpd.sios.enabled').read_text()==('1' if success else '0')
        assert (root/'uhttpd.main.listen_http').read_text()=='192.0.2.9:8080'
    assert (root/'uhttpd.sios.listen_http').read_text()=='192.0.2.9:80'
    print('PASS simulated LAN-only listeners and LuCI recovery on either probe failure')
    write(**{'network.lan.proto':'dhcp','network.lan.device':'br-lan','swrt_uplink.main.port_mode':'lan'})
    for address,saved,success in [('192.168.5.55','',False),('203.0.113.2','sios_ap',False),('192.168.5.55','sios_ap',True)]:
        write(**{'network.sios_ap_restore':saved,'lease':json.dumps({'up':True,'l3_device':'br-lan','ipv4-address':[{'address':address}]})})
        assert (subprocess.run(['sh','-c',script],env=env).returncode==0)==success
    assert (root/'uhttpd.main.listen_http').read_text()=='192.168.5.55:8080'
    assert (root/'uhttpd.sios.listen_http').read_text()=='192.168.5.55:80'
    (root/'lease').unlink()
    write(**{'network.lan.proto':'static','network.lan.device':'bridge','swrt_uplink.main.port_mode':'auto'})
    print('PASS private DHCP on managed AP only')
    tool('ip','echo "$*" >> "$MOCK/ip.log"')
    tool('udhcpc','[ "$RESULT" = dhcp ]')
    for dev,up in [('enA','1'),('enB','1')]:
        (root/dev/'device').mkdir(parents=True)
        write(**{dev+'/carrier':up,dev+'/carrier_changes':'1'})
    (root/'bridge/brif/enB').mkdir(parents=True)
    tick=(overlay/'sios-port-watch').read_text().split('while ! /usr/sbin/')[0]+'\ntick\n'
    for folder in ['/sys/class/net/','/var/lock/','/var/run/']:tick=tick.replace(folder,td+'/')
    for outcome in ['dhcp','bad','good']:
        for name in ['applied','result','mutations','sios-ports.last']:(root/name).unlink(missing_ok=True)
        def tick_once():
            subprocess.run(['sh','-c',tick],env=dict(env,RESULT=outcome))
            assert (root/'bridge/brif/enB').is_dir()
            assert not (root/'ip.log').exists()
        tick_once()
        assert not (root/'applied').exists()
        tick_once()
        if outcome=='dhcp':
            assert not (root/'applied').exists()
        else:
            assert (root/'result').read_text().strip()==('rollback' if outcome=='bad' else 'confirm')
            assert [json.loads(s) for s in (root/'mutations').read_text().splitlines()]==[
                ['br0',{'ports':['enB','enA']}],['wan',{'auto':'0'}],['wan6',{'auto':'0'}]]
            (root/'bridge/brif/enA').rmdir()
    print('PASS DHCP upstream retained, LAN fallback, failed apply rollback, fixed LAN unchanged')

# Fresh image defaults only. No production UCI or credentials are read.
import sys
sys.path.insert(0,str(overlay.parents[2]))
from radios import wireless, field
def fixture_radio(name,path):
    return f"config wifi-device '{name}'\n option path '{path}'\n option band '5g'\n option channel '36'\n option htmode 'HE20'\n option disabled '0'\n option country 'CN'\n"
fixture=fixture_radio('a','bus/mmc_host/a')+fixture_radio('b','bus.pcie/b')+'''config wifi-iface 'main'
 option device 'a'
 option network 'lan'
 option mode 'ap'
 option ssid 'Example'
 option encryption 'psk2'
 option key 'test-only'
 option disabled '0'
config wifi-iface 'sta'
 option network 'wwan'
 option mode 'sta'
 option disabled '1'
'''
rows=wireless(fixture).split('config wifi-iface ')[1:]
assert {field(row,'device'):field(row,'ssid') for row in rows}=={'a':'Sios-Photonicat1-2.4G','b':'Sios-Photonicat1-5G'}
assert field(fixture,'key')=='test-only' and field(fixture,'encryption')=='psk2'
assert len(rows)==2 and all(field(row,'key') is None and field(row,'encryption')=='none' for row in rows)
assert 'test-only' not in wireless(fixture)
print('PASS default SSIDs, board/PCI mapping and AP security')

# Run the same parser as the gateway without a real wireless device or writes.
factory=(overlay.parent/'libexec/sios-wifi-factory').read_text()
functions=factory.split('factory() {',1)[0]
def radio_sh(cmd,data):
    return subprocess.run(['sh','-ec',functions+'\n'+cmd],input=data,text=True,check=True,capture_output=True).stdout
def sample(path,fmt,flags='',two=True):
    iw='Supported interface modes:\n * AP\nBand 1:\n HT20/HT40\n'
    if two: iw+=' * 2412.0 MHz [1] (20.0 dBm)\n'
    if fmt:
        iw+='Band 2:\n HT20/HT40\n VHT Capabilities (0x123):\n'
        if fmt=='HE': iw+=' HE Iftypes: AP\n'
        iw+=''.join(f' * {5000+5*n}.0 MHz [{n}] (20.0 dBm) {flags}\n' for n in (36,40,44,48))
    return radio_sh('iw() { cat; }; probe phy7 '+path,iw)
board=sample('bus/mmc_host/a','VHT')
def choose(extra):
    return radio_sh('plan bus/mmc_host/a',extra+board).splitlines()
assert choose('')==['bus/mmc_host/a 2g HT20 auto']
for bus in ('pcie','usb','bus/mmc_host/other'):
    assert choose(sample(bus,'HE'))==['bus/mmc_host/a 2g HT20 auto',bus+' 5g HE80 36']
assert choose(sample('pcie','VHT'))[-1]=='pcie 5g VHT80 36'
for extra in (sample('pcie',None),sample('pcie','HE','(no IR)'),sample('pcie','HE','(disabled)')):
    fallback=choose(extra)
    assert fallback==['pcie 2g HT20 auto','bus/mmc_host/a 5g VHT80 36']
    result=radio_sh('country=CN; render','\n'.join(fallback)+'\n')
    assert "option ssid 'Sios-Photonicat1-2.4G'" in result and "option ssid 'Sios-Photonicat1-5G'" in result
    assert 'option key' not in result and result.count("option encryption 'none'")==2
assert choose(sample('usb','HE','(no 80MHz)'))[-1]=='usb 5g HE20 36'
assert choose(sample('pcie','HE','(no IR)',False))==choose('')
assert choose(sample('pcie','VHT')+sample('usb','HE'))[-1]=='usb 5g HE80 36'
print('PASS factory AP detection, SDIO/PCIe/USB, HE/VHT, passive channels and absent cards')
