//! An operator's tagged TV service is bridged to a single, untagged set-top box.
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, run},
};
use serde_json::{Value, json};
use std::{fs, path::Path};

const TAG: &str = "sios_tv_tag";
const BRIDGE: &str = "sios_tv_bridge";
const SERVICE: &str = "sios_tv";
const INGRESS: &str = "sios_tv_ingress";
const EGRESS: &str = "sios_tv_egress";
const LINK: &str = "sios-tv-tag";
const TV: &str = "br-sios-tv";
const LAN: &str = "br-lan";
fn ports() -> &'static [&'static str] {
    if crate::air6::firmware() { &["lan"] } else { &["lan1", "lan2", "lan3"] }
}
fn tv_ports() -> &'static [&'static str] {
    if crate::air6::firmware() { &["lan"] } else { &["lan2", "lan3"] }
}

fn custom() -> Error {
    Error::new(
        "unsupported",
        "主网桥、WAN 或电视专网已有其他配置，请在原管理工具中维护。",
    )
}
fn unknown() -> Error {
    Error::new(
        "service_failed",
        "电视专网的端口、VLAN 或隔离状态尚未核实，请检查网线及组网。",
    )
}
fn vid(val: &Value) -> Option<u16> {
    let s = val.as_str()?;
    s.parse::<u16>()
        .ok()
        .filter(|v| (1..=4094).contains(v) && v.to_string() == s)
}
fn has(v: &Value, name: &str) -> bool {
    match v {
        Value::String(s) => s
            .split_whitespace()
            .any(|p| p.split([':', '.']).next() == Some(name)),
        Value::Array(a) => a.iter().any(|v| has(v, name)),
        _ => false,
    }
}
fn exact(source: &Value, kind: &str, expected: &Value) -> bool {
    source[".type"] == kind
        && source.as_object().is_some_and(|row| {
            row.iter().filter(|(k, _)| !k.starts_with('.')).count()
                == expected.as_object().unwrap().len()
        })
        && expected
            .as_object()
            .unwrap()
            .iter()
            .all(|(k, v)| source.get(k) == Some(v))
}
fn tag(id: u16) -> Value {
    json!({"type":"8021q","ifname":"wan","name":LINK,"vid":id.to_string(),"ipv6":"0","sios_managed":"1"})
}
fn bridge(port: &str, original_ports: &[&str]) -> Value {
    json!({"type":"bridge","name":TV,"ports":[port,LINK],"ipv6":"0","sios_managed":"1","sios_original_ports":original_ports})
}
fn interface() -> Value {
    json!({"device":TV,"proto":"none","delegate":"0","sios_managed":"1"})
}
fn zone() -> Value {
    // An unmanaged logical interface may have no carrier. Match its bridge directly.
    json!({"name":SERVICE,"device":[TV],"input":"DROP","output":"DROP","forward":"DROP","sios_managed":"1"})
}
fn routed_guard(incoming: bool) -> Value {
    let (src, dest, name) = if incoming {
        (SERVICE, "*", "Sios IPTV ingress")
    } else {
        ("*", SERVICE, "Sios IPTV egress")
    };
    json!({"src":src,"dest":dest,"name":name,"proto":"all","target":"DROP","sios_managed":"1"})
}

