//! Main LAN APs only. Read settings once, and plan against the transaction snapshot.
use crate::{
    config::{self, Plan},
    platform::{Error, Result, call, valid_section},
    string,
};
use serde_json::{Value, json};
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
};

fn value<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or("")
}
fn editable(mode: &str) -> bool {
    matches!(mode, "none" | "psk2" | "sae" | "sae-mixed")
}
fn owe_supported(band: &Value) -> bool {
    if band == "6g" {
        crate::air6::firmware()
    } else {
        matches!(band.as_str(), Some("2g" | "5g")) && crate::air6::uses_mac80211()
    }
}
fn profile_security_supported(band: &Value, mode: &str) -> bool {
    if mode == "owe" { return owe_supported(band); }
    if band == "6g" { mode == "sae" } else { editable(mode) }
}
fn flag(v: &Value) -> Option<bool> {
    match v.as_str() {
        Some("1" | "on" | "yes" | "true") => Some(true),
        Some("0" | "off" | "no" | "false") => Some(false),
        None if v.is_null() => Some(false),
        _ => None,
    }
}
pub(crate) fn broadcast(ap: &Value) -> Option<bool> {
    flag(&ap["hidden"]).map(|hidden| !hidden)
}
fn profile_disabled(ap: &Value) -> Option<bool> {
    // Do not introduce a second flag on profiles respecting a firmware default.
    if !ap["default_disabled"].is_null() {
        return None;
    }
    flag(&ap["disabled"])
}
fn radio<'a>(db: &'a Value, ap: &Value) -> &'a Value {
    &db[value(ap, "device")]
}
fn cn_blocks_six(radio: &Value) -> bool {
    radio["band"] == "6g"
        && radio["country_code"].as_str().or_else(||radio["country"].as_str()) == Some("CN")
}
pub(crate) fn enabled(db: &Value, ap: &Value) -> Option<bool> {
    let r = radio(db, ap);
    if r[".type"] != "wifi-device" {
        return None;
    }
    Some(!profile_disabled(ap)? && !flag(&r["disabled"])?)
}
pub(crate) fn aps(db: &Value) -> Result<Vec<&str>> {
    Ok(db
        .as_object()
        .ok_or_else(|| Error::unavailable("无线配置"))?
        .iter()
        .filter(|(id, ap)| {
            valid_section(id)
                && id.as_str() != air6_groups::MLO_SECTION
                && ap[".type"] == "wifi-iface"
                && ap["mode"] == "ap"
                && (ap["network"] == "lan"
                    || ap["network"]
                        .as_array()
                        .is_some_and(|n| n.len() == 1 && n[0] == "lan"))
        })
        .map(|(id, _)| id.as_str())
        .collect())
}
mod air6_groups;

