"""Check a custom staged overlay against its source tree without contacting a router."""
import json
import os
from pathlib import Path
import re
import subprocess
import sys

root = Path(__file__).resolve().parents[1]
if len(sys.argv) != 2:
    sys.exit('Usage: python3 tools/check-profile.py out/my-router')
overlay = Path(sys.argv[1]).resolve()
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
import hashlib
digest=hashlib.sha256()
assets=sorted([*(root/'web').glob('*.js'),*(root/'web').glob('*.css')])
for asset in assets:
    digest.update(asset.name.encode()+b'\0'+hashlib.sha256(asset.read_bytes()).digest())
revision=digest.hexdigest()[:20]
folder='modules-'+revision
if page.count(f'src="./{folder}/app.js?')!=1:
    sys.exit('Missing versioned module entry')
for asset in assets:
    target=web/folder/asset.name if asset.suffix=='.js' else web/asset.name
    if not target.is_file() or target.read_bytes()!=asset.read_bytes():
        sys.exit('Inconsistent asset revision: '+asset.name)
# Never accept build-time JS injection or an old topology in a new profile.
for name in ('app.js','topology.js','topology.css','battery.js','photonicat.css','icons/topology-device.svg'):
    if not (web/name).is_file() or (web/name).read_bytes()!=(root/'web'/name).read_bytes():
        sys.exit('Missing or stale UI asset: '+name)
if features and not (web/'photonicat-1.png').is_file():
    sys.exit('Missing Photonicat topology render')
binary = overlay/'usr/libexec/rpcd/sios'
if not binary.is_file() or not os.access(binary,os.X_OK):
    sys.exit('Missing executable')
for name,fields in methods.items():
    if fields!=contract[name]:
        sys.exit(f'Field mismatch for {name}')
print('Profile registration, roles and UI match:', ', '.join(sorted(methods)))
