//! Two-port 802.1Q switching. The management bridge is never VLAN-filtered.
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, run},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

const BR: &str = "br-sios-vl";
const DEV: &str = "sios_vl_bridge";
const NET: &str = "sios_vl";
const PREFIX: &str = "sios_vl_id_";
fn ports() -> [&'static str; 2] {
    if crate::air6::firmware() { ["lan", "wan"] } else { ["lan2", "lan3"] }
}
const LIMIT: usize = 16;
fn custom() -> Error {
    Error::new(
        "unsupported",
        "端口或网桥已有其他配置。Sios 不会接管现有的 VLAN、IPTV 或第三方端口分配。",
    )
}
fn unknown() -> Error {
    Error::new(
        "service_failed",
        "内核端口归属或 VLAN 表与配置不一致，尚未确认生效。",
    )
}
fn invalid() -> Error {
    Error::new(
        "invalid_input",
        "VLAN ID 须为 1 至 4094 的整数，最多 16 个，不可重复。每个端口的无标签 VLAN 必须在列表中。",
    )
}
fn vid(text: &str) -> Result<u16> {
    text.parse::<u16>()
        .ok()
        .filter(|n| (1..=4094).contains(n) && n.to_string() == text)
        .ok_or_else(invalid)
}
#[derive(Debug, Default, Clone, PartialEq)]
struct Group {
    ids: BTreeSet<u16>,
    native: [Option<u16>; 2],
}
impl Group {
    fn parse(a: &Value) -> Result<Self> {
        if a["enabled"] == false {
            return Ok(Self::default());
        }
        if a["enabled"] != true {
            return Err(invalid());
        }
        let mut ids = BTreeSet::new();
        for token in a["vids"].as_str().ok_or_else(invalid)?.split(',') {
            if !ids.insert(vid(token.trim())?) || ids.len() > LIMIT {
                return Err(invalid());
            }
        }
        let mut native = [None, None];
        for (i, key) in ["native2", "native3"].iter().enumerate() {
            let s = a[key].as_str().ok_or_else(invalid)?.trim();
            if !s.is_empty() {
                let n = vid(s)?;
                if !ids.contains(&n) {
                    return Err(invalid());
                }
                native[i] = Some(n);
            }
        }
        Ok(Self { ids, native })
    }
    fn row(&self, n: u16) -> Value {
        json!({"device":BR,"vlan":n.to_string(),"local":"0","ports":ports().iter().enumerate().map(|(i,p)|format!("{p}:{}",if self.native[i]==Some(n){"u*"}else{"t"})).collect::<Vec<_>>(),"sios_managed":"1"})
    }
}
fn bridge(original: &Value) -> Value {
    json!({"name":BR,"type":"bridge","vlan_filtering":"1","ipv6":"0","ports":ports(),"sios_managed":"1","sios_original_ports":original})
}
fn iface() -> Value {
    json!({"device":BR,"proto":"none","delegate":"0","sios_managed":"1"})
}
fn exact(r: &Value, kind: &str, v: &Value) -> bool {
    r[".type"] == kind
        && r.as_object().is_some_and(|m| {
            m.keys().filter(|k| !k.starts_with('.')).count() == v.as_object().unwrap().len()
        })
        && v.as_object()
            .unwrap()
            .iter()
            .all(|(k, x)| r.get(k) == Some(x))
}
fn reserved(v: &Value) -> bool {
    match v {
        Value::String(s) => s.split_whitespace().any(|s| {
            matches!(
                s.trim_start_matches('@').split([':', '.']).next(),
                Some("lan2" | "lan3" | "br-sios-vl" | "sios_vl")
            )
        }),
        Value::Array(a) => a.iter().any(reserved),
        _ => false,
    }
}
fn main_vlan(v: &Value) -> bool {
    match v {
        Value::String(s) => s.split_whitespace().any(|s| s.starts_with("br-lan.")),
        Value::Array(a) => a.iter().any(main_vlan),
        _ => false,
    }
}
struct Topology<'a> {
    main: &'a str,
    original: Value,
    group: Group,
}
fn topology(s: &Snapshot) -> Result<Topology<'_>> {
    let n = s
        .get("network")
        .and_then(Value::as_object)
        .ok_or_else(custom)?;
    let mut bases = n
        .iter()
        .filter(|(_, r)| r[".type"] == "device" && r["name"] == "br-lan");
    let (main, b) = bases.next().ok_or_else(custom)?;
    if bases.next().is_some()
        || b["type"] != "bridge"
        || b.get("vlan_filtering").is_some_and(|v| v != "0")
        || n.get("lan").is_none_or(|r| {
            r[".type"] != "interface" || r["device"] != "br-lan" || r.get("ifname").is_some()
        })
    {
        return Err(custom());
    }
    let active = n.contains_key(DEV);
    let original = if active {
        &n[DEV]["sios_original_ports"]
    } else {
        &b["ports"]
    };
    let is_air6 = crate::air6::firmware();
    let list = match original {
        Value::Array(ports) => ports.clone(),
        Value::String(ports) if is_air6 => ports.split_whitespace().map(|p| json!(p)).collect(),
        _ => return Err(custom()),
    };
    let wanted = if is_air6 { & ["lan", "wan"][..] } else { & ["lan1", "lan2", "lan3"][..] };
    if list.len() != wanted.len() || !wanted.iter().all(|p| list.iter().any(|v| v == p))
    {
        return Err(custom());
    }
    if active
        && ((if is_air6 { !b["ports"].is_null() || b["bridge_empty"] != "1" } else { b["ports"] != json!(["lan1"]) })
            || !exact(&n[DEV], "device", &bridge(original))
            || n.get(NET).is_none_or(|r| !exact(r, "interface", &iface())))
    {
        return Err(custom());
    }
    if is_air6 && (!active && !b["bridge_empty"].is_null()
        || n.get("wan").is_some_and(|w| w["auto"] != "0")) {
        return Err(custom());
    }
    let mut group = Group::default();
    for (id, r) in n {
        if id == main || active && (id == DEV || id == NET) {
            continue;
        }
        if let Some(text) = id.strip_prefix(PREFIX) {
            let v = vid(text).map_err(|_| custom())?;
            if !active || !group.ids.insert(v) || group.ids.len() > LIMIT {
                return Err(custom());
            }
            for (i, p) in ports().iter().enumerate() {
                if r["ports"][i] == format!("{p}:u*") && group.native[i].replace(v).is_some() {
                    return Err(custom());
                }
            }
            if !exact(r, "bridge-vlan", &group.row(v)) {
                return Err(custom());
            }
        } else if id == NET
            || id == DEV
            || id.starts_with("sios_tv")
            || matches!(r[".type"].as_str(), Some("switch" | "switch_vlan"))
            || r[".type"] == "bridge-vlan" && r["device"] == "br-lan"
            || r["ifname"] == "br-lan" && matches!(r["type"].as_str(), Some("8021q" | "8021ad"))
            || ["device", "name", "ifname", "ports"]
                .iter()
                .any(|k| reserved(&r[k]) || main_vlan(&r[k]))
        {
            return Err(custom());
        }
    }
    if active == group.ids.is_empty() {
        return Err(custom());
    }
    for pkg in ["wireless", "dhcp", "firewall"] {
        let data = s.get(pkg).and_then(Value::as_object).ok_or_else(custom)?;
        if data.values().any(|r| {
            ["device", "network", "interface", "src", "dest"]
                .iter()
                .any(|k| reserved(&r[k]))
        }) {
            return Err(custom());
        }
    }
    Ok(Topology {
        main,
        original: original.clone(),
        group,
    })
}
fn change(a: &Value, s: &Snapshot) -> Result<Plan> {
    let t = topology(s)?;
    let to = Group::parse(a)?;
    let from = &t.group;
    if from == &to {
        return Err(Error::new("no_changes", "端口 VLAN 没有变化。"));
    }
    let mut p = Plan::default();
    if from.ids.is_empty() {
        if crate::air6::firmware() {
            p.delete("network", t.main, Some("ports"));
            p.set("network", t.main, json!({"bridge_empty":"1"}));
        } else {
            p.set("network", t.main, json!({"ports":["lan1"]}));
        }
        p.add("network", DEV, "device", bridge(&t.original));
        p.add("network", NET, "interface", iface());
    }
    for v in from.ids.difference(&to.ids) {
        p.delete("network", &format!("{PREFIX}{v}"), None);
    }
    for v in &to.ids {
        let id = format!("{PREFIX}{v}");
        let row = to.row(*v);
        if !from.ids.contains(v) {
            p.add("network", &id, "bridge-vlan", row)
        } else if from.row(*v) != row {
            p.set("network", &id, row)
        }
    }
    if to.ids.is_empty() {
        p.delete("network", NET, None);
        p.delete("network", DEV, None);
        p.set("network", t.main, json!({"ports":t.original}));
        if crate::air6::firmware() {
            p.delete("network", t.main, Some("bridge_empty"));
        }
        p.summary
            .push("移除端口 VLAN，有线口恢复到主局域网。".into())
    } else {
        p.summary.push(if crate::air6::firmware() { "两个有线口将只交换以下 VLAN。请通过主 Wi-Fi 管理。".into() } else { "LAN 2 和 LAN 3 将只交换以下 VLAN；不提供路由、DHCP 或管理地址。LAN 1 和主 Wi-Fi 保留管理连接。".into() });
        for v in &to.ids {
            let mode = |i: usize| {
                if to.native[i] == Some(*v) {
                    "无标签"
                } else {
                    "带标签"
                }
            };
            p.summary
                .push(format!("VLAN {v}：{} {}，{} {}", port_labels()[0], mode(0), port_labels()[1], mode(1)))
        }
    }
    Ok(p)
}

