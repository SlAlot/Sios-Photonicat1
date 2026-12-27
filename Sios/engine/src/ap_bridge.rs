//! Reversible wired bridge and address-service changes. This module performs no I/O.
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    pub package: String,
    pub section: String,
    pub key: String,
    pub old: Option<Value>,
    pub new: Option<Value>,
}

pub fn bridge_mac(value: &str) -> Option<String> {
    let bytes: Vec<u8> = value
        .split(':')
        .map(|pair| {
            (pair.len() == 2 && pair.bytes().all(|c| c.is_ascii_hexdigit()))
                .then(|| u8::from_str_radix(pair, 16).ok())
                .flatten()
        })
        .collect::<Option<_>>()?;
    (bytes.len() == 6 && bytes[0] & 1 == 0 && bytes.iter().any(|b| *b != 0))
        .then(|| value.to_ascii_lowercase())
}

pub fn edits(before: &Value) -> Result<Vec<Edit>, &'static str> {
    let n = &before["network"];
    let get = |name: &str| n[name].as_object().ok_or("missing network section");
    let bridge = n
        .as_object()
        .ok_or("missing network")?
        .iter()
        .filter(|(_, v)| v["name"] == "br-lan")
        .collect::<Vec<_>>();
    let [(id, br)] = bridge.as_slice() else {
        return Err("ambiguous bridge");
    };
    if br[".type"] != "device"
        || br["type"] != "bridge"
        || br["vlan_filtering"].as_str().is_some_and(|v| v != "0")
    {
        return Err("custom bridge");
    }
    let air6 = before["air6"] == true;
    let ports = match &br["ports"] {
        Value::Array(ports) => ports.clone(),
        Value::String(ports) if air6 => ports.split_whitespace().map(|p| json!(p)).collect(),
        _ => return Err("missing bridge members"),
    };
    let expected_ports = if air6 { & ["lan"][..] } else { & ["lan1", "lan2", "lan3"][..] };
    if !expected_ports.iter().all(|p| ports.contains(&json!(p)))
        || ports.iter().any(|p| !p.as_str().is_some_and(|p| expected_ports.contains(&p) || air6 && p == "wan"))
        || (!air6 && ports.len() != expected_ports.len())
    {
        return Err("custom bridge members");
    }
    if n.as_object().unwrap().values().any(|v| {
        v[".type"] == "bridge-vlan"
            || v[".type"] == "device"
                && v["name"] != "br-lan"
                && v["ports"]
                    .as_array()
                    .is_some_and(|p| p.contains(&json!("wan")))
    }) {
        return Err("reserved switch port");
    }
    let lan = get("lan")?;
    if n["lan"][".type"] != "interface"
        || n["lan"]["device"] != "br-lan"
        || n["lan"]["proto"] != "static"
        || !lan.contains_key("ipaddr")
        || lan.keys().any(|k| {
            !matches!(
                k.as_str(),
                ".type" | "device" | "proto" | "ipaddr" | "netmask" | "ip6assign" | "delegate"
            )
        })
    {
        return Err("custom management interface");
    }
    let pools = before["dhcp"]
        .as_object()
        .ok_or("missing DHCP")?
        .iter()
        .filter(|(_, v)| v[".type"] == "dhcp" && v["interface"] == "lan")
        .collect::<Vec<_>>();
    let [(pool, _)] = pools.as_slice() else {
        return Err("ambiguous address service");
    };
    for id in ["wan", "wan6"] {
        if air6 && n[id].is_null() { continue; }
        let supported = if id == "wan" {
            matches!(n[id]["proto"].as_str(), Some("dhcp" | "pppoe" | "static"))
        } else {
            n[id]["proto"] == "dhcpv6"
        };
        if n[id][".type"] != "interface" || !supported || (n[id]["device"] != "wan" && !(air6 && id == "wan6" && n[id]["device"] == "@wan")) {
            return Err("custom WAN");
        }
    }
    let mac = before["bridge_mac"]
        .as_str()
        .and_then(bridge_mac)
        .ok_or("missing bridge address")?;
    if let Some(configured) = br.get("macaddr")
        && configured.as_str().and_then(bridge_mac).as_deref() != Some(&mac)
    {
        return Err("bridge address differs");
    }
    let mut out = Vec::new();
    let mut set = |p: &str, s: &str, k: &str, new: Option<Value>| {
        let old = before[p][s].get(k).cloned();
        if old != new {
            out.push(Edit {
                package: p.into(),
                section: s.into(),
                key: k.into(),
                old,
                new,
            });
        }
    };
    let mut members = ports.clone();
    if !members.contains(&json!("wan")) { members.push(json!("wan")); }
    set("network", id, "ports", Some(json!(members)));
    if br.get("macaddr").is_none() {
        set("network", id, "macaddr", Some(json!(mac)));
    }
    for id in ["wan", "wan6"] {
        if air6 && n[id].is_null() { continue; }
        set("network", id, "auto", Some(json!("0")));
    }
    if air6 && n["sios_air6_port"][".type"] == "sios_port" && n["sios_air6_port"]["mode"] == "auto" {
        set("network", "sios_air6_port", "mode", Some(json!("paused")));
    }
    set("network", "lan", "proto", Some(json!("dhcp")));
    set("network", "lan", "delegate", Some(json!("0")));
    for k in ["ipaddr", "netmask", "ip6assign"] {
        set("network", "lan", k, None);
    }
    for (k, v) in [
        ("ignore", "1"),
        ("dhcpv4", "disabled"),
        ("dhcpv6", "disabled"),
        ("ra", "disabled"),
        ("ndp", "disabled"),
    ] {
        set("dhcp", pool, k, Some(json!(v)));
    }
    if let Some(board) = before.get("swrt_uplink") {
        if board["main"][".type"] != "settings"
            || !matches!(
                board["main"]["port_mode"].as_str(),
                Some("lan" | "wan" | "auto")
            )
        {
            return Err("custom port controller");
        }
        set("swrt_uplink", "main", "port_mode", Some(json!("lan")));
    }
    Ok(out)
}
