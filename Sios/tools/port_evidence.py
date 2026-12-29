"""Offline review inventory. A declared state is never a hardware attestation."""
import json
from pathlib import Path

states = {"unsupported", "missing", "implemented", "offline", "device", "partial"}

def native_sources(root):
    aliases = dict(wifi="wireless", wifi_radio="wifi_radios", wan="wired", port="wired",
                   access_point="network_mode", dhcp_lease="lan", binding="lan", local_dns="dns",
                   ipv6_wan="ipv6", ipv6_lan="ipv6", timezone="system_time",
                   settings_restore="settings_backup_inspect")
    kinds=json.loads((root/"api/config.json").read_text())
    return {k:aliases.get(k,k) for k in kinds}

def inventory(rows, roles, kinds, policy_hash):
    items = {}
    for name, row in rows.items():
        method, _, kind = name.partition("/")
        rules = row.get("rules") or {}
        dependencies = sorted(set(row.get("requires") or []) | set(rules.get("requires") or []))
        read = kinds.get(kind) if method == "config_submit" else None
        grants=roles.get(method, [])
        readable=not (method=="config_submit" and kind and (not read or any(
            not any(g.endswith("/read") for g in roles.get(r, [])) for r in (read,"config_status")
        )))
        items[name] = dict(mode=row.get("mode"), acl=sorted(grants), readbackGranted=readable,
            ui=row.get("ui", []), requires=dependencies, write=rules.get("write"),
            readback=read, statusMethod="config_status" if read else None,
            state="missing", owner="", hardware="", freshness="", rollback="", evidence={})
    return dict(version=1, policy=policy_hash, items=items)

def check(template, report):
    if report.keys()!=template.keys() or report["version"]!=1 or report["policy"]!=template["policy"]:
        raise ValueError("different policy or version")
    if report["items"].keys()!=template["items"].keys():
        raise ValueError("missing or extra method")
    for name, base in template["items"].items():
        entry=report["items"][name]
        if entry.keys()!=base.keys() or any(entry[k]!=base[k] for k in
            ("mode","acl","readbackGranted","ui","requires","write","statusMethod")):
            raise ValueError(name+" changed contract")
        if (base["readback"] or name.startswith("config_submit/")) and entry["readback"]!=base["readback"]:
            raise ValueError(name+" changed transaction source")
        state=entry["state"]
        if state not in states:
            raise ValueError(name+" invalid state")
        required=["hardware","owner"]
        proof=["scope"]
        if state not in {"missing","unsupported"}:
            required.extend(["freshness","rollback"])
            if entry["mode"]=="write":
                required.append("readback")
            proof.extend(["denied","absent"])
        if state in {"offline","device"}:
            proof.extend(["offline","desktop","mobile"])
        if state=="device":
            if name.startswith("config_submit/") and not base["readback"]:
                raise ValueError(name+" missing trusted transaction source")
            method=name.partition("/")[0]
            if method=="config_submit" and base["readback"]:
                method=base["readback"]
            proof.extend(["dependencies","recovery"])
            if entry["ui"]:
                proof.extend(["stale","dark","light"])
            if method in {"hnat_qos","hnat_qos_save","flow_acceleration","sqm","overview","cellular","multiwan","aggregation"}:
                proof.extend(["baseline","load","budget"])
            if method in {"cellular","modems","modem_action","modem_profile"}:
                proof.extend(["portReuse","dialContinuity"])
            if method in {"hnat_qos","hnat_qos_save"}:
                proof.extend(["disabledPolling","pathCounters"])
            if not entry["acl"] or not entry["readbackGranted"]:
                raise ValueError(name+" no staged grant")
            if entry["mode"]=="write" and not any(grant.endswith("/write") for grant in entry["acl"]):
                raise ValueError(name+" no staged write grant")
            proof.extend(["device","readback","continuity"])
            if entry["mode"]=="write":
                proof.extend(["authorization","rollback","conflict"])
        if state=="unsupported":
            proof.extend(["denied","hidden","deepLink"])
        for obj,keys in [(entry,required),(entry["evidence"],proof)]:
            for key in keys:
                if not isinstance(obj.get(key),str) or obj[key].strip().lower() in {"","待填","未验证","todo","tbd","—"}:
                    raise ValueError(name+" missing "+key)

if __name__=="__main__":
    import sys
    if len(sys.argv)!=3:
        sys.exit("usage: port_evidence.py TEMPLATE REPORT")
    check(*(json.loads(Path(p).read_text()) for p in sys.argv[1:]))
    print("Report structure checked. Review the underlying evidence separately.")