#[derive(Debug, PartialEq)]
struct Service<'a> {
    port: &'a str,
    id: u16,
}
struct Topology<'a> {
    main: &'a str,
    original_ports: Vec<&'a str>,
    active: Option<Service<'a>>,
    internet_tag: Option<u16>,
}
fn topology(s: &Snapshot) -> Result<Topology<'_>> {
    let n = s.get("network").ok_or_else(custom)?;
    let rows = n.as_object().ok_or_else(custom)?;
    let fw = s
        .get("firewall")
        .and_then(Value::as_object)
        .ok_or_else(custom)?;
    for package in ["wireless", "dhcp"] {
        let sections = s
            .get(package)
            .and_then(Value::as_object)
            .ok_or_else(custom)?;
        if sections.values().any(|r| {
            ["network", "interface", "device"]
                .iter()
                .any(|k| [SERVICE, TV, LINK].iter().any(|v| has(&r[k], v)))
        }) {
            return Err(custom());
        }
    }
    if !crate::air6::firmware() && s.get("swrt_uplink")
        .and_then(|v| v["main"]["port_mode"].as_str())
        != Some("wan")
    {
        return Err(Error::new(
            "unsupported",
            "请先将 WAN/LAN 口设为固定 WAN，再配置电视专网。",
        ));
    }
    if crate::air6::firmware() && (n["wan"].is_null() || n["wan"]["auto"] == "0") {
        return Err(Error::new("unsupported", "请先将 WAN/LAN 口设为固定 WAN，再配置电视专网。"));
    }
    let mut base = n.clone();
    for id in [TAG, BRIDGE, SERVICE] {
        base.as_object_mut().unwrap().remove(id);
    }
    let internet_tag = crate::wan_vlan::configured(&base)?;
    let active = if [TAG, BRIDGE, SERVICE].iter().any(|k| rows.contains_key(*k))
        || [SERVICE, INGRESS, EGRESS]
            .iter()
            .any(|id| fw.contains_key(*id))
    {
        let id = vid(&n[TAG]["vid"]).ok_or_else(custom)?;
        let port = n[BRIDGE]["ports"][0]
            .as_str()
            .filter(|p| tv_ports().contains(p))
            .ok_or_else(custom)?;
        if !exact(&n[TAG], "device", &tag(id))
            || !exact(&n[SERVICE], "interface", &interface())
            || !fw.get(SERVICE).is_some_and(|r| exact(r, "zone", &zone()))
            || !fw
                .get(INGRESS)
                .is_some_and(|r| exact(r, "rule", &routed_guard(true)))
            || !fw
                .get(EGRESS)
                .is_some_and(|r| exact(r, "rule", &routed_guard(false)))
            || internet_tag == Some(id)
        {
            return Err(custom());
        }
        Some(Service { port, id })
    } else {
        None
    };
    let mut bridges = rows
        .iter()
        .filter(|(_, r)| r[".type"] == "device" && r["name"] == LAN);
    let (main, b) = bridges.next().ok_or_else(custom)?;
    if bridges.next().is_some()
        || n["lan"]["device"] != LAN
        || n["lan"][".type"] != "interface"
        || b["type"] != "bridge"
        || b.get("vlan_filtering").is_some_and(|v| v != "0")
    {
        return Err(custom());
    }
    let source = if active.is_some() {
        &n[BRIDGE]["sios_original_ports"]
    } else {
        &b["ports"]
    };
    let original_ports = match source {
        Value::Array(xs) => xs.iter().map(Value::as_str).collect::<Option<Vec<_>>>().ok_or_else(custom)?,
        Value::String(ports) if crate::air6::firmware() => ports.split_whitespace().collect(),
        _ => return Err(custom()),
    };
    if original_ports.len() != ports().len() || !ports().iter().all(|p| original_ports.contains(p)) {
        return Err(custom());
    }
    if let Some(service) = &active {
        let remaining: Vec<_> = original_ports
            .iter()
            .filter(|&&p| p != service.port)
            .collect();
        if (if remaining.is_empty() { !b["ports"].is_null() } else { b["ports"] != json!(remaining) })
            || !exact(&n[BRIDGE], "device", &bridge(service.port, &original_ports))
        {
            return Err(custom());
        }
    }
    for (key, row) in rows {
        if [main.as_str(), TAG, BRIDGE, SERVICE].contains(&key.as_str()) {
            continue;
        }
        if row[".type"] == "bridge-vlan"
            || ["ports", "device", "ifname", "name"].iter().any(|k| {
                [LINK, TV, "lan2", "lan3"]
                    .iter()
                    .any(|name| has(&row[k], name))
            })
        {
            return Err(custom());
        }
    }
    for (key, row) in fw {
        if ![SERVICE, INGRESS, EGRESS].contains(&key.as_str())
            && ["name", "network", "device", "src", "dest"]
                .iter()
                .any(|k| {
                    [SERVICE, TV, LINK, "lan2", "lan3"]
                        .iter()
                        .any(|v| has(&row[k], v))
                })
        {
            return Err(custom());
        }
    }
    Ok(Topology {
        main,
        original_ports,
        active,
        internet_tag,
    })
}

