"""Check the actual local upload flow with mock platform validation. No install."""
from pathlib import Path
import sys,os,subprocess,tempfile,json
sys.path.insert(0,str(Path(__file__).resolve().parents[1]/'adapters/swrt'))
from upgrade import adapt
base,firmware=map(Path,sys.argv[1:])
with tempfile.TemporaryDirectory() as tmp:
    d=Path(tmp)
    for folder in ['sbin','etc','tmp/sysinfo','proc']:(d/folder).mkdir(parents=True)
    def exe(name,text):
        p=d/name
        p.write_text('#!/bin/sh\n'+text+'\n')
        p.chmod(0o700)
    exe('uci','exit 1')
    exe('ubus',"""[ "$3" = system ] && [ "$4" = validate_firmware_image ] || exit 1
echo '{"valid":true,"allow_backup":false}'""")
    exe('sbin/sysupgrade','''[ "$1" = -T ] && [ "$#" = 2 ] || exit 1
echo validate >> "$SWRT_UPGRADE_ROOT/checks"
[ "$REFUSE" != 1 ]''')
    (d/'tmp/sysinfo/board_name').write_text('ariaboard,photonicat')
    (d/'etc/swrt-release.json').write_text(json.dumps(dict(board='ariaboard,photonicat',repository='SlAlot/Sios-Photonicat1',version='1.1.6')))
    fs='squashfs' if 'squashfs' in firmware.name else 'ext4'
    def set_fs(kind):
        mount='/rom' if kind=='squashfs' else '/'
        (d/'proc/mounts').write_text(f'/dev/mock {mount} {kind} ro 0 0\n')
    script=d/'upgrade'
    script.write_text(adapt((base/'usr/libexec/swrt-upgrade').read_text()))
    env=dict(os.environ,PATH=tmp+':'+os.environ['PATH'],SWRT_UPGRADE_ROOT=tmp,SWRT_UPGRADE_SCRIPT=str(script))
    def request(op,*args,refuse=False):
        with firmware.open('rb') as f:
            out=subprocess.run(['sh',script,op,*args],stdin=f,stdout=subprocess.PIPE,env=dict(env,REFUSE=str(int(refuse))))
        return json.loads(out.stdout)
    length=str(firmware.stat().st_size)
    set_fs('ext4' if fs=='squashfs' else 'squashfs')
    assert not request('stage-local',length)['ok']
    assert not (d/'checks').exists()
    assert not (d/'tmp/swrt-upgrade/firmware.img.gz').exists()
    set_fs(fs)
    assert not request('stage-local',length,refuse=True)['ok']
    assert not (d/'tmp/swrt-upgrade/firmware.img.gz').exists()
    result=request('stage-local',length)
    assert result['state']['phase']=='ready' and result['release']['local'] and result['release']['size']==int(length)
    assert request('discard-local')['state']['phase']=='idle'
    assert not (d/'tmp/swrt-upgrade/firmware.img.gz').exists()
    assert (d/'checks').read_text().splitlines()==['validate','validate']
    print('PASS local staging, fwtool metadata, filesystem magic, mock platform rejection/acceptance, discard')