fn verify_table(g: &Group, table: &Value) -> Result<()> {
    for (i, p) in ports().iter().enumerate() {
        let entries = table[p].as_array().ok_or_else(unknown)?;
        if entries.len() != g.ids.len()
            || !g.ids.iter().all(|v| {
                entries.iter().any(|r| {
                    r["vid"] == *v
                        && r.get("vid_end").is_none()
                        && r["flags"] == if g.native[i] == Some(*v) { 6 } else { 0 }
                })
            })
        {
            return Err(unknown());
        }
    }
    if table[BR] != json!([]) {
        return Err(unknown());
    }
    Ok(())
}
// An uncompressed AF_BRIDGE dump omits AF_SPEC on an identified bridge with zero
// local memberships. Missing links, malformed attributes and failed dumps are not empty tables.
const RTNL: &str = r#"import * as r from 'rtnl';
let rows=r.request(r.const.RTM_GETLINK,r.const.NLM_F_DUMP,{family:7,ext_mask:2});
if(type(rows)!='array'||r.error()) exit(1);
let out={}; for(let n in rows) {
 if(index(['br-lan','lan1','lan2','lan3','lan','wan','br-sios-vl'],n.ifname)<0) continue;
 if(n.family!=7 || exists(out,n.ifname)) exit(1);
 let v=n.af_spec?.bridge?.bridge_vlan_info;
 if(n.ifname=='br-sios-vl' && !exists(n,'af_spec')) v=[];
 if(type(v)!='array') exit(1); out[n.ifname]=v;
} print(sprintf('%J',out));"#;
fn verify_baseline(table: &Value, active: bool) -> Result<()> {
    let stock = json!([{"vid":1,"flags":6}]);
    if table["br-lan"] != stock || !crate::air6::firmware() && table["lan1"] != stock
        || !active && (table.get(BR).is_some() || ports().iter().any(|n| table[n] != stock))
    {
        return Err(unknown());
    }
    Ok(())
}
fn kernel() -> Result<Value> {
    serde_json::from_str(&run("/usr/bin/ucode", &["-e", RTNL])?).map_err(|_| unknown())
}
pub fn verify(s: &Snapshot) -> Result<()> {
    let t = topology(s)?;
    if !crate::air6::firmware() && !fs::read_to_string("/tmp/sysinfo/board_name").is_ok_and(|s| s.trim() == "nradio,wt9106") {
        return Err(custom());
    }
    let active = !t.group.ids.is_empty();
    let master = |p: &str| fs::read_link(format!("/sys/class/net/{p}/master")).ok();
    let main = |p: &str| master(p).is_some_and(|v| v.ends_with("br-lan"));
    if (!crate::air6::firmware() && !main("lan1"))
        || !ports()
            .iter()
            .all(|p| master(p).is_some_and(|v| v.ends_with(if active { BR } else { "br-lan" })))
    {
        return Err(unknown());
    }
    if fs::read_to_string("/sys/class/net/br-lan/bridge/vlan_filtering")
        .ok()
        .is_none_or(|v| v.trim() != "0")
    {
        return Err(unknown());
    }
    for p in ports() {
        let expected = format!("upper_{}", if active { BR } else { "br-lan" });
        for entry in fs::read_dir(format!("/sys/class/net/{p}")).map_err(|_| unknown())? {
            let file = entry.map_err(|_| unknown())?.file_name();
            let n = file.to_string_lossy();
            if n.starts_with("upper_") && n != expected {
                return Err(custom());
            }
        }
    }
    let table = kernel()?;
    verify_baseline(&table, active)?;
    if !active {
        return if !Path::new("/sys/class/net/br-sios-vl")
            .try_exists()
            .map_err(|_| unknown())?
        {
            Ok(())
        } else {
            Err(unknown())
        };
    }
    let mut members = fs::read_dir(format!("/sys/class/net/{BR}/brif"))
        .map_err(|_| unknown())?
        .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|_| unknown())?;
    members.sort();
    if members != ports()
        || !fs::read_to_string(format!("/sys/class/net/{BR}/bridge/vlan_filtering"))
            .is_ok_and(|s| s.trim() == "1")
        || !fs::read_to_string(format!("/proc/sys/net/ipv6/conf/{BR}/disable_ipv6"))
            .is_ok_and(|s| s.trim() == "1")
        || !run("ip", &["-o", "addr", "show", "dev", BR])?
            .trim()
            .is_empty()
    {
        return Err(unknown());
    }
    verify_table(&t.group, &table)
}
pub fn plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    verify(s)?;
    if crate::air6::firmware() && a["enabled"] == true {
        let any_ap = crate::air6::lan_ap_active();
        if !any_ap {
            return Err(Error::new("unsupported", "设置前请先启用主 Wi-Fi，保留 Sios 管理连接。"));
        }
    }
    change(a, s)
}