fn change(args: &Value, s: &Snapshot) -> Result<Plan> {
    let t = topology(s)?;
    let mut p = Plan::default();
    match args["enabled"].as_bool() {
        Some(false) => {
            let old = t
                .active
                .ok_or_else(|| Error::new("no_changes", "电视专口已经关闭。"))?;
            p.set("network", t.main, json!({"ports":t.original_ports}));
            for id in [SERVICE, BRIDGE, TAG] {
                p.delete("network", id, None)
            }
            for id in [INGRESS, EGRESS, SERVICE] {
                p.delete("firewall", id, None);
            }
            p.summary.push(format!(
                "恢复 {} 为主局域网端口，并移除电视专网的 VLAN {}。",
                old.port.to_uppercase(),
                old.id
            ));
        }
        Some(true) => {
            let port = args["port"]
                .as_str()
                .filter(|v| tv_ports().contains(v))
                .ok_or_else(|| Error::new("invalid_input", "请选择可用的机顶盒端口。"))?;
            if crate::air6::firmware() && !crate::air6::lan_ap_active() {
                return Err(Error::new("unsupported", "请先启用主 Wi-Fi，保留 Sios 管理连接。"));
            }
            let id = vid(&args["vid"]).ok_or_else(|| {
                Error::new("invalid_input", "电视 VLAN ID 须为 1 至 4094 的整数。")
            })?;
            if t.internet_tag == Some(id) {
                return Err(Error::new(
                    "conflict",
                    "电视和互联网不能使用相同的 VLAN ID。",
                ));
            }
            if t.active
                .as_ref()
                .is_some_and(|a| a.port == port && a.id == id)
            {
                return Err(Error::new("no_changes", "电视专口没有变化。"));
            }
            if crate::air6::firmware() {
                p.delete("network", t.main, Some("ports"));
            } else {
                p.set("network", t.main, json!({"ports":t.original_ports.iter().copied().filter(|v|*v!=port).collect::<Vec<_>>()}));
            }
            if t.active.is_some() {
                p.set("network", TAG, tag(id));
                p.set("network", BRIDGE, bridge(port, &t.original_ports));
            } else {
                p.add("network", TAG, "device", tag(id));
                p.add("network", BRIDGE, "device", bridge(port, &t.original_ports));
                p.add("network", SERVICE, "interface", interface());
                p.add("firewall", SERVICE, "zone", zone());
                p.add("firewall", INGRESS, "rule", routed_guard(true));
                p.add("firewall", EGRESS, "rule", routed_guard(false));
            }
            p.summary.push(format!("{} 将脱离主局域网，专门转发 WAN 上的电视 VLAN {id}。管理连接请使用未分配的 LAN 口或主 Wi-Fi。",port.to_uppercase()));
        }
        None => return Err(Error::new("invalid_input", "请选择是否启用电视专口。")),
    }
    Ok(p)
}

