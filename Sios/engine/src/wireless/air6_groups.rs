use super::*;

const FIELDS: [&str; 4] = ["ssid", "encryption", "key", "ieee80211w"];
const ORIGINAL: &str = "sios_group_original";

pub(super) const MLO_SECTION: &str = "sios_air6_mlo";

const MLO_IFNAME: &str = "sios-mld";

pub(super) fn mlo_devices(profile: &Value) -> impl Iterator<Item = &str> {
    profile["device"].as_array().into_iter().flatten().filter_map(Value::as_str)
}

pub(super) fn mlo_configured(profile: &Value) -> bool {
    profile[".type"] == "wifi-iface" && profile["mlo"] == "1" && profile["disabled"] != "1"
}

fn mlo_netdev<'a>(status: &'a Value, device: &str) -> Option<&'a str> {
    status[device]["interfaces"].as_array()?.iter()
        .find(|entry| entry["section"] == MLO_SECTION)
        .and_then(|entry| entry["ifname"].as_str())
        .filter(|name| crate::platform::valid_ifname(name))
}

fn radio_link<'a>(radio: &Value, link: &Value, bss: &'a Value) -> Option<&'a Value> {
    // hostapd status is keyed by radio index. The over-the-air link ID is separate.
    let addr = link["macaddr"].as_str().filter(|v| !v.is_empty());
    let idx = value(radio, "radio").parse::<u64>().ok()?;
    let mut rows = bss["links"].as_array()?.iter().filter(|entry| match addr {
        Some(mac) => entry["bssid"].as_str().is_some_and(|x| x.eq_ignore_ascii_case(mac)),
        None => entry["link_id"].as_u64() == Some(idx),
    });
    let row = rows.next()?;
    let freq = row["freq"].as_u64()?;
    let valid = match value(radio,"band") {
        "2g" => (2412..=2484).contains(&freq),
        "5g" => (4900..=5895).contains(&freq),
        "6g" => (5935..=7115).contains(&freq),
        _ => false,
    };
    (valid && rows.next().is_none()).then_some(row)
}

fn mlo_links(db: &Value, netifd: &Value, hostapd: &Value, bss: &Value, ifname: Option<&str>) -> Vec<Value> {
    mlo_devices(&db[MLO_SECTION]).map(|device| {
        let radio = &db[device];
        let matching = ifname.is_some() && mlo_netdev(netifd, device) == ifname;
        let id = value(radio, "radio");
        let link = &hostapd["interfaces"][ifname.unwrap_or("")]["links"][id];
        let frequency = radio_link(radio, link, bss)
            .and_then(|entry| entry["freq"].as_u64()).filter(|frequency| *frequency > 0);
        let ready = matching && netifd[device]["up"] == true && netifd[device]["pending"] != true
            && link["running"] == true && link["state"] == "ENABLED" && link["pending"] != true && frequency.is_some();
        json!({"band": radio["band"], "active": ready,
            "state": if matching { link["state"].as_str() } else { None },
            "frequencyMHz": if ready { frequency } else { None }})
    }).collect()
}

pub(super) fn observe_mlo(db: &Value, netifd: &Value) -> Vec<Value> {
    let profile = &db[MLO_SECTION];
    if !mlo_configured(profile) {
        return Vec::new();
    }
    let ifname = mlo_devices(profile).find_map(|device| mlo_netdev(netifd, device));
    let hostapd = ifname.and_then(|_| call("hostapd", "status", json!({})).ok()).unwrap_or_default();
    let bss = ifname.and_then(|name| call(&format!("hostapd.{name}"), "get_status", json!({})).ok())
        .filter(|data| data["ssid"] == profile["ssid"]).unwrap_or_default();
    mlo_links(db, netifd, &hostapd, &bss, ifname)
}