fn pair<'a>(db: &Value, ids: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let one = |band: &str| {
        let mut it = ids
            .iter()
            .copied()
            .filter(|id| radio(db, &db[*id])["band"] == band);
        let id = it.next()?;
        (it.next().is_none() && enabled(db, &db[id]) == Some(true)).then_some(id)
    };
    let (a, b) = (one("2g")?, one("5g")?);
    let (first, second) = (&db[a], &db[b]);
    let mode = value(first, "encryption");
    // Keep pre-marker profiles compatible. An explicit split takes precedence
    // over matching credentials even when the SSID is identical.
    if [first, second].iter().any(|row| row.get("sios_pair").is_some_and(|v| v != "1")) {
        return None;
    }
    (first["sios_group"].is_null() && second["sios_group"].is_null() && !value(first, "ssid").is_empty()
        && first["ssid"] == second["ssid"]
        && profile_security_supported(&json!("2g"), mode)
        && second["encryption"] == mode
        && (matches!(mode, "none" | "owe") || !value(first, "key").is_empty() && first["key"] == second["key"]))
        .then_some((a, b))
}
fn revision(ap: &Value) -> String {
    let mut h = DefaultHasher::new();
    for key in [
        "ssid",
        "sios_pair",
        "encryption",
        "device",
        "network",
        "disabled",
        "hidden",
    ] {
        ap[key].to_string().hash(&mut h);
    }
    format!("{:016x}", h.finish())
}
// netifd retains the ifname after cfg80211 has stopped an AP.
fn carrier_value(text: &str) -> Option<bool> {
    match text.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

pub(crate) fn ap_carrier(name: &str) -> Option<bool> {
    if !crate::air6::uses_mac80211() { return Some(true); }
    if !crate::platform::valid_ifname(name) { return None; }
    let path = std::path::Path::new("/sys/class/net").join(name);
    // A down interface can return EINVAL on a carrier read.
    if std::fs::read_to_string(path.join("operstate")).is_ok_and(|s| s.trim() == "down") {
        return Some(false);
    }
    carrier_value(&std::fs::read_to_string(path.join("carrier")).ok()?)
}

#[test]
fn carrier_requires_affirmative_readback() {
    assert_eq!(carrier_value("1\n"), Some(true));
    assert_eq!(carrier_value("0"), Some(false));
    assert_eq!(carrier_value(""), None);
}

fn active(status: &Value, ap: &Value, id: &str) -> Option<bool> {
    let r = &status[value(ap, "device")];
    if r["pending"] == true {
        return None;
    }
    if !r["up"].as_bool()? {
        return Some(false);
    }
    let rows = r["interfaces"].as_array()?;
    if let Some(hit) = rows.iter().find(|i| i["section"] == id) {
        return hit["ifname"]
            .as_str()
            .filter(|v| !v.is_empty())
            .and_then(ap_carrier);
    }
    rows.iter()
        .all(|i| i["section"].as_str().is_some())
        .then_some(false)
}
pub(crate) fn lan_overview(db: &Value, status: &Value) -> Value {
    let rows = aps(db).unwrap_or_default().into_iter().filter_map(|id| {
        let ap = &db[id];
        let band = radio(db, ap)["band"].as_str()?;
        if !matches!(band, "2g" | "5g" | "6g") {
            return None;
        }
        let active = active(status, ap, id)
            .or_else(|| (enabled(db, ap) == Some(false)).then_some(false));
        Some(json!({"id":id,"band":band,"ssid":ap["ssid"],"active":active}))
    }).collect::<Vec<_>>();
    json!(rows)
}

#[test]
fn lan_overview_uses_live_radio_sections_and_reports_paused_band() {
    let db = json!({
        "radio0":{".type":"wifi-device","band":"2g"},
        "radio1":{".type":"wifi-device","band":"5g"},
        "ap0":{".type":"wifi-iface","mode":"ap","network":"lan","device":"radio0","disabled":"1","ssid":"Home"},
        "ap1":{".type":"wifi-iface","mode":"ap","network":["lan"],"device":"radio1","ssid":"Home","key":"example"}
    });
    let runtime = json!({
        "radio0":{"up":true,"interfaces":[{"section":"sios_sta","ifname":"phy18.0-sta0"}]},
        "radio1":{"up":true,"interfaces":[{"section":"ap1","ifname":"phy18.1-ap0"}]}
    });
    assert_eq!(lan_overview(&db, &runtime), json!([
        {"id":"ap0","band":"2g","ssid":"Home","active":false},
        {"id":"ap1","band":"5g","ssid":"Home","active":true}
    ]));
}

fn check_main_ssid(db: &Value, ssid: &str) -> Result<()> {
    let mld = &db[air6_groups::MLO_SECTION];
    if air6_groups::mlo_configured(mld) && mld["ssid"] == ssid {
        return Err(Error::new("invalid_input", "主网络名称与独立 MLO 网络重名，请使用不同的名称。"));
    }
    Ok(())
}

pub(crate) fn uses_mlo_radio(db: &Value, id: &str) -> bool {
    let profile = &db[air6_groups::MLO_SECTION];
    air6_groups::mlo_configured(profile)
        && air6_groups::mlo_devices(profile).any(|device| device == id)
}

pub(crate) fn overview_mlo(db: &Value, status: &Value) -> Option<Value> {
    let profile = &db[air6_groups::MLO_SECTION];
    if profile["mlo"] != "1" {
        return None;
    }
    Some(json!({
        "ssid":profile["ssid"],
        "links":status.is_object().then(|| air6_groups::observe_mlo(db, status)
            .iter().filter(|link| link["active"] == true).count()),
    }))
}

fn describe(db: &Value, status: &Value, config_revision: &str) -> Result<Value> {
    let ids = aps(db)?;
    let both = pair(db, &ids);
    let entries = ids
        .into_iter()
        .map(|id| {
            let ap = &db[id];
            let radio = radio(db, ap);
            let security = value(ap, "encryption");
            json!({
                "section":id, "ssid":value(ap,"ssid"), "security":security,
                "has_key":!matches!(security, "none" | "owe") && valid_key(value(ap, "key")),
                "radio_id": (radio[".type"]=="wifi-device" && valid_section(value(ap,"device"))).then(||value(ap,"device")),
                "band":radio["band"], "channel":radio["channel"], "enabled":enabled(db,ap),
                "active":active(status,ap,id), "broadcast":broadcast(ap),
                "profile_enabled":profile_disabled(ap).map(|v| !v),
                "radio_enabled":if radio[".type"]=="wifi-device" {flag(&radio["disabled"]).map(|v| !v)}else{None},
                "repeater_reserved":crate::extra_links::reserved_radio(db,value(ap,"device")),
                "region_blocked":crate::air6::uses_mac80211() && cn_blocks_six(radio),
                "radio_can_start":crate::air6::uses_mac80211() && radio["band"] == "6g" && !cn_blocks_six(radio),
                "editable":profile_security_supported(&radio["band"], security) && radio[".type"]=="wifi-device",
                "owe_supported":owe_supported(&radio["band"]),
                "band_group":ap["sios_group"].as_str().filter(|v| matches!(*v,"dual"|"tri")),
                "paired":both.is_some_and(|(a,b)|id==a||id==b),
                "revision":revision(ap), "config_revision":config_revision
            })
        })
        .collect();
    Ok(Value::Array(entries))
}
pub fn read() -> Result<Value> {
    let mut profiles = read_for(config::Scope::Network)?;
    if crate::air6::uses_mac80211() {
        let db = call("uci", "get", json!({"config":"wireless"}))?;
        let db = &db["values"];
        let profile = &db[air6_groups::MLO_SECTION];
        let runtime = call("network.wireless", "status", json!({})).unwrap_or_default();
        let links = air6_groups::observe_mlo(db, &runtime);
        let bands: Vec<_> = profile["device"].as_array().into_iter().flatten()
            .filter_map(|device| db[device.as_str()?]["band"].as_str()).collect();
        let active = links.iter().filter(|link| link["active"] == true).count();
        for row in profiles.as_array_mut().into_iter().flatten() {
            let ap = &db[row["section"].as_str().unwrap_or("")];
            row["mlo_configurable"] = json!(true);
            row["mlo_enabled"] = json!(air6_groups::mlo_configured(profile));
            row["mlo_ssid"] = profile["ssid"].clone();
            row["mlo_has_key"] = json!(valid_key(value(profile, "key")));
            row["mlo_bands"] = json!(bands);
            row["mlo_ap_links"] = json!(active);
            row["mlo_links"] = json!(links);
            row["mlo_unavailable"] = json!(air6_groups::mlo_eligible(db, ap));
        }
    } else if crate::air6::firmware() {
        let caps = call("mtwifi", "band", json!({})).unwrap_or(Value::Null);
        for row in profiles.as_array_mut().into_iter().flatten() {
            if let Some(band) = caps["bands"].as_array().and_then(|bands| bands.iter().find(|b| b["device"] == row["radio_id"])) {
                row["mld_capable"] = band["mld"].clone();
            }
        }
    }
    Ok(profiles)
}

fn pairing_targets(db: &Value) -> Option<[&str; 2]> {
    let ids = [backup_target(db, "2g").ok()?, backup_target(db, "5g").ok()?];
    ids.iter()
        .all(|id| {
            let ap = &db[*id];
            enabled(db, ap) == Some(true)
                && editable(value(ap, "encryption"))
                && !value(ap, "ssid").is_empty()
                && (ap["encryption"] == "none" || valid_key(value(ap, "key")))
                && !crate::extra_links::reserved_radio(db, value(ap, "device"))
        })
        .then_some(ids)
}

fn matching_bss<'a>(db: &Value, status: &'a Value, id: &str) -> Option<&'a str> {
    let ap = &db[id];
    if active(status, ap, id) != Some(true) {
        return None;
    }
    let runtime = status[value(ap, "device")]["interfaces"]
        .as_array()?
        .iter()
        .find(|row| row["section"] == id)?;
    let settings = &runtime["config"];
    let name = runtime["ifname"].as_str()?;
    (settings["ssid"] == ap["ssid"]
        && settings["encryption"] == ap["encryption"]
        && (ap["encryption"] == "none" || settings["key"] == ap["key"])
        && !name.is_empty()
        && name.len() < 16
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)))
    .then_some(name)
}

