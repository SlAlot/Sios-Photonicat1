//! LAN multicast forwarding on the WT9106 bridge. netifd owns the live bridge.
use crate::config::{Plan, Snapshot};
use crate::platform::{Error, Result};
use serde_json::{Value, json};
use std::fs;

const BRIDGE: &str = "br-lan";
const SNOOP: &str = "igmp_snooping";
const QUERIER: &str = "multicast_querier";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Flags {
    snoop: bool,
    querier: bool,
}

impl Flags {
    fn mode(self) -> Option<&'static str> {
        match (self.snoop, self.querier) {
            (false, false) => Some("off"),
            (true, false) => Some("listen"),
            (true, true) => Some("query"),
            (false, true) => None,
        }
    }
}
fn unsupported() -> Error {
    Error::new(
        "unsupported",
        "当前主网桥使用自定义端口、VLAN 或组播配置，请在原管理工具中维护。",
    )
}
fn flag(row: &Value, key: &str, default: bool) -> Result<bool> {
    match row.get(key) {
        None => Ok(default),
        Some(v) if v == "1" => Ok(true),
        Some(v) if v == "0" => Ok(false),
        _ => Err(unsupported()),
    }
}
fn configured(s: &Snapshot) -> Result<(&str, Flags)> {
    let network = s
        .get("network")
        .and_then(Value::as_object)
        .ok_or_else(unsupported)?;
    let lan = network.get("lan").ok_or_else(unsupported)?;
    if lan[".type"] != "interface" || lan["device"] != BRIDGE || lan.get("ifname").is_some() {
        return Err(unsupported());
    }
    let mut bridges = network
        .iter()
        .filter(|(_, r)| r[".type"] == "device" && r["name"] == BRIDGE);
    let (id, bridge) = bridges.next().ok_or_else(unsupported)?;
    if bridges.next().is_some()
        || bridge["type"] != "bridge"
        || flag(bridge, "vlan_filtering", false)?
        || network
            .values()
            .any(|r| r[".type"] == "bridge-vlan" && r["device"] == BRIDGE)
    {
        return Err(unsupported());
    }
    let air6 = crate::air6::firmware();
    let mut ports: Vec<_> = match &bridge["ports"] {
        Value::Array(rows) => rows.iter().map(Value::as_str).collect(),
        Value::String(ports) if air6 => ports.split_whitespace().map(Some).collect(),
        Value::Null if air6 && (crate::lan_vlan::managed(s) || network.contains_key("sios_tv_tag")) => vec![],
        _ => return Err(unsupported()),
    };
    ports.sort_unstable();
    let accepted = if air6 {
        ports == [Some("lan"), Some("wan")] || ports == [Some("lan")] || ports.is_empty()
    } else {
        ports == [Some("lan1"), Some("lan2"), Some("lan3")] || (ports == [Some("lan1")] && crate::lan_vlan::managed(s))
    };
    if !accepted { return Err(unsupported()); }
    let snoop = flag(bridge, SNOOP, false)?;
    // This netifd version inherits the querier flag from snooping unless set explicitly.
    let flags = Flags {
        snoop,
        querier: flag(bridge, QUERIER, snoop)?,
    };
    flags.mode().ok_or_else(unsupported)?;
    Ok((id, flags))
}
fn runtime() -> Result<Flags> {
    if !crate::air6::firmware() && fs::read_to_string("/tmp/sysinfo/board_name")
        .unwrap_or_default()
        .trim()
        != "nradio,wt9106"
    {
        return Err(unsupported());
    }
    let read = |key| match fs::read_to_string(format!("/sys/class/net/br-lan/bridge/{key}"))
        .ok()
        .as_deref()
        .map(str::trim)
    {
        Some("0") => Ok(false),
        Some("1") => Ok(true),
        _ => Err(Error::unavailable("网桥运行状态")),
    };
    if read("vlan_filtering")? {
        return Err(unsupported());
    }
    Ok(Flags {
        snoop: read("multicast_snooping")?,
        querier: read(QUERIER)?,
    })
}
fn matches(actual: Flags, expected: Flags) -> Result<()> {
    if actual == expected {
        Ok(())
    } else {
        Err(Error::new(
            "service_failed",
            "主网桥运行状态与配置不一致，请刷新核对。",
        ))
    }
}
pub fn verify(s: &Snapshot) -> Result<()> {
    matches(runtime()?, configured(s)?.1)
}
pub fn read(s: &Snapshot) -> Value {
    let config = configured(s);
    let live = runtime();
    let reason = match (&config, &live) {
        (Err(e), _) | (_, Err(e)) => Some(e.message().to_owned()),
        (Ok((_, a)), Ok(b)) => matches(*b, *a).err().map(|e| e.message().to_owned()),
    };
    json!({"supported":reason.is_none(),"reason":reason,"mode":config.ok().and_then(|(_,v)|v.mode()),"snooping":live.as_ref().ok().map(|v|v.snoop),"querier":live.as_ref().ok().map(|v|v.querier)})
}
pub fn plan(args: &Value, s: &Snapshot) -> Result<Plan> {
    verify(s)?;
    change(args, s)
}

