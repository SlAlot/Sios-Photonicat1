"""Offline check for the native fw4 and RFS overlay or the assembled root."""
from pathlib import Path
import argparse,subprocess,json

def check(root,partial=False,queues=False):
    def require(cond,msg):
        if not cond: raise SystemExit(msg)
    lib=(root/'usr/share/ucode/fw4.uc').read_text()
    rules=(root/'usr/share/firewall4/templates/ruleset.uc').read_text().split('chain forward {',1)[-1]
    require(all(s in lib for s in ('sios_owner == "client_access"','sios_managed == "1"','sios_client_[0-9a-f]{12}')), 'Missing managed pause ownership')
    require(0<=rules.find('Sios early pause')<rules.find('flow offload @ft')<rules.find('ct state vmap'), 'Invalid forward order')
    line=next((l for l in rules.splitlines() if 'flow offload @ft' in l),'')
    gmac=(root/'usr/libexec/sios-gmac').is_file()
    guard='meta mark == 0 ct mark == 0' if gmac else 'meta mark & 0xff00ffff == 0 ct mark & 0xff00ffff == 0'
    if gmac:
        steering=(root/'usr/libexec/network/packet-steering.uc').read_text()
        require('gmac_irq_cpu(dev)' in steering and 'if (local_flows == null)' in steering,'Missing RPS/RFS isolation')
    for word in (guard,'ct direction original','Sios direct offload'):
        require(word in line,word)
    for direction in ('iifname','oifname'):
        for iface in ('tun','utun'):
            require(f'{direction} != "{iface}*"' in line,'Missing tunnel guard')
    for name in ('usr/libexec/sios/steering','etc/init.d/sios-steering'):
        p=root/name
        require(p.is_file() and p.stat().st_mode&0o111,name)
        subprocess.run(['sh','-n',p],check=True)
    for prefix in ('S97','K03'):
        p=root/'etc/rc.d'/(prefix+'sios-steering')
        require(p.is_symlink() and p.resolve()==(root/'etc/init.d/sios-steering').resolve(),str(p))
    if partial:return
    require('sios-observe' in (root/'etc/init.d/sios-ports').read_text(),'Missing observation directory')
    for prog,marker in [('usr/libexec/sios-engine',b'sios-observe'),('usr/sbin/wlmb-server',b'sios-observe')]:
        require(marker in (root/prog).read_bytes(),prog)
    acl=json.loads((root/'usr/share/rpcd/acl.d/sios.json').read_text())['sios']
    for role,method in [('read','hnat_qos'),('write','hnat_qos_save')]:
        granted=set(acl[role]['ubus']['sios'])
        require(granted & {'hnat_qos','hnat_qos_save'}==({method} if queues else set()),role+' queue ACL')
    if queues:
        require((root/'usr/libexec/sios/hnat-qos').stat().st_mode&0o111,'Missing queue provider')

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('root',type=Path)
    parser.add_argument('--queues',action='store_true')
    a=parser.parse_args()
    check(a.root,queues=a.queues)
    print('Native platform rootfs checks passed')
