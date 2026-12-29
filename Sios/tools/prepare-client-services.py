"""Collect matching OpenWrt fingerprint packages. No firmware assembly or feed updates."""
import argparse
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

native = Path(__file__).resolve().parents[1]/'adapters/native-clients'
services = runpy.run_path(str(native/'services.py'))
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument('tree', type=Path, help='Trusted prepared OpenWrt build tree')
parser.add_argument('base', type=Path, help='Unmodified extracted target root')
parser.add_argument('output', type=Path, help='New SIOS_CLIENT_ROOT')
parser.add_argument('--compile', action='store_true', help='Build the selected package targets first')
args = parser.parse_args()
tree = args.tree.resolve(strict=True)
base = args.base.resolve(strict=True)
output = args.output.absolute()
if output.exists() or output.is_symlink():
    parser.error('Use a new output directory')
if not output.parent.is_dir() or output.resolve().is_relative_to(base):
    parser.error('Use an existing parent outside the target root')
config = set((tree/'.config').read_text().splitlines())
required = (native/'openwrt.config').read_text().splitlines()
missing = [key for key in required if key and key not in config]
if missing:
    parser.error('Enable matching packages and run defconfig first: '+' '.join(missing))
targets = ['network/services/umdns','network/services/unetmsg','utils/ucode',
           'feeds/packages/udhcpsnoop','feeds/packages/ufp','base-files']
if args.compile:
    for path in targets:
        if not (tree/'package'/path/'Makefile').is_file():
            parser.error('Missing package recipe '+path)
    subprocess.run(['make','-j2',*['package/'+path+'/compile' for path in targets]],cwd=tree,check=True)
roots = list((tree/'build_dir').glob('target-*/linux-*/base-files/.pkgdir/base-files'))
if len(roots)!=1 or services['identity'](roots[0])!=services['identity'](base):
    parser.error('Need one matching base-files build. Check target and revision')
target = roots[0].parents[3]
packages = []
for name in ['ufp','udhcpsnoop','umdns','unetmsg','ucode-mod-struct']:
    dirs = list(target.glob('*/ipkg-*/'+name))
    if len(dirs)!=1:
        parser.error('Expected exactly one built package '+name)
    packages.extend(dirs)
with tempfile.TemporaryDirectory(dir=output.parent) as work:
    payload = Path(work)/'payload'
    for rel in ['etc/openwrt_release', *services['FILES']]:
        candidates = [(p,p/rel) for p in [roots[0],*packages] if (p/rel).is_file()]
        if len(candidates)!=1:
            parser.error('Missing or ambiguous '+rel)
        srcdir,src = candidates[0]
        if src.is_symlink() or not src.resolve().is_relative_to(srcdir.resolve()):
            parser.error('Unexpected source link '+rel)
        dst = payload/rel
        dst.parent.mkdir(parents=True,exist_ok=True)
        shutil.copy(src,dst)
    # Validate executable format, linked libraries, conflicts and service order
    # using the same importer that image assembly uses. Never modify the base.
    services['stage'](base,Path(work)/'check',payload)
    output.mkdir()
    shutil.copytree(payload,output,dirs_exist_ok=True)
print('Verified client payload',output)
