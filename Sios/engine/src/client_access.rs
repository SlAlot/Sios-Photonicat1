//! Sios policies for traffic forwarded from the main LAN to WAN.
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, run},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::Path;

const PREFIX: &str = "sios_client_";
const OWNER: &str = "client_access";

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PausedDevice {
    mac: String,
    name: String,
}

pub(crate) fn mac_address(raw: &str) -> Option<String> {
    let raw = raw.to_ascii_lowercase();
    let mut parts = raw.split(':');
    let valid = raw.len() == 17
        && raw != "00:00:00:00:00:00"
        && parts.clone().count() == 6
        && parts
            .clone()
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
        && u8::from_str_radix(parts.next()?, 16).ok()? & 1 == 0;
    valid.then_some(raw)
}
fn id(mac: &str) -> String {
    format!("{PREFIX}{}", mac.replace(':', ""))
}
fn name(mac: &str) -> String {
    format!("Sios pause {mac}")
}
fn values(mac: &str, label: &str) -> Value {
    let mut row = json!({"name":name(mac),"sios_owner":OWNER,"sios_managed":"1","src":"lan","dest":"wan","family":"any","proto":"all","src_mac":mac,"target":"REJECT"});
    if !label.is_empty() {
        row["sios_label"] = json!(label);
    }
    row
}
pub fn reserved(section: &str, row: &Value) -> bool {
    section.starts_with(PREFIX) || row["sios_owner"] == OWNER
}
fn inventory(s: &Snapshot) -> Result<Vec<Value>> {
    let sections = s
        .get("firewall")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::unavailable("防火墙配置"))?;
    let mut result = Vec::new();
    for (section, row) in sections
        .iter()
        .filter(|(section, row)| reserved(section, row))
    {
        let conflict = || {
            Error::new(
                "conflict",
                "设备限制规则的名称或内容已被其他配置占用，请在防火墙中核对。",
            )
        };
        let mac = row["src_mac"]
            .as_str()
            .and_then(mac_address)
            .ok_or_else(conflict)?;
        let label = row["sios_label"].as_str().unwrap_or("");
        let mut expected = values(&mac, label);
        expected[".type"] = json!("rule");
        if section != &id(&mac) || expected != *row {
            return Err(conflict());
        }
        result.push(json!({"mac":mac,"name":label}));
    }
    Ok(result)
}
fn zones(s: &Snapshot) -> Result<()> {
    for name in ["lan", "wan"] {
        let mut zones = s["firewall"]
            .as_object()
            .into_iter()
            .flat_map(|map| map.values())
            .filter(|r| r[".type"] == "zone" && r["name"] == name);
        let Some(zone) = zones.next() else {
            return Err(Error::new("unsupported", "需要主 LAN 与 WAN 防火墙区域。"));
        };
        let members = &zone["network"];
        let members: Vec<_> = members
            .as_str()
            .into_iter()
            .chain(
                members
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str),
            )
            .flat_map(str::split_whitespace)
            .collect();
        if zones.next().is_some()
            || zone.get("enabled").is_some_and(|v| v != "1")
            || members.is_empty()
            || (name == "lan" && !members.contains(&"lan"))
            || !matches!(zone["family"].as_str(), None | Some("any"))
        {
            return Err(Error::new(
                "unsupported",
                "请核对 LAN 与 WAN 区域的接口、地址族和启用状态。",
            ));
        }
    }
    Ok(())
}
pub fn installed() -> bool {
    Path::new("/sbin/fw4").exists() && Path::new("/usr/sbin/nft").exists()
}
pub fn read(s: &Snapshot) -> Result<Value> {
    let records = inventory(s)?;
    let reason = if !installed() {
        Some("需要 firewall4 与 nftables。".into())
    } else {
        zones(s).err().map(|e| e.message().to_owned())
    };
    Ok(
        json!({"can_pause":reason.is_none(),"can_restore":installed(),"reason":reason,"paused":records}),
    )
}

fn policies(snapshot: &Snapshot) -> Result<Vec<PausedDevice>> {
    serde_json::from_value(json!(inventory(snapshot)?))
        .map_err(|_| Error::unavailable("Sios 设备限制"))
}