fn pairing_readback(db: &Value, status: &Value, hostapd: impl Fn(&str) -> Option<Value>) -> Value {
    let Some(ids) = pairing_targets(db) else {
        return json!({"configured":null,"running":false});
    };
    let configured = pair(db, &ids).is_some();
    let running = match ids.map(|id| matching_bss(db, status, id)) {
        [Some(a), Some(b)] if a != b => [a, b].into_iter().zip(ids).all(|(name, id)| {
            hostapd(name)
                .is_some_and(|bss| bss["status"] == "ENABLED" && bss["ssid"] == db[id]["ssid"])
        }),
        _ => false,
    };
    json!({"configured":configured,"running":running})
}

pub(crate) fn pairing_status() -> Result<Value> {
    let before = config::revision_for(config::Scope::WirelessPower)?;
    let db = call("uci", "get", json!({"config":"wireless"}))?;
    let status = call("network.wireless", "status", json!({}))?;
    let result = pairing_readback(&db["values"], &status, |name| {
        if ap_carrier(name) != Some(true) { return None; }
        call(&format!("hostapd.{name}"), "get_status", json!({})).ok()
    });
    if config::revision_for(config::Scope::WirelessPower)? != before {
        return Ok(json!({"configured":null,"running":false}));
    }
    Ok(result)
}

fn backup_target<'a>(db: &'a Value, band: &str) -> Result<&'a str> {
    let ids = aps(db)?;
    let mut peers = ids
        .into_iter()
        .filter(|id| radio(db, &db[*id])["band"] == band);
    match (peers.next(), peers.next()) {
        (Some(id), None) if matches!(band, "2g" | "5g" | "6g") => Ok(id),
        _ => Err(Error::new(
            "unsupported",
            "无法在当前设备唯一匹配备份中的主 Wi-Fi 频段。",
        )),
    }
}

pub(crate) fn backup_profiles(
    s: &config::Snapshot,
) -> Result<Option<Vec<crate::settings_backup::Wifi>>> {
    let Some(db) = s.get("wireless") else {
        return Ok(None);
    };
    let mut entries = Vec::new();
    for id in aps(db)? {
        let ap = &db[id];
        let band = value(radio(db, ap), "band");
        let security = value(ap, "encryption");
        let open = matches!(security, "none" | "owe");
        let key = if open {
            ""
        } else {
            value(ap, "key")
        };
        if !profile_security_supported(&json!(band), security)
            || !open && !valid_key(key)
        {
            return Err(Error::new(
                "unsupported",
                "主 Wi-Fi 加密方式不在 Sios 备份的支持范围。",
            ));
        }
        backup_target(db, band)?;
        let unsupported = || Error::new("unsupported", "主 Wi-Fi 的启停或广播策略不受支持。");
        entries.push(crate::settings_backup::Wifi {
            paired: ap.get("sios_pair").map(|v| v == "1"),
            band: band.into(),
            ssid: value(ap, "ssid").into(),
            security: security.into(),
            key: key.into(),
            broadcast: broadcast(ap).ok_or_else(unsupported)?,
            enabled: !profile_disabled(ap).ok_or_else(unsupported)?,
        });
    }
    Ok((!entries.is_empty()).then_some(entries))
}

pub(crate) fn restore_profiles(
    s: &config::Snapshot,
    wifi: &[crate::settings_backup::Wifi],
) -> Result<Plan> {
    let db = s
        .get("wireless")
        .ok_or_else(|| Error::new("unsupported", "当前设备没有可恢复的主 Wi-Fi 配置。"))?;
    let mut plan = Plan::default();
    let mut seen = std::collections::BTreeSet::new();
    for entry in wifi {
        let id = backup_target(db, &entry.band)?;
        let ap = &db[id];
        let radio_id = value(ap, "device");
        check_main_ssid(db, &entry.ssid)?;
        if !seen.insert(id)
            || radio(db, ap)[".type"] != "wifi-device"
            || profile_disabled(ap).is_none()
            || broadcast(ap).is_none()
            || crate::extra_links::reserved_radio(db, radio_id)
            || !profile_security_supported(&json!(entry.band), value(ap, "encryption"))
            || !profile_security_supported(&json!(entry.band), &entry.security)
            || entry.ssid.is_empty()
            || entry.ssid.len() > 32
            || entry.ssid.chars().any(char::is_control)
            || if matches!(entry.security.as_str(), "none" | "owe") {
                !entry.key.is_empty()
            } else {
                !valid_key(&entry.key)
            }
        {
            return Err(Error::new(
                "invalid_backup",
                "备份中的主 Wi-Fi 设置与当前设备不兼容。",
            ));
        }
        let mut values = json!({"ssid":entry.ssid,"encryption":entry.security,"key":entry.key,"disabled":if entry.enabled{"0"}else{"1"},"hidden":if entry.broadcast{"0"}else{"1"}});
        if let Some(paired) = entry.paired {
            values["sios_pair"] = json!(if paired { "1" } else { "0" });
        } else if ap.get("sios_pair").is_some() {
            plan.delete("wireless", id, Some("sios_pair"));
        }
        plan.set("wireless", id, values);
    }
    Ok(plan)
}