pub(crate) fn backup(s: &Snapshot) -> Option<crate::settings_backup::PortVlan> {
    let group = topology(s).ok()?.group;
    Some(crate::settings_backup::PortVlan {
        vids: group.ids.into_iter().collect(),
        native: group.native,
    })
}

pub(crate) fn restore(s: &Snapshot, values: crate::settings_backup::PortVlan) -> Result<Plan> {
    if values.vids.is_empty() && values.native.iter().any(Option::is_some) {
        return Err(invalid());
    }
    let a = json!({"enabled":!values.vids.is_empty(),
        "vids":values.vids.iter().map(u16::to_string).collect::<Vec<_>>().join(","),
        "native2":values.native[0].map(|v| v.to_string()).unwrap_or_default(),
        "native3":values.native[1].map(|v| v.to_string()).unwrap_or_default()});
    if topology(s)?.group == Group::parse(&a)? {
        Ok(Plan::default())
    } else {
        change(&a, s)
    }
}

pub(crate) fn managed(s: &Snapshot) -> bool {
    topology(s).is_ok_and(|t| !t.group.ids.is_empty())
}

pub(crate) fn changed(before: &Snapshot, after: &Snapshot) -> bool {
    matches!((topology(before), topology(after)), (Ok(a), Ok(b)) if a.group != b.group)
}

