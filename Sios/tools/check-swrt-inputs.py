"""Read-only check for the external inputs to build-swrt.sh. Does not build an image."""
import hashlib
import os
from pathlib import Path
import shutil
import sys

root = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(root/'adapters/swrt'))
from swrt_inputs import BASES, QMI_THREAD

errors = []
if not __debug__ or os.getenv('PYTHONOPTIMIZE'):
    errors.append('Unset PYTHONOPTIMIZE and run without -O')
if sys.version_info < (3, 11):
    sys.exit('Python 3.11+ required')
for name in ('cargo','rustc','rsync','jq','debugfs','e2fsck','readelf','gzip','sha256sum'):
    if not shutil.which(name):
        errors.append('Missing command '+name)


def directory(name, files):
    raw = os.getenv(name)
    if not raw or not Path(raw).is_absolute() or not Path(raw).is_dir():
        errors.append('Set '+name+' to an existing absolute directory')
        return None
    path = Path(raw)
    for filename in files:
        if not (path/filename).is_file():
            errors.append(name+' missing '+filename)
    return path


def pinned(path, digest, label):
    if not path.is_file():
        errors.append('Missing '+label)
    else:
        with path.open('rb') as stream:
            if hashlib.file_digest(stream,'sha256').hexdigest() != digest:
                errors.append('SHA-256 mismatch for '+label)


directory('SIOS_ENGINE', ['Cargo.lock','Cargo.toml','src/main.rs',
                           'router/95-sios-client-platform','router/sios-usb-net.hotplug'])
if os.getenv('SIOS_CLIENT_ROOT'):
    import runpy
    clients = runpy.run_path(str(root/'adapters/native-clients/services.py'))
    source = directory('SIOS_CLIENT_ROOT', ['etc/openwrt_release', *clients['FILES']])
    if source:
        try:
            _, _, _, target, arch = clients['identity'](source)
            if (target, arch) != ('rockchip/armv8', 'aarch64_generic'):
                errors.append('SIOS_CLIENT_ROOT does not match the Photonicat target')
        except (OSError, ValueError) as error:
            errors.append('SIOS_CLIENT_ROOT metadata error '+str(error))
cm = directory('QMODEM_CM_SRC', ['QmiWwanCM.c'])
if cm:
    pinned(cm/'QMIThread.c', QMI_THREAD, 'QMODEM_CM_SRC/QMIThread.c')
directory('SWRT_PLATFORM', ['kernel.img','photonicat-host.sha256','services-root/lib/modules/6.12.112/ath11k.ko'])
sdk = directory('STAGING_DIR', ['host/bin/fwtool'])
if sdk:
    for exe in ['gcc','ar','strip']:
        if not any(os.access(f,os.X_OK) for f in sdk.glob('toolchain-*/bin/aarch64-openwrt-linux-musl-'+exe)):
            errors.append('Missing executable in STAGING_DIR: aarch64-openwrt-linux-musl-'+exe)
    if len(list(sdk.glob('target-aarch64_*/usr/include/json-c/json.h'))) != 1:
        errors.append('Expected one target json-c header under STAGING_DIR')
fs = os.getenv('SWRT_FS')
if fs not in BASES:
    errors.append('Set SWRT_FS explicitly to squashfs or ext4 after checking the target')
else:
    if fs == 'squashfs':
        for name in ['unsquashfs','mksquashfs']:
            if not shutil.which(name):
                errors.append('Missing command '+name)
    cache = Path(os.getenv('SWRT_BASE_DIR') or root/'out/swrt-base')
    if not cache.is_absolute():
        errors.append('SWRT_BASE_DIR must be absolute')
    base = cache/f'immortalwrt-photonicat-1-{fs}-sysupgrade-2.3.img.gz'
    pinned(base, BASES[fs], str(base))
if errors:
    sys.exit('Firmware input check failed (docs/SWRT.md)\n- '+'\n- '.join(errors))
print('Input paths and pinned base/QMIThread hashes checked. Platform, engine and offline caches still require build verification.')