pub(crate) fn verify_config(s: &config::Snapshot, plan: &Plan) -> Result<()> {
    let db = s
        .get("wireless")
        .ok_or_else(|| Error::unavailable("无线配置"))?;
    let running = call("network.wireless", "status", json!({}))?;
    let profile = &db[air6_groups::MLO_SECTION];
    if plan.changes.iter().any(|change| matches!(change,
        config::Change::Set { package, section, .. } | config::Change::Add { package, section, .. }
        | config::Change::Delete { package, section, .. }
        if package == "wireless" && (section == air6_groups::MLO_SECTION || uses_mlo_radio(db, section)))) {
        let enabled = air6_groups::mlo_configured(profile);
        let links = air6_groups::observe_mlo(db, &running);
        let registered = running.as_object().into_iter().flatten().any(|(_, radio)| {
            radio["interfaces"].as_array().into_iter().flatten()
                .any(|entry| entry["section"] == air6_groups::MLO_SECTION)
        });
        if enabled && (links.len() < 2 || links.iter().any(|link| link["active"] != true))
            || !enabled && registered {
            return Err(Error::new("service_pending", "正在等待多链路无线网络应用设定。"));
        }
    }
    for id in aps(db)? {
        let ap = &db[id];
        if !plan.changes.iter().any(|change| {
            matches!(change,
            config::Change::Set { section, .. } | config::Change::Delete { section, .. }
                if section == id || section == value(ap, "device"))
        }) {
            continue;
        }
        let wanted = enabled(db, ap);
        if wanted.is_none() || active(&running, ap, id) != wanted {
            return Err(Error::new(
                "service_pending",
                "无线接口尚未达到预期启用状态。",
            ));
        }
        if wanted == Some(true) {
            let current = running[value(ap, "device")]["interfaces"]
                .as_array()
                .and_then(|rows| rows.iter().find(|row| row["section"] == id));
            if current.and_then(|r| r["config"]["ssid"].as_str()) != ap["ssid"].as_str() {
                return Err(Error::new(
                    "service_pending",
                    "尚未核实无线接口广播的网络名称。",
                ));
            }
            let six = radio(db, ap)["band"] == "6g" && crate::air6::uses_mac80211();
            if six || plan.changes.iter().any(|c| matches!(c, config::Change::Set { section, values, .. } if section == id && (values.get("sios_group").is_some() || values["encryption"] == "owe")) || matches!(c, config::Change::Delete { section, option: Some(key), .. } if section == id && key == "sios_group")) {
                air6_groups::verify_bss(ap, six, current.and_then(|r|r["ifname"].as_str()).unwrap_or(""))?;
            }
            let device = value(ap, "device");
            let radio_changed = plan.changes.iter().any(|change| matches!(change,
                config::Change::Set { package, section, values }
                if package == "wireless" && section == device && (values.get("htmode").is_some() ||
                    crate::air6::uses_mac80211() && values.get("country").is_some())));
            if crate::air6::firmware() && radio_changed {
                crate::wifi_radio::verify_air6_ap(db, id, device,
                    current.and_then(|row| row["ifname"].as_str()).unwrap_or(""))?;
            }
        }
    }
    Ok(())
}
pub fn power_read(session: &str) -> Result<Value> {
    let mut allowed = true;
    for method in ["config_submit", "config_status"] {
        if !crate::maintenance::permit(session, "ubus", "sios", method)? {
            allowed = false;
            break;
        }
    }
    Ok(json!({"allowed":allowed,"profiles":read_for(config::Scope::WirelessPower)?}))
}
fn read_for(scope: config::Scope) -> Result<Value> {
    let before = config::revision_for(scope)?;
    let db = call("uci", "get", json!({"config":"wireless"}))?;
    let status = call("network.wireless", "status", json!({})).unwrap_or_default();
    if config::revision_for(scope)? != before {
        return Err(Error::new("conflict", "读取期间无线配置已变化，请重试。"));
    }
    let mut report = describe(&db["values"], &status, &before)?;
    if crate::air6::uses_mac80211() {
        annotate_ap_states(&mut report, &status, || call("hostapd", "status", json!({})).ok());
    }
    Ok(report)
}

fn annotate_ap_states(report: &mut Value, status: &Value, host: impl FnOnce() -> Option<Value>) {
    if let Some(rows) = report.as_array_mut()
        && rows.iter().any(|r| r["enabled"] == true && r["active"] != true)
        && let Some(host) = host()
    {
        for row in rows {
            annotate_ap_startup(row, status, &host);
        }
    }
}

fn annotate_ap_startup(row: &mut Value, status: &Value, host: &Value) {
    if row["enabled"] != true || row["active"] == true { return; }
    let (Some(id), Some(section)) = (row["radio_id"].as_str(), row["section"].as_str()) else { return };
    let iface = status[id]["interfaces"].as_array().into_iter().flatten()
        .find(|r| r["section"] == section).and_then(|r| r["ifname"].as_str());
    let Some(iface) = iface else { return };
    if let Some(state @ ("DFS" | "ACS" | "COUNTRY_UPDATE" | "HT_SCAN")) =
        host["interfaces"][iface]["state"].as_str()
    {
        row["startup"] = json!(state);
    }
}

#[test]
fn jp_wait_is_scoped_to_the_inactive_bss() {
    let status = json!({"r":{"interfaces":[{"section":"wifi2","ifname":"phy0.1-ap0"}]}});
    let profile = json!({"enabled":true,"active":false,"section":"wifi2","radio_id":"r"});
    for state in ["ACS", "DFS", "COUNTRY_UPDATE", "HT_SCAN", "ENABLED", "DISABLED"] {
        let host = json!({"interfaces":{"phy0.1-ap0":{"state":state}}});
        let mut report = json!([profile.clone()]);
        annotate_ap_states(&mut report, &status, || Some(host.clone()));
        assert_eq!(report[0]["startup"].as_str(), (!matches!(state, "ENABLED" | "DISABLED")).then_some(state));
        for key in ["section", "active", "enabled"] {
            let mut row = profile.clone();
            row[key] = json!(key == "active");
            annotate_ap_startup(&mut row, &status, &host);
            assert!(row.get("startup").is_none());
        }
    }
}

fn six_security(row: &Value, changes: &mut Value) -> Result<()> {
    changes["ieee80211w"] = json!("2");
    if changes["encryption"] == "sae" {
        let key = changes["key"].as_str().unwrap_or_else(|| value(row, "key"));
        if !valid_key(key) {
            return Err(Error::new("invalid_input", "请为 6 GHz WPA3 设置 8 至 63 字节的密码。"));
        }
        // Preserve hostapd's default and H2E-capable settings. Repair legacy hunting-only SAE.
        if row.get("sae_pwe").is_some() && !matches!(value(row, "sae_pwe"), "1" | "2") {
            changes["sae_pwe"] = json!("1");
        }
    }
    Ok(())
}

fn valid_key(key: &str) -> bool {
    (8..=63).contains(&key.len()) && !key.chars().any(char::is_control)
}
pub(crate) fn band_group(db: &Value) -> Option<&'static str> {
    air6_groups::mode(db)
}

pub(crate) fn require_independent_bands(db: &Value) -> Result<()> {
    if let Some(mode) = band_group(db) {
        return Err(Error::new("conflict", if mode == "tri" {
            "请先关闭三频合一，再单独设置 Wi-Fi。"
        } else { "请先关闭双频合一，再单独设置 Wi-Fi。" }));
    }
    Ok(())
}

pub(crate) fn independent_six(db: &Value, device: &str) -> bool {
    db[device][".type"] == "wifi-device" && db[device]["band"] == "6g"
        && band_group(db) == Some("dual")
        && !db.as_object().into_iter().flatten().any(|(_, ap)| {
            ap["device"] == device && matches!(ap["sios_group"].as_str(), Some("dual" | "tri"))
        })
}

pub fn power_plan(args: &Value, db: &Value) -> Result<Plan> {
    power_with_radio(args, db, None)
}

