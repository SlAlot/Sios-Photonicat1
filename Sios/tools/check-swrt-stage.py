"""Reject stale parts in disposable copies of an already verified SWRT stage."""
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

if len(sys.argv) != 3:
    sys.exit("Usage: python3 tools/check-swrt-stage.py STAGE TARGET")
source = Path(sys.argv[1]).resolve()
check = Path(__file__).with_name('check-profile.py')
for name, expected in [
    ('usr/libexec/rpcd/sios', 'Staged executable differs'),
    ('etc/sios/lock-schedule-v1', 'Missing or stale SWRT asset'),
    ('lib/upgrade/keep.d/sios-lock-schedule', 'Missing or stale SWRT asset'),
    ('usr/libexec/sios-wifi-factory', 'Missing or stale SWRT asset'),
    ('www-sios/photonicat-1.png', 'Missing Photonicat topology render'),
    ('etc/rc.d/S98sios-ports', 'Missing or invalid service link'),
]:
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp)/'image'
        shutil.copytree(source, stage, symlinks=True)
        item = stage/name
        if not item.resolve().is_relative_to(stage.resolve()):
            sys.exit('Unexpected link outside test directory')
        if item.is_symlink():
            item.unlink()
        else:
            item.write_bytes(b'stale')
        result = subprocess.run([sys.executable, str(check), str(stage), '--target', sys.argv[2]],
                                text=True, capture_output=True)
        if result.returncode == 0 or expected not in result.stderr:
            sys.exit(f'Unexpected result for {name}: {result.stderr}')
print('PASS rejected stale target binary, lock scheduler assets, wireless script, topology image and missing startup link')
