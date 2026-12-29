"""Import only matching target package payloads into the offline SWRT overlay."""
from pathlib import Path
import os, re, shutil, subprocess

SERVICES=('ufp','umdns','unetmsg','dhcpsnoop')
FILES = """
etc/init.d/ufp usr/lib/ucode/uht.so usr/sbin/ufpd usr/share/ufp/devices.bin
usr/share/ufp/plugin_dhcp.uc usr/share/ufp/plugin_mdns.uc usr/share/ufp/plugin_wifi.uc
etc/init.d/umdns etc/seccomp/umdns.json usr/sbin/umdns usr/share/ucode/cli/modules/mdns.uc
etc/hotplug.d/net/10-dhcpsnoop etc/init.d/dhcpsnoop usr/sbin/udhcpsnoop
etc/init.d/unetmsg usr/sbin/unetmsgd usr/share/ucode/unetmsg/client.uc
usr/share/ucode/unetmsg/unetmsgd-client.uc usr/share/ucode/unetmsg/unetmsgd-remote.uc
usr/share/ucode/unetmsg/unetmsgd.uc usr/share/ucode/unetmsg/utils.uc usr/lib/ucode/struct.so
""".split()

def identity(tree):
    meta=tree/'etc/openwrt_release'
    if not meta.resolve().is_relative_to(tree.resolve()) or not meta.is_file() or meta.stat().st_size>8192:
        raise ValueError('Missing target build metadata')
    result=[]
    for field in ('ID','RELEASE','REVISION','TARGET','ARCH'):
        values=re.findall(r"^DISTRIB_"+field+r"='([^'\n]+)'$",meta.read_text(),re.M)
        if len(values)!=1: raise ValueError('Missing or ambiguous build field '+field)
        result.append(values[0])
    return result

def stage(root,out,source):
    def effective(rel):
        p=out/rel
        return p if p.exists() else root/rel
    if not source:
        if not all(effective('etc/init.d/'+name).is_file() for name in SERVICES):
            print('Basic DHCP/ARP/AP identification only. Full UFP and mDNS not verified. Set SIOS_CLIENT_ROOT to matching target packages.')
        return
    source=Path(source).resolve(strict=True)
    if identity(root)!=identity(source):
        raise ValueError('Client packages do not match target build')
    if not effective('usr/lib/ucode/socket.so').is_file():
        raise ValueError('Missing ucode-mod-socket')
    for rel in FILES:
        src=source/rel
        if not src.resolve().is_relative_to(source) or src.is_symlink() or not src.is_file() or not src.stat().st_size:
            raise ValueError('Missing or unsafe client dependency '+rel)
        if rel.endswith('.so') or rel in ('usr/sbin/umdns','usr/sbin/udhcpsnoop'):
            header=subprocess.check_output(['readelf','-h',src],text=True,env=dict(os.environ,LC_ALL='C'))
            if 'AArch64' not in header: raise ValueError('Wrong architecture '+rel)
            libs=subprocess.check_output(['readelf','-d',src],text=True,env=dict(os.environ,LC_ALL='C'))
            for name in re.findall(r'NEEDED.*?\[([^\]]+)\]',libs):
                if not any(effective(folder+name).is_file() for folder in ('lib/','usr/lib/')):
                    raise ValueError('Missing library '+name)
        if effective(rel).exists():
            if effective(rel).read_bytes()!=src.read_bytes():raise ValueError('Conflicting target file '+rel)
            continue
        dst=out/rel
        dst.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(src,dst)
        dst.chmod(0o755 if rel.startswith(('usr/sbin/','etc/init.d/','etc/hotplug.d/')) else 0o644)
    # Never bring over credentials, UCI or service links from the input tree.
    for name,text in [('umdns',"config umdns\n option jail 1\n list network lan\n"),('dhcpsnoop','# Managed interfaces only\n')]:
        if not effective('etc/config/'+name).exists():
            (out/'etc/config').mkdir(parents=True,exist_ok=True)
            (out/'etc/config'/name).write_text(text)
    for service in SERVICES:
        script=effective('etc/init.d/'+service)
        order=re.search(r'^START=([0-9]+)$',script.read_text(),re.M)
        if not order:raise ValueError('Missing start order '+service)
        rel='etc/rc.d/S'+order[1]+service
        if not effective(rel).is_symlink():
            (out/'etc/rc.d').mkdir(parents=True,exist_ok=True)
            (out/rel).symlink_to('../init.d/'+service)
