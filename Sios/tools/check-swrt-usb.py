"""Use a disposable sysfs tree and simulated netifd. No hardware or host networking."""
import os, subprocess as sp, sys, tempfile
from pathlib import Path
root,qemu=map(Path,sys.argv[1:])
with tempfile.TemporaryDirectory() as tmp:
    t=Path(tmp)
    for p in ['etc/sios','var/run','sys/class/net/br-lan/brif','tmp/sysinfo','usr/libexec']:
        (t/p).mkdir(parents=True)
    def exe(name,s):
        f=t/name
        f.write_text('#!/bin/sh\n'+s)
        f.chmod(0o755)
    exe('uci','[ "$2" = get ] || exit 1; case "$3" in network.lan.device) echo br-lan;; network.lan.proto) echo static;; *) exit 1;; esac')
    exe('ubus','''case "$3" in
    get) echo '{"values":{}}';;
    add_device|remove_device)
        n=$(echo "$4"|jq -er .name)
        echo "$3 $n" >> "$MOCK/actions"
        path="$MOCK/sys/class/net/br-lan/brif/$n"
        if [ "$3" = add_device ];then mkdir "$path";else rmdir "$path";fi;;
    *) exit 1;;esac''')
    for name,driver,external in [('st0123abcd','r8152',True),('stabcdef01','r8152',False),('st12345678','qmi_wwan',True),('wwan0','qmi_wwan',False)]:
        net=t/'sys/class/net'/name
        dev=t/'sys/devices'/name/'usb1/1-1/1-1:1.0'
        net.mkdir()
        dev.mkdir(parents=True)
        (net/'device').symlink_to(dev)
        (dev/'driver').symlink_to('/tmp/'+driver)
        (dev.parent/'idVendor').write_text('abcd')
        node=dev.parents[2]/'of_node'
        node.mkdir()
        (node/'dr_mode').write_bytes(b'host\0')
        if external:(node/'extcon').touch()
    legacy=(root/'usr/libexec/sios-usb-lan').exists()
    if legacy:
        raw=(root/'usr/libexec/sios-usb-lan').read_text()
        for folder in ['/sys/','/etc/','/var/']:raw=raw.replace(folder,tmp+folder)
        def apply():
            sp.run(['sh','-c',raw,'sh','apply'],env=dict(os.environ,MOCK=tmp,PATH=tmp+':'+os.environ['PATH']),check=True)
        apply()
        assert not (t/'actions').exists()
        (t/'etc/sios/usb-lan').touch()
        apply();apply()
        (t/'etc/sios/usb-lan').unlink()
        apply()
        assert (t/'actions').read_text().splitlines()==['add_device st0123abcd','remove_device st0123abcd']
        print('PASS LAN addition, idempotence, storage rollback, internal bus and QMI exclusion')
    (t/'tmp/sysinfo/board_name').write_text('ariaboard,photonicat')
    import shutil
    for name,src in [('engine',root/'usr/libexec/sios-engine'),('qemu',qemu)]:shutil.copy2(src,t/name)
    for name in ['st0123abcd','stabcdef01','st12345678','wwan0']:
        dev=t/'sys/devices'/name/'usb1/1-1/1-1:1.0'
        if name=='st0123abcd':
            node=dev.parents[2]/'of_node'
            (node/'extcon').unlink()
            (node/'dr_mode').write_bytes(b'otg\0' if legacy else b'host\0')
            (node/'sios,external-usb').touch()
        (dev.parent/'idProduct').write_text('1111')
        net=t/'sys/class/net'/name
        (net/'uevent').write_text('INTERFACE='+name+'\n')
        (net/'device').unlink()
        (net/'device').symlink_to('/'+str(dev.relative_to(t)))
        result=sp.run(['unshare','-Ur','chroot',tmp,'/qemu','/engine','usb-identify',name],capture_output=True)
        if name=='st0123abcd':
            assert b'"ifname":"st' in result.stdout,(result.stdout,result.stderr)
        else:assert b'ifname' not in result.stdout and b'unsupported' in result.stdout,result.stdout
    print('PASS ARM64 usb-identify on synthetic external and internal controllers')
    if legacy:
        # A role switch and UDC on the internal controller are never candidates.
        raw=(root/'usr/libexec/sios-usb-output').read_text().replace('/sys/',tmp+'/sys/')
        def role_status(expect):
            r=sp.run(['sh','-c',raw,'sh','status'],capture_output=True,text=True)
            if expect is None:assert r.returncode!=0,r
            else:assert r.returncode==0 and r.stdout.strip()==expect,r
        config=t/'sys/kernel/config'
        config.mkdir(parents=True)
        for name in ['modem','external']:
            controller=t/'sys/devices'/name
            switch=t/'sys/class/usb_role'/(name+'-role-switch')
            u=controller/'gadget/udc'/name
            u.mkdir(parents=True)
            (u/'function').write_text('')
            (u/'state').write_text('configured')
            switch.mkdir(parents=True)
            (switch/'device').symlink_to(controller)
            (switch/'role').write_text('host')
            (t/'sys/class/udc').mkdir(exist_ok=True)
            (t/'sys/class/udc'/name).symlink_to(u)
        role_status(None)
        (controller/'of_node').mkdir()
        (controller/'of_node/sios,external-usb').touch()
        role_status('host')
        (switch/'role').write_text('device')
        role_status('idle')
        (u/'function').write_text('foreign')
        role_status(None)
        g=config/'usb_gadget/sios-pcat'
        f=g/'functions/ncm.link'
        f.mkdir(parents=True)
        (f/'ifname').write_text('siosg0')
        (g/'UDC').write_text('external')
        role_status('ncm detached')
        (t/'sys/class/net/br-lan/brif/siosg0').mkdir()
        (u/'state').write_text('not attached')
        role_status('ncm waiting')
        (u/'state').write_text('configured')
        role_status('ncm connected')
        assert (t/'sys/class/usb_role/modem-role-switch/role').read_text()=='host'
        print('PASS role isolation, missing or foreign UDC, bridge and enumeration readback')
        # Run the boot dispatcher with a simulated sysfs and stub the hardware writes.
        boot=raw.replace('/etc/',tmp+'/etc/').replace('case "$1" in\n    restore)', '''case "$1" in
        ncm|ecm|rndis|host) echo "$1"; exit 0;;
        restore)''')
        exe('restore-test',boot)
        def restore(expected):
            run=sp.run([t/'restore-test','restore'],text=True,capture_output=True)
            if expected is None:assert run.returncode!=0 and not run.stdout,run
            else:assert run.returncode==0 and run.stdout.strip()==expected,run
        saved=t/'etc/sios/usb-output'
        saved.write_text('ncm')
        restore('') # idempotent, no role change
        (g/'UDC').write_text('')
        restore(None) # foreign binding
        (u/'function').write_text('')
        for profile in ['ncm','ecm','rndis']:
            saved.write_text(profile)
            restore(profile)
        saved.write_text('bad')
        restore(None)
        saved.unlink()
        restore('host')
        assert (t/'sys/class/usb_role/modem-role-switch/role').read_text()=='host'
        print('PASS simulated boot dispatch, saved profiles, invalid and foreign state')
    else:
        assert not (root/'usr/libexec/sios-usb-output').exists()
        assert not (root/'etc/init.d/sios-usb-lan').exists()
        node=t/'sys/devices/external/of_node'
        node.mkdir(parents=True)
        (node/'sios,external-usb').touch()
        print('PASS host-only, no LAN bridge or gadget helpers')
    # Exercise the installed early return without invoking UCI or the scanner.
    for hook in ('usb/20-modem-usb','net/20-modem-net'):
        src=root/'etc/hotplug.d'/hook
        if not src.exists():continue  # stage before base image overlay
        guard=src.read_text().split('manual=$(uci',1)[0]
        assert 'sios,external-usb' in guard
        guard=guard.replace('/sys',tmp+'/sys')+'\necho scan\n'
        for name in ['modem','external']:
            for action in ('bind','add','remove'):
                path=f'/devices/{name}/xhci-hcd.0.auto/usb1/1-1'
                run=sp.run(['sh','-c',guard],env=dict(os.environ,DEVPATH=path,ACTION=action),
                           capture_output=True,text=True,check=True,timeout=3)
                assert run.stdout.strip()==('scan' if name=='modem' else '')
        print('PASS hotplug isolation',hook)
