"""Install only in a disposable rootfs overlay."""
from pathlib import Path
import shutil,subprocess
base=Path(__file__).resolve().parent
def stage(root,out):
    for rel in ('usr/share/ucode/fw4.uc','usr/share/firewall4/templates/ruleset.uc'):
        target=out/rel
        target.parent.mkdir(exist_ok=True,parents=True)
        if not target.exists():shutil.copy2(root/rel,target)
    subprocess.run(['patch','--batch','-F0','-p2','-i',base/'010-sios-forward.patch'],cwd=out,check=True)
    for rel in ('usr/libexec/sios/steering','etc/init.d/sios-steering'):
        target=out/rel
        target.parent.mkdir(exist_ok=True,parents=True)
        shutil.copyfile(base/target.name,target)
        target.chmod(0o755)
    for prefix in ('S97','K03'):
        link=out/'etc/rc.d'/(prefix+'sios-steering')
        link.parent.mkdir(exist_ok=True,parents=True)
        link.symlink_to('../init.d/sios-steering')