pub(super) fn mlo_eligible(db: &Value, ap: &Value) -> Option<&'static str> {
    let device = value(ap, "device");
    let radio = &db[device];
    if cn_blocks_six(radio) {
        return Some("当前地区停用 6 GHz");
    }
    if crate::extra_links::reserved_radio(db, device) {
        return Some("此频段正在用于 Wi-Fi 中继");
    }
    if flag(&radio["disabled"]) != Some(false) {
        return Some("请先启用该无线电");
    }
    if radio["type"] != "mac80211" || value(radio, "path").is_empty()
        || value(radio, "radio").parse::<u8>().ok().filter(|index| *index < 3).is_none() {
        return Some("未找到 Air 6 对应的无线电");
    }
    if !value(radio, "htmode").starts_with("EHT") {
        return Some("请将该频段设为 Wi-Fi 7");
    }
    None
}

pub(super) fn mode(db: &Value) -> Option<&'static str> {
    let members = aps(db).unwrap_or_default();
    if members.iter().any(|id| db[*id]["sios_group"] == "tri") {
        Some("tri")
    } else if members.iter().any(|id| db[*id]["sios_group"] == "dual") {
        Some("dual")
    } else {
        None
    }
}

fn mlo_bands(combination: &str) -> Option<&'static [&'static str]> {
    Some(match combination {
        "2g-5g" => &["2g", "5g"],
        "2g-6g" => &["2g", "6g"],
        "5g-6g" => &["5g", "6g"],
        "2g-5g-6g" => &["2g", "5g", "6g"],
        _ => return None,
    })
}

pub(super) fn band_settings(args: &Value, db: &Value) -> Result<Plan> {
    let mlo = args.get("mlo_enabled").is_some();
    let bands: &[&str] = if mlo && args["mlo_enabled"] == true {
        mlo_bands(value(args, "mlo_bands")).unwrap_or_default()
    } else if !mlo {
        match value(args, "band_group") {
            "dual" => &["2g", "5g"],
            "tri" => &["2g", "5g", "6g"],
            _ => &[],
        }
    } else { &[] };
    let mut radios = crate::wifi_radio::plan_band_settings(&args["radios"], db, bands, mlo)?;
    let mut proposed = db.clone();
    for change in &radios.changes {
        if let config::Change::Set { section, values, .. } = change {
            proposed[section]["htmode"] = values["htmode"].clone();
            proposed[section]["channel"] = values["channel"].clone();
        }
    }
    let mut plan = if mlo { plan_mlo(args, &proposed)? } else { plan_group(args, &proposed)? };
    plan.changes.append(&mut radios.changes);
    plan.summary.append(&mut radios.summary);
    Ok(plan)
}

pub(super) fn plan_mlo(args: &Value, db: &Value) -> Result<Plan> {
    if !crate::air6::uses_mac80211() {
        return Err(Error::new("unsupported", "此设备不支持原生 MLO。"));
    }
    plan_native_mlo(args, db)
}

fn plan_native_mlo(args: &Value, db: &Value) -> Result<Plan> {
    let enabled = args["mlo_enabled"].as_bool()
        .ok_or_else(|| Error::new("invalid_input", "请选择是否启用 MLO。"))?;
    let old = &db[MLO_SECTION];
    if !old.is_null() && (old[".type"] != "wifi-iface" || old["mlo"] != "1") {
        return Err(Error::new("conflict", "MLO 配置名称已被其他无线网络占用。"));
    }
    let mut plan = Plan::default();
    if !enabled {
        if !old.is_null() { plan.delete("wireless", MLO_SECTION, None); }
        plan.summary.push("关闭 MLO 网络".into());
        return Ok(plan);
    }
    let bands = mlo_bands(value(args, "mlo_bands"))
        .ok_or_else(|| Error::new("invalid_input", "请选择 MLO 链路频段。"))?;
    let ssid = string(args, "mlo_ssid")?;
    let key = value(args, "mlo_key");
    let key = if key.is_empty() { value(old, "key") } else { key };
    if ssid.trim().is_empty() || ssid.len() > 32 || ssid.chars().any(char::is_control)
        || aps(db)?.iter().any(|id| db[*id]["ssid"] == ssid) {
        return Err(Error::new("invalid_input", "请为 MLO 设置不同于主网络的名称，最多 32 字节。"));
    }
    if !valid_key(key) {
        return Err(Error::new("invalid_input", "MLO 使用 WPA3，需要 8 至 63 字节的密码。"));
    }
    let mut devices = Vec::new();
    let mut indices = std::collections::BTreeSet::new();
    let mut shared_path = None;
    for band in bands {
        let ap = &db[backup_target(db, band)?];
        if let Some(reason) = mlo_eligible(db, ap) {
            return Err(Error::new("unsupported", reason));
        }
        let device = value(ap, "device");
        let radio = &db[device];
        let path = value(radio, "path");
        if path != *shared_path.get_or_insert(path) || !indices.insert(value(radio, "radio")) {
            return Err(Error::new("unsupported", "所选频段未连接到同一片 Air 6 无线芯片。"));
        }
        devices.push(device);
    }
    if ssid == value(old, "ssid") && mlo_configured(old) && value(old, "key") == key
        && old["encryption"] == "sae" && old["ieee80211w"] == "2"
        && mlo_devices(old).eq(devices.iter().copied()) {
        return Ok(plan);
    }
    let values = json!({
        "device":devices, "mode":"ap", "network":"lan", "ssid":ssid, "ifname":MLO_IFNAME,
        "encryption":"sae", "key":key, "ieee80211w":"2", "mlo":"1", "disabled":"0"
    });
    if old.is_null() {
        plan.add("wireless", MLO_SECTION, "wifi-iface", values);
    } else {
        plan.set("wireless", MLO_SECTION, values);
    }
    plan.summary.push("应用 Wi-Fi 7 MLO 链路与独立 WPA3 网络".into());
    Ok(plan)
}

