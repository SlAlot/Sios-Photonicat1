from copy import deepcopy
from port_evidence import inventory, check, native_sources
import subprocess, tempfile
from pathlib import Path

with tempfile.TemporaryDirectory() as tmp:
    test=Path(tmp)/"feedback"
    subprocess.run(["rustc","--edition=2024","--test","adapters/mediatek/common/feedback.rs","-o",test],check=True)
    subprocess.run([test],check=True)

for profile in ("wired","cellular"):
    method="config_submit/"+profile
    template=inventory({method:{"mode":"write"}},{"config_submit":["sios/write"]},{profile:profile},profile)
    report=deepcopy(template)
    item=report["items"][method]
    item.update(state="offline", hardware="mock",owner="fixture",freshness="fixture",rollback="snapshot")
    item["evidence"]={k:"fixture" for k in ["scope","denied","absent","offline","desktop","mobile"]}
    check(template,report)
    for field,value in [("state","device"),("acl",[]),("readback","other"),("rollback","")]:
        broken=deepcopy(report)
        broken["items"][method][field]=value
        try: check(template,broken)
        except ValueError: continue
        raise AssertionError(field)
print("Evidence regression passed")

method="hnat_qos_save"
for grant in ["sios/read","sios/write"]:
    template=inventory({method:{"mode":"write","ui":["hnat-qos.js"]}},{method:[grant]},{},"fixture")
    report=deepcopy(template)
    item=report["items"][method]
    item.update(state="device",hardware="fixture",owner="driver",freshness="fixture",
                readback="hnat_qos",rollback="restore")
    fields="scope denied absent offline desktop mobile device readback continuity dependencies recovery authorization rollback conflict stale dark light baseline load budget disabledPolling pathCounters".split()
    item["evidence"]={k:"fixture" for k in fields}
    if grant=="sios/read":
        try: check(template,report)
        except ValueError as err: assert "write grant" in str(err)
        else: raise AssertionError("read-only write evidence")
        continue
    check(template,report)
    for key in fields:
        broken=deepcopy(report)
        broken["items"][method]["evidence"][key]="待填"
        try: check(template,broken)
        except ValueError: continue
        raise AssertionError("unchecked device evidence "+key)
print("PASS staged write grants, UI recovery and resource evidence")

for source,extra in [("multiwan",[]), ("aggregation",[]), ("cellular",["dialContinuity","portReuse"])]:
    name="config_submit/"+source
    template=inventory({name:{"mode":"write"}},{"config_submit":["sios/write"],source:["sios/read"],"config_status":["sios/read"]},{source:source},"fixture")
    report=deepcopy(template)
    item=report["items"][name]
    item.update(state="device",hardware="fixture",owner="driver",freshness="fixture",rollback="restore")
    item["evidence"]={k:"fixture" for k in fields+extra}
    check(template,report)
    for key in ["baseline","load","budget"]+extra:
        broken=deepcopy(report)
        del broken["items"][name]["evidence"][key]
        try: check(template,broken)
        except ValueError as err: assert key in str(err)
        else: raise AssertionError("unchecked transaction evidence "+key)
print("PASS transaction evidence follows the trusted readback method")

sources=native_sources(Path("."))
assert sources["wifi"]=="wireless" and sources["wan"]=="wired"
name="config_submit/aggregation"
roles={"config_submit":["sios/write"],"config_status":["sios/read"],"aggregation":["sios/read"]}
for missing in ("config_status","aggregation",None):
    grants={k:v for k,v in roles.items() if k!=missing}
    template=inventory({name:{"mode":"write"}},grants,sources,"native")
    report=deepcopy(template)
    item=report["items"][name]
    assert item["readback"]=="aggregation"
    item.update(state="device",hardware="fixture",owner="driver",freshness="fixture",rollback="restore")
    item["evidence"]={k:"fixture" for k in fields}
    if missing:
        try: check(template,report)
        except ValueError as err: assert "grant" in str(err)
        else: raise AssertionError(missing)
        continue
    check(template,report)
    for key in ("baseline","load","budget","readback"):
        broken=deepcopy(report)
        row=broken["items"][name]
        if key=="readback": row[key]="wired"
        else: del row["evidence"][key]
        try: check(template,broken)
        except ValueError: continue
        raise AssertionError(key)
print("PASS native transaction source, grants and budget")