fn members(bridge: &str) -> Result<Vec<String>> {
    fs::read_dir(format!("/sys/class/net/{bridge}/brif"))
        .and_then(|entries| {
            entries
                .map(|e| e.map(|d| d.file_name().to_string_lossy().into_owned()))
                .collect()
        })
        .map_err(|_| unknown())
}
fn device_match(key: &str) -> Value {
    json!({"match":{"op":"==","left":{"meta":{"key":key}},"right":TV}})
}
fn jump(chain: &str) -> Value {
    json!({"jump":{"target":chain}})
}
fn rules<'a>(table: &'a [Value], chain: &str) -> Result<Vec<&'a [Value]>> {
    if !table.iter().any(|row| row["chain"]["name"] == chain) {
        return Err(unknown());
    }
    table
        .iter()
        .filter(|row| row["rule"]["chain"] == chain)
        .map(|row| {
            row["rule"]["expr"]
                .as_array()
                .map(Vec::as_slice)
                .ok_or_else(unknown)
        })
        .collect()
}
// Accept only the stock conntrack path and rules that provably exclude this bridge
// before its first filter. An earlier general-purpose rule requires external review.
fn unrelated(expr: &[Value], key: &str) -> bool {
    let Some(first) = expr.first() else {
        return false;
    };
    let m = &first["match"];
    let other = |v: &Value| {
        v.as_str()
            .is_some_and(|s| s != TV && !s.contains(['*', '?', '+']))
    };
    if m["op"] == "=="
        && m["left"]["meta"]["key"] == key
        && (other(&m["right"])
            || m["right"]["set"]
                .as_array()
                .is_some_and(|xs| xs.iter().all(other)))
    {
        return true;
    }
    if m["op"] == "=="
        && m["left"]["meta"]["key"] == key.trim_end_matches("name")
        && m["right"] == "lo"
    {
        return true;
    }
    if expr.len() == 1 && first["vmap"]["key"] == json!({"ct":{"key":"state"}}) {
        return first["vmap"]["data"]["set"].as_array().is_some_and(|rows| {
            rows.iter().all(|r| {
                matches!(r[0].as_str(), Some("related" | "established"))
                    && r[1] == json!({"accept":null})
            })
        });
    }
    expr.len() == 2
        && ((m["left"]["meta"]["key"] == "l4proto" && expr[1]["flow"]["op"] == "add")
            || (m["right"] == "syn" && expr[1] == jump("syn_flood")))
}
fn isolated(table: &[Value]) -> Result<()> {
    for (base, key, target) in [
        ("input", "iifname", "input_sios_tv"),
        ("output", "oifname", "output_sios_tv"),
        ("forward", "iifname", "forward_sios_tv"),
    ] {
        let base_rules = rules(table, base)?;
        let mut saw_egress = false;
        let mut dispatched = false;
        for expr in base_rules {
            let e: Vec<_> = expr
                .iter()
                .filter(|v| v.get("counter").is_none())
                .cloned()
                .collect();
            if base == "forward" && e == [jump("drop_to_sios_tv")] {
                saw_egress = true;
                continue;
            }
            if e == [device_match(key), jump(target)] {
                dispatched = true;
                break;
            }
            // Even a specific source zone could route to TV before the egress filter.
            if base == "forward" && !saw_egress && e.last().is_some_and(|x| x.get("jump").is_some())
                || !unrelated(&e, key)
            {
                return Err(unknown());
            }
            if e.last()==Some(&jump("syn_flood")) && !rules(table,"syn_flood")?.iter().all(|r| matches!(r.last(),Some(v) if *v==json!({"return":null}) || *v==json!({"drop":null}))) {return Err(unknown());}
        }
        if !dispatched || base == "forward" && !saw_egress {
            return Err(unknown());
        }
    }
    for (name, expected) in [
        ("input_sios_tv", vec![jump("drop_from_sios_tv")]),
        ("output_sios_tv", vec![jump("drop_to_sios_tv")]),
        ("forward_sios_tv", vec![json!({"drop":null})]),
        (
            "drop_to_sios_tv",
            vec![device_match("oifname"), json!({"drop":null})],
        ),
        (
            "drop_from_sios_tv",
            vec![device_match("iifname"), json!({"drop":null})],
        ),
    ] {
        let chain = rules(table, name)?;
        if !chain.first().is_some_and(|expr| {
            expr.iter()
                .filter(|v| v.get("counter").is_none())
                .eq(&expected)
        }) {
            return Err(unknown());
        }
    }
    Ok(())
}
fn check(s: &Snapshot) -> Result<()> {
    let t = topology(s)?;
    if !crate::air6::firmware() && fs::read_to_string("/tmp/sysinfo/board_name")
        .unwrap_or_default()
        .trim()
        != "nradio,wt9106"
        || !Path::new("/sbin/fw4").is_file()
    {
        return Err(custom());
    }
    if fs::read_to_string("/sys/class/net/br-lan/bridge/vlan_filtering")
        .map_err(|_| unknown())?
        .trim()
        != "0"
    {
        return Err(custom());
    }
    let main = members(LAN)?;
    for &port in ports() {
        if main.iter().any(|v| v == port) != t.active.as_ref().is_none_or(|a| a.port != port) {
            return Err(unknown());
        }
    }
    let tags = fs::read_to_string("/proc/net/vlan/config").map_err(|_| unknown())?;
    let mut actual = crate::wan_vlan::running_tags(&tags)?;
    let mut expected = Vec::new();
    if let Some(id) = t.internet_tag {
        expected.push(("sios-wan".into(), id))
    }
    if let Some(a) = &t.active {
        expected.push((LINK.into(), a.id))
    }
    actual.sort();
    expected.sort();
    if actual != expected {
        return Err(unknown());
    }
    if let Some(a) = t.active {
        let mut tv = members(TV)?;
        tv.sort();
        if tv != [a.port, LINK] {
            return Err(unknown());
        }
        for iface in [TV, LINK] {
            if fs::read_to_string(format!("/proc/sys/net/ipv6/conf/{iface}/disable_ipv6"))
                .map_err(|_| unknown())?
                .trim()
                != "1"
            {
                return Err(unknown());
            }
        }
        if !run("ip", &["-o", "addr", "show", "dev", TV])?
            .trim()
            .is_empty()
            || run("fw4", &["device", TV])?.trim() != SERVICE
        {
            return Err(unknown());
        }
        let raw = run("nft", &["-j", "list", "table", "inet", "fw4"])?;
        let table: Value = serde_json::from_str(&raw).map_err(|_| unknown())?;
        isolated(table["nftables"].as_array().ok_or_else(unknown)?)?;
    } else if Path::new("/sys/class/net/br-sios-tv")
        .try_exists()
        .map_err(|_| unknown())?
        || Path::new("/sys/class/net/sios-tv-tag")
            .try_exists()
            .map_err(|_| unknown())?
    {
        return Err(unknown());
    }
    Ok(())
}
pub fn verify(s: &Snapshot) -> Result<()> {
    check(s)
}
pub fn confirm(s: &Snapshot) -> Result<()> {
    verify(s)?;
    if let Some(active) = topology(s)?.active {
        for port in ["wan", active.port] {
            if fs::read_to_string(format!("/sys/class/net/{port}/carrier"))
                .unwrap_or_default()
                .trim()
                != "1"
            {
                return Err(Error::new(
                    "service_failed",
                    "请接通有线 WAN 和机顶盒，核对实际播放。",
                ));
            }
        }
    }
    Ok(())
}
pub fn read(s: &Snapshot) -> Value {
    let t = topology(s);
    let reason = check(s).err().map(|e| e.message().to_owned());
    let enabled = t.as_ref().ok().map(|t| t.active.is_some());
    let active = t.ok().and_then(|t| t.active);
    json!({"supported":reason.is_none(),"reason":reason,"enabled":enabled,"ports":tv_ports(),"port":active.as_ref().map(|a|a.port),"vid":active.map(|a|a.id)})
}

