// Compiled with the Sios transaction engine. Only direct, distinct Ethernet
// devices on a single untagged LAN bridge can participate.
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, call},
};
use serde_json::{Value, json};
use std::path::Path;

fn unavailable() -> Error {
    Error::new(
        "unsupported",
        "无法确认两个独立网口和 LAN 网桥，请检查 VLAN 和接口占用。",
    )
}
fn name(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() < 16
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
        })
        .ok_or_else(unavailable)
}
pub fn layout(n: &Value) -> Result<(&str, &str, &str, &str)> {
    let wan = name(&n["wan"]["device"])?;
    let bridge = name(&n["lan"]["device"])?;
    let mut rows = n
        .as_object()
        .ok_or_else(unavailable)?
        .iter()
        .filter(|(_, v)| v[".type"] == "device" && v["type"] == "bridge" && v["name"] == bridge);
    let (id, row) = rows.next().ok_or_else(unavailable)?;
    let ports = row["ports"]
        .as_array()
        .filter(|p| p.len()==1 || (p.len()==2 && p[1]==wan && n["wan"]["auto"]=="0" && n["wan6"]["auto"]=="0"))
        .ok_or_else(unavailable)?;
    let lan = name(&ports[0])?;
    if rows.next().is_some()
        || wan == lan
        || row["vlan_filtering"] == "1"
        || n["lan"]["proto"] != "static"
        || !matches!(
            n["wan"]["proto"].as_str(),
            Some("dhcp" | "pppoe" | "static")
        )
        || n["wan6"]["proto"] != "dhcpv6"
        || !(n["wan6"]["device"] == wan || n["wan6"]["device"] == "@wan")
    {
        return Err(unavailable());
    }
    for (key, v) in n.as_object().unwrap() {
        if key == id || matches!(key.as_str(), "wan" | "wan6") {
            continue;
        }
        if v[".type"] == "bridge-vlan" && v["device"] == bridge
            || [wan, lan].iter().any(|p| {
                v["device"] == *p
                    || v["ifname"] == *p
                    || v["ports"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|x| x == *p))
            })
        {
            return Err(unavailable());
        }
    }
    Ok((id, bridge, wan, lan))
}
fn physical(p: &str) -> bool {
    let base = Path::new("/sys/class/net").join(p);
    base.join("device").is_dir()
        && !base.join("wireless").exists()
        && std::fs::read_to_string(base.join("type")).is_ok_and(|v| v.trim() == "1")
        && base
            .join("device")
            .canonicalize()
            .is_ok_and(|d| !d.ancestors().any(|p| p.join("idVendor").exists()))
}
pub fn supported(n: &Value) -> bool {
    layout(n).is_ok_and(|(_, _, a, b)| physical(a) && physical(b))
}
pub(crate) fn changes(s: &Snapshot, mode: &str) -> Result<Plan> {
    let n = &s["network"];
    if crate::wan_vlan::uses_tag(n) { return Err(unavailable()); }
    let (id, _, wan, lan) = layout(n)?;
    let mut p = Plan::default();
    if !matches!(mode,"wan"|"lan"|"auto") || mode=="auto" && n["wan"]["proto"]!="dhcp" {
        return Err(Error::new("invalid_input","请选择有效模式，自适应需要 DHCP 上联。"));
    }
    p.set("network",id,json!({"ports":if mode=="lan"{vec![lan,wan]}else{vec![lan]}}));
    for key in ["wan","wan6"] {
        if mode=="lan" {p.set("network",key,json!({"auto":"0"}));}
        else if n[key].get("auto").is_some(){p.delete("network",key,Some("auto"));}
    }
    p.set("swrt_uplink","main",json!({"port_mode":mode}));
    p.summary.push("设置 WAN/LAN 网口工作方式，保留固定 LAN 口".into());
    Ok(p)
}
pub fn plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    if !supported(&s["network"]) || a.as_object().is_none_or(|m| m.len() != 1) {
        return Err(unavailable());
    }
    changes(s, crate::string(a, "mode")?)
}
pub fn verify(s: &Snapshot) -> Result<()> {
    let (_, br, wan, lan) = layout(&s["network"])?;
    let active = call("network.interface.wan", "status", json!({}))?;
    let master = Path::new("/sys/class/net").join(br).join("brif");
    let bridged=s["network"]["wan"]["auto"]=="0";
    if !master.join(lan).exists() || master.join(wan).exists()!=bridged ||
       (if bridged {active["up"]!=false} else {active["device"]!=wan && active["autostart"]!=true}) {
        return Err(unavailable());
    }
    Ok(())
}
pub fn uplink() -> Result<Value> {
    let data = call("uci", "get", json!({"config":"network"}))?;
    let projected = wan_projection(&data["values"])?;
    let n = &projected;
    let (_, _, wan, lan) = layout(n)?;
    if !supported(n) {
        return Err(unavailable());
    }
    let mode =
        crate::platform::uci("swrt_uplink", "main", Some("port_mode")).ok_or_else(unavailable)?;
    let carrier = |p: &str| {
        let flags = std::fs::read_to_string(format!("/sys/class/net/{p}/flags")).ok()?;
        if u32::from_str_radix(flags.trim().strip_prefix("0x")?, 16).ok()? & 1 == 0 {
            return None;
        }
        std::fs::read_to_string(format!("/sys/class/net/{p}/carrier"))
            .ok()
            .and_then(|v| match v.trim() {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            })
    };
    let joined=n["wan"]["auto"]=="0";
    let role=if joined{"lan"}else{"wan"};
    let detection=if carrier(wan)==Some(false){"unplugged"}else if joined{"lan"}else if call("network.interface.wan","status",json!({})).ok().is_some_and(|v|v["up"]==true){"dhcp"}else{"detecting"};
    Ok(
        json!({"port_mode":mode,"detection":detection,"wan_device":wan,"lan_device":lan,"carrier":carrier(wan),"lan_carrier":carrier(lan),"role":role,"port_label":"WAN / LAN","adaptive_available":n["wan"]["proto"]=="dhcp" && !crate::wan_vlan::uses_tag(&data["values"])}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swrt_single_port() {
        let s:Snapshot=serde_json::from_value(json!({"network":{"wan":{"device":"enA","proto":"dhcp"},"wan6":{"device":"enA","proto":"dhcpv6"},"lan":{"device":"br0","proto":"static"},"b":{".type":"device","type":"bridge","name":"br0","ports":["enB"]}},"swrt_uplink":{"main":{"port_mode":"wan"}}})).unwrap();
        let new=changes(&s,"lan").unwrap().expected(&s).unwrap();
        assert_eq!(new["network"]["wan6"]["device"],"enA");
        assert_eq!(new["network"]["b"]["ports"],json!(["enB","enA"]));
        assert_eq!(changes(&new,"wan").unwrap().expected(&new).unwrap(),s);
        assert!(changes(&new,"swap").is_err());
        assert!(changes(&new, "bad").is_err());
        assert_eq!(
            changes(&new, "auto").unwrap().expected(&new).unwrap()["swrt_uplink"]["main"]["port_mode"],
            "auto"
        );
        let mut broken = new;
        broken.get_mut("network").unwrap()["b"]["ports"] = json!(["enA", "enB"]);
        assert!(changes(&broken, "wan").is_err());
    }
}

// QModem creates DHCP interfaces on this build. Its generation marker, owner
// and netifd lease must all match before reporting a live data connection.
pub fn redial(s: &Snapshot, old: &Snapshot) -> Result<()> {
    let (id, row) = changed_modem(s, old)?;
    if row["state"] != "enabled" || s["qmodem"]["main"]["enable_dial"] != "1" {
        return Err(unavailable());
    }
    crate::platform::run("/etc/init.d/qmodem_network", &["reconfigure", id])?;
    Ok(())
}
fn changed_modem<'a>(s: &'a Snapshot, old: &Snapshot) -> Result<(&'a str, &'a Value)> {
    let mut changed = s["qmodem"]
        .as_object()
        .ok_or_else(unavailable)?
        .iter()
        .filter(|(id, row)| {
            row[".type"] == "modem-device"
                && old["qmodem"][id.as_str()] != **row
                && crate::platform::valid_section(id)
        });
    let (id, row) = changed.next().ok_or_else(unavailable)?;
    if changed.next().is_some() {
        return Err(unavailable());
    }
    Ok((id, row))
}
pub fn verify_modem(s: &Snapshot, old: &Snapshot) -> Result<()> {
    let (id, row) = changed_modem(s, old)?;
    let iface = row["alias"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "-")
        .unwrap_or(id);
    if !crate::platform::valid_section(iface) {
        return Err(unavailable());
    }
    let active = call("network.interface", "dump", json!({}))?;
    let links = active["interface"].as_array().ok_or_else(unavailable)?;
    let dir = format!("/var/run/qmodem/{id}_dir");
    let generation = std::fs::read_to_string(format!("{dir}/generation")).unwrap_or_default();
    if row["enable_dial"] == "0" {
        return if generation.is_empty()
            && !links.iter().any(|l| {
                (l["interface"] == iface || l["interface"] == format!("{iface}v6"))
                    && l["up"] == true
            }) {
            Ok(())
        } else {
            Err(unavailable())
        };
    }
    let backend: Value = serde_json::from_slice(
        &std::fs::read(format!("{dir}/backend.json")).map_err(|_| unavailable())?,
    )
    .map_err(|_| unavailable())?;
    if generation.trim().is_empty() || backend["generation"] != generation.trim() {
        return Err(unavailable());
    }
    for (key, address) in [
        (iface.to_owned(), "ipv4-address"),
        (format!("{iface}v6"), "ipv6-address"),
    ] {
        if row["pdp_type"] == "ip" && address == "ipv6-address"
            || row["pdp_type"] == "ipv6" && address == "ipv4-address"
        {
            continue;
        }
        if crate::platform::uci("network", &key, Some("modem_config")).as_deref() != Some(id) {
            return Err(unavailable());
        }
        if !links.iter().any(|l| {
            l["interface"] == key
                && l["up"] == true
                && l[address].as_array().is_some_and(|a| {
                    a.iter().any(|x| {
                        x["address"]
                            .as_str()
                            .and_then(|s| s.parse::<std::net::IpAddr>().ok())
                            .is_some_and(|ip| {
                                !ip.is_loopback()
                                    && !ip.is_unspecified()
                                    && !ip.is_multicast()
                                    && ip.is_ipv4() == (address == "ipv4-address")
                            })
                    })
                })
        }) {
            return Err(unavailable());
        }
    }
    Ok(())
}

// Recover the parent only for a tag wholly owned by this adapter. The port
// switch still checks the unprojected layout and rejects an active VLAN.
pub fn wan_projection(n: &Value) -> Result<Value> {
    let mut projected = n.clone();
    if let Some(tag) = n.get("sios_wan_vlan") {
        crate::wan_vlan::configured(n)?.ok_or_else(unavailable)?;
        let base = name(&tag["ifname"])?;
        projected.as_object_mut().ok_or_else(unavailable)?.remove("sios_wan_vlan");
        projected["wan"]["device"] = json!(base);
        if projected["wan6"]["device"] == "sios-wan" {
            projected["wan6"]["device"] = json!(base);
        }
    }
    Ok(projected)
}