fn port_labels() -> [&'static str; 2] {
    if crate::air6::firmware() { ["LAN", "WAN / LAN"] } else { ["LAN 2", "LAN 3"] }
}

pub fn read(s: &Snapshot) -> Value {
    let reason = verify(s).err().map(|e| e.message().to_owned());
    let group = topology(s).ok().map(|t| t.group);
    json!({"ports":port_labels(),"wifi_management":crate::air6::firmware(),"supported":reason.is_none(),"reason":reason,"enabled":group.as_ref().map(|g|!g.ids.is_empty()),"vids":group.as_ref().map(|g|&g.ids),"native":group.as_ref().map(|g|g.native)})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn base() -> Snapshot {
        let mut s = Snapshot::new();
        for k in ["wireless", "dhcp", "firewall", "swrt_uplink"] {
            s.insert(k.into(), json!({}));
        }
        s.insert("network".into(),json!({"base":{".type":"device","type":"bridge","name":"br-lan","ports":["lan3","lan1","lan2"],"igmp_snooping":"1"},"lan":{".type":"interface","device":"br-lan"},"wan":{".type":"interface","device":"wan"}}));
        s
    }
    fn input(ids: &str, a: &str, b: &str) -> Value {
        json!({"enabled":true,"vids":ids,"native2":a,"native3":b})
    }
    #[test]
    fn preserves_ports_and_unrelated_sections() {
        let s = base();
        let first = input("20, 10", "20", "");
        let a = change(&first, &s).unwrap().expected(&s).unwrap();
        assert_eq!(topology(&a).unwrap().group, Group::parse(&first).unwrap());
        assert!(change(&first, &a).is_err());
        let next = input("10,30", "10", "30");
        let b = change(&next, &a).unwrap().expected(&a).unwrap();
        assert_eq!(topology(&b).unwrap().group, Group::parse(&next).unwrap());
        assert_eq!(
            b["network"]["sios_vl_id_10"]["ports"],
            json!(["lan2:u*", "lan3:t"])
        );
        assert_eq!(
            change(&json!({"enabled":false}), &b)
                .unwrap()
                .expected(&b)
                .unwrap(),
            s
        );
    }
    #[test]
    fn validates_membership() {
        for v in [
            input("1,1", "", ""),
            input("0", "", ""),
            input("4095", "", ""),
            input("1,", "", ""),
            input("01", "", ""),
            input("1", "2", ""),
            input("1", "", "2"),
            input("1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17", "", ""),
        ] {
            assert!(Group::parse(&v).is_err())
        }
        assert!(Group::parse(&input("1,4094", "4094", "1")).is_ok());
    }
    #[test]
    fn backup_roundtrip_preserves_only_owned_port_settings() {
        let source = base();
        let tagged = change(&input("10,20", "10", "20"), &source)
            .unwrap()
            .expected(&source)
            .unwrap();
        let mut target = base();
        let network = target.get_mut("network").unwrap().as_object_mut().unwrap();
        let mut bridge = network.remove("base").unwrap();
        bridge["stp"] = json!("1");
        network.insert("other_section".into(), bridge);
        let saved = backup(&tagged).unwrap();
        assert_eq!(saved.vids, vec![10, 20]);
        assert_eq!(saved.native, [Some(10), Some(20)]);
        let restored = restore(&target, saved).unwrap().expected(&target).unwrap();
        assert!(managed(&restored));
        assert_eq!(restored["network"]["other_section"]["stp"], "1");
        assert!(changed(&target, &restored));
        assert_eq!(
            restore(&restored, backup(&source).unwrap())
                .unwrap()
                .expected(&restored)
                .unwrap(),
            target
        );
        assert!(
            restore(
                &target,
                crate::settings_backup::PortVlan {
                    vids: vec![],
                    native: [Some(1), None]
                }
            )
            .is_err()
        );
    }
    #[test]
    fn refuses_foreign_configuration() {
        for (pkg, name, row) in [
            ("network", "sios_tv_tag", json!({".type":"device"})),
            (
                "network",
                "external",
                json!({".type":"interface","device":"br-lan.10"}),
            ),
            (
                "network",
                "external",
                json!({".type":"bridge-vlan","device":"br-lan"}),
            ),
            ("firewall", "zone", json!({"device":["lan2.10"]})),
            ("wireless", "ap", json!({"network":"sios_vl"})),
        ] {
            let mut s = base();
            s.get_mut(pkg).unwrap()[name] = row;
            assert!(topology(&s).is_err())
        }
        let a = base();
        let mut s = change(&input("8", "", ""), &a)
            .unwrap()
            .expected(&a)
            .unwrap();
        s.get_mut("network").unwrap()["sios_vl_id_8"]["third_party"] = json!("1");
        assert!(change(&json!({"enabled":false}), &s).is_err());
    }
    #[test]
    fn requires_exact_kernel_evidence() {
        let g = Group::parse(&input("10", "10", "")).unwrap();
        let ok =
            json!({"br-sios-vl":[],"lan2":[{"vid":10,"flags":6}],"lan3":[{"vid":10,"flags":0}]});
        assert!(verify_table(&g, &ok).is_ok());
        for (port, value) in [
            (BR, Value::Null),
            (BR, json!([{"vid":1,"flags":6}])),
            ("lan3", json!([])),
            ("lan2", json!([{"vid":10,"flags":4}])),
            ("lan3", json!([{"vid":10,"flags":0,"vid_end":11}])),
        ] {
            let mut bad = ok.clone();
            bad[port] = value;
            assert!(verify_table(&g, &bad).is_err());
        }
        let mut stock = json!({});
        for p in ["lan1", "lan2", "lan3", "br-lan"] {
            stock[p] = json!([{"vid":1,"flags":6}]);
        }
        assert!(verify_baseline(&stock, false).is_ok());
        stock["lan3"] = json!([]);
        assert!(verify_baseline(&stock, false).is_err());
    }
}