pub(crate) fn backup(s: &Snapshot) -> Option<crate::settings_backup::Iptv> {
    let active = topology(s).ok()?.active;
    Some(crate::settings_backup::Iptv {
        enabled: active.is_some(),
        port: active.as_ref().map(|value| value.port.to_owned()),
        vid: active.as_ref().map(|value| value.id),
    })
}

pub(crate) fn restore(s: &Snapshot, values: crate::settings_backup::Iptv) -> Result<Plan> {
    let target = match (values.enabled, values.port.as_deref(), values.vid) {
        (false, None, None) => None,
        (true, Some(port @ ("lan2" | "lan3")), Some(id @ 1..=4094)) => Some(Service { port, id }),
        _ => {
            return Err(Error::new(
                "invalid_backup",
                "备份中的 IPTV 开关、端口或 VLAN 不一致。",
            ));
        }
    };
    if target.is_none() && !tracked(s) {
        return Ok(Plan::default());
    }
    if topology(s)?.active == target {
        return Ok(Plan::default());
    }
    match target {
        Some(target) => change(
            &json!({"enabled":true,"port":target.port,"vid":target.id.to_string()}),
            s,
        ),
        None => change(&json!({"enabled":false}), s),
    }
}

fn tracked(s: &Snapshot) -> bool {
    [
        ("network", &[TAG, BRIDGE, SERVICE][..]),
        ("firewall", &[SERVICE, INGRESS, EGRESS][..]),
    ]
    .into_iter()
    .any(|(package, sections)| {
        s.get(package)
            .is_some_and(|rows| sections.iter().any(|section| rows.get(*section).is_some()))
    })
}