pub(crate) fn backup(snapshot: &Snapshot) -> Option<Vec<PausedDevice>> {
    if !installed() || zones(snapshot).is_err() {
        return None;
    }
    policies(snapshot).ok()
}

fn restore_policies(snapshot: &Snapshot, devices: Vec<PausedDevice>) -> Result<Plan> {
    let invalid = || Error::new("invalid_backup", "备份中的设备限制包含无效或重复的记录。");
    if devices.len() > 128 {
        return Err(invalid());
    }
    let old: BTreeMap<_, _> = policies(snapshot)?
        .into_iter()
        .map(|record| (record.mac, record.name))
        .collect();
    let mut wanted = BTreeMap::new();
    for record in devices {
        let mac = mac_address(&record.mac).ok_or_else(invalid)?;
        let name = record.name.trim();
        if name.len() > 256
            || name.chars().any(char::is_control)
            || wanted.insert(mac, name.to_owned()).is_some()
        {
            return Err(invalid());
        }
    }
    if !wanted.is_empty() {
        zones(snapshot)?;
    }
    let mut result = Plan::default();
    for mac in old.keys().filter(|mac| !wanted.contains_key(*mac)) {
        result.delete("firewall", &id(mac), None);
    }
    for (mac, label) in wanted {
        match old.get(&mac) {
            None => result.add("firewall", &id(&mac), "rule", values(&mac, &label)),
            Some(previous) if previous == &label => (),
            Some(_) if label.is_empty() => result.delete("firewall", &id(&mac), Some("sios_label")),
            Some(_) => result.set("firewall", &id(&mac), json!({"sios_label":label})),
        }
    }
    Ok(result)
}

pub(crate) fn restore(snapshot: &Snapshot, devices: Vec<PausedDevice>) -> Result<Plan> {
    if !installed() {
        return Err(Error::new(
            "unsupported",
            "恢复设备上网限制需要 firewall4 与 nftables。",
        ));
    }
    restore_policies(snapshot, devices)
}

pub(crate) fn changed(before: &Snapshot, after: &Snapshot) -> bool {
    matches!((policies(before), policies(after)), (Ok(a), Ok(b)) if a != b)
}
pub fn plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    let mac = a["mac"]
        .as_str()
        .and_then(mac_address)
        .ok_or_else(|| Error::new("invalid_input", "请选择有效的单播 MAC 地址。"))?;
    let pause = a["paused"]
        .as_bool()
        .ok_or_else(|| Error::new("invalid_input", "请选择暂停或恢复。"))?;
    let records = inventory(s)?;
    if records.iter().any(|r| r["mac"] == mac) == pause {
        return Err(Error::new("conflict", "配置状态已改变，请刷新后核对。"));
    }
    let mut p = Plan::default();
    if pause {
        zones(s)?;
        let label = a["name"].as_str().unwrap_or("").trim();
        if label.len() > 256 || label.chars().any(char::is_control) {
            return Err(Error::new("invalid_input", "设备名称过长或含有控制字符。"));
        }
        p.add("firewall", &id(&mac), "rule", values(&mac, label));
        p.summary.push(format!(
            "暂停 {mac} 从主 LAN 经 WAN 发起的 IPv4、IPv6 流量。"
        ));
    } else {
        p.delete("firewall", &id(&mac), None);
        p.summary.push(format!(
            "移除 {mac} 的 Sios 上网限制。其他访问策略继续生效。"
        ));
    }
    Ok(p)
}

