"""Exercise offline dependency gates without running target binaries."""
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory

stage=runpy.run_path(str(Path(__file__).resolve().parents[1]/'adapters/native-clients/services.py'))['stage']
with TemporaryDirectory() as temp:
    root,src,out=[Path(temp)/name for name in ('root','packages','overlay')]
    for tree in (root,src):
        (tree/'etc').mkdir(parents=True)
    stage(root,out,None)
    assert not out.exists()
    ident="".join("DISTRIB_"+key+"='fixture'\n" for key in ('ID','RELEASE','REVISION','TARGET','ARCH'))
    (root/'etc/openwrt_release').write_text(ident)
    (root/'usr/lib/ucode').mkdir(parents=True)
    (root/'usr/lib/ucode/socket.so').touch()
    for meta,reason in [(ident.replace("TARGET='fixture'","TARGET='other'"),'do not match'),
                        (ident,'Missing or unsafe')]:
        (src/'etc/openwrt_release').write_text(meta)
        try:
            stage(root,out,src)
        except ValueError as error:
            assert reason in str(error)
        else:
            raise AssertionError('Invalid package set passed')
        assert not out.exists()
print('PASS basic mode, different target and incomplete client package set')
