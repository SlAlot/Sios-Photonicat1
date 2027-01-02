"""Check a custom staged overlay against its source tree without contacting a router."""
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
import argparse
cli = argparse.ArgumentParser(description=__doc__)
cli.add_argument('overlay', type=Path)
cli.add_argument('--target', help='Rebuild and compare the actual target executable')
args = cli.parse_args()
overlay = args.overlay.resolve()
os.chdir(root)
env = dict(os.environ, CARGO_TARGET_DIR=str(root/'target'))
features=['--features','swrt'] if (overlay/'etc/init.d/sios-ports').is_file() else []
subprocess.run(['cargo','build','--locked','--bin','sios',*features], env=env, check=True)
methods = json.loads(subprocess.check_output(['target/debug/sios','list']))
contract = json.loads(subprocess.check_output(['target/debug/sios','contract']))
if not {'overview','logout','capabilities'} <= methods.keys():
    sys.exit('Missing required methods')
expected = json.loads(Path('router/sios.json').read_text())
published = json.loads((overlay/'usr/share/rpcd/acl.d/sios.json').read_text())
def grants(acl):
    return {(role,mode,name) for role,group in acl.items() for mode in ('read','write')
            for name in group.get(mode,{}).get('ubus',{}).get('sios',[])}
want = {g for g in grants(expected) if g[2] in methods}
if grants(published) != want or {m for _,_,m in want} != set(methods):
    sys.exit('Staged grants differ from the registered methods or source roles')
page = (overlay/'www-sios/index.html').read_text()
meta = re.findall(r'name="sios-methods" content="([^"]+)"',page)
if len(meta)!=1 or set(meta[0].split())!=set(methods):
    sys.exit('Staged UI does not match registration')
web=overlay/'www-sios'
digest=hashlib.sha256()
assets=sorted([*(root/'web').glob('*.js'),*(root/'web').glob('*.css')])
for asset in assets:
    digest.update(asset.name.encode()+b'\0'+hashlib.sha256(asset.read_bytes()).digest())
revision=digest.hexdigest()[:20]
folder='modules-'+revision
if page.count(f'src="./{folder}/app.js?')!=1:
    sys.exit('Missing versioned module entry')
if features:
    sys.path.insert(0,str(root/'adapters/swrt'))
    from swrt_inputs import firmware_version
    if page.count(f'src="./{folder}/app.js?v={firmware_version()}"')!=1:
        sys.exit('Sios UI build version differs from firmware version')
styles = re.findall(r'href="\./([\w.-]+\.css)([^"]*)"', page)
if not styles or any(query != "?rev=" + revision or not (root / "web" / name).is_file()
                     for name, query in styles):
    sys.exit("Missing or stale stylesheet reference")
for asset in assets:
    target=web/folder/asset.name if asset.suffix=='.js' else web/asset.name
    if not target.is_file() or target.read_bytes()!=asset.read_bytes():
        sys.exit('Inconsistent asset revision: '+asset.name)
# Never accept build-time JS injection or an old topology in a new profile.
for name in ('app.js','topology.js','topology.css','battery.js','battery.css','icons/topology-device.svg'):
    if not (web/name).is_file() or (web/name).read_bytes()!=(root/'web'/name).read_bytes():
        sys.exit('Missing or stale UI asset: '+name)
if features:
    for service in ('S98sios-ports','S99sios-agent'):
        link = overlay/'etc/rc.d'/service
        if not link.is_symlink() or os.readlink(link) != '../init.d/'+service[3:] or not os.access(link,os.X_OK):
            sys.exit('Missing or invalid service link: '+service)
    assets = root/'adapters/swrt/overlay'
    for source in assets.rglob('*'):
        if source.is_file():
            path = source.relative_to(assets)
            target = overlay/path
            if source.stat().st_mode & 0o111 and not os.access(target, os.X_OK):
                sys.exit('Missing executable bit: '+str(path))
            if not target.is_file() or source.read_bytes() != target.read_bytes():
                sys.exit('Missing or stale SWRT asset: '+str(path))
    if not (web/'photonicat-1.png').is_file() or (web/'photonicat-1.png').read_bytes() != (root/'web/photonicat-1.png').read_bytes():
        sys.exit('Missing Photonicat topology render')
binary = overlay/'usr/libexec/rpcd/sios'
if not binary.is_file() or not os.access(binary,os.X_OK):
    sys.exit('Missing executable')
if args.target:
    if not re.fullmatch('[a-z0-9_]+(-[a-z0-9_]+)+', args.target):
        cli.error('Invalid target')
    if args.target == 'aarch64-unknown-linux-musl':
        env.setdefault('CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER','rust-lld')
    subprocess.run(['cargo','build','--locked','--bin','sios',*features,'--release','--target',args.target], env=env, check=True)
    if binary.read_bytes() != (root/'target'/args.target/'release/sios').read_bytes():
        sys.exit('Staged executable differs from the current target build')
for name,fields in methods.items():
    if fields!=contract[name]:
        sys.exit(f'Field mismatch for {name}')
print('Profile registration, roles and UI match:', ', '.join(sorted(methods)))