pub(crate) fn changed(before: &Snapshot, after: &Snapshot) -> bool {
    (tracked(before) || tracked(after)) && backup(before) != backup(after)
}
pub fn plan(args: &Value, s: &Snapshot) -> Result<Plan> {
    check(s)?;
    change(args, s)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Snapshot {
        serde_json::from_value(json!({"network":{"lan":{".type":"interface","device":"br-lan"},"wan":{".type":"interface","device":"wan","proto":"dhcp"},"mainbridge":{".type":"device","type":"bridge","name":"br-lan","ports":ports(),"stp":"1"}},"swrt_uplink":{"main":{"port_mode":"wan"}},"firewall":{"main":{".type":"zone","network":["lan"],"name":"lan"}},"wireless":{},"dhcp":{}})).unwrap()
    }
    fn enable() -> Value {
        json!({"enabled":true,"port":"lan3","vid":"85"})
    }
    #[test]
    fn enabling_moving_and_removing_returns_to_original() {
        let original = fixture();
        let first = change(&enable(), &original)
            .unwrap()
            .expected(&original)
            .unwrap();
        assert_eq!(topology(&first).unwrap().active.unwrap().port, "lan3");
        assert_eq!(
            first["network"]["mainbridge"]["ports"],
            json!(["lan1", "lan2"])
        );
        assert!(crate::wan_vlan::uses_tag(&first["network"]));
        let second = change(&json!({"enabled":true,"vid":"86","port":"lan2"}), &first)
            .unwrap()
            .expected(&first)
            .unwrap();
        assert_eq!(second["network"][TAG]["vid"], "86");
        assert_eq!(
            second["network"]["mainbridge"]["ports"],
            json!(["lan1", "lan3"])
        );
        assert_eq!(
            change(&json!({"enabled":false}), &second)
                .unwrap()
                .expected(&second)
                .unwrap(),
            original
        );
    }

    #[test]
    fn settings_backup_round_trips_enabled_and_disabled_iptv() {
        let original = fixture();
        let disabled = backup(&original).unwrap();
        assert!(!disabled.enabled && disabled.port.is_none() && disabled.vid.is_none());
        let enabled = change(&enable(), &original)
            .unwrap()
            .expected(&original)
            .unwrap();
        let saved = backup(&enabled).unwrap();
        assert_eq!(saved.port.as_deref(), Some("lan3"));
        assert_eq!(saved.vid, Some(85));
        assert!(
            restore(&enabled, backup(&enabled).unwrap())
                .unwrap()
                .changes
                .is_empty()
        );
        assert!(changed(&original, &enabled));
        assert!(
            restore(
                &enabled,
                crate::settings_backup::Iptv {
                    enabled: false,
                    port: Some("lan3".into()),
                    vid: Some(85)
                }
            )
            .is_err()
        );
        let restored = restore(&original, saved)
            .unwrap()
            .expected(&original)
            .unwrap();
        assert_eq!(backup(&restored), backup(&enabled));
        let removed = restore(&enabled, disabled)
            .unwrap()
            .expected(&enabled)
            .unwrap();
        assert_eq!(removed, original);
    }
    #[test]
    fn preserves_nonstandard_order_and_the_internet_vlan() {
        let mut s = fixture();
        let n = s.get_mut("network").unwrap();
        n["mainbridge"]["ports"] = json!(["lan3", "lan1", "lan2"]);
        n["sios_wan_vlan"] = json!({".type":"device","type":"8021q","ifname":"wan","name":"sios-wan","vid":"100","sios_managed":"1"});
        n["wan"]["device"] = json!("sios-wan");
        assert!(change(&json!({"enabled":true,"port":"lan2","vid":"100"}), &s).is_err());
        let active = change(&enable(), &s).unwrap().expected(&s).unwrap();
        assert_eq!(
            change(&json!({"enabled":false}), &active)
                .unwrap()
                .expected(&active)
                .unwrap(),
            s
        );
        let mut partial = active;
        partial
            .get_mut("firewall")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(INGRESS);
        assert!(topology(&partial).is_err());
    }
    #[test]
    fn verifies_terminal_verdicts_and_egress_order() {
        let mut table = Vec::new();
        for (chain, expr) in [
            (
                "input",
                vec![device_match("iifname"), jump("input_sios_tv")],
            ),
            (
                "output",
                vec![device_match("oifname"), jump("output_sios_tv")],
            ),
            ("forward", vec![jump("drop_to_sios_tv")]),
            (
                "forward",
                vec![device_match("iifname"), jump("forward_sios_tv")],
            ),
            ("input_sios_tv", vec![jump("drop_from_sios_tv")]),
            ("output_sios_tv", vec![jump("drop_to_sios_tv")]),
            (
                "forward_sios_tv",
                vec![json!({"counter":{"packets":12}}), json!({"drop":null})],
            ),
            (
                "drop_from_sios_tv",
                vec![device_match("iifname"), json!({"drop":null})],
            ),
            (
                "drop_to_sios_tv",
                vec![device_match("oifname"), json!({"drop":null})],
            ),
        ] {
            table.push(json!({"chain":{"name":chain}}));
            table.push(json!({"rule":{"chain":chain,"expr":expr}}));
        }
        assert!(isolated(&table).is_ok());
        let mut missing = table.clone();
        missing.pop();
        assert!(isolated(&missing).is_err());
        for chain in ["input", "forward", "output_sios_tv", "drop_to_sios_tv"] {
            let mut reordered = table.clone();
            reordered.insert(0, json!({"rule":{"chain":chain,"expr":[{"accept":null}]}}));
            assert!(isolated(&reordered).is_err());
        }
    }
    #[test]
    fn rejects_conflicts_and_foreign_refs() {
        let original = fixture();
        for bad in [
            json!({"port":"lan1","vid":"85"}),
            json!({"port":"lan2","vid":"0"}),
            json!({"port":"lan3","vid":"4095"}),
        ] {
            let mut bad = bad;
            bad["enabled"] = json!(true);
            assert!(change(&bad, &original).is_err());
        }
        for (pkg, key, row) in [
            ("wireless", "extra", json!({"network":"sios_tv"})),
            ("dhcp", "extra", json!({"interface":"sios_tv"})),
            ("network", "foreign", json!({"device":"lan3.85"})),
            ("firewall", "vpn", json!({"dest":"sios_tv"})),
        ] {
            let mut s = original.clone();
            s.get_mut(pkg).unwrap()[key] = row;
            assert!(change(&enable(), &s).is_err());
        }
        let mut s = change(&enable(), &original)
            .unwrap()
            .expected(&original)
            .unwrap();
        s.get_mut("firewall").unwrap()[SERVICE]["input"] = json!("ACCEPT");
        assert!(change(&json!({"enabled":false}), &s).is_err());
    }
}
