"""Exercise a new, read-only native integration against the original SWRT v2.3 PMU client."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import tempfile

here = Path(__file__).resolve().parent
root = here.parents[1]
cli = argparse.ArgumentParser(description=__doc__)
cli.add_argument("original", type=Path, help="Trusted unmodified SWRT v2.3 source root")
cli.add_argument("output", type=Path, help="New disposable test directory")
args = cli.parse_args()
work = args.output.resolve()
sources = ('core','router','web','api','adapters/openwrt','adapters/example')
if any((root/name).resolve() in work.parents for name in sources):
    cli.error("Keep the output outside the copied source directories")
if not __debug__ or os.environ.get('PYTHONOPTIMIZE') or work.exists() or args.output.is_symlink():
    cli.error("Enable assertions and choose a new output directory")
if (root/'adapters/provider.json').read_text().strip() != '{}':
    cli.error("Start with an empty stock provider")
with tempfile.TemporaryDirectory() as tmp:
    # No other target source, hooks or board fixtures enter this exercise.
    for name, expected in {
        'tests/test_power.py':'0a071f6006d7585c442fd020538d783a8e721a6ae58a97f9324931e1de1b6c62',
        'package/swrt-pcat-manager/files/power-client.c':'49fb63382269442851f94359e43988815e5cec2c47cc5647ac39c926b2d64b4f',
    }.items():
        raw = (args.original/name).read_bytes().replace(b'\r\n', b'\n')
        if hashlib.sha256(raw).hexdigest() != expected:
            cli.error('Unexpected SWRT v2.3 source: '+name)
        dst = Path(tmp)/name
        dst.parent.mkdir(parents=True, exist_ok=True)
        dst.write_bytes(raw)
    work.mkdir(parents=True)
    for name in sources:
        shutil.copytree(root/name,work/name,ignore=shutil.ignore_patterns('photonicat*','__pycache__'))
    for name in ('Cargo.toml','Cargo.lock','adapters/provider.json','adapters/device.json',
                 'tools/stage.py','tools/check-profile.py'):
        (work/name).parent.mkdir(exist_ok=True)
        shutil.copyfile(root/name,work/name)
    board = work/'adapters/lab'
    board.mkdir()
    shutil.copyfile(here/'native.rs',board/'mod.rs')
    main = work/'core/main.rs'
    text = main.read_text()
    assert text.count('../adapters/openwrt/mod.rs') == 1
    main.write_text(text.replace('../adapters/openwrt/mod.rs','../adapters/lab/mod.rs'))
    policy = work/'adapters/device.json'
    policy.write_text(json.dumps(dict(version=1, wireless=True,wired=True,modem=False,battery='read',usb='off')))
    os.environ.pop('CARGO_TARGET_DIR',None)
    subprocess.run(['cargo','build','--locked','--quiet'],cwd=work,check=True)
    server = runpy.run_path(str(Path(tmp)/'tests/test_power.py'))['PowerClientTests']
    server.setUpClass()
    try:
        test = server()
        test.setUp()
        mock = Path(tmp)/'ubus'
        shutil.copyfile(here/'ubus',mock)
        mock.chmod(0o700)
        def rpc(method, deny=''):
            env = dict(os.environ, PATH=tmp+':'+os.environ['PATH'], CLIENT=str(server.binary),
                       SWRT_POWER_ROOT=str(test.root), DENY=deny)
            result = subprocess.check_output([work/'target/debug/sios','call',method],
                text=True,input=json.dumps({'ubus_rpc_session':'a'*32}),env=env,timeout=12)
            assert 'omit-me' not in result and 'ignore-sta' not in result
            return json.loads(result)
        power = rpc('hardware_status')['data']['power']
        assert power['percent']==74 and power['external'] is True and 'charging' not in power
        assert rpc('overview')['data']['power']==power
        caps = rpc('capabilities')['data']
        assert 'hardware_status' in caps['methods'] and 'battery' in caps['features'], caps
        assert caps['bands']==['5g'] and 'battery_policy' not in caps['features']
        assert rpc('wireless')['data'][0]['editable'] is False
        assert rpc('wired')['data']['up'] is False
        assert rpc('hardware_save')['error']['code']=='unsupported'
        assert rpc('hardware_status','hardware_status')['error']['code']=='session'
        assert 'power' not in rpc('overview','hardware_status')['data']
        assert 'battery' not in rpc('capabilities','hardware_status')['data']['features']
        # Only synthetic data is exported for optional browser replay, outside the overlay.
        replay = {m:rpc(m)['data'] for m in ('capabilities','overview','hardware_status','wireless','wired')}
        (work/'fixture.json').write_text(json.dumps(replay))
        test.pmu['charge-percentage']=0
        test.pmu['on-battery']=1
        zero=rpc('hardware_status')['data']['power']
        assert zero['percent']==0 and zero['external'] is False
        test.wrong_echo=True
        assert not rpc('hardware_status')['ok']
        assert 'hardware_status' not in rpc('capabilities')['data']['methods']
        assert 'power' not in rpc('overview')['data']
        assert not test.writes()
        # Test firmware policy behavior independently. Never offer these writes in Sios.
        test.wrong_echo=False
        test.pmu.update({'on-battery':0,'charge-percentage':7350})
        before=test.call('status')
        assert before['ok'] and not before['events'] and not before['car']['state']
        old=test.request(mode='ups', minutes=5)
        try:
            assert test.call('configure',old)['ok']
            applied=test.call('status')
            assert applied['car']['state']==1 and applied['car']['timeout']==300
            assert not test.call('configure',old)['ok']
            test.fail_once='schedule-power-event-set'
            assert not test.call('configure',test.request(mode='daily'))['ok']
            assert test.call('status')['car']==applied['car']
        finally:
            assert test.call('configure',test.request(mode='manual'))['ok']
            restored=test.call('status')
            assert restored['ok'] and restored['events']==before['events'] and not restored['car']['state']
        print("PASS isolated upstream UPS, stale revision, rollback and manual restore")
    finally:
        test.doCleanups()
        server.doClassCleanups()
    print("PASS original C client with simulated PMU, ACL, missing data, battery and network reads")
    target='aarch64-unknown-linux-musl'
    subprocess.run(['python3','tools/stage.py',target,'image'],cwd=work,check=True)
    subprocess.run(['python3','tools/check-profile.py','image','--target',target],cwd=work,check=True)
