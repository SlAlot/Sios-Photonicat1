"""Exercise the real staged ucode under a fake sysfs; never write host queues."""
from pathlib import Path
import os,runpy,sys,subprocess,tempfile
here=Path(__file__).resolve().parents[1]
root=Path(sys.argv[1]).resolve()
sdk=Path(os.environ['STAGING_DIR'])
with tempfile.TemporaryDirectory() as tmp:
    d=Path(tmp)
    for script in ['native-platform/stage.py','swrt/steering.py']:
        runpy.run_path(str(here/'adapters'/script))['stage'](root,d)
    assert (d/"etc/modules.d/nf-flow").read_text()=="nf_flow_table\n"
    rules=(d/'usr/share/firewall4/templates/ruleset.uc').read_text()
    line=next(l for l in rules.splitlines() if 'Sios direct offload' in l)
    assert 'meta mark == 0 ct mark == 0' in line
    for direction in ('iifname','oifname'):
        for tun in ('tun','utun'):
            assert f'{direction} != "{tun}*"' in line
    uc=(d/'usr/libexec/network/packet-steering.uc').read_text()
    script=d/'test.uc'
    script.write_text(uc.replace('/sys/',tmp+'/sys/').replace('/proc/',tmp+'/proc/'))
    def put(name,data):
        f=d/name
        f.parent.mkdir(parents=True,exist_ok=True)
        f.write_text(str(data))
        return f
    for cpu in range(4):
        put(f'sys/bus/cpu/devices/cpu{cpu}/topology/core_id',cpu)
    put('proc/interrupts',' 41: 2 0 0 0 GIC lan9\n 64: 0 3 0 0 GIC portB\n')
    irq=put('proc/irq/41/effective_affinity_list',0)
    put('proc/irq/64/effective_affinity_list',1)
    queues=[]
    for nic,dev in [('lan9','platform/mac0'),('portB','platform/mac1'),('eth7','platform/usb4/4-1')]:
        device=d/'sys/devices'/dev
        put(device/'of_node/compatible','rockchip,rk3568-gmac\0snps,dwmac-4.20a\0')
        (device/'driver').symlink_to('/fake/driver')
        net=d/'sys/class/net'/nic
        q=net/'queues/rx-0'
        queues.append((put(q/'rps_cpus','0'),put(q/'rps_flow_cnt',512)))
        (net/'device').symlink_to(device)
    def run(*args):
        subprocess.run([sdk/'hostpkg/bin/ucode',script,*args],check=True,
            env={'LD_LIBRARY_PATH':f'{sdk}/hostpkg/lib:{sdk}/host/lib'})
        assert queues[2][0].read_text()=='0' and queues[2][1].read_text()=='512'
        return [int(r.read_text(),16) for r,_ in queues[:2]]
    a,b=run('1')
    assert a!=b and not a&1 and not b&2 and a and b,(a,b)
    assert all(r.read_text()=='512' for _,r in queues)
    put('sys/devices/platform/mac0/of_node/compatible','rockchip,rk3568-gmac-other\0')
    assert run('1')[0]==1
    put('sys/devices/platform/mac0/of_node/compatible','rockchip,rk3568-gmac\0')
    assert not run('1')[0]&1
    irq.write_text('0-3')
    assert run('1')[0]==1
    assert run('0')==[0,0]
    assert run('-l','256','2')==[15,15]
    assert queues[0][1].read_text()=='256'
    put('sys/bus/cpu/devices/cpu2/online',0)
    assert run('1')==[15,15]
    assert run('0')==[0,0]
    assert queues[0][1].read_text()=='256'
    print('PASS GMAC IRQ, multi-core fallback, USB isolation, RFS, disabled, all CPUs and CPU offline')
    # Test rule predicates with real packets. No flowtable required in the host
    # kernel. A hit here proves eligibility only, not an accelerated packet.
    predicate=line.split('{%+ endif %}',1)[1].split('counter flow offload',1)[0]
    subprocess.run(['unshare','-Urn','bash','-es','--',predicate],input=r"""
set -euo pipefail
ip link set lo up
ip link add direct0 type dummy
ip link add tun7 type dummy
ip link add utun9 type dummy
for dev in direct0 tun7 utun9;do ip link set "$dev" up;done
ip addr add 192.0.2.1/32 dev lo
ip route add default dev direct0 src 192.0.2.1
ip route add 198.51.100.6 dev tun7 src 192.0.2.1
ip route add 198.51.100.7 dev utun9 src 192.0.2.1
nft add table inet verify
nft 'add chain inet verify out {type filter hook output priority -140; policy accept;}'
nft 'add rule inet verify out udp dport 22002 meta mark set 0xa10000'
nft 'add rule inet verify out udp dport 22003 ct mark set 0xa20000'
nft 'add rule inet verify out udp dport 22004 meta mark set 0x10'
nft 'add rule inet verify out udp dport 22005 ct mark set 0x340000'
nft 'add rule inet verify out udp dport 22001-22007 counter'
nft "add rule inet verify out $1 counter"
python3 - <<'SEND'
import socket
for i in range(1,8):
    with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as s:
        s.sendto(b'x',('198.51.100.'+str(i),22000+i))
SEND
nft list chain inet verify out | awk '/counter packets/{for(i=1;i<=NF;i++) if($i=="packets") {n++;if($(i+1)!=(n==1?7:1))bad=1}}END{exit n!=2||bad}'
echo 'PASS 7 UDP packets, only unmarked non-tunnel direct traffic eligible'
""",text=True,check=True)