fn power_with_radio(args: &Value, db: &Value, request: Option<&Value>) -> Result<Plan> {
    if !independent_six(db, value(&db[string(args, "section")?], "device")) {
        require_independent_bands(db)?;
    }
    let id = string(args, "section")?;
    let want = args["enabled"]
        .as_bool()
        .ok_or_else(|| Error::new("invalid_input", "网络启用状态无效。"))?;
    if args.as_object().is_none_or(|v| v.len() != 2) || !aps(db)?.contains(&id) {
        return Err(Error::new("unsupported", "只能调整选定的主 LAN 无线网络。"));
    }
    let ap = &db[id];
    if want && crate::extra_links::reserved_radio(db, value(ap, "device")) {
        return Err(Error::new(
            "unsupported",
            "该频段正用于 Wi-Fi 中继，请先断开中继或切换频段。",
        ));
    }
    let radio = radio(db, ap);
    let native_six = crate::air6::uses_mac80211() && radio["band"] == "6g";
    if want && native_six && cn_blocks_six(radio) {
        return Err(Error::new("unsupported", "中国大陆地区停用 6 GHz。"));
    }
    if want && native_six && enabled(db, ap) != Some(true) {
        crate::wifi_radio::check_six_start(value(ap, "device"), db, request)?;
    }
    let start_radio = want && native_six && flag(&radio["disabled"]) == Some(true);
    if radio[".type"] != "wifi-device"
        || !start_radio && flag(&radio["disabled"]) != Some(false)
        || profile_disabled(ap).is_none()
    {
        return Err(Error::new(
            "unsupported",
            "无线电未启用或接口配置无法确认。",
        ));
    }
    let mut plan = Plan::default();
    if start_radio {
        plan.set("wireless", value(ap, "device"), json!({"disabled":"0"}));
    }
    let band = match radio["band"].as_str() {
        Some("2g") => "2.4 GHz",
        Some("5g") => "5 GHz",
        Some("6g") => "6 GHz",
        _ => id,
    };
    let label = value(ap, "ssid");
    if profile_disabled(ap) == Some(want) {
        plan.set("wireless", id, json!({"disabled":if want{"0"}else{"1"}}));
    }
    plan.summary.push(format!(
        "{} {band} 的主网络「{label}」。",
        if want { "启用" } else { "停用" }
    ));
    if !want {
        plan.summary
            .push("连接此网络的设备会断开。请先确认可通过网线或其他 Wi-Fi 管理路由器。".into());
    }
    Ok(plan)
}
// Apply both onboarding profiles in the same transaction, even when they
// currently share credentials. The normal single-profile editor still
// propagates changes to a paired profile.
fn setup_plan(args: &Value, db: &Value) -> Result<Plan> {
    let invalid = || Error::new("invalid_input", "请核对主 Wi-Fi 频段及配置。");
    let profiles = args["profiles"].as_array().ok_or_else(invalid)?;
    let unified = args["unified"].as_bool().ok_or_else(invalid)?;
    if !(1..=2).contains(&profiles.len()) || unified && profiles.len() != 2 {
        return Err(invalid());
    }
    let ids = aps(db)?;
    let paired = pair(db, &ids);
    if paired.is_some() && profiles.len() != 2 {
        return Err(Error::new(
            "conflict",
            "请同时提交两个已合一的 Wi-Fi 频段。",
        ));
    }
    let mut plan = Plan::default();
    let mut bands = std::collections::HashSet::new();
    let mut names = Vec::new();
    let mut credentials = Vec::new();
    for profile in profiles {
        let id = string(profile, "section")?;
        let ap = &db[id];
        let device = radio(db, ap);
        let band = value(device, "band");
        if !matches!(band, "2g" | "5g")
            || backup_target(db, band).ok() != Some(id)
            || !bands.insert(band)
            || device[".type"] != "wifi-device"
            || crate::extra_links::reserved_radio(db, value(ap, "device"))
            || unified && enabled(db, ap) != Some(true)
        {
            return Err(invalid());
        }
        if revision(ap) != string(profile, "revision")? {
            return Err(Error::new("conflict", "无线配置已变化，请刷新后再试。"));
        }
        let ssid = string(profile, "ssid")?;
        check_main_ssid(db, ssid)?;
        let security = string(profile, "security")?;
        let key = string(profile, "key")?;
        let previous = value(ap, "encryption");
        if ssid.trim().is_empty()
            || ssid.len() > 32
            || ssid.chars().any(char::is_control)
            || security == "none"
            || !profile_security_supported(&device["band"], security)
            || !profile_security_supported(&device["band"], previous)
        {
            return Err(invalid());
        }
        if (!key.is_empty() && !valid_key(key))
            || key.is_empty() && (security != previous || unified && paired.is_none())
        {
            return Err(Error::new(
                "invalid_input",
                "请设置 8 至 63 字节的 Wi-Fi 密码。",
            ));
        }
        let mut changes = json!({"ssid":ssid,"encryption":security});
        if !key.is_empty() {
            changes["key"] = json!(key);
        }
        changes["sios_pair"] = json!(if unified { "1" } else { "0" });
        plan.set("wireless", id, changes);
        names.push(ssid);
        credentials.push((security, key));
        let label = if band == "2g" { "2.4 GHz" } else { "5 GHz" };
        plan.summary.push(format!("{label} Wi-Fi：{ssid}"));
    }
    if let [first, second] = names.as_slice()
        && ((*first == *second) != unified || unified && credentials[0] != credentials[1])
    {
        return Err(Error::new(
            "invalid_input",
            "双频合一时使用同一组名称和密码，分开设置时使用不同名称。",
        ));
    }
    plan.summary
        .push("无线连接可能短暂中断，请使用设置后的 Wi-Fi 重新连接。".into());
    Ok(plan)
}

