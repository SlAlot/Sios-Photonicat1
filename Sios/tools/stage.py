"""Stage the generic OpenWrt port without writing to a live router."""
import argparse, hashlib, json, os, pathlib, re, shutil, subprocess
root = pathlib.Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser()
parser.add_argument('target', help="Rust target triple")
parser.add_argument('output',type=pathlib.Path,help="new rootfs overlay directory")
parser.add_argument('--swrt',action='store_true',help="Photonicat SWRT profile")
args = parser.parse_args()
if not re.fullmatch('[a-z0-9_]+(-[a-z0-9_]+)+',args.target):
    parser.error('Invalid target')
args.output=args.output.absolute()
os.chdir(root)
if args.target=='aarch64-unknown-linux-musl':
    os.environ.setdefault('CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER','rust-lld')
os.environ['CARGO_TARGET_DIR']=str(root/'target')
build=['cargo','build','--locked','--bin','sios']
if args.swrt:
    if json.loads((root/'adapters/provider.json').read_text()):
        parser.error("SWRT uses its native adapter")
    build += ['--features','swrt']
subprocess.run(build,check=True)
binary=root/'target/debug/sios'
methods=json.loads(subprocess.check_output([binary,'list']))
assert 'overview' in methods and 'logout' in methods
cfg=json.loads((root/'adapters/provider.json').read_text())
external=set(cfg.get('methods',[]))
reserved=external & {'logout','capabilities'}
unknown=external-methods.keys()
if reserved or unknown:
    parser.error(f'Invalid provider methods: {sorted(reserved|unknown)}')
rules=json.loads((root/'api/rules.json').read_text())['methods']
for name in external:
    missing=set(rules.get(name,{}).get('requires',[]))-methods.keys()
    if missing:
        parser.error(f'{name} needs {sorted(missing)}')
kinds=set(cfg.get('kinds',[]))
if ('config_submit' in external) != bool(kinds):
    parser.error('Enable config_submit and its non-empty kinds together')
if kinds and (not {'config_status','config_submit'} <= external or kinds-json.loads((root/'api/config.json').read_text()).keys()):
    parser.error('Configuration kinds require known payloads and both task methods')
if any(m.startswith('signaling_') for m in external) and 'signaling_status' not in external:
    parser.error('Signaling requires signaling_status')
features=set(cfg.get('features',[]))
if 'lock_schedule' in features and not {'cellular','panel_read','panel_control'} <= external:
    parser.error('lock_schedule needs cellular, panel_read and panel_control')
if 'traffic' in features and 'overview' not in external:
    parser.error('traffic needs a provider overview with system.traffic and system.rates')
if 'battery_policy' in features and 'battery' not in features:
    parser.error('battery_policy needs battery')
for flag,source in {'battery':'hardware_status','battery_policy':'hardware_save','usb':'hardware_status','buttons':'hardware_status','lights':'hardware_status',
                    'firmware_upload':'ota','modem_upload':'modem_flash_action',
                    'package_upload':'packages_action','plugin_view':'plugins_list'}.items():
    if flag in features and source not in methods:
        parser.error(f'{flag} needs {source}')
if 'signaling_export' in features and 'signaling_packets' not in external:
    parser.error('Signaling export requires signaling_packets')
subprocess.run(build+['--release','--target',args.target],check=True)
package=root/'target'/args.target/'release/sios'
acl={}
covered=set()
for role,entry in json.loads((root/'router/sios.json').read_text()).items():
    new={}
    for level in ('read','write'):
        selected=sorted(set(entry[level]['ubus']['sios']) & methods.keys())
        if selected:
            new[level]={'ubus':{'sios':selected}}
            covered.update(selected)
    if new:
        acl[role]={'description':entry['description'],**new}
if covered!=methods.keys():
    raise SystemExit("Missing ACL")
out=args.output
out.mkdir(parents=True,exist_ok=False)
for path in ['usr/libexec/rpcd','usr/share/rpcd/acl.d']:
    (out/path).mkdir(parents=True)
shutil.copy2(package,out/'usr/libexec/rpcd/sios')
(out/'usr/share/rpcd/acl.d/sios.json').write_text(json.dumps(acl,indent=2)+'\n')
if args.swrt:
    shutil.copytree(root/'adapters/swrt/overlay',out,dirs_exist_ok=True)
    for path in [str(p.relative_to(out)) for folder in ("etc/init.d","usr/sbin","usr/libexec","www-sios/cgi-bin") for p in (out/folder).iterdir() if p.is_file()]:
        (out/path).chmod(0o755)
    (out/'etc/rc.d').mkdir()
    for name,order in [("sios-ports",98),("sios-agent",99)]:
        (out/f"etc/rc.d/S{order}{name}").symlink_to("../init.d/"+name)
web=out/'www-sios'
shutil.copytree('web',web,dirs_exist_ok=args.swrt,ignore=shutil.ignore_patterns('cgi-bin','luci-static','*.md','*.rej','*.orig','*.bak','*~','*.map','.DS_Store'))
# Static assets never need execute permission, even on Windows checkouts.
for asset in web.rglob('*'):
    if asset.is_file() and 'cgi-bin' not in asset.relative_to(web).parts:
        asset.chmod(0o644)
index=web/'index.html'
text=index.read_text()
# A query on app.js does not propagate to relative ES module imports.
# Keep the original source tree intact and serve one immutable module graph.
assets=sorted([*web.glob('*.js'),*web.glob('*.css')])
digest=hashlib.sha256()
for asset in assets:
    digest.update(asset.name.encode()+b'\0'+hashlib.sha256(asset.read_bytes()).digest())
revision=digest.hexdigest()[:20]
modules=web/('modules-'+revision)
modules.mkdir()
for asset in assets:
    if asset.suffix=='.js':
        os.link(asset,modules/asset.name)
if args.swrt:
    import sys
    sys.path.insert(0,str(root/'adapters/swrt'))
    from swrt_inputs import firmware_version
    text,count=re.subn(r'(?<=src="\./app\.js\?v=)[^"]+',firmware_version(),text)
    if count!=1:
        raise ValueError('Missing unique app build version')
assert text.count('src="./app.js?')==1
text=text.replace('src="./app.js?',f'src="./{modules.name}/app.js?')
text=re.sub(r'(href="\./[\w.-]+\.css)(?:\?[^"]*)?"',rf'\1?rev={revision}"',text)
assert text.count('content="openwrt"')==1
index.write_text(text.replace('content="openwrt">','content="openwrt">\n  <meta name="sios-methods" content="'+' '.join(sorted(methods))+'">'))
published={m for group in acl.values() for perm in group.values() if isinstance(perm,dict) for m in perm['ubus']['sios']}
declared=set(re.search('name="sios-methods" content="([^"]+)"',index.read_text())[1].split())
if published!=methods.keys() or declared!=published:
    parser.error('ACL, registration and HTML disagree')
print('Staged',out,sorted(methods))
