//! A single ISP 802.1Q tag on the dedicated WAN port; never edit a LAN bridge.
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, call},
};
use serde_json::{Value, json};
use std::{fs, path::Path};

const SECTION: &str = "sios_wan_vlan";
const DEVICE: &str = "sios-wan";
const BASE: &str = "wan";
fn unsupported() -> Error {
    Error::new(
        "unsupported",
        "已有自定义 VLAN、桥接或接口引用，Sios 不接管。",
    )
}
fn unknown() -> Error {
    Error::new(
        "service_failed",
        "尚未核实有线端口的 VLAN 状态，请检查网线及接口，或恢复原配置。",
    )
}
fn vid(s: &str) -> Option<u16> {
    s.parse::<u16>()
        .ok()
        .filter(|v| (1..=4094).contains(v) && v.to_string() == s)
}
fn exact_tag(r: &Value) -> Option<u16> {
    if r[".type"] != "device"
        || r["type"] != "8021q"
        || r["ifname"] != BASE
        || r["name"] != DEVICE
        || r["sios_managed"] != "1"
        || r.as_object()?.keys().any(|k| {
            !k.starts_with('.')
                && !matches!(
                    k.as_str(),
                    "type" | "ifname" | "name" | "vid" | "sios_managed"
                )
        })
    {
        return None;
    }
    vid(r["vid"].as_str()?)
}
fn lower(v: &Value) -> bool {
    match v {
        Value::String(s) => s.split_whitespace().any(|n| {
            let n = n.split(':').next().unwrap_or(n);
            n == BASE || n == DEVICE || n.starts_with("wan.")
        }),
        Value::Array(a) => a.iter().any(lower),
        _ => false,
    }
}
pub fn configured(n: &Value) -> Result<Option<u16>> {
    let rows = n.as_object().ok_or_else(unsupported)?;
    let tagged = rows
        .get(SECTION)
        .map(|r| exact_tag(r).ok_or_else(unsupported))
        .transpose()?;
    let dev = if tagged.is_some() { DEVICE } else { BASE };
    if n["wan"][".type"] != "interface"
        || n["wan"]["device"] != dev
        || n["wan"].get("ifname").is_some()
        || n["wan"].get("type").is_some()
    {
        return Err(unsupported());
    }
    if let Some(w) = rows.get("wan6")
        && (w[".type"] != "interface"
            || w["proto"] != "dhcpv6"
            || w.get("ifname").is_some()
            || w.get("type").is_some()
            || w["device"] != dev && w["device"] != "@wan")
    {
        return Err(unsupported());
    }
    for (id, r) in rows {
        if matches!(id.as_str(), "wan" | "wan6" | SECTION) {
            continue;
        }
        if r[".type"] == "switch"
            || r[".type"] == "switch_vlan"
            || ["ifname", "device", "ports", "name"]
                .iter()
                .any(|k| lower(&r[k]))
        {
            return Err(unsupported());
        }
    }
    Ok(tagged)
}
pub fn uses_tag(n: &Value) -> bool {
    n.get(SECTION).is_some() || n["wan"]["device"] != BASE || n.get("sios_tv_tag").is_some()
}
pub(crate) fn running_tags(text: &str) -> Result<Vec<(String, u16)>> {
    let mut rows = text.lines();
    if !rows
        .next()
        .is_some_and(|v| v.contains("VLAN Dev name") && v.contains("VLAN ID"))
        || !rows.next().is_some_and(|v| v.starts_with("Name-Type:"))
    {
        return Err(unknown());
    }
    let mut out = Vec::new();
    for row in rows.filter(|r| !r.trim().is_empty()) {
        let mut cols = row.split('|').map(str::trim);
        let (Some(name), Some(id), Some(parent), None) =
            (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            return Err(unknown());
        };
        if name == DEVICE || parent == BASE {
            if parent != BASE {
                return Err(unsupported());
            }
            out.push((name.into(), id.parse().map_err(|_| unknown())?));
        }
    }
    Ok(out)
}
fn live_tags() -> Result<Vec<(String, u16)>> {
    running_tags(
        &fs::read_to_string("/proc/net/vlan/config")
            .map_err(|_| Error::unavailable("802.1Q 内核状态"))?,
    )
}
fn inspect_before(old: Option<u16>) -> Result<()> {
    check_available(old, &live_tags()?, device_exists()?)
}
fn device_exists() -> Result<bool> {
    Path::new("/sys/class/net/sios-wan")
        .try_exists()
        .map_err(|_| unknown())
}
fn check_available(old: Option<u16>, rows: &[(String, u16)], exists: bool) -> Result<()> {
    if rows
        .iter()
        .any(|(name, v)| name != DEVICE || Some(*v) != old)
        || rows.is_empty() && exists
    {
        return Err(unsupported());
    }
    Ok(())
}
fn compatible_board() -> bool {
    fs::read_to_string("/tmp/sysinfo/board_name").is_ok_and(|s| s.trim() == "nradio,wt9106")
        && Path::new("/sys/class/net/wan").is_dir()
}
pub fn info(n: &Value) -> Value {
    let result = (|| {
        if !compatible_board() {
            return Err(unsupported());
        }
        let old = configured(n)?;
        inspect_before(old)?;
        Ok(old)
    })();
    match result {
        Ok(id) => json!({"supported":true,"id":id}),
        Err(e) => json!({"supported":false,"reason":e.message()}),
    }
}
pub fn extend(p: &mut Plan, n: &Value, value: &Value) -> Result<()> {
    let raw = value
        .as_str()
        .ok_or_else(|| Error::new("invalid_input", "VLAN ID 须为 1 至 4094 的整数。"))?;
    let wanted = if raw.is_empty() {
        None
    } else {
        Some(
            vid(raw)
                .ok_or_else(|| Error::new("invalid_input", "VLAN ID 须为 1 至 4094 的整数。"))?,
        )
    };
    let old = configured(n)?;
    if wanted == old {
        return Ok(());
    }
    match (old,wanted) {
        (None,Some(v)) => p.add("network",SECTION,"device",json!({"type":"8021q","name":DEVICE,"ifname":BASE,"vid":v.to_string(),"sios_managed":"1"})),
        (Some(_),Some(v)) => p.set("network",SECTION,json!({"vid":v.to_string()})),
        (Some(_),None) => p.delete("network",SECTION,None),
        _ => unreachable!(),
    }
    let dev = if wanted.is_some() { DEVICE } else { BASE };
    p.set("network", "wan", json!({"device":dev}));
    p.summary.push(match wanted {
        Some(v) => {
            format!("有线互联网使用 VLAN {v}（802.1Q）；仅作用于第四口，不修改 LAN、访客或 IPTV。")
        }
        None => "移除 Sios 有线互联网标签，恢复未标记 WAN。".into(),
    });
    Ok(())
}
pub fn changed(before: &Snapshot, after: &Snapshot) -> bool {
    let n = |s: &Snapshot| s.get("network").and_then(|n| n.get(SECTION)).cloned();
    n(before) != n(after)
}
pub fn before_apply(before: &Snapshot, after: &Snapshot) -> Result<()> {
    if changed(before, after) {
        if !compatible_board() {
            return Err(unsupported());
        }
        inspect_before(configured(&before["network"])?)?;
        configured(&after["network"])?;
        if after
            .get("swrt_uplink")
            .and_then(|u| u["main"]["port_mode"].as_str())
            != Some("wan")
        {
            return Err(unsupported());
        }
        if after["network"]["wan"]["proto"] == "pppoe" && !crate::wired::pppoe_available() {
            return Err(Error::new(
                "unsupported",
                "设备缺少 PPPoE 组件，请重新核对。",
            ));
        }
    }
    Ok(())
}
pub fn confirm(target: &Snapshot, restoring: bool) -> Result<()> {
    let tags = live_tags()?;
    let expected = configured(&target["network"])?;
    let status = if expected.is_some() || !restoring {
        call("network.interface.wan", "status", json!({}))?
    } else {
        Value::Null
    };
    check_runtime(expected, restoring, &tags, device_exists()?, &status)
}
fn check_runtime(
    expected: Option<u16>,
    restoring: bool,
    tags: &[(String, u16)],
    exists: bool,
    status: &Value,
) -> Result<()> {
    let device = if let Some(id) = expected {
        if !exists || tags != [(DEVICE.into(), id)] {
            return Err(unknown());
        }
        DEVICE
    } else {
        if exists || !tags.is_empty() {
            return Err(unknown());
        }
        if restoring {
            return Ok(());
        }
        BASE
    };
    if status["device"] != device || status["up"] != true {
        return Err(unknown());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn net() -> Snapshot {
        serde_json::from_value(json!({"network":{"wan":{".type":"interface","device":"wan","proto":"dhcp"},"wan6":{".type":"interface","device":"wan","proto":"dhcpv6"},"lan":{".type":"interface","device":"br-lan"},"b":{".type":"device","name":"br-lan","type":"bridge","ports":["lan1","lan2"]}}})).unwrap()
    }
    fn change(s: &Snapshot, v: &str, proto: &str) -> Result<Snapshot> {
        let mut p = Plan::default();
        crate::wired::wan_devices(&mut p, s, Some(&json!(v)), proto)?;
        p.expected(s)
    }
    #[test]
    fn add_renumber_remove_and_keep_ipv6() {
        let s = net();
        for proto in ["pppoe", "dhcp", "static"] {
            let a = change(&s, "35", proto).unwrap();
            assert_eq!(configured(&a["network"]).unwrap(), Some(35));
            assert_eq!(
                a["network"]["wan6"]["device"],
                if proto == "pppoe" { "@wan" } else { DEVICE }
            );
            let b = change(&a, "4094", proto).unwrap();
            let c = change(&b, "", proto).unwrap();
            assert_eq!(configured(&c["network"]).unwrap(), None);
            assert_eq!(c["network"]["b"], s["network"]["b"]);
            assert!(changed(&a, &b));
            assert!(!changed(&s, &c));
        }
    }
    #[test]
    fn rejects_foreign_references_and_invalid_ids() {
        let s = net();
        for v in ["0", "4095", "2.5", "+12", "0001", "x", "-1"] {
            assert!(change(&s, v, "dhcp").is_err());
        }
        for foreign in [
            json!({".type":"bridge-vlan","ports":["wan:t"]}),
            json!({".type":"device","name":"wan.10"}),
            json!({".type":"interface","device":DEVICE}),
            json!({".type":"device","ifname":"wan","type":"8021ad"}),
        ] {
            let mut f = s.clone();
            f.get_mut("network").unwrap()["foreign"] = foreign;
            assert!(change(&f, "100", "dhcp").is_err());
        }
        let mut f = change(&s, "35", "dhcp").unwrap();
        f.get_mut("network").unwrap()[SECTION]["egress_qos_mapping"] = json!(["0:6"]);
        assert!(change(&f, "", "dhcp").is_err());
    }
    #[test]
    fn parses_only_relevant_kernel_links() {
        let head = "VLAN Dev name | VLAN ID\nName-Type: VLAN_NAME_TYPE_PLUS_VID_NO_PAD\n";
        assert_eq!(
            running_tags(&format!("{head}foo | 1 | eth0\nsios-wan | 35 | wan\n")).unwrap(),
            [(DEVICE.into(), 35)]
        );
        assert!(running_tags("").is_err());
        assert!(running_tags(&format!("{head}sios-wan | 35 | lan1")).is_err());
    }
    #[test]
    fn require_matching_kernel_link_and_up_interface() {
        let rows = vec![(DEVICE.into(), 35)];
        let status = json!({"device":DEVICE,"up":true});
        assert!(check_runtime(Some(35), false, &rows, true, &status).is_ok());
        for (id, exists, live) in [
            (36, true, status.clone()),
            (35, false, status.clone()),
            (35, true, json!({"device":BASE,"up":true})),
            (35, true, json!({"device":DEVICE,"up":false})),
        ] {
            assert!(check_runtime(Some(id), false, &rows, exists, &live).is_err());
        }
        assert!(check_runtime(None, true, &[], false, &Value::Null).is_ok());
        assert!(check_runtime(None, false, &[], false, &Value::Null).is_err());
        assert!(check_runtime(None, false, &[], false, &json!({"device":BASE,"up":true})).is_ok());
        assert!(check_runtime(None, true, &rows, true, &Value::Null).is_err());
        assert!(check_available(None, &rows, true).is_err());
        assert!(check_available(None, &[], true).is_err());
        assert!(check_available(Some(35), &[("external".into(), 35)], true).is_err());
        assert!(check_available(Some(35), &rows, true).is_ok());
    }
    #[test]
    fn ipv6_alias_absent_and_independent_interfaces() {
        for proto in ["dhcp", "static", "pppoe"] {
            let mut s = net();
            s.get_mut("network").unwrap()["wan6"]["device"] = json!("@wan");
            assert_eq!(
                change(&s, "100", proto).unwrap()["network"]["wan6"]["device"],
                "@wan"
            );
            s.get_mut("network")
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove("wan6");
            assert!(
                change(&s, "100", proto).unwrap()["network"]
                    .get("wan6")
                    .is_none()
            );
            let mut s = net();
            s.get_mut("network").unwrap()["wan6"]["device"] = json!("eth1");
            assert!(change(&s, "100", proto).is_err());
            let mut p = Plan::default();
            crate::wired::wan_devices(&mut p, &s, None, proto).unwrap();
            assert_eq!(p.expected(&s).unwrap(), s);
        }
    }
    #[test]
    fn switching_to_lan_or_auto_requires_plain_wan() {
        let mut s = net();
        s.insert(
            "swrt_uplink".into(),
            json!({"main":{".type":"uplink","port_mode":"wan"}}),
        );
        for mode in ["lan", "auto"] {
            let args = json!({"mode":mode});
            assert!(crate::routing::plan("port", &args, &s).is_ok());
            let t = change(&s, "35", "dhcp").unwrap();
            assert!(crate::routing::plan("port", &args, &t).is_err());
            assert_eq!(t["swrt_uplink"], s["swrt_uplink"]);
        }
    }
}
