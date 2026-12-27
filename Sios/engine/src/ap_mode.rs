//! The access point bridges its wireless and Ethernet clients to the upstream LAN.
//! The modem stays available locally. Early IPv4 and IPv6 rules prohibit routed transit.
use crate::{
    ap_bridge::{self, Edit},
    config::{Plan, Snapshot},
    platform::{Error, Result, call, run},
};
use serde_json::{Value, json};
use std::{fs, net::Ipv4Addr, path::Path};

const SAVED: &str = "sios_ap_restore";
const GUARDS: [(&str, &str); 2] = [("sios_ap_guard4", "rule"), ("sios_ap_guard6", "rule6")];

// Stable on-disk corruption check. The inverse projection is validated separately.
fn record_checksum(mac: &str, record: &str) -> String {
    let hash = mac
        .bytes()
        .chain([0])
        .chain(record.bytes())
        .fold(0xcbf29ce484222325u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
    format!("{hash:016x}")
}

fn unsupported(reason: &str) -> Error {
    Error::new("unsupported", reason)
}
fn conflict() -> Error {
    Error::new("conflict", "接入点配置已被其他管理端调整，请核对配置备份。")
}
pub fn authorized(session: &str) -> Result<bool> {
    for method in ["network_mode", "config_submit", "config_status"] {
        if !crate::maintenance::permit(session, "ubus", "sios", method)? {
            return Ok(false);
        }
    }
    Ok(true)
}
pub fn authorize(session: &str) -> Result<()> {
    if authorized(session)? {
        Ok(())
    } else {
        Err(Error::new(
            "permission",
            "此账号需要整机工作模式的读取和配置应用权限。",
        ))
    }
}
fn guard_values() -> Value {
    json!({"in":"loopback", "invert":"1", "priority":"1", "action":"prohibit"})
}

fn add_edit(
    edits: &mut Vec<Edit>,
    snapshot: &Snapshot,
    package: &str,
    section: &str,
    key: &str,
    value: &str,
) {
    let old = snapshot[package][section].get(key).cloned();
    let new = Some(json!(value));
    if old != new {
        edits.push(Edit {
            package: package.into(),
            section: section.into(),
            key: key.into(),
            old,
            new,
        });
    }
}

fn profile(snapshot: &Snapshot, mac: &str) -> Result<Vec<Edit>> {
    for name in ["network", "wireless", "firewall", "dhcp"] {
        if !snapshot.get(name).is_some_and(Value::is_object) {
            return Err(unsupported("尚未读全网络、无线、地址服务和防火墙配置。"));
        }
    }
    let network = &snapshot["network"];
    if network["loopback"]["device"] != "lo"
        || network.get(SAVED).is_some()
        || GUARDS.iter().any(|(id, _)| network.get(*id).is_some())
    {
        return Err(unsupported("本机回环接口或接入点保留配置与预期不符。"));
    }
    let mut source = json!(snapshot);
    let air6 = crate::air6::firmware();
    source["air6"] = json!(air6);
    source["bridge_mac"] = json!(mac);
    let mut edits = ap_bridge::edits(&source).map_err(|_| unsupported("需要由 br-lan 管理三个 LAN 口，并使用独立的普通有线 WAN。请核对端口 VLAN、IPTV 和管理地址配置。"))?;
    if network
        .as_object()
        .unwrap()
        .iter()
        .any(|(name, row)| match row[".type"].as_str() {
            Some("interface") => {
                !matches!(
                    name.as_str(),
                    "loopback" | "lan" | "wan" | "wan6" | "cpephy" | "cpephy6"
                ) && row["modem_config"].as_str().is_none()
                    && !(air6 && matches!(name.as_str(), "modem5g" | "modem5g_6")
                        && matches!(row["proto"].as_str(), Some("ql_datacall" | "dhcpv6")))
            }
            Some("globals" | "device") => false,
            _ => true,
        })
    {
        return Err(unsupported(
            "网络中已有自定义接口、路由或策略，需先核对其用途。",
        ));
    }
    if snapshot["dhcp"].as_object().unwrap().values().any(|r| {
        r[".type"] == "dhcp"
            && r["interface"] != "lan"
            && (r["ignore"] != "1"
                || ["ra", "dhcpv6", "ndp"]
                    .iter()
                    .any(|k| r.get(*k).is_some_and(|v| v != "disabled")))
    }) {
        return Err(unsupported(
            "另一个网络仍使用本机地址服务，请先核对访客或独立子网。",
        ));
    }
    for row in snapshot["wireless"]
        .as_object()
        .unwrap()
        .values()
        .filter(|r| r[".type"] == "wifi-iface")
    {
        if row["mode"] != "ap" || !(row["network"] == "lan" || row["network"] == json!(["lan"])) {
            return Err(unsupported(
                "访客、无线中继或其他独立无线网络需要单独规划。",
            ));
        }
    }
    let firewall = snapshot["firewall"].as_object().unwrap();
    let mut defaults = firewall.iter().filter(|(_, r)| r[".type"] == "defaults");
    let (id, row) = defaults
        .next()
        .filter(|_| defaults.next().is_none())
        .ok_or_else(|| unsupported("无法唯一识别 firewall4 默认设置。"))?;
    for key in ["flow_offloading", "flow_offloading_hw"] {
        if row.get(key).is_some() {
            add_edit(&mut edits, snapshot, "firewall", id, key, "0");
        }
    }
    if firewall.values().any(|r| {
        matches!(r[".type"].as_str(), Some("redirect" | "nat"))
            || r[".type"] == "zone" && !matches!(r["name"].as_str(), Some("wan" | "lan"))
    }) {
        return Err(unsupported(
            "现有端口映射、独立防火墙区域或 NAT 需要单独规划。",
        ));
    }
    if let Some(mwan) = snapshot.get("mwan3") {
        let rule = &mwan["default_v4"];
        if rule[".type"] != "rule"
            || rule["family"] != "ipv4"
            || rule["dest_ip"] != "0.0.0.0/0"
            || rule["use_policy"] != "swrt_failover"
            || rule.as_object().is_none_or(|row| {
                row.keys().any(|key| {
                    !matches!(key.as_str(), ".type" | "family" | "dest_ip" | "use_policy")
                })
            })
            || mwan
                .as_object()
                .is_none_or(|rows| rows.values().filter(|r| r[".type"] == "rule").count() != 1)
        {
            return Err(unsupported(
                "当前多 WAN 规则含自定义选路策略，请先核对其用途。",
            ));
        }
        add_edit(
            &mut edits,
            snapshot,
            "mwan3",
            "default_v4",
            "use_policy",
            "default",
        );
    }
    Ok(edits)
}

pub fn managed(s: &Snapshot) -> bool {
    s.get("network")
        .and_then(|n| n.get(SAVED))
        .is_some_and(|r| r[".type"] == "sios_ap" && r["version"] == "1")
}

fn write_edits(plan: &mut Plan, edits: &[Edit], reverse: bool) {
    for edit in edits {
        let value = if reverse { &edit.old } else { &edit.new };
        if let Some(value) = value {
            plan.set(&edit.package, &edit.section, json!({(&edit.key):value}));
        } else {
            plan.delete(&edit.package, &edit.section, Some(&edit.key));
        }
    }
}

fn configured_address(s: &Snapshot) -> Option<Ipv4Addr> {
    let value = &s["network"]["lan"]["ipaddr"];
    let raw = match value {
        Value::String(address) => address.as_str(),
        Value::Array(addresses) if addresses.len() == 1 => addresses[0].as_str()?,
        _ => return None,
    };
    let address = match raw.split_once('/') {
        Some((address, prefix)) if prefix.parse::<u8>().ok()? <= 32 => address,
        Some(_) => return None,
        None => raw,
    };
    address.parse().ok().filter(management_ip)
}

fn restore(s: &Snapshot) -> Result<Plan> {
    let marker = &s["network"][SAVED];
    if marker.as_object().is_none_or(|row| row.len() != 5) {
        return Err(conflict());
    }
    let record = marker["edits"]
        .as_str()
        .filter(|v| v.len() <= 8192)
        .ok_or_else(conflict)?;
    let edits: Vec<Edit> = serde_json::from_str(record).map_err(|_| conflict())?;
    let mac = marker["bridge_mac"]
        .as_str()
        .and_then(ap_bridge::bridge_mac)
        .ok_or_else(conflict)?;
    if marker["checksum"].as_str() != Some(&record_checksum(&mac, record)) {
        return Err(conflict());
    }
    let mut plan = Plan::default();
    for (id, kind) in GUARDS {
        let mut expected = guard_values();
        expected[".type"] = json!(kind);
        if s["network"][id] != expected {
            return Err(conflict());
        }
        plan.delete("network", id, None);
    }
    for e in &edits {
        let row = s
            .get(&e.package)
            .and_then(|v| v.get(&e.section))
            .ok_or_else(conflict)?;
        if row.get(&e.key) != e.new.as_ref() {
            return Err(conflict());
        }
    }
    plan.delete("network", SAVED, None);
    write_edits(&mut plan, &edits, true);
    let original = plan.expected(s)?;
    // Only accept the inverse of a plan this version would create from the recovered profile.
    if profile(&original, &mac).map_err(|_| conflict())? != edits {
        return Err(conflict());
    }
    let address = configured_address(&original).ok_or_else(conflict)?;
    plan.management_address = Some(format!("http://{address}/sios/"));
    plan.summary = vec![
        format!("恢复路由器管理地址 {address}。"),
        "恢复原网口角色、地址服务、流量转发和多 WAN 设置。".into(),
    ];
    Ok(plan)
}

pub fn make_plan(s: &Snapshot, target: &str, mac: &str) -> Result<Plan> {
    if target == "router" && managed(s) {
        return restore(s);
    }
    if target != "ap" || managed(s) {
        return Err(Error::new("invalid_input", "请选择与当前模式不同的目标。"));
    }
    let edits = profile(s, mac)?;
    configured_address(s).ok_or_else(|| unsupported("无法读取原管理地址。"))?;
    let mut plan = Plan::default();
    write_edits(&mut plan, &edits, false);
    for (id, kind) in GUARDS {
        plan.add("network", id, kind, guard_values());
    }
    let record = serde_json::to_string(&edits).map_err(|_| conflict())?;
    if record.len() > 8192 {
        return Err(unsupported("当前配置超过可恢复的记录大小。"));
    }
    plan.add("network", SAVED, "sios_ap", json!({"version":"1", "bridge_mac":mac,"checksum":record_checksum(mac,&record),"edits":record}));
    plan.summary = vec![
        if crate::air6::firmware() { "主 Wi-Fi 和两个网口加入上游局域网。上游设备可访问管理页面。".into() } else { "主 Wi-Fi 和四个网口加入上游局域网。上游设备可访问管理页面。".into() },
        "上游负责分配地址和客户端上网，本机停止主网地址服务。蜂窝模组留给本机使用。".into(),
        format!("在上游 DHCP 租约中找到 {mac}，在其新地址打开 /sios/ 并重新登录。"),
    ];
    Ok(plan)
}

pub fn mac() -> Option<String> {
    ap_bridge::bridge_mac(
        fs::read_to_string("/sys/class/net/br-lan/address")
            .ok()?
            .trim(),
    )
}
pub fn carrier(name: &str) -> Option<bool> {
    match fs::read_to_string(format!("/sys/class/net/{name}/carrier"))
        .ok()?
        .trim()
    {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

fn rules(family: &str) -> Result<Vec<Value>> {
    serde_json::from_str(&run("ip", &["-j", family, "rule", "list"])?)
        .map_err(|_| Error::unavailable("策略路由表"))
}
fn guard_ok(rule: &Value) -> bool {
    rule["priority"] == 1
        && matches!(rule.get("not"), Some(Value::Null | Value::Bool(true)))
        && rule["iif"] == "lo"
        && rule["action"] == "prohibit"
        && rule["src"] == "all"
        && rule.as_object().is_some_and(|r| {
            r.keys()
                .all(|k| matches!(k.as_str(), "priority" | "not" | "src" | "iif" | "action"))
        })
}
fn validate_rules(list: &[Value], ap: bool) -> Result<()> {
    let early: Vec<_> = list
        .iter()
        .filter(|r| r["priority"].as_u64().is_none_or(|v| v <= 1))
        .collect();
    if !early
        .iter()
        .any(|r| **r == json!({"priority":0,"src":"all","table":"local"}))
        || early.len() != 1 + usize::from(ap)
        || ap && !early.iter().any(|r| guard_ok(r))
    {
        return Err(unsupported("IPv4 或 IPv6 策略路由的优先级与所选模式不符。"));
    }
    Ok(())
}
fn check_rules(ap: bool) -> Result<()> {
    for flag in ["-4", "-6"] {
        validate_rules(&rules(flag)?, ap)?;
    }
    Ok(())
}
fn offload_disabled() -> Result<()> {
    let text = run("nft", &["-j", "list", "table", "inet", "fw4"])?;
    let rules: Value =
        serde_json::from_str(&text).map_err(|_| Error::unavailable("防火墙运行规则"))?;
    if rules["nftables"]
        .as_array()
        .is_none_or(|entries| entries.iter().any(|r| r.get("flowtable").is_some()))
    {
        return Err(unsupported("防火墙仍有活动流量加速表。"));
    }
    Ok(())
}

fn management_ip(ip: &Ipv4Addr) -> bool {
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !ip.is_link_local()
}
pub fn live_address(live: &Value) -> Option<Ipv4Addr> {
    if live["up"] != true || live["l3_device"] != "br-lan" {
        return None;
    }
    live["ipv4-address"]
        .as_array()?
        .iter()
        .filter_map(|r| r["address"].as_str()?.parse::<Ipv4Addr>().ok())
        .find(management_ip)
}
pub fn before_apply(before: &Snapshot, after: &Snapshot) -> Result<()> {
    check_rules(managed(before))?;
    if managed(after) {
        if carrier("wan") != Some(true) {
            return Err(unsupported("请先用网线连接上游 LAN 和本机 WAN/LAN 口。"));
        }
        if mac().as_deref() != after["network"][SAVED]["bridge_mac"].as_str() {
            return Err(conflict());
        }
        if Path::new("/var/etc/openclash.include").is_file() {
            return Err(unsupported(
                "OpenClash 正在接管路由流量，请先核对并停止代理。",
            ));
        }
        for flag in ["bridge-nf-call-iptables", "bridge-nf-call-ip6tables"] {
            if fs::read_to_string(format!("/proc/sys/net/bridge/{flag}"))
                .is_ok_and(|s| s.trim() != "0")
            {
                return Err(unsupported("网桥启用了 IP 层过滤，须先核对桥接流量规则。"));
            }
        }
    }
    Ok(())
}

fn requires_router(kind: &str) -> bool {
    // Previews from older builds have no kind and must also be checked.
    !matches!(
        kind,
        "access_point" | "wifi" | "wifi_power" | "wifi_radio" | "timezone" | "modem_profile"
    )
}
pub fn ensure_router_only(kind: &str) -> Result<()> {
    if !requires_router(kind) {
        return Ok(());
    }
    let network = call("uci", "get", json!({"config":"network"}))?;
    let rows = network["values"]
        .as_object()
        .ok_or_else(|| Error::unavailable("整机工作模式"))?;
    if rows.contains_key(SAVED) {
        return Err(unsupported(
            "请先在「网络 → 整机工作模式」恢复路由器模式，再调整这项路由设置。",
        ));
    }
    Ok(())
}
pub fn verify(s: &Snapshot) -> Result<()> {
    let ap = managed(s);
    check_rules(ap)?;
    let live = call("network.interface.lan", "status", json!({}))?;
    let address = live_address(&live)
        .ok_or_else(|| Error::new("service_failed", "正在等待管理接口取得 IPv4 地址。"))?;
    if ap {
        if live["proto"] != "dhcp"
            || carrier("wan") != Some(true)
            || !Path::new("/sys/class/net/br-lan/brif/wan").exists()
            || mac().as_deref() != s["network"][SAVED]["bridge_mac"].as_str()
        {
            return Err(unsupported("尚未核实第四口桥接、管理地址及网桥 MAC。"));
        }
        if !live["route"].as_array().is_some_and(|rows| {
            rows.iter().any(|r| {
                r["target"] == "0.0.0.0"
                    && r["mask"] == 0
                    && r["nexthop"]
                        .as_str()
                        .and_then(|v| v.parse::<Ipv4Addr>().ok())
                        .is_some_and(|ip| !ip.is_unspecified())
            })
        }) {
            return Err(unsupported("上游尚未提供 IPv4 默认网关。"));
        }
        offload_disabled()?;
    } else {
        if Some(address) != configured_address(s) || live["proto"] != "static" {
            return Err(unsupported("原管理地址尚未恢复。"));
        }
        let port = s
            .get("swrt_uplink")
            .map(|cfg| &cfg["main"]["port_mode"])
            .unwrap_or(&Value::Null);
        if crate::air6::firmware() { return crate::wired::verify_port(s); }
        let bridged = Path::new("/sys/class/net/br-lan/brif/wan").exists();
        if port == "lan" && !bridged || port == "wan" && bridged {
            return Err(unsupported("第四口尚未恢复原有角色。"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
