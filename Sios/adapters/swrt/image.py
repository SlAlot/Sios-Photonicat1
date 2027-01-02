"""Offline SWRT ext4 image assembly. No block devices, mounts or network IO."""
import argparse,hashlib,ipaddress,json,os,re,shutil,struct,subprocess,tempfile,zlib
from pathlib import Path
def run(*args,**kwargs):
    return subprocess.run(args,check=True,**kwargs)
def sha(path):
    with path.open('rb') as f:
        return hashlib.file_digest(f,'sha256').hexdigest()
def schedule_acl(text):
    acl=json.loads(text)
    methods=acl['luci-app-network-panel']['write']['ubus']['network-panel']
    if 'lock_execute' not in methods:
        raise ValueError('missing native lock control')
    if 'lock_schedule_save' not in methods:
        methods.append('lock_schedule_save')
    return json.dumps(acl,ensure_ascii=False,indent=2)+'\n'

def patch(root,out,engine):
    from swrt_inputs import firmware_version
    version = firmware_version()
    def save(relative,text):
        p=out/relative
        p.parent.mkdir(parents=True,exist_ok=True)
        p.write_text(text)
        p.chmod(0o755 if (root/relative).stat().st_mode&0o111 else 0o644)
    def change(relative,fn):
        old=(root/relative).read_text()
        new=fn(old)
        assert old!=new,relative
        save(relative,new)
    import upgrade,qmodem
    for hook in ('usb/20-modem-usb','net/20-modem-net'):
        change('etc/hotplug.d/'+hook,qmodem.skip_external_events)
        run('sh','-n',out/'etc/hotplug.d'/hook)
    run('python3',Path(__file__).resolve().parents[2]/'tools/check-swrt-fetch.py',root)
    change('usr/libexec/swrt-upgrade',upgrade.adapt)
    change('etc/swrt-release.json',lambda s:json.dumps(dict(board=json.loads(s)['board'],repository='SlAlot/Sios-Photonicat1',version=version,base_commit=json.loads(s)['commit']))+'\n')
    change('www/luci-static/resources/view/system/swrt-upgrade.js',lambda s:s.replace('SlAlot/ImmortalWrt_Photonicat1','SlAlot/Sios-Photonicat1').replace('SWRT','Sios'))
    change('www/luci-static/resources/view/status/include/10_system.js',lambda s:s.replace("(L.isObject(boardinfo.release)?boardinfo.release.description+' / ':'')+(luciversion||'')",f"'Sios-{version}'"))
    change('etc/openwrt_release',lambda s:re.sub(r"(?m)^DISTRIB_DESCRIPTION=.*$", f"DISTRIB_DESCRIPTION='Sios-{version}'",s))
    run('sh','-n',out/'usr/libexec/swrt-upgrade')
    f='usr/share/qmodem/modem_support.json'
    models=json.loads((root/f).read_text())
    aliases=json.loads((Path(__file__).resolve().parents[2]/'companion/docs/qmodem-profile-aliases.json').read_text())
    for bus in ['usb','pcie']:
        entries=models['modem_support'][bus]
        for model,source in aliases.items():
            ref=entries[source]
            assert ref['manufacturer']=='quectel' and ref['platform']=='qualcomm' and ref['data_interface']==bus
            if model in entries and entries[model]!=ref:
                raise ValueError('Recheck native QModem profile before applying a compatibility alias')
            entries[model]=ref.copy()
    save(f,json.dumps(models,ensure_ascii=False,indent=4)+'\n')
    change('usr/share/qmodem/modem_dial.sh',qmodem.dial)
    run('sh','-n',out/'usr/share/qmodem/modem_dial.sh')
    (out/'etc/sios').mkdir(parents=True,exist_ok=True)
    (out/'etc/sios/qmodem-sample-v1').write_text('1\n')
    change('usr/share/rpcd/acl.d/network-panel.json',schedule_acl)
    change('etc/init.d/qmodem_network',qmodem.network)
    change('www/luci-static/resources/view/wlmb-server/index-v1_1_6_release.js',qmodem.panel_js)
    from radios import wireless,remove_section
    change('etc/config/wireless',wireless)
    # Gate automatic interface creation only while the factory seed is untouched.
    seed=out/'usr/share/sios/wireless.factory'
    seed.parent.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(out/'etc/config/wireless',seed)
    change('lib/wifi/mac80211.uc',lambda s:s.replace('let board = json(','''if (readfile("/etc/config/wireless") == readfile("/usr/share/sios/wireless.factory"))
    exit(0);
let board = json(''').replace("set ${si}.disabled='0'","set ${si}.disabled='1'"))
    change('etc/init.d/reload-sdio-wifi',lambda s:s.replace('modprobe ath10k_sdio; sleep 5s; wifi config; wifi;', 'modprobe ath10k_sdio; sleep 5s; wifi config; /usr/libexec/sios-wifi-factory || logger -t sios-wifi "Factory probe failed, keeping current configuration"; wifi;'))
    run('sh','-n',out/'usr/libexec/sios-wifi-factory')
    run('sh','-n',out/'etc/init.d/reload-sdio-wifi')
    change('etc/config/qmodem',lambda s:qmodem.once(s,"config main 'main'","config main 'main'\n\toption enable_usb_scan '1'"))
    # Use the generic transaction engine's policy names. Keep the original
    # QModem hotplug ownership checks and every existing IPv4 tracker.
    def mwan(s):
        s=s.replace("'wan_m1'","'wired'").replace("'failover'","'swrt_failover'").replace("'default_rule_v4'","'default_v4'")
        s=s.replace("\toption proto 'all'\n","").replace("\toption sticky '0'\n","")
        # A disabled placeholder does not belong to the Sios repeater transaction.
        s=remove_section(remove_section(s,'member','wwan_m2'),'interface','wwan')
        return s.replace("\tlist use_member 'wwan_m2'\n","")
    change('etc/config/mwan3',mwan)
    change('etc/hotplug.d/iface/95-swrt-qmodem-mwan',lambda s:s.replace('mwan3.failover','mwan3.swrt_failover').replace('/etc/init.d/mwan3 reload','').replace('/etc/init.d/mwan3','/etc/init.d/sios-multiwan'))
    def network(s):
        s=remove_section(s,'interface','wwan')
        if not re.search(r'^config\s+globals\b',s,re.M):
            s+="\nconfig globals 'globals'\n\toption packet_steering '1'\n"
        return s
    change('etc/config/network',network)
    change('etc/config/firewall',lambda s:qmodem.once(s,"option flow_offloading_hw '1'","option flow_offloading_hw '0'").replace("\tlist network 'wwan'\n","")+"""
config rule
    option name 'Block management from WAN'
    option src 'wan'
    option proto 'tcp'
    option dest_port '80 8080'
    option target 'REJECT'
""")
    # Bind recovery first. The disabled site is enabled after the local probe.
    lan=(root/'etc/config/network').read_text().split("config interface 'lan'")[1].split("config interface")[0]
    addr=ipaddress.ip_interface(re.search(r"ipaddr\s+'([^']+)'",lan)[1]).ip
    assert addr.is_private and addr.version==4 and not addr.is_loopback and not addr.is_unspecified
    def listeners(s):
        s=re.sub(r'(?m)^[ \t]*list listen_http.*\n','',s)
        return s.replace('config uhttpd main',f"""config uhttpd main
    list listen_http '{addr}:8080'
    option ubus_prefix '/ubus'""")+f"""
config uhttpd sios
    option enabled '0'
    list listen_http '{addr}:80'
    option home '/www-sios'
    option index_page 'index.html'
    option ubus_prefix '/ubus'
    option rfc1918_filter '1'
    option cgi_prefix '/cgi-bin'
    option script_timeout '180'
    option network_timeout '35'
    option max_requests '8'
"""
    change('etc/config/uhttpd',listeners)
    for src,dst in [('sios-usb-net.hotplug','net/10-sios-usb')]:
        path=out/'etc/hotplug.d'/dst
        path.parent.mkdir(parents=True,exist_ok=True)
        path.write_text((engine/'router'/src).read_text().replace('/usr/libexec/rpcd/sios','/usr/libexec/sios-engine'))
        path.chmod(0o755)
    for f in [out/'usr/share/qmodem/modem_dial.sh',*list((out/'etc/init.d').iterdir()),*list((out/'usr/sbin').glob('sios-*'))]:
        run('sh','-n',f)