// Check the installed chain, not a render of the persistent configuration.
fn chain(name: &str) -> Result<Vec<Value>> {
    let out = run("nft", &["-j", "list", "chain", "inet", "fw4", name])?;
    let tree: Value =
        serde_json::from_str(&out).map_err(|_| Error::unavailable("防火墙运行状态"))?;
    let entries = tree["nftables"]
        .as_array()
        .filter(|es| es.iter().any(|e| e["chain"]["name"] == name))
        .ok_or_else(|| Error::unavailable("防火墙运行链"))?;
    Ok(entries
        .iter()
        .filter_map(|e| e.get("rule").cloned())
        .collect())
}
fn ether_source(expr: &Value) -> Option<String> {
    let m = &expr["match"];
    (m["op"] == "==" && m["left"] == json!({"payload":{"protocol":"ether","field":"saddr"}}))
        .then(|| m["right"].as_str().and_then(mac_address))
        .flatten()
}
fn lan_order(rules: &[Value], mac: &str) -> bool {
    let comment = format!("!fw4: {}", name(mac));
    for r in rules {
        let Some(expr) = r["expr"].as_array() else {
            return false;
        };
        if r["comment"] == comment {
            let verdict = match expr.as_slice() {
                [_, end] => end,
                [_, count, end] if count.get("counter").is_some() => end,
                _ => return false,
            };
            return ether_source(&expr[0]).as_deref() == Some(mac)
                && *verdict == json!({"jump":{"target":"reject_to_wan"}});
        }
        if !expr
            .first()
            .and_then(ether_source)
            .is_some_and(|m| m != mac)
        {
            return false;
        }
    }
    false
}
fn early_pause(rules: &[Value], mac: &str) -> bool {
    for rule in rules {
        let Some(expr) = rule["expr"].as_array() else { return false };
        let [iface, source, counter, verdict] = expr.as_slice() else { return false };
        let Some(addr) = ether_source(source) else { return false };
        let m = &iface["match"];
        if m["left"] != json!({"meta":{"key":"iifname"}})
            || m["op"] != "=="
            || !(m["right"].is_string() || m["right"]["set"].is_array())
            || counter.get("counter").is_none()
            || *verdict != json!({"jump":{"target":"reject_to_wan"}})
            || rule["comment"] != format!("!fw4: Sios early pause {addr}")
        {
            return false;
        }
        if addr == mac { return true; }
    }
    false
}

