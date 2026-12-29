"""Install only against the pinned SWRT packet steering implementation."""
import hashlib
from pathlib import Path
import shutil
import subprocess

def stage(root, out):
    rel = Path('usr/libexec/network/packet-steering.uc')
    src, dst = root/rel, out/rel
    if hashlib.sha256(src.read_bytes()).hexdigest() != 'f3621cb1b931cdff9f5359f9de043370f4c0014771a893a0f9324a4633026e60':
        raise ValueError('Review new packet steering source before applying the GMAC policy')
    dst.parent.mkdir(parents=True, exist_ok=True)
    if dst.exists() or (root/'usr/libexec/platform/packet-steering.sh').exists():
        raise ValueError('Another platform owns packet steering')
    shutil.copy2(src, dst)
    subprocess.run(['patch','--batch','-F0','-p1','-i',Path(__file__).resolve().with_name('packet-steering.patch')],
                   cwd=dst.parent, check=True)
    # Policy routing must see every marked packet, including after path changes.
    rules = out/'usr/share/firewall4/templates/ruleset.uc'
    text = rules.read_text()
    guard = 'meta mark & 0xff00ffff == 0 ct mark & 0xff00ffff == 0'
    if text.count(guard) != 1:
        raise ValueError('Unrecognized direct offload guard')
    rules.write_text(text.replace(guard, 'meta mark == 0 ct mark == 0'))
    # The original autoload list still names a separate module not shipped
    # with the pinned kernel. Keep the three real flowtable modules.
    rel = Path('etc/modules.d/nf-flow')
    modules = Path('lib/modules/6.12.112')
    def exists(name):
        return any((tree/modules/(name+'.ko')).is_file() for tree in (root,out))
    if not all(exists(name) for name in ('nf_flow_table','nf_flow_table_inet','nft_flow_offload')):
        raise ValueError('Incomplete flowtable kernel modules')
    if not exists('nf_flow_table_hw') and not (out/rel).exists():
        names = (root/rel).read_text().splitlines()
        if names != ['nf_flow_table','nf_flow_table_hw']:
            raise ValueError('Unexpected nf-flow autoload list')
        (out/rel).parent.mkdir(parents=True, exist_ok=True)
        (out/rel).write_text('nf_flow_table\n')