def unpack(path,target):
    stream=zlib.decompressobj(31)
    with path.open('rb') as src,target.open('xb') as dst:
        for chunk in iter(lambda:src.read(262144),b''):
            dst.write(stream.decompress(chunk))
    assert stream.eof
    with target.open('rb') as f:
        boot=f.read(9*1024*1024)
    assert boot[510:512]==b'\x55\xaa' and boot[32768:32772]==b'RKNS' and boot[8388608:8388612]==bytes.fromhex('d00dfeed')
    start,size=struct.unpack_from('<II',boot,470)
    assert (start+size)*512==target.stat().st_size
    return start*512
def kernel_partition(image,tmp,platform,offset):
    boot=tmp/'boot.ext4'
    with image.open('rb') as f:
        start,sectors=struct.unpack_from('<II',f.read(512),454)
        assert (start,sectors)==(65536,32768) and (start+sectors)*512<=offset
        f.seek(start*512)
        boot.write_bytes(f.read(sectors*512))
    shutil.copy2(platform/'kernel.img',tmp/'kernel.img')
    def dump(name,dest):
        run('debugfs','-R',f'dump /{name} {dest}',boot,cwd=tmp)
        return sha(tmp/dest)
    script=dump('boot.scr','script.before')
    plan=tmp/'kernel.plan'
    plan.write_text('rm /kernel.img\nwrite kernel.img /kernel.img\nsif /kernel.img mode 0100644\n')
    run('debugfs','-w','-f',plan,boot,cwd=tmp)
    run('e2fsck','-fn',boot)
    assert script==dump('boot.scr','script.after')
    assert dump('kernel.img','kernel.readback')==sha(platform/'kernel.img')
    assert boot.stat().st_size==sectors*512
    with image.open('r+b') as f:
        f.seek(start*512)
        f.write(boot.read_bytes())
    print('Verified boot script and FIT',sha(platform/'kernel.img'))
