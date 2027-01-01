"""Offline metadata exercise. Never invokes a real installer or packs a firmware."""
import json,os,subprocess,sys,tempfile
from pathlib import Path
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'adapters/swrt'))
from upgrade import adapt
from image import stamp_image
script=adapt((Path(sys.argv[1])/'usr/libexec/swrt-upgrade').read_text())
with tempfile.TemporaryDirectory() as tmp:
    root=Path(tmp)
    overlay=root/'staged'
    identity=overlay/'etc/swrt-release.json'
    identity.parent.mkdir(parents=True)
    base=dict(repository='SlAlot/Sios-Photonicat1',board='ariaboard,photonicat',version='1.1.6')
    meta=root/'meta'
    def stage(data):
        identity.write_text(json.dumps(base))
        meta.write_text('{"version":{"target":"rockchip/armv8"}}')
        (overlay/'app').write_text(data)
        token=stamp_image(overlay,meta,'base','kernel','squashfs',[])
        assert token==json.loads(meta.read_text())['imageId']==json.loads(identity.read_text())['imageId']
        return token
    old=stage('one')
    assert old==stage('one')
    for name in ('rom/etc','tmp/sysinfo','tmp/swrt-upgrade','proc'):
        (root/name).mkdir(parents=True,exist_ok=True)
    (root/'rom/etc/swrt-release.json').write_bytes(identity.read_bytes())
    (root/'tmp/sysinfo/board_name').write_text(base['board'])
    (root/'proc/mounts').write_text('dev /rom squashfs ro 0 0\n')
    target=stage('two')
    assert old!=target
    folder=root/'tmp/swrt-upgrade'
    env=dict(os.environ,SWRT_UPGRADE_ROOT=tmp)
    for value in [target,None,'short',42]:
        (folder/'sios-meta').write_text(json.dumps(dict(imageId=value)))
        (folder/'release.json').write_text(json.dumps(dict(imageId=old,sha256='3'*64)))
        exercise=script.replace('    status) emit_status ;;','    status) attach_image_id; emit_status ;;')
        assert exercise!=script
        status=json.loads(subprocess.check_output(['sh','-s','--','status'],input=exercise,text=True,env=env))
        assert status['current']=='1.1.6' and status['imageId']==old
        assert status['release'].get('imageId')==(target if value==target else None)
        assert status['release']['sha256']=='3'*64
print('PASS simulated OTA current and target identity, legacy, malformed and same-version images')
