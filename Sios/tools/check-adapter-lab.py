"""Offline provider exercise. No modem commands or real router sockets."""
import argparse
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import threading

import demo

root = Path(__file__).resolve().parents[1]
cli = argparse.ArgumentParser(description=__doc__)
cli.add_argument("work", type=Path, help="new directory for the isolated build")
cli.add_argument("--serve", action="store_true", help="serve the exercise on loopback until interrupted")
cli.add_argument("--target", default="aarch64-unknown-linux-musl")
args = cli.parse_args()
if not __debug__:
    cli.error("Python assertions must be enabled")
work = args.work.resolve()
profile = dict(methods=["overview", "cellular", "panel_read", "panel_control"],
               features=["traffic", "lock_schedule"])
work.mkdir(mode=0o700, parents=True)
for folder in ("core", "adapters", "web", "router", "api", "tools"):
    shutil.copytree(root/folder, work/folder, ignore=shutil.ignore_patterns("target", "__pycache__"))
for name in ("Cargo.toml", "Cargo.lock"):
    shutil.copyfile(root/name, work/name)
(work/"adapters/provider.json").write_text(json.dumps(profile))
env = os.environ.copy()
for key in ("SIOS_PROVIDER_SOCKET", "CARGO_TARGET_DIR"):
    env.pop(key, None)
for command in (["stage", args.target, "image"], ["check-profile", "image", "--target", args.target]):
    subprocess.run([sys.executable, "tools/"+command[0]+".py", *command[1:]], cwd=work, env=env, check=True)
system = json.loads(subprocess.check_output(
    ["cargo", "run", "--locked", "--manifest-path", "companion/backend/Cargo.toml",
     "--example", "wan_overview"], cwd=root, env=env))

class Fixture(demo.Device):
    def __init__(self):
        super().__init__()
        self.rules = []
        self.jobs = {}
        self.data["cellular"]["capabilities"] = dict(lockBand=True, lockCell=True)
        self.data["overview"]["system"].update(system)

    def dispatch(self, msg):
        method, a, owner = msg["method"], msg["args"], msg["owner"]
        if method in ("overview", "cellular"):
            return demo.ok(self.data[method])
        op = a.get("method")
        if method == "panel_read" and op == "lock_status" and a["modem"] == "slot0":
            job = os.urandom(16).hex()
            self.jobs[owner] = (job, dict(groups=dict(NR=dict(mode=0, entries=[], availableBands=[78])),
                                          lockSchedule=self.rules))
            return demo.ok(dict(job=job))
        if method == "panel_read" and op == "control_result":
            job, result = self.jobs.get(owner, (None, None))
            if job and job == a["job"]:
                return demo.ok(dict(state="done", result=result))
        if method == "panel_control" and op == "lock_schedule_save":
            assert set(msg["grants"]) == {"cellular","panel_read"}
            body = json.loads(a["payload"])
            if body["modem"] != "slot0" or body["previous"] != self.rules:
                return demo.error("conflict", "Refresh before saving")
            # Synthetic fixture only. Never execute a rule.
            self.rules = body["rules"]
            return demo.ok(dict(saved=True))
        return demo.error("unsupported", "Not available in this exercise")

    def request(self, owner, method, a):
        return json.loads(subprocess.check_output(
            [work/"target/debug/sios", "call", method], env=env, timeout=8,
            input=json.dumps(dict(a, ubus_rpc_session=owner)).encode()))

def serve(listener, device):
    while True:
        conn, _ = listener.accept()
        with conn:
            data = json.loads(conn.makefile("rb").readline())
            conn.sendall(json.dumps(device.dispatch(data)).encode()+b"\n")

with tempfile.TemporaryDirectory() as tmp, socket.socket(socket.AF_UNIX) as listener:
    address = str(Path(tmp)/"fixture.sock")
    listener.bind(address)
    listener.listen()
    env["SIOS_PROVIDER_SOCKET"] = address
    subprocess.run(["cargo", "build", "--locked"], cwd=work, env=env, check=True)
    ubus = Path(tmp)/"ubus"
    ubus.write_text("""#!/bin/sh
case "$4.$5" in
session.access)
    if [ -n "$DENIED" ]; then
        case "$6" in *"$DENIED"*) echo '{"access":false}'; exit 0;; esac
    fi
    echo '{"access":true}';;
session.destroy) echo '{}';;
*) exit 1;;
esac
""")
    ubus.chmod(0o700)
    env.pop("DENIED", None)
    env["PATH"] = tmp+":"+env["PATH"]
    dev = Fixture()
    threading.Thread(target=serve, args=(listener,dev), daemon=True).start()

    def rpc(name, **kw):
        reply = dev.request("a"*32, name, kw)
        assert reply["ok"], reply
        return reply["data"]

    def read():
        job = rpc("panel_read", method="lock_status", modem="slot0", force=True)["job"]
        assert not dev.request("b"*32,"panel_read",dict(method="control_result",job=job))["ok"]
        return rpc("panel_read", method="control_result", job=job)["result"]["lockSchedule"]

    dev.data["capabilities"] = rpc("capabilities")
    assert set(profile["features"]) <= set(dev.data["capabilities"]["features"])
    actual = rpc("overview")["system"]
    assert actual["traffic"]["todayBytes"] == actual["traffic"]["monthBytes"] == 5000000
    assert actual["rates"] == dict(downloadBytesPerSecond=1000000,uploadBytesPerSecond=250000)
    assert rpc("cellular")["capabilities"]["lockCell"]
    rules = [dict(time="22:00",days="67",enabled=True,operation=dict(mode="band",rat="NR",entries=[dict(band=78)])),
             dict(time="07:00",days="17",enabled=True,operation=dict(mode="automatic")),
             dict(time="10:00",days="1",enabled=True,operation=dict(mode="cell",rat="NR",entries=[dict(pci=0,arfcn=640000)]))]

    def save(old, new):
        return dict(method="lock_schedule_save",payload=json.dumps(dict(modem="slot0",previous=old,rules=new)))

    for denied in ("cellular","panel_read","panel_control"):
        env["DENIED"] = denied
        assert "lock_schedule" not in rpc("capabilities")["features"]
        assert not dev.request("a"*32,"panel_control",save([],rules))["ok"]
        del env["DENIED"]
        assert read()==[]
    rpc("panel_control", **save(read(),rules))
    assert read()==rules
    assert dev.request("a"*32,"panel_control",save([],[]))["error"]["code"]=="conflict"
    assert dev.request("a"*32,"panel_control",save(rules,rules*2))["error"]["code"]=="invalid_input"
    assert read()==rules
    rpc("panel_control", **save(rules,[]))
    assert read()==[]
    print("PASS staged profile, RPC meter, job ownership, band/cell rules, conflict and removal",flush=True)
    if args.serve:
        demo.WEB = work/"image/www-sios"
        with demo.server() as srv:
            srv.device = dev
            print("http://"+srv.host+"/",flush=True)
            try:
                srv.timeout=1
                while not (work/"stop").exists():
                    srv.handle_request()
            except KeyboardInterrupt:
                pass
