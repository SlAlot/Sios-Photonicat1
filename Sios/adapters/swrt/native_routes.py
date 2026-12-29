"""Migrate the pinned SWRT root offline. Keep UCI data, never run package hooks."""
import re
import shutil
import tarfile
from pathlib import Path

PACKAGES = ('mwan3', 'luci-app-mwan3', 'luci-i18n-mwan3-zh-cn')

def migrate(root, out, squash):
    removed = set((root/'etc/rc.d').glob('*mwan3'))
    for name in PACKAGES:
        folder = root/'lib/apk/packages'
        removed.update(folder.glob(name+'.*'))
        for item in (folder/(name+'.list')).read_text().splitlines():
            if item == '/etc/config/mwan3':
                continue
            if 'mwan3' not in item or '..' in item or not re.fullmatch('/[a-zA-Z0-9_+./-]+',item):
                raise ValueError(item)
            path = root/item[1:]
            if path.is_symlink() or path.is_file():
                removed.add(path)
    db = root/'lib/apk/db'
    dst = out/'lib/apk/db'
    dst.mkdir(parents=True,exist_ok=True)
    entries = (db/'installed').read_text().split('\n\n')
    keep = [entry for entry in entries if not any('P:'+name in entry.splitlines() for name in PACKAGES)]
    if len(entries)-len(keep) != len(PACKAGES):
        raise ValueError('Unexpected legacy package set')
    (dst/'installed').write_text('\n\n'.join(keep))
    with tarfile.open(db/'scripts.tar.gz') as src, tarfile.open(dst/'scripts.tar.gz','w:gz') as target:
        for member in src:
            if not any(member.name.startswith(name+'-') for name in PACKAGES):
                target.addfile(member,src.extractfile(member) if member.isfile() else None)
    service = out/'etc/init.d/sios-multiwan'
    service.parent.mkdir(parents=True,exist_ok=True)
    shutil.copyfile(Path(__file__).resolve().parents[1]/'native-multiwan/sios-multiwan',service)
    service.chmod(0o755)
    (out/'etc/rc.d').mkdir(exist_ok=True)
    for prefix in ('S96','K04'):
        (out/'etc/rc.d'/(prefix+'sios-multiwan')).symlink_to('../init.d/sios-multiwan')
    commands = []
    for path in sorted(removed):
        path.parent.resolve().relative_to(root.resolve())
        if squash:
            path.unlink()
        else:
            commands.append('rm /'+path.relative_to(root).as_posix())
    return commands