pub(super) fn plan_group(args: &Value, db: &Value) -> Result<Plan> {
    plan_group_for(args, db, crate::air6::uses_mac80211())
}

fn plan_group_for(args: &Value, db: &Value, mac80211: bool) -> Result<Plan> {
    let mode = string(args, "band_group")?;
    let count = match mode {
        "split" => 0,
        "dual" => 2,
        "tri" => 3,
        _ => return Err(Error::new("invalid_input", "请选择频段组合。")),
    };
    let ssid = value(args, "ssid");
    let security = value(args, "security");
    let key = value(args, "key");
    let passwordless = matches!(security, "none" | "owe");
    let group_security = editable(security) || mac80211 && security == "owe";
    if count != 0
        && (ssid.trim().is_empty()
            || ssid.len() > 32
            || ssid.chars().any(char::is_control)
            || !group_security
            || count == 3 && security != "sae"
            || passwordless && !key.is_empty()
            || !passwordless && !key.is_empty() && !valid_key(key)
            || mlo_configured(&db[MLO_SECTION]) && db[MLO_SECTION]["ssid"] == ssid)
    {
        return Err(Error::new(
            "invalid_input",
            "请核对网络名称、密码与加密方式。三频合一使用 WPA3。",
        ));
    }
    let mut plan = Plan::default();
    let mut shared_key = key;
    let mlo = args["mlo"] == true;
    if mlo && (!mac80211 || count != 3) {
        return Err(Error::new("unsupported", "MLO 需要启用开源无线的三频配置。"));
    }
    for (index, band) in ["2g", "5g", "6g"].into_iter().enumerate() {
        let id = match backup_target(db, band) {
            Ok(id) => id,
            Err(_) if index >= count && !aps(db)?.iter().any(|id| {
                radio(db, &db[*id])["band"] == band && db[*id].get(ORIGINAL).is_some()
            }) => continue,
            Err(error) => return Err(error),
        };
        let ap = &db[id];
        let member = !ap["sios_group"].is_null();
        if index >= count && !member {
            continue;
        }
        if index < count && (crate::extra_links::reserved_radio(db, value(ap, "device"))
            || enabled(db, ap) != Some(true) || mac80211 && cn_blocks_six(radio(db, ap)))
        {
            return Err(Error::new(
                "conflict",
                "请先启用要合一的频段，并解除该频段的中继占用。",
            ));
        }
        let mut changes = json!({});
        if index < count {
            if !profile_security_supported_for_group(band, value(ap, "encryption"), mac80211) {
                return Err(Error::new("unsupported", "此主网络的加密设置无法合并。"));
            }
            if !passwordless && shared_key.is_empty() {
                if index == 0
                    && member
                    && ap["encryption"] == security
                    && valid_key(value(ap, "key"))
                {
                    shared_key = value(ap, "key");
                } else {
                    return Err(Error::new(
                        "invalid_input",
                        "请设置 8 至 63 字节的共享密码。",
                    ));
                }
            }
            if !member {
                let mut snapshot = serde_json::Map::new();
                for field in FIELDS {
                    if let Some(v) = ap.get(field) {
                        snapshot.insert(field.into(), v.clone());
                    }
                }
                changes[ORIGINAL] = json!(Value::Object(snapshot).to_string());
            }
            changes["sios_group"] = json!(mode);
            changes["ssid"] = json!(ssid);
            changes["encryption"] = json!(security);
            if !passwordless {
                changes["key"] = json!(shared_key);
            }
            if matches!(security, "sae" | "sae-mixed" | "owe") {
                changes["ieee80211w"] = json!(if security == "sae-mixed" { "1" } else { "2" });
            }
        } else {
            let original: Value = serde_json::from_str(value(ap, ORIGINAL))
                .ok()
                .filter(Value::is_object)
                .ok_or_else(|| Error::new("conflict", "缺少此频段原来的设置。"))?;
            if !original["ssid"].is_string()
                || !profile_security_supported_for_group(band, value(&original, "encryption"), mac80211)
            {
                return Err(Error::new("conflict", "无法恢复此频段的原配置。"));
            }
            for field in FIELDS {
                if let Some(v) = original.get(field) {
                    changes[field] = v.clone();
                }
            }
            for option in [ORIGINAL, "sios_group"] {
                plan.delete("wireless", id, Some(option));
            }
        }
        check_main_ssid(db, value(&changes, "ssid"))?;
        if band == "6g" && mac80211 {
            if changes["encryption"] == "sae" && changes.get("key").is_none() {
                return Err(Error::new("conflict", "原 6 GHz 网络缺少 WPA3 密码，无法恢复。"));
            }
            six_security(ap, &mut changes)?;
        }
        for field in FIELDS {
            if changes.get(field).is_none() && ap.get(field).is_some() {
                plan.delete("wireless", id, Some(field));
            }
        }
        plan.set("wireless", id, changes);
    }
    plan.summary.push(
        match count {
            0 => "恢复各频段原来的名称与加密设置",
            2 => "2.4 GHz 与 5 GHz 共用名称与加密设置",
            _ => "三个频段共用 WPA3 名称与密码",
        }
        .into(),
    );
    // Accept older combined requests while new clients manage MLO independently.
    if let Some(enabled) = args["mlo"].as_bool() {
        let mlo_ssid = value(args, "mlo_ssid");
        if enabled && mlo_ssid == ssid {
            return Err(Error::new("invalid_input", "MLO 与共享网络需要使用不同的名称。"));
        }
        let mlo_plan = plan_native_mlo(&json!({"mlo_enabled":enabled, "mlo_bands":"5g-6g",
            "mlo_ssid":mlo_ssid, "mlo_key":shared_key}), db)?;
        plan.changes.extend(mlo_plan.changes);
        plan.summary.extend(mlo_plan.summary);
    }
    Ok(plan)
}
fn profile_security_supported_for_group(band: &str, security: &str, mac80211: bool) -> bool {
    if band == "6g" {
        matches!(security, "owe" | "sae")
    } else {
        editable(security) || mac80211 && security == "owe"
    }
}