pub fn plan(args: &Value, db: &Value) -> Result<Plan> {
    if crate::air6::firmware() && (args.get("mlo_enabled").is_some() || args.get("band_group").is_some()) {
        return air6_groups::band_settings(args, db);
    }
    if args.get("profiles").is_some() || !independent_six(db, value(&db[string(args, "section")?], "device")) {
        require_independent_bands(db)?;
    }
    if args.get("profiles").is_some() {
        return setup_plan(args, db);
    }
    let id = string(args, "section")?;
    let ssid = string(args, "ssid")?;
    let security = string(args, "security")?;
    let key = string(args, "key")?;
    let ids = aps(db)?;
    let ap = &db[id];
    let previous = value(ap, "encryption");
    let band = &radio(db, ap)["band"];
    if !ids.contains(&id)
        || revision(ap) != string(args, "revision")?
        || radio(db, ap)[".type"] != "wifi-device"
    {
        return Err(Error::new("conflict", "无线配置已变化，请刷新后再试。"));
    }
    if ssid.is_empty()
        || ssid.len() > 32
        || ssid.chars().any(char::is_control)
        || !profile_security_supported(band, security)
        || !profile_security_supported(band, previous)
    {
        return Err(Error::new("invalid_input", "请核对 Wi-Fi 名称与加密方式。"));
    }
    check_main_ssid(db, ssid)?;
    let passwordless = matches!(security, "none" | "owe");
    if !passwordless
        && (!key.is_empty() && !valid_key(key) || key.is_empty() && security != previous)
    {
        return Err(Error::new(
            "invalid_input",
            "为新加密方式设置 8 至 63 字节的密码。",
        ));
    }
    let peer = pair(db, &ids).and_then(|(a, b)| {
        if id == a {
            Some(b)
        } else if id == b {
            Some(a)
        } else {
            None
        }
    });
    if peer.is_some_and(|p| !profile_security_supported(&radio(db, &db[p])["band"], security)) {
        return Err(Error::new("invalid_input", "两个频段必须支持同一种加密方式。"));
    }
    if peer.map(|p| revision(&db[p])).as_deref().unwrap_or("")
        != args["peer_revision"].as_str().unwrap_or("")
        || peer.is_none() && args.get("peer_broadcast").is_some()
    {
        return Err(Error::new("conflict", "双频配置已变化，请刷新后再试。"));
    }
    let mut plan = Plan {
        summary: vec![format!("Wi-Fi 名称：{ssid}"), format!("加密：{security}")],
        ..Plan::default()
    };
    for (target, field) in
        std::iter::once((id, "broadcast")).chain(peer.map(|p| (p, "peer_broadcast")))
    {
        let row = &db[target];
        let mut changes = json!({"ssid":ssid,"encryption":security});
        if peer.is_none() && matches!(band.as_str(), Some("2g" | "5g"))
            && (row["ssid"] != ssid || row["encryption"] != security || !key.is_empty())
        {
            changes["sios_pair"] = json!("0");
        }
        if passwordless {
            // An empty string sent to ubus does not create a missing option.
            // Delete any old key explicitly when switching to an open network.
            if row.get("key").is_some() {
                plan.delete("wireless", target, Some("key"));
            }
        } else if !key.is_empty() {
            changes["key"] = json!(key);
        }
        if band == "6g" && crate::air6::firmware() {
            six_security(row, &mut changes)?;
        } else if security == "owe" && (value(row, "encryption") != "owe"
                || row["ieee80211w"].as_str().is_some_and(|pmf| pmf != "2"))
        {
            changes["ieee80211w"] = json!("2");
        } else if security != "owe" && value(row, "encryption") == "owe" && row["ieee80211w"] == "2" {
            plan.delete("wireless", target, Some("ieee80211w"));
        }
        if let Some(request) = args.get(field) {
            let wanted = request
                .as_bool()
                .ok_or_else(|| Error::new("invalid_input", "SSID 广播状态无效。"))?;
            let current = broadcast(row).ok_or_else(|| {
                Error::new("unsupported", "当前 SSID 广播策略需在高级无线设置中编辑。")
            })?;
            if current != wanted {
                changes["hidden"] = json!(if wanted { "0" } else { "1" });
                let band = match radio(db, row)["band"].as_str() {
                    Some("2g") => "2.4 GHz",
                    Some("5g") => "5 GHz",
                    Some(b) => b,
                    None => target,
                };
                plan.summary.push(format!(
                    "{band} 名称广播：{}",
                    if wanted { "开启" } else { "关闭" }
                ));
            }
        }
        plan.set("wireless", target, changes);
    }
    if args.get("air6_radio").is_some() || args.get("enabled").is_some() {
        if !crate::air6::firmware() {
            return Err(crate::air6::unsupported());
        }
        let selected = args.get("power_section").and_then(Value::as_str).unwrap_or(id);
        if selected != id && peer != Some(selected) {
            return Err(Error::new("invalid_input", "无线设置与频段不匹配。"));
        }
        let device = value(&db[selected], "device");
        if crate::extra_links::reserved_radio(db, device) {
            return Err(Error::new("unsupported", "该频段正用于 Wi-Fi 中继。"));
        }
        if let Some(wanted) = args.get("enabled") {
            let mut power = power_with_radio(&json!({"section":selected,"enabled":wanted}), db, args.get("air6_radio"))?;
            plan.changes.append(&mut power.changes);
            plan.summary.append(&mut power.summary);
        }
        if let Some(request) = args.get("air6_radio") {
            if request["radio"] != device {
                return Err(Error::new("invalid_input", "无线设置与频段不匹配。"));
            }
            let mut radio = crate::wifi_radio::plan(request, db)?;
            plan.changes.append(&mut radio.changes);
            plan.summary.append(&mut radio.summary);
        }
    }
    plan.summary
        .push("无线连接可能短暂中断，重新连接后查看应用结果。".into());
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Value {
        let mut db = json!({"r2":{".type":"wifi-device","band":"2g"},"r5":{".type":"wifi-device","band":"5g"},
            "main":{".type":"wifi-iface","device":"r2","mode":"ap","network":["lan"],"ssid":"Home","encryption":"psk2","key":"secret-fixture"}});
        db["other"] = db["main"].clone();
        db["other"]["device"] = json!("r5");
        db["other"]["hidden"] = json!("1");
        db["guest"] = db["main"].clone();
        db["guest"]["network"] = json!("guest");
        db
    }
    fn edit(db: &Value) -> Value {
        json!({"section":"main","ssid":"Home","security":"psk2","key":"","revision":revision(&db["main"]),"peer_revision":revision(&db["other"])})
    }
    #[test]
    fn first_setup_updates_both_bands_and_leaves_guest_and_radio_options_alone() {
        let db = config();
        let mut args = json!({"unified":false,"profiles":[
            {"section":"main","revision":revision(&db["main"]),"ssid":"Home 24","security":"psk2","key":""},
            {"section":"other","revision":revision(&db["other"]),"ssid":"Home 5","security":"psk2","key":""}
        ]});
        let expected = plan(&args, &db)
            .unwrap()
            .expected(&[("wireless".to_owned(), db.clone())].into_iter().collect())
            .unwrap();
        assert_eq!(expected["wireless"]["main"]["ssid"], "Home 24");
        assert_eq!(expected["wireless"]["other"]["ssid"], "Home 5");
        assert_eq!(expected["wireless"]["other"]["key"], db["other"]["key"]);
        assert_eq!(
            expected["wireless"]["other"]["hidden"],
            db["other"]["hidden"]
        );
        assert_eq!(expected["wireless"]["guest"], db["guest"]);
        args["unified"] = json!(true);
        args["profiles"][1]["ssid"] = json!("Home 24");
        assert!(plan(&args, &expected["wireless"]).is_err());
        args["profiles"][0]["revision"] = json!(revision(&expected["wireless"]["main"]));
        args["profiles"][1]["revision"] = json!(revision(&expected["wireless"]["other"]));
        assert!(plan(&args, &expected["wireless"]).is_err());
        args["profiles"][0]["key"] = json!("shared-fixture");
        args["profiles"][1]["key"] = json!("shared-fixture");
        assert!(plan(&args, &expected["wireless"]).is_ok());
        args["profiles"][1]["section"] = json!("guest");
        assert!(plan(&args, &expected["wireless"]).is_err());
    }
    #[test]
    fn pairing_is_verified_only_with_two_current_running_bsses() {
        let mut db = config();
        let mut runtime = json!({});
        for (radio, id, name) in [("r2", "main", "phy0-ap0"), ("r5", "other", "phy1-ap0")] {
            runtime[radio] = json!({"up":true,"interfaces":[{"section":id,"ifname":name,
                "config":{"ssid":db[id]["ssid"],"encryption":db[id]["encryption"],"key":db[id]["key"]}}]});
        }
        let hostapd = |_: &str| Some(json!({"status":"ENABLED","ssid":"Home"}));
        assert_eq!(
            pairing_readback(&db, &runtime, hostapd),
            json!({"configured":true,"running":true})
        );
        for rejected in [
            None,
            Some(json!({"status":"ENABLED","ssid":"Old name"})),
            Some(json!({"status":"DISABLED","ssid":"Home"})),
        ] {
            let result = pairing_readback(&db, &runtime, |name| {
                if name == "phy1-ap0" {
                    rejected.clone()
                } else {
                    hostapd(name)
                }
            });
            assert_eq!(result, json!({"configured":true,"running":false}));
        }
        runtime["r5"]["interfaces"][0]["config"]["key"] = json!("old-credential");
        assert_eq!(
            pairing_readback(&db, &runtime, hostapd),
            json!({"configured":true,"running":false})
        );
        db["other"]["key"] = json!("old-credential");
        assert_eq!(
            pairing_readback(&db, &runtime, hostapd),
            json!({"configured":false,"running":true})
        );
        runtime["r5"]["pending"] = json!(true);
        assert_eq!(
            pairing_readback(&db, &runtime, hostapd),
            json!({"configured":false,"running":false})
        );
        db["other"]["disabled"] = json!("1");
        assert_eq!(
            pairing_readback(&db, &runtime, |_| panic!("unusable profile")),
            json!({"configured":null,"running":false})
        );
    }
    #[test]
    fn missing_wireless_is_omitted_from_backup_and_rejected_on_restore() {
        let s = config::Snapshot::new();
        assert!(backup_profiles(&s).unwrap().is_none());
        let profile = crate::settings_backup::Wifi {
            paired: None,
            band: "5g".into(),
            ssid: "Fixture".into(),
            security: "none".into(),
            key: String::new(),
            enabled: true,
            broadcast: true,
        };
        let error = restore_profiles(&s, &[profile]).err().unwrap();
        assert_eq!(serde_json::to_value(error).unwrap()["code"], "unsupported");
    }
    #[test]
    fn six_security_repairs_legacy_sae_without_replacing_keys() {
        let mut row = json!({"sae_pwe":"0","key":"test-pass"});
        let mut changes = json!({"encryption":"sae"});
        six_security(&row, &mut changes).unwrap();
        assert_eq!(changes, json!({"encryption":"sae","ieee80211w":"2","sae_pwe":"1"}));
        for setting in ["1","2"] {
            row["sae_pwe"] = json!(setting);
            let mut changes = json!({"encryption":"sae"});
            six_security(&row, &mut changes).unwrap();
            assert!(changes.get("sae_pwe").is_none());
        }
        assert!(six_security(&json!({}), &mut json!({"encryption":"sae"})).is_err());
        assert!(six_security(&json!({}), &mut json!({"encryption":"sae","key":"new-pass"})).is_ok());
        let mut owe = json!({"encryption":"owe"});
        six_security(&json!({}), &mut owe).unwrap();
        assert_eq!(owe, json!({"encryption":"owe","ieee80211w":"2"}));
    }
    #[test]
    fn independent_six_cannot_be_renamed_to_active_mld() {
        let mut db = config();
        db["r6"] = json!({".type":"wifi-device","band":"6g"});
        db["six"] = json!({".type":"wifi-iface","device":"r6","mode":"ap","network":"lan",
            "ssid":"Six","encryption":"sae","key":"six-test-key","ieee80211w":"2"});
        db[air6_groups::MLO_SECTION] = json!({".type":"wifi-iface","device":["r2","r5","r6"],
            "mode":"ap","network":"lan","mlo":"1","ssid":"Joined"});
        let mut request = json!({"section":"six","ssid":"Joined","security":"sae","key":"",
            "revision":revision(&db["six"])});
        assert!(plan(&request,&db).is_err());
        request["ssid"] = json!("Independent");
        assert!(plan(&request,&db).is_ok());
    }
    #[test]
    fn wifi_key_is_validated_in_bytes() {
        assert!(!valid_key("1234567"));
        assert!(valid_key("12345678"));
        assert!(!valid_key("1234\n5678"));
        assert!(!valid_key(&"中".repeat(22)));
    }
    #[test]
    fn open_profile_edit_leaves_no_empty_or_obsolete_key_option() {
        let mut db = config();
        db.as_object_mut().unwrap().remove("other");
        let mut args = edit(&db);
        args["peer_revision"] = json!("");
        args["security"] = json!("none");
        let snapshot = [("wireless".into(), db.clone())].into();
        let after = plan(&args, &db).unwrap().expected(&snapshot).unwrap();
        assert!(after["wireless"]["main"].get("key").is_none());

        db["main"] = after["wireless"]["main"].clone();
        args["revision"] = json!(revision(&db["main"]));
        args["ssid"] = json!("New open network");
        let snapshot = [("wireless".into(), db.clone())].into();
        let after = plan(&args, &db).unwrap().expected(&snapshot).unwrap();
        assert!(after["wireless"]["main"].get("key").is_none());
    }

    #[test]
    fn six_ghz_personal_profiles_preserve_sae_and_foreign_profiles() {
        let mut db = config();
        db["r2"]["band"] = json!("6g");
        db["main"]["encryption"] = json!("sae");
        let mut args = edit(&db);
        args["peer_revision"] = json!("");
        args["ssid"] = json!("Studio");
        args["security"] = json!("sae");
        let snapshot = [("wireless".into(), db.clone())].into();
        let after = plan(&args, &db).unwrap().expected(&snapshot).unwrap();
        let mut expected = db.clone();
        expected["main"]["ssid"] = json!("Studio");
        assert_eq!(after["wireless"], expected);
        for mode in ["none", "psk2", "sae-mixed", "owe", "wpa3"] {
            args["security"] = json!(mode);
            assert!(plan(&args, &db).is_err());
            let mut custom = db.clone();
            custom["main"]["encryption"] = json!(mode);
            args["security"] = json!("sae");
            args["revision"] = json!(revision(&custom["main"]));
            assert!(plan(&args, &custom).is_err());
            let rows = describe(&custom, &Value::Null, "rev").unwrap();
            assert_eq!(
                rows.as_array()
                    .unwrap()
                    .iter()
                    .find(|r| r["section"] == "main")
                    .unwrap()["editable"],
                false
            );
            args["revision"] = json!(revision(&db["main"]));
        }
    }
    #[test]
    fn power_touches_one_ap_only_and_can_restore_it() {
        let db = config();
        let args = |on| json!({"section":"main","enabled":on});
        let snap = |v: Value| [("wireless".into(), v)].into();
        let off = power_plan(&args(false), &db)
            .unwrap()
            .expected(&snap(db.clone()))
            .unwrap();
        let mut expected = db.clone();
        expected["main"]["disabled"] = json!("1");
        assert_eq!(off["wireless"], expected);
        assert!(
            power_plan(&args(false), &expected)
                .unwrap()
                .changes
                .is_empty()
        );
        let on = power_plan(&args(true), &expected)
            .unwrap()
            .expected(&off)
            .unwrap();
        expected["main"]["disabled"] = json!("0");
        assert_eq!(on["wireless"], expected);
        for bad in [
            json!({"section":"guest","enabled":true}),
            json!({"section":"r2","enabled":true}),
            json!({"section":"main","enabled":"false"}),
            json!({"section":"main","enabled":true,"key":"other"}),
        ] {
            assert!(power_plan(&bad, &db).is_err());
        }
        for (section, val) in [("main", "custom"), ("r2", "1"), ("r2", "custom")] {
            let mut changed = db.clone();
            changed[section]["disabled"] = json!(val);
            assert!(power_plan(&args(true), &changed).is_err());
        }
    }
    #[test]
    fn firmware_default_power_flag_is_not_overridden() {
        let mut db = config();
        db["main"]["default_disabled"] = json!("1");
        let args = json!({"section":"main", "enabled":true});
        assert!(power_plan(&args, &db).is_err());
        let profiles = describe(&db, &Value::Null, "rev").unwrap();
        let row = profiles
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["section"] == "main")
            .unwrap();
        assert!(row["profile_enabled"].is_null());
        assert!(row["active"].is_null());
    }
    #[test]
    fn reports_only_the_matching_interface_and_known_runtime() {
        let db = config();
        let mut status = json!({"r2":{"up":true,"interfaces":[{"section":"guest","ifname":"wlan2"}]},"r5":{"up":true,"interfaces":[{"section":"other","ifname":"wlan1"}]}});
        let rows = describe(&db, &status, "cfg").unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 2);
        assert_eq!(rows[0]["active"], false);
        assert_eq!(rows[1]["active"], true);
        assert_eq!(rows[1]["broadcast"], false);
        assert!(!rows.to_string().contains("secret-fixture"));
        status["r5"]["pending"] = json!(true);
        assert_eq!(active(&status, &db["other"], "other"), None);
        for interfaces in [
            Value::Null,
            json!([{"ifname":"x"}]),
            json!([{"section":"main"}]),
        ] {
            status["r2"]["interfaces"] = interfaces;
            assert_eq!(active(&status, &db["main"], "main"), None);
        }
    }
    #[test]
    fn independent_rename_does_not_link_equal_credentials() {
        let mut db = config();
        db["main"]["ssid"] = json!("Different");
        let mut args = edit(&db);
        args["peer_revision"] = json!("");
        let result = plan(&args, &db).unwrap()
            .expected(&[("wireless".into(), db.clone())].into()).unwrap();
        let next = &result["wireless"];
        assert_eq!(next["other"], db["other"]);
        assert_eq!(next["main"]["ssid"], next["other"]["ssid"]);
        assert!(pair(next, &aps(next).unwrap()).is_none());
        let saved = backup_profiles(&result).unwrap().unwrap();
        let dst = [("wireless".into(), config())].into();
        let restored = restore_profiles(&dst, &saved).unwrap().expected(&dst).unwrap();
        let restored = &restored["wireless"];
        assert!(pair(restored, &aps(restored).unwrap()).is_none());
        let mut again = edit(next);
        again["peer_revision"] = json!("");
        again["ssid"] = json!("Only 2g");
        let result = plan(&again, next).unwrap()
            .expected(&[("wireless".into(), next.clone())].into()).unwrap();
        assert_eq!(result["wireless"]["other"], db["other"]);
    }

    #[test]
    fn broadcast_preserves_peer_credentials_and_foreign_interfaces() {
        let db = config();
        let mut args = edit(&db);
        args["broadcast"] = json!(false);
        let changes = plan(&args, &db).unwrap();
        assert!(
            changes
                .summary
                .iter()
                .any(|s| s.contains("2.4 GHz 名称广播：关闭"))
        );
        let after = changes
            .expected(&[("wireless".into(), db.clone())].into())
            .unwrap();
        let result = &after["wireless"];
        assert_eq!(result["guest"], db["guest"]);
        assert_eq!(result["other"], db["other"]);
        assert_eq!(result["main"]["hidden"], "1");
        assert_eq!(result["main"]["key"], db["main"]["key"]);
        args["peer_broadcast"] = json!("false");
        assert!(plan(&args, &db).is_err());
        args["section"] = json!("guest");
        assert!(plan(&args, &db).is_err());
    }
    #[test]
    fn preserve_custom_hidden_modes_and_reject_obsolete_pairs() {
        let mut db = config();
        db["other"]["hidden"] = json!("2");
        let mut args = edit(&db);
        assert!(plan(&args, &db).is_ok());
        assert_eq!(broadcast(&db["other"]), None);
        args["peer_broadcast"] = json!(true);
        assert!(plan(&args, &db).is_err());
        db["other"]["key"] = json!("changed-key");
        assert!(plan(&args, &db).is_err());
    }
}