pub fn verify(before: &Snapshot, after: &Snapshot) -> Result<()> {
    let old = inventory(before)?;
    let new = inventory(after)?;
    let lan = chain("forward_lan")?;
    let forward = chain("forward")?;
    for r in &new {
        let mac = r["mac"].as_str().unwrap_or("");
        if !early_pause(&forward, mac) || !lan.iter().any(|r| lan_order(std::slice::from_ref(r), mac)) {
            return Err(Error::new("service_failed", "未能确认设备限制先于流量卸载和已有连接放行。"));
        }
    }
    for r in old
        .iter()
        .filter(|r| !new.iter().any(|v| v["mac"] == r["mac"]))
    {
        let mac = r["mac"].as_str().unwrap_or("");
        if forward.iter().any(|r| r["comment"] == format!("!fw4: Sios early pause {mac}"))
            || lan
            .iter()
            .any(|rule| rule["comment"] == format!("!fw4: {}", name(mac)))
        {
            return Err(Error::new(
                "service_failed",
                "原有上网限制仍在运行，尚未核实生效。",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAC: &str = "02:aa:bb:cc:dd:05";
    fn config() -> Snapshot {
        Snapshot::from([(
            "firewall".into(),
            json!({"l":{".type":"zone","name":"lan","network":"lan"},"w":{".type":"zone","name":"wan","network":["wan","wwan"]},"other":{".type":"rule","src":"wan","target":"ACCEPT"}}),
        )])
    }
    fn toggle(paused: bool) -> Value {
        json!({"mac":MAC.to_uppercase(),"paused":paused,"name":"我的设备"})
    }
    #[test]
    fn reversible_mac_policy_preserves_other_rules_and_management() {
        let initial = config();
        let paused = plan(&toggle(true), &initial)
            .unwrap()
            .expected(&initial)
            .unwrap();
        let row = &paused["firewall"][id(MAC)];
        assert_eq!(
            (&row["src"], &row["dest"], &row["family"], &row["src_mac"]),
            (&json!("lan"), &json!("wan"), &json!("any"), &json!(MAC))
        );
        assert_eq!(
            inventory(&paused).unwrap(),
            vec![json!({"name":"我的设备","mac":MAC})]
        );
        assert!(plan(&toggle(true), &paused).is_err());
        assert_eq!(
            plan(&toggle(false), &paused)
                .unwrap()
                .expected(&paused)
                .unwrap(),
            initial
        );
        assert!(plan(&toggle(false), &initial).is_err());
    }

    #[test]
    fn settings_backup_rebuilds_rules_and_never_claims_foreign_sections() {
        let before = config();
        let paused = plan(&toggle(true), &before)
            .unwrap()
            .expected(&before)
            .unwrap();
        let restore = |target: &Snapshot, records| {
            restore_policies(target, records)
                .unwrap()
                .expected(target)
                .unwrap()
        };
        assert_eq!(restore(&before, policies(&paused).unwrap()), paused);
        assert_eq!(restore(&paused, Vec::new()), before);
        let renamed = restore(
            &paused,
            vec![PausedDevice {
                mac: MAC.into(),
                name: String::new(),
            }],
        );
        assert_eq!(renamed["firewall"]["other"], before["firewall"]["other"]);
        assert!(renamed["firewall"][id(MAC)].get("sios_label").is_none());
        let duplicate = |mac: &str| PausedDevice {
            mac: mac.into(),
            name: String::new(),
        };
        assert!(
            restore_policies(
                &before,
                vec![duplicate(MAC), duplicate(&MAC.to_uppercase())]
            )
            .is_err()
        );
        let mut conflict = before;
        conflict.get_mut("firewall").unwrap()[id(MAC)] = json!({".type":"rule","target":"ACCEPT"});
        assert!(restore_policies(&conflict, policies(&paused).unwrap()).is_err());
    }
    #[test]
    fn edited_cloned_or_foreign_sections_fail_closed() {
        let s = config();
        let paused = plan(&toggle(true), &s).unwrap().expected(&s).unwrap();
        for k in [
            "sios_owner",
            "src",
            "dest",
            "target",
            "enabled",
            "dest_port",
            "sios_managed",
        ] {
            let mut changed = paused.clone();
            changed.get_mut("firewall").unwrap()[id(MAC)][k] = json!("external");
            assert!(plan(&toggle(false), &changed).is_err());
        }
        let mut changed = paused.clone();
        changed.get_mut("firewall").unwrap()["clone"] = paused["firewall"][id(MAC)].clone();
        assert!(inventory(&changed).is_err());
        for mac in [
            "ff:ff:ff:ff:ff:ff",
            "00:00:00:00:00:00",
            "+0:aa:bb:cc:dd:ee",
            "02:ab:cd",
            "aabbccddeeff",
        ] {
            assert!(mac_address(mac).is_none());
        }
        let mut zones_changed = paused;
        zones_changed.get_mut("firewall").unwrap()["w2"] = s["firewall"]["w"].clone();
        assert!(zones(&zones_changed).is_err());
        assert!(plan(&toggle(false), &zones_changed).is_ok());
    }
    #[test]
    fn verify_chain_precedence_and_dual_stack_scope() {
        let source = json!({"match":{"op":"==","left":{"payload":{"protocol":"ether","field":"saddr"}},"right":MAC}});
        let jump = json!({"jump":{"target":"reject_to_wan"}});
        let rule = json!({"comment":format!("!fw4: {}",name(MAC)),"expr":[source,{"counter":{"packets":0,"bytes":0}},jump]});
        let accept = json!({"expr":[{"accept":null}]});
        assert!(lan_order(&[rule.clone(), accept.clone()], MAC));
        assert!(!lan_order(&[accept.clone(), rule.clone()], MAC));
        let mut limited = rule.clone();
        limited["expr"][1] =
            json!({"match":{"left":{"meta":{"key":"nfproto"}},"right":"ipv4","op":"=="}});
        assert!(!lan_order(&[limited], MAC));
        let lan = json!({"expr":[{"match":{"op":"==","left":{"meta":{"key":"iifname"}},"right":"br-lan"}},{"jump":{"target":"forward_lan"}}]});
        let early = json!({"expr":[lan["expr"][0],source,{"counter":{}},jump],
            "comment":format!("!fw4: Sios early pause {MAC}")});
        assert!(early_pause(std::slice::from_ref(&early), MAC));
        assert!(!early_pause(&[accept, early.clone()], MAC));
        let flow = json!({"expr":[{"flow":{"op":"add"}}]});
        assert!(!early_pause(&[flow, early], MAC));
    }
}