def stamp_image(out, meta, base_hash, boot_hash, fs, changes):
    # A build identity, distinct from the final compressed asset checksum.
    # Include kernel, base, filesystem, deletion plan and staged payload.
    manifest = hashlib.sha256(json.dumps([base_hash,boot_hash,fs,changes],
        separators=(',',':')).encode())
    for path in sorted(out.rglob('*')):
        data = (['link',os.readlink(path)] if path.is_symlink() else
                ['file',sha(path)] if path.is_file() else ['dir'])
        manifest.update(json.dumps([path.relative_to(out).as_posix(),
            path.lstat().st_mode,data],separators=(',',':')).encode())
    image_id=manifest.hexdigest()
    for target in (out/'etc/swrt-release.json',meta):
        row=json.loads(target.read_text())
        row['imageId']=image_id
        target.write_text(json.dumps(row,separators=(',',':'))+'\n')
    return image_id

def assemble(args,tmp):
    from swrt_inputs import BASES
    base_hash=sha(args.base)
    fs=next((name for name,value in BASES.items() if value==base_hash),None)
    if not fs:
        raise ValueError('Unrecognized SWRT 2.3 base image')
    squash=fs=='squashfs'
    if any(k in args.output.name and k!=fs for k in ('ext4','squashfs')):
        raise ValueError('Wrong image type in output name')
    image=tmp/'raw'
    offset=unpack(args.base,image)
    kernel_partition(image,tmp,args.platform,offset)
    meta=tmp/'meta'
    run(args.fwtool,'-i',meta,args.base)
    board=json.loads(meta.read_text())
    assert board['version']['target']=='rockchip/armv8' and len(board['supported_devices'])==1
    root=tmp/'base'
    root.mkdir()
    ext=tmp/'root.ext4'
    with image.open('rb') as f,ext.open('wb') as dst:
        f.seek(offset)
        shutil.copyfileobj(f,dst)
    length=ext.stat().st_size
    def unsquash(src,dest):
        listing=subprocess.check_output(['unsquashfs','-lln',src],text=True)
        devices=[line.split() for line in listing.splitlines() if line.startswith(('c','b'))]
        assert len(devices)==1 and devices[0][0:4]==['crw-------','0/0','5,','1'] and devices[0][-1]=='squashfs-root/dev/console'
        run('unsquashfs','-no-progress','-excludes','-d',dest,src,'dev/console',stdout=subprocess.DEVNULL)
    if squash:unsquash(ext,root)
    else:run('debugfs','-R','rdump / base',ext,cwd=tmp,stderr=subprocess.DEVNULL)
    out=tmp/'overlay'
    # Cached stage directories can predate the board provisioning scripts.
    overlay=Path(__file__).resolve().parent/'overlay'
    for script in ('usr/libexec/sios-rm550-init','usr/libexec/sios-rm550-raw','usr/libexec/sios-wifi-factory'):
        if (args.stage/script).read_bytes()!=(overlay/script).read_bytes():
            raise ValueError('Outdated SWRT stage, rerun tools/stage.py for '+script)
    shutil.copytree(args.stage,out,symlinks=True)
    services=args.platform/'services-root'
    mods='lib/modules/6.12.112'
    required={p.name for p in (root/mods).glob('*.ko')}|{'wireguard.ko','ifb.ko','sch_cake.ko','ax88796b.ko','r8152.ko','asix.ko','ax88179_178a.ko'}
    assert required<={p.name for p in (services/mods).glob('*.ko')}
    shutil.copytree(services,out,dirs_exist_ok=True,symlinks=True)
    import runpy
    runpy.run_path(str(Path(__file__).resolve().parents[1]/"native-clients/install.py"))["stage"](out)
    runpy.run_path(str(Path(__file__).resolve().parents[1]/"native-platform/stage.py"))["stage"](root,out)
    runpy.run_path(str(Path(__file__).resolve().with_name("steering.py")))["stage"](root,out)
    runpy.run_path(str(Path(__file__).resolve().parents[1]/"native-clients/services.py"))["stage"](root,out,os.environ.get("SIOS_CLIENT_ROOT"))
    # Also repair platforms cached before STOP links were packaged.
    for service in ('miniupnpd','ddns','sqm'):
        script=(out/'etc/init.d'/service).read_text()
        for key,prefix in [('START','S'),('STOP','K')]:
            order=re.search(r'^'+key+r'=(\d+)$',script,re.M)
            if not order:
                assert key=='STOP'
                continue
            link=out/'etc/rc.d'/(prefix+order[1]+service)
            if not link.is_symlink():link.symlink_to('../init.d/'+service)
            assert link.resolve()==(out/'etc/init.d'/service).resolve()
    for dep in ['etc/ssl/certs/ca-certificates.crt','lib/apk/packages/luci-app-openclash.list',
                'lib/apk/packages/luci-app-passwall.list','www/cgi-bin/luci','bin/ping','usr/bin/nslookup','usr/bin/curl','usr/bin/timeout','usr/sbin/iw','usr/bin/apk','usr/bin/ucode','usr/lib/ucode/nl80211.so','sbin/fw4','usr/sbin/nft','usr/lib/libnftnl.so.11','usr/lib/libmnl.so.0','usr/lib/libuuid.so.1','usr/lib/libcap-ng.so.0','usr/sbin/miniupnpd','usr/share/nftables.d/table-post/20-miniupnpd.nft',
                *['usr/share/nftables.d/chain-post/'+chain+'/20-miniupnpd.nft' for chain in ('forward','dstnat','srcnat')]]:
        path=out/dep
        if not path.exists() and not path.is_symlink():path=root/dep
        if path.is_symlink() and os.path.isabs(os.readlink(path)):path=root/os.readlink(path).lstrip('/')
        assert path.is_file(),dep
    (out/'www-sios/luci-static').symlink_to('../www/luci-static')
    shutil.copy2(args.engine_bin,out/'usr/libexec/sios-engine')
    shutil.copy2(args.panel,out/'usr/sbin/wlmb-server')
    run(os.environ['CC_aarch64_unknown_linux_musl'],'-Os','-Wall','-Werror','-static','-s',
        Path(__file__).with_name('gmac.c'),'-o',out/'usr/libexec/sios-gmac')
    for exe in ['usr/libexec/sios-gmac','usr/libexec/sios-engine','usr/libexec/rpcd/sios','usr/sbin/wlmb-server']:
        p=out/exe
        assert 'AArch64' in subprocess.check_output(['readelf','-h',p],text=True)
        assert 'INTERP' not in subprocess.check_output(['readelf','-l',p],text=True)
        p.chmod(0o755)
    cm=out/'usr/bin/quectel-CM-M'
    cm.parent.mkdir(exist_ok=True,parents=True)
    shutil.copy2(args.cm,cm)
    assert 'AArch64' in subprocess.check_output(['readelf','-h',cm],text=True)
    assert b'QMODEM_RM550_SESSION_APN' in cm.read_bytes()
    patch(root,out,args.engine)
    if os.environ.get("SIOS_CLIENT_ROOT"):
        # Only the seed LAN bridge, never the internal modem or raw WAN.
        net=(out/'etc/config/network').read_text()
        lan=net.split("config interface 'lan'",1)[1].split("config ",1)[0]
        bridge=re.findall(r"(?m)^\s*option device '([a-zA-Z0-9_-]{1,15})'\s*$",lan)
        if len(bridge)!=1 or not any("option name '"+bridge[0]+"'" in block and
                "option type 'bridge'" in block for block in net.split('config ')):
            raise ValueError('Missing unique LAN bridge')
        snoop=out/'etc/config/dhcpsnoop'
        if snoop.is_file() and snoop.read_text()=='# Managed interfaces only\n':
            snoop.write_text("config device\n\toption name '"+bridge[0]+"'\n\toption ingress '1'\n\toption egress '0'\n")
        assert all((services/mods/m).is_file() for m in ['sch_ingress.ko','cls_u32.ko','act_mirred.ko','ifb.ko'])
        assert (services/'sbin/tc').is_file()
    assert (out/'www-sios/topology.js').is_file()
    from native_routes import migrate
    cmds=migrate(root,out,squash)
    if not (out/'usr/bin/ping').is_file():
        raise ValueError('Rebuild SWRT_PLATFORM with iputils-ping')
    with image.open('rb') as raw:
        boot_hash=hashlib.sha256(raw.read(offset)).hexdigest()
    identity=stamp_image(out,meta,base_hash,boot_hash,fs,cmds)
    files={}
    links={}
    modes={}
    for p in sorted(out.rglob('*')):
        name=p.relative_to(out).as_posix()
        assert re.fullmatch(r'[A-Za-z0-9._+/-]+',name),name
        target='/'+name
        old=root/name
        if p.is_symlink():
            assert not old.is_symlink() and not old.exists() and (os.readlink(p).startswith('../init.d/sios-') or os.readlink(p) in {'../init.d/ufp','../init.d/umdns','../init.d/dhcpsnoop','../init.d/unetmsg','../init.d/miniupnpd','../init.d/ddns','../init.d/sqm','../www/luci-static'})
            links[name]=os.readlink(p)
            cmds.append(f'symlink {target} {os.readlink(p)}')
        elif p.is_dir():
            if not old.is_dir():cmds.append(f'mkdir {target}')
        else:
            assert not old.is_symlink()
            if old.is_file():cmds.append('rm '+target)
            executable = name in {'usr/bin/quectel-CM-M','usr/share/qmodem/modem_dial.sh'} or (old.is_file() and bool(old.stat().st_mode&0o111)) or name.startswith(('www-sios/cgi-bin/', 'usr/libexec/', 'usr/sbin/', 'etc/init.d/', 'etc/hotplug.d/'))
            if (services/name).is_file(): executable=bool(p.stat().st_mode&0o111) and not name.endswith('.ko')
            mode='0100600' if name in {'etc/config/ddns','etc/config/upnpd','etc/config/qmodem','etc/config/wireless'} else ('0100755' if executable else '0100644')
            modes[name]=int(mode,8)
            cmds.extend([f'write overlay/{name} {target}', f'sif {target} mode '+mode])
            files[name]=sha(p)
    verify=tmp/'verify'; verify.mkdir()
    if squash:
        # Only /dev/console is a device node in the pinned upstream image.
        # Recreate it as a SquashFS pseudo-file without using host mknod.
        shutil.copytree(out,root,dirs_exist_ok=True,symlinks=True)
        for name,mode in modes.items(): (root/name).chmod(mode & 0o7777)
        packed=tmp/'root.squashfs'
        run('mksquashfs',root,packed,'-no-progress','-noappend','-all-root',
            '-no-xattrs','-comp','xz','-b','262144','-processors','4',
            '-p','dev/console c 0600 0 0 5 1',stdout=subprocess.DEVNULL)
        assert packed.stat().st_size<length
        with packed.open('ab') as f:f.truncate(length)
        ext=packed
        unsquash(ext,verify)
        for p in root.rglob('*'):
            got=verify/p.relative_to(root)
            if p.is_symlink(): assert os.readlink(p)==os.readlink(got),p
            elif p.is_file(): assert sha(p)==sha(got) and p.stat().st_mode==got.stat().st_mode,p
            else: assert got.is_dir(),p
    else:
        cmdfile=tmp/'apply'
        cmdfile.write_text('\n'.join(cmds)+'\n')
        run('debugfs','-w','-f',cmdfile,ext,cwd=tmp,stdout=subprocess.DEVNULL)
        run('e2fsck','-fn',ext)
        run('debugfs','-R','rdump / verify',ext,cwd=tmp,stderr=subprocess.DEVNULL)
    for name,h in files.items():
        assert sha(verify/name)==h and (verify/name).stat().st_mode==modes[name],name
    assert (verify/"usr/share/qmodem/modem_dial.sh").stat().st_mode & 0o111 == 0o111
    for name,dest in links.items():
        assert os.readlink(verify/name)==dest and (verify/name).resolve().exists(),name
    for name in ['S98sios-ports','S99sios-agent']:
        assert (verify/'etc/rc.d'/name).resolve().is_file()
    run('python3',Path(__file__).resolve().parents[2]/'tools/check-native-multiwan.py',verify)
    run("python3",Path(__file__).resolve().parents[2]/"tools/check-native-platform.py",verify)
    tools=Path(__file__).resolve().parents[2]/"tools/portctl"
    run("cargo","run","--locked","--offline","--manifest-path",tools/"Cargo.toml","--","match-stage",args.stage,verify)
    if os.environ.get("SIOS_CLIENT_ROOT"):
        run("cargo","run","--locked","--offline","--manifest-path",tools/"Cargo.toml","--","audit-port",tools/"profiles/photonicat.json",verify)
    print('Verified',len(files),'files from',fs,'including web assets and target binaries')
    with image.open('r+b') as f,ext.open('rb') as src:
        f.seek(offset);shutil.copyfileobj(src,f)
    gz=tmp/'test.img.gz'
    with gz.open('wb') as f:
        run('gzip','-n','-3','-c',image,stdout=f)
    run(args.fwtool,'-I',meta,gz)
    run(args.fwtool,'-i',tmp/'readback',gz)
    assert meta.read_bytes()==(tmp/'readback').read_bytes()
    assert json.loads((verify/'etc/swrt-release.json').read_text())['imageId']==identity
    assert unpack(gz,tmp/'recheck')==offset and sha(tmp/'recheck')==sha(image)
    args.output.parent.mkdir(parents=True,exist_ok=True)
    with args.output.open('xb') as f,gz.open('rb') as src:shutil.copyfileobj(src,f)
    digest=sha(args.output)
    assert digest==sha(gz)
    args.output.with_suffix('.gz.sha256').write_text(digest+'  '+args.output.name+'\n')
    print(args.output,digest)
if __name__=='__main__':
    parser=argparse.ArgumentParser()
    for key in ['platform','base','stage','engine','engine-bin','panel','cm','fwtool','output']:
        parser.add_argument('--'+key,required=True,type=lambda s:Path(s).resolve())
    with tempfile.TemporaryDirectory() as work:assemble(parser.parse_args(),Path(work))