pub(crate) fn backup(s: &Snapshot) -> Option<&'static str> {
    configured(s).ok()?.1.mode()
}

pub(crate) fn restore(s: &Snapshot, mode: &str) -> Result<Plan> {
    let (_, current) = configured(s)?;
    if current.mode() == Some(mode) {
        return Ok(Plan::default());
    }
    change(&json!({"mode":mode}), s)
}

pub(crate) fn changed(before: &Snapshot, after: &Snapshot) -> bool {
    matches!((configured(before), configured(after)), (Ok((_, a)), Ok((_, b))) if a != b)
}

fn change(args: &Value, s: &Snapshot) -> Result<Plan> {
    let (id, current) = configured(s)?;
    let mode = args["mode"].as_str();
    let (snoop, querier, label) = match mode {
        Some("off") => ("0", "0", "关闭组播侦听"),
        Some("listen") => ("1", "0", "侦听上游查询"),
        Some("query") => ("1", "1", "在主网桥发送组播查询"),
        _ => return Err(Error::new("invalid_input", "选择有效的组播方式。")),
    };
    if current.mode() == mode {
        return Err(Error::new("no_changes", "组播方式没有变化。"));
    }
    let mut p = Plan::default();
    p.set(
        "network",
        id,
        json!({"igmp_snooping":snoop,"multicast_querier":querier}),
    );
    p.summary.push(format!(
        "主局域网 br-lan 将{label}。应用期间局域网可能短暂重连。"
    ));
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Snapshot {
        serde_json::from_value(json!({"network":{"lan":{".type":"interface","device":"br-lan"},"b":{".type":"device","type":"bridge","name":"br-lan","ports":["lan2","lan1","lan3"],"stp":"1"}}})).unwrap()
    }
    #[test]
    fn modes_preserve_the_bridge_and_match_netifd_defaults() {
        let mut s = fixture();
        for mode in ["query", "listen", "off"] {
            let p = change(&json!({"mode":mode}), &s).unwrap();
            assert_eq!(p.changes.len(), 1);
            s = p.expected(&s).unwrap();
            assert_eq!(configured(&s).unwrap().1.mode(), Some(mode));
            assert_eq!(s["network"]["b"]["stp"], "1");
        }
        assert!(change(&json!({"mode":"off"}), &s).is_err());
        let bridge = &mut s.get_mut("network").unwrap()["b"];
        bridge[SNOOP] = json!("1");
        bridge.as_object_mut().unwrap().remove(QUERIER);
        assert_eq!(configured(&s).unwrap().1.mode(), Some("query"));
    }
    #[test]
    fn backup_restores_the_mode_on_the_current_bridge() {
        let mut s = fixture();
        let saved = backup(&s).unwrap();
        let row = s.get_mut("network").unwrap().as_object_mut().unwrap();
        let mut bridge = row.remove("b").unwrap();
        bridge[SNOOP] = json!("1");
        row.insert("new_bridge_id".into(), bridge);
        let restored = restore(&s, saved).unwrap().expected(&s).unwrap();
        assert!(changed(&s, &restored));
        assert_eq!(backup(&restored), Some("off"));
        assert_eq!(restored["network"]["new_bridge_id"]["stp"], "1");
        assert!(restore(&restored, saved).unwrap().changes.is_empty());
        assert!(restore(&s, "unknown").is_err());
    }
    #[test]
    fn reject_custom_bridges_and_unverified_runtime() {
        for (key, value) in [
            ("ports", json!(["lan1", "wan"])),
            ("vlan_filtering", json!("1")),
            (SNOOP, json!("other")),
            (QUERIER, json!("1")),
        ] {
            let mut s = fixture();
            s.get_mut("network").unwrap()["b"][key] = value;
            assert!(configured(&s).is_err());
        }
        let mut s = fixture();
        s.get_mut("network").unwrap()["tv"] = json!({".type":"bridge-vlan","device":"br-lan"});
        assert!(configured(&s).is_err());
        assert!(
            matches(
                Flags {
                    snoop: true,
                    querier: true
                },
                Flags {
                    snoop: true,
                    querier: false
                }
            )
            .is_err()
        );
    }
}