fn six_bss_frequency(status: &str) -> bool {
    status.lines().find_map(|line| line.strip_prefix("freq="))
        .and_then(|s| s.parse::<u16>().ok())
        .is_some_and(|f| f == 5935 || (5955..=7115).contains(&f) && (f - 5955).is_multiple_of(20))
}

pub(super) fn verify_bss(ap: &Value, six: bool, iface: &str) -> Result<()> {
    let pending = || {
        Error::new(
            "service_pending",
            "正在核实各频段实际广播的名称与加密方式。",
        )
    };
    if !crate::platform::valid_ifname(iface) {
        return Err(pending());
    }
    let status = crate::platform::run("hostapd_cli", &["-i", iface, "status"]).map_err(|_| pending())?;
    match status.lines().find_map(|line| line.strip_prefix("state=")) {
        Some("ENABLED") => (),
        Some("DFS") => return Err(Error::new("service_pending", "正在进行 DFS 雷达检测，检测完成后恢复广播。")),
        Some("ACS") => return Err(Error::new("service_pending", "正在扫描并自动选择信道。")),
        _ => return Err(pending()),
    }
    if six && !six_bss_frequency(&status) {
        return Err(Error::new("service_pending", "尚未确认热点实际运行在 6 GHz 频段。"));
    }
    let current = crate::platform::run("hostapd_cli", &["-i", iface, "get_config"]).map_err(|_| pending())?;
    let fields: std::collections::BTreeMap<_, _> =
        current.lines().filter_map(|s| s.split_once('=')).collect();
    let modes: Vec<_> = fields
        .get("key_mgmt")
        .into_iter()
        .flat_map(|v| v.split_ascii_whitespace())
        .collect();
    let valid = match value(ap, "encryption") {
        "none" => modes.is_empty() && fields.get("wpa").is_none_or(|v| *v == "0"),
        "owe" => modes.contains(&"OWE"),
        "sae" => modes.contains(&"SAE") && !modes.contains(&"WPA-PSK"),
        "psk2" => modes.contains(&"WPA-PSK") && !modes.contains(&"SAE"),
        "sae-mixed" => modes.contains(&"WPA-PSK") && modes.contains(&"SAE"),
        _ => false,
    };
    if fields.get("ssid").copied() != ap["ssid"].as_str() || !valid {
        return Err(pending());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn six_ghz_requires_a_real_primary_frequency() {
        assert!(six_bss_frequency("state=ENABLED\nfreq=6135\nchannel=37"));
        for state in ["freq=5180","freq=2412","freq=6000","channel=37","freq=7125"] {
            assert!(!six_bss_frequency(state));
        }
    }

    fn fixture() -> Value {
        let mut db = json!({});
        for (i, band) in ["2g", "5g", "6g"].iter().enumerate() {
            let dev = format!("rad{i}");
            db[&dev] = json!({".type":"wifi-device", "band":band});
            db[format!("ap{i}")] = json!({".type":"wifi-iface", "mode":"ap", "network":"lan", "device":dev, "ssid":band, "encryption":if i == 2 {"owe"} else {"none"}});
        }
        db["ap1"]["encryption"] = json!("psk2");
        db["ap1"]["key"] = json!("original-test-key");
        db["ap2"]["ieee80211w"] = json!("2");
        db
    }

    fn apply_group(db: &Value, mode: &str, sec: &str, key: &str) -> Result<Value> {
        let args = json!({"band_group":mode,"ssid":"Shared","security":sec,"key":key});
        let before = [("wireless".into(), db.clone())].into_iter().collect();
        Ok(plan_group(&args, db)?.expected(&before)?["wireless"].clone())
    }

    #[test]
    fn grouped_network_blocks_individual_settings_and_can_split() {
        let db = fixture();
        let dual = apply_group(&db, "dual", "psk2", "shared-test-key").unwrap();
        assert_eq!(mode(&dual), Some("dual"));
        assert!(crate::wireless::require_independent_bands(&dual).is_err());
        assert!(crate::wireless::power_plan(&json!({"section":"ap2","enabled":false}), &dual).is_ok());
        assert!(crate::wireless::power_plan(&json!({"section":"ap1","enabled":false}), &dual).is_err());
        let tri = apply_group(&db, "tri", "sae", "shared-test-key").unwrap();
        assert!(!crate::wireless::independent_six(&tri, "rad2"));
        let split = apply_group(&dual, "split", "", "").unwrap();
        assert!(crate::wireless::require_independent_bands(&split).is_ok());
    }

    #[test]
    fn regroup_preserves_original_security_and_restores_only_members() {
        let db = fixture();
        let dual = apply_group(&db, "dual", "psk2", "shared-test-key").unwrap();
        assert_eq!(dual["ap2"], db["ap2"]);
        let tri = apply_group(&dual, "tri", "sae", "new-test-key").unwrap();
        let protected = apply_group(&tri, "tri", "sae", "").unwrap();
        for i in 0..3 {
            assert_eq!(protected[format!("ap{i}")]["key"], "new-test-key");
        }
        let dual_again = apply_group(&tri, "dual", "none", "").unwrap();
        assert_eq!(dual_again["ap2"], db["ap2"]);
        assert!(dual_again["ap1"].get("key").is_none());
        assert_eq!(apply_group(&dual_again, "split", "", "").unwrap(), db);
    }

    #[test]
    fn mac80211_mlo_adds_a_distinct_ap_with_two_radios_and_can_restore_split() {
        let mut db = fixture();
        for (i, channel) in [(1, "36"), (2, "37")] {
            let row = &mut db[format!("rad{i}")];
            row["radio"] = json!(i.to_string());
            row["type"] = json!("mac80211");
            row["path"] = json!("pcie/air6");
            row["htmode"] = json!("EHT80");
            row["channel"] = json!(channel);
        }
        let args = json!({"band_group":"tri","ssid":"Shared","security":"sae","key":"shared-test-key",
                          "mlo":true,"mlo_ssid":"Shared-MLO"});
        let before = [("wireless".into(), db.clone())].into_iter().collect();
        let next = plan_group_for(&args, &db, true).unwrap().expected(&before).unwrap();
        let ap = &next["wireless"][MLO_SECTION];
        assert_eq!(ap["device"], json!(["rad1","rad2"]));
        assert_eq!(ap["mode"], "ap");
        assert_eq!(ap["key"], "shared-test-key");
        let restored = apply_group(&next["wireless"], "split", "", "").unwrap();
        assert_eq!(restored["ap1"], db["ap1"]);
        assert_eq!(restored[MLO_SECTION], *ap);

        db["rad2"]["country"] = json!("CN");
        assert!(plan_group_for(&args, &db, true).is_err());
        assert!(plan_group_for(&args, &db, false).is_err());
        assert!(crate::platform::valid_ifname("phy0-ap0"));
        assert!(!crate::platform::valid_ifname("../phy0-ap0"));
    }

    #[test]
    fn cn_mlo_uses_two_radios_without_grouping_and_keeps_original_networks() {
        let mut db = fixture();
        for i in 0..3 {
            let row = &mut db[format!("rad{i}")];
            row["type"] = json!("mac80211");
            row["path"] = json!("pcie/air6");
            row["radio"] = json!(i.to_string());
            row["country"] = json!("CN");
            row["htmode"] = json!("EHT80");
            row["channel"] = json!("auto");
        }
        let request = json!({"mlo_enabled":true,"mlo_bands":"2g-5g","mlo_ssid":"Test MLO","mlo_key":"test-password"});
        let apply = |state: &Value, plan: Plan| {
            plan.expected(&[(String::from("wireless"),state.clone())].into_iter().collect())
                .unwrap()["wireless"].clone()
        };
        let mlo = apply(&db, plan_native_mlo(&request,&db).unwrap());
        assert_eq!(mlo["ap0"], db["ap0"]);
        assert_eq!(mlo["ap1"], db["ap1"]);
        assert_eq!(mlo[MLO_SECTION]["device"], json!(["rad0","rad1"]));
        assert_eq!(mlo[MLO_SECTION]["encryption"], "sae");
        assert!(plan_native_mlo(&json!({"mlo_enabled":true,"mlo_bands":"5g-6g",
            "mlo_ssid":"MLO","mlo_key":"test-password"}),&db).is_err());
        assert!(plan_group_for(&json!({"band_group":"tri","ssid":"Shared","security":"sae","key":"test-password"}),&db,true).is_err());
        let group = plan_group_for(&json!({"band_group":"dual","ssid":"Shared","security":"owe"}),&mlo,true).unwrap();
        let grouped = apply(&mlo, group);
        assert_eq!(grouped["ap0"]["ssid"], grouped["ap1"]["ssid"]);
        assert_eq!(grouped["ap1"]["encryption"], "owe");
        assert!(grouped["ap1"].get("key").is_none());
        assert_eq!(grouped[MLO_SECTION],mlo[MLO_SECTION]);
        let split = apply_group(&grouped,"split","","").unwrap();
        assert_eq!(split,mlo);
        let removed = apply(&split,plan_native_mlo(&json!({"mlo_enabled":false}),&split).unwrap());
        assert_eq!(removed,db);
    }

    #[test]
    fn six_link_matches_bssid_and_band_even_with_reordered_ids() {
        let radio = json!({"band":"6g","radio":"2"});
        let link = json!({"macaddr":"02:00:00:00:00:0e"});
        let mut bss = json!({"links":[{"link_id":2,"freq":5520,"bssid":"02:00:00:00:00:0c"},
            {"link_id":1,"freq":6055,"bssid":"02:00:00:00:00:0E"}]});
        assert_eq!(radio_link(&radio,&link,&bss).unwrap()["freq"],6055);
        bss["links"][1]["freq"] = json!(5520);
        assert!(radio_link(&radio,&link,&bss).is_none());
        bss["links"][1]["freq"] = json!(6055);
        bss["links"][1]["bssid"] = json!("00:00:00:00:00:0e");
        assert!(radio_link(&radio,&link,&bss).is_none());
    }
    #[test]
    fn mlo_requires_each_hostapd_link_to_be_live_on_the_same_mld() {
        let mut db = fixture();
        db["rad0"]["radio"] = json!("0");
        db["rad1"]["radio"] = json!("1");
        db[MLO_SECTION] = json!({"device":["rad0","rad1"]});
        let radio = |ifname| json!({"up":true,"interfaces":[{"section":MLO_SECTION,"ifname":ifname}]});
        let mut netifd = json!({"rad0":radio("sios-mld"),"rad1":radio("wrong-mld")});
        let mut hostapd = json!({"interfaces":{"sios-mld":{"links":{
            "0":{"running":true,"state":"ENABLED"},"1":{"running":true,"state":"ENABLED"}
        }}}});
        let bss = json!({"links":[{"link_id":0,"freq":2437},{"link_id":1,"freq":5180}]});
        let read = |n: &Value, h: &Value| mlo_links(&db,n,h,&bss,Some("sios-mld"));
        assert_eq!(read(&netifd,&hostapd)[1]["active"], false);
        netifd["rad1"] = radio("sios-mld");
        assert!(read(&netifd,&hostapd).iter().all(|link| link["active"] == true));
        hostapd["interfaces"]["sios-mld"]["links"]["1"] = json!({"running":false,"state":"DFS"});
        assert_eq!(read(&netifd,&hostapd)[1]["state"], "DFS");
        assert_eq!(read(&netifd,&hostapd)[1]["active"], false);
    }

    #[test]
    fn group_rejects_incompatible_security_and_ambiguous_or_disabled_members() {
        let mut db = fixture();
        assert!(apply_group(&db, "tri", "psk2", "test-password").is_err());
        assert!(apply_group(&db, "tri", "sae", "").is_err());
        db["ap2"]["disabled"] = json!("1");
        assert!(apply_group(&db, "tri", "sae", "test-password").is_err());
        db["another"] = db["ap1"].clone();
        assert!(apply_group(&db, "dual", "psk2", "test-password").is_err());
    }
}

#[test]
fn native_group_restores_existing_five_ghz_owe() {
    let db = json!({
        "r2":{".type":"wifi-device","band":"2g"},
        "r5":{".type":"wifi-device","band":"5g"},
        "r6":{".type":"wifi-device","band":"6g"},
        "ap2":{".type":"wifi-iface","device":"r2","mode":"ap","network":"lan","ssid":"Two","encryption":"none"},
        "ap5":{".type":"wifi-iface","device":"r5","mode":"ap","network":"lan","ssid":"Five","encryption":"owe","ieee80211w":"2"},
        "ap6":{".type":"wifi-iface","device":"r6","mode":"ap","network":"lan","ssid":"Six","encryption":"owe","ieee80211w":"2"}
    });
    let apply = |db: &Value, args: Value| {
        plan_group_for(&args,db,true).unwrap()
            .expected(&[("wireless".into(), db.clone())].into_iter().collect()).unwrap()["wireless"].clone()
    };
    let joined = apply(&db,json!({"band_group":"tri","ssid":"Shared","security":"sae","key":"test-password"}));
    assert_eq!(joined["ap5"]["encryption"], "sae");
    let restored = apply(&joined,json!({"band_group":"split"}));
    assert_eq!(restored["ap5"], db["ap5"]);
}
