"""Mandatory offline check of a complete Sios multi-uplink rootfs (not an overlay)."""
from pathlib import Path
import os
import sys

def check(root):
    errors = []
    for pattern in ('etc/init.d/mwan3', 'etc/rc.d/*mwan3', 'usr/sbin/mwan3*',
                    'etc/hotplug.d/iface/*-mwan3*', 'usr/share/rpcd/ucode/mwan3',
                    'usr/libexec/luci-mwan3', 'lib/mwan3/*', 'lib/apk/packages/*mwan3.list',
                    'usr/lib/opkg/info/*mwan3.list'):
        errors.extend(str(p.relative_to(root)) for p in root.glob(pattern))
    for name in ('etc/init.d/sios-multiwan','usr/libexec/sios-engine','usr/sbin/nft','usr/bin/ping'):
        path = root/name
        if not path.is_file() or not path.stat().st_mode & 0o111:
            errors.append(name)
    for prefix in ('S96','K04'):
        link = root/('etc/rc.d/'+prefix+'sios-multiwan')
        if not link.is_symlink() or os.readlink(link) != '../init.d/sios-multiwan':
            errors.append(link.name)
    if not (root/'etc/config/mwan3').is_file():
        errors.append('missing UCI policy')
    if not any((root/name).is_file() and not (root/name).is_symlink()
               for name in ('usr/libexec/ip-full','sbin/ip','usr/sbin/ip')):
        errors.append('ip-full')
    for script in [*root.glob('etc/hotplug.d/iface/*'),root/'usr/share/qmodem/modem_dial.sh']:
        if script.is_file() and not script.is_symlink():
            body = script.read_bytes()
            if b'/etc/init.d/mwan3' in body or b'call mwan3 ' in body:
                errors.append(str(script.relative_to(root)))
    if not errors:
        engine = (root/'usr/libexec/sios-engine').read_bytes()
        service = (root/'etc/init.d/sios-multiwan').read_bytes()
        for token in (b'native-multiwan',b'native-multiwan-stop'):
            if token not in engine or token not in service:
                errors.append(token.decode())
        if b'sios_native_wan' not in engine:
            errors.append('missing nft backend')
    if errors:
        raise SystemExit('Multi-uplink validation failed: '+', '.join(errors))
    print('PASS native multi-uplink layout. Live routing still requires device tests.')

if __name__ == '__main__':
    check(Path(sys.argv[1]))
