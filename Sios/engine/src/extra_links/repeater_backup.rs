use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum RepeaterBackup {
    Off {},
    Configured {
        band: String,
        ssid: String,
        security: String,
        key: String,
    },
}

pub(crate) fn unreserve_ap_settings(p: &mut Plan, s: &Snapshot) {
    if let Some(wireless) = s.get("wireless") {
        radio::unreserve(p, wireless);
    }
}

fn inspect(s: &Snapshot) -> Result<RepeaterBackup> {
    let row = table(s, "wireless")?.get(WIFI);
    let network = table(s, "network")?.get(WIFI);
    let custom = || err("当前中继配置由其他服务管理或包含 Sios 无法还原的选项。");
    let (net, row) = match (network, row) {
        (None, None) => return Ok(RepeaterBackup::Off {}),
        (Some(net), Some(row)) => (net, row),
        _ => return Err(custom()),
    };
    let id = row["device"]
        .as_str()
        .filter(|v| valid_section(v))
        .ok_or_else(custom)?;
    let band = s["wireless"][id]["band"]
        .as_str()
        .filter(|v| matches!(*v, "2g" | "5g"))
        .ok_or_else(custom)?;
    let ssid = row["ssid"]
        .as_str()
        .filter(|v| (1..=32).contains(&v.len()) && !v.chars().any(char::is_control))
        .ok_or_else(custom)?;
    let security = row["encryption"]
        .as_str()
        .filter(|v| matches!(*v, "none" | "psk2" | "sae" | "sae-mixed"))
        .ok_or_else(custom)?;
    let key = row["key"].as_str().unwrap_or_default();
    let fixed_metric = if s.contains_key("mwan3") { "240" } else { "4" };
    if !owned(net, "interface")
        || net["proto"] != "dhcp"
        || net["delegate"] != "0"
        || net["metric"] != fixed_metric
        || !net.as_object().unwrap().keys().all(|k| {
            matches!(
                k.as_str(),
                ".type" | "sios_managed" | "proto" | "delegate" | "metric"
            )
        })
        || !owned(row, "wifi-iface")
        || row["mode"] != "sta"
        || row["network"] != WIFI
        || !row.as_object().unwrap().keys().all(|k| {
            matches!(
                k.as_str(),
                ".type"
                    | "sios_managed"
                    | "device"
                    | "network"
                    | "mode"
                    | "ssid"
                    | "encryption"
                    | "key"
                    | "sios_repeater_previous_channel"
                    | "sios_repeater_channel"
            )
        })
        || s["wireless"][id][".type"] != "wifi-device"
        || if security == "none" {
            !row["key"].is_null()
        } else {
            !(8..=63).contains(&key.len()) || key.chars().any(char::is_control)
        }
    {
        return Err(custom());
    }
    Ok(RepeaterBackup::Configured {
        band: band.into(),
        ssid: ssid.into(),
        security: security.into(),
        key: key.into(),
    })
}

pub(crate) fn repeater_membership_changes(s: &Snapshot, data: Option<&RepeaterBackup>) -> bool {
    data.is_some_and(|v| {
        matches!(v, RepeaterBackup::Off {})
            == s.get("network").is_some_and(|n| n.get(WIFI).is_some())
    })
}

pub(crate) fn before_repeater_restore(before: &Snapshot, after: &Snapshot) -> Result<()> {
    gate("repeater")?;
    if after["network"].get(WIFI).is_some()
        && !radios(before)
            .iter()
            .any(|id| after["wireless"][WIFI]["device"] == id.as_str())
    {
        return Err(err("中继频段状态有变化，请重新检查备份。"));
    }
    Ok(())
}

pub(crate) fn backup_repeater(s: &Snapshot) -> Option<RepeaterBackup> {
    gate("repeater").ok()?;
    inspect(s).ok()
}

fn plan(
    s: &Snapshot,
    data: RepeaterBackup,
    radios: &[String],
    channel: Option<u16>,
) -> Result<Plan> {
    let existing = inspect(s)?;
    let args = match data {
        RepeaterBackup::Off {} if matches!(existing, RepeaterBackup::Off {}) => {
            return Ok(Plan::default());
        }
        RepeaterBackup::Off {} => json!({"enabled":false}),
        RepeaterBackup::Configured {
            band,
            ssid,
            security,
            key,
        } => {
            if security == "none" && !key.is_empty()
                || security != "none" && !(8..=63).contains(&key.len())
            {
                return Err(invalid("备份中的 Wi-Fi 中继凭据无效。"));
            }
            let mut candidates = radios.iter().filter(|id| {
                s["wireless"][*id]["band"] == band && radio::can_reserve(&s["wireless"], id)
            });
            let id = candidates
                .next()
                .filter(|_| candidates.next().is_none())
                .ok_or_else(|| err("无法在当前设备唯一匹配备份中的中继频段。"))?;
            let mut args =
                json!({"enabled":true,"radio":id,"ssid":ssid,"security":security,"key":key});
            if let Some(channel) = channel {
                args["channel"] = json!(channel);
            }
            args
        }
    };
    if args["enabled"] == true && matches!(existing, RepeaterBackup::Configured { .. }) {
        firewall(&mut Plan::default(), s, WIFI, true, true)?;
    }
    build_link("repeater", &args, s, radios, true)
}

pub(crate) fn restore_repeater(
    before: &Snapshot,
    staged: &Snapshot,
    data: Option<RepeaterBackup>,
) -> Result<Plan> {
    let channel = if data.is_none() {
        before.get("wireless").and_then(radio::reservation_channel)
    } else {
        None
    };
    let wanted = match data {
        Some(data) => data,
        None => {
            let Some(wireless) = before.get("wireless") else {
                return Ok(Plan::default());
            };
            if !wireless[WIFI]["device"]
                .as_str()
                .is_some_and(|id| radio::reserved_radio(wireless, id))
            {
                return Ok(Plan::default());
            }
            inspect(before)?
        }
    };
    gate("repeater")?;
    plan(staged, wanted, &radios(before), channel)
}

pub(crate) fn repeater_changed(before: &Snapshot, after: &Snapshot) -> bool {
    ["network", "wireless"]
        .into_iter()
        .any(|p| before.get(p).and_then(|v| v.get(WIFI)) != after.get(p).and_then(|v| v.get(WIFI)))
}

pub(crate) fn verify_repeater_restore(s: &Snapshot) -> Result<bool> {
    if s["network"].get(WIFI).is_some() {
        let state = repeater_status(s);
        if state.can_confirm() {
            let station = &s["wireless"][WIFI];
            let active = call("network.wireless", "status", json!({}))?;
            let ifname = station["device"]
                .as_str()
                .and_then(|radio| active[radio]["interfaces"].as_array())
                .and_then(|rows| rows.iter().find(|row| row["section"] == WIFI))
                .and_then(|row| row["ifname"].as_str())
                .filter(|name| valid_dev(name));
            if !ifname
                .and_then(|name| run("iw", &["dev", name, "link"]).ok())
                .zip(station["ssid"].as_str())
                .is_some_and(|(link, ssid)| associated(&link, ssid))
            {
                return Err(Error::new(
                    "service_pending",
                    "正在核对中继是否已连接到备份指定的 Wi-Fi。",
                ));
            }
        }
        if state.verified_online() {
            return Ok(true);
        }
        if !s.contains_key("mwan3") && state.can_confirm() {
            return Ok(false);
        }
        return Err(Error::new("repeater_not_ready", state.message()));
    }

    let dump = call("network.interface", "dump", json!({}))?;
    let status = call("network.wireless", "status", json!({}))?;
    let pending = || Error::new("service_pending", "正在核对中继接口是否已断开。");
    let rows = dump["interface"].as_array().ok_or_else(pending)?;
    let wireless = status.as_object().ok_or_else(pending)?;
    if rows.iter().any(|row| row["interface"] == WIFI)
        || wireless.values().any(|r| {
            r["interfaces"]
                .as_array()
                .is_some_and(|v| v.iter().any(|i| i["section"] == WIFI))
        })
    {
        return Err(pending());
    }
    Ok(true)
}

fn associated(link: &str, expected: &str) -> bool {
    link.lines()
        .next()
        .is_some_and(|line| line.starts_with("Connected to "))
        && link
            .lines()
            .any(|line| line.trim_start().strip_prefix("SSID: ") == Some(expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(radio: &str) -> Snapshot {
        serde_json::from_value(json!({
            "network":{"wan":{".type":"interface","proto":"dhcp"}},
            "firewall":{
                "exterior":{".type":"zone","name":"wan","masq":"1","input":"DROP","forward":"REJECT","network":["wan"]},
                "allow_lan":{".type":"forwarding","src":"lan","dest":"wan"},
                "foreign":{".type":"rule","name":"Keep me","enabled":"0"}
            },
            "wireless":{
                (radio):{".type":"wifi-device","type":"mac80211","band":"2g","channel":"11"},
                "home":{".type":"wifi-iface","device":radio,"network":"lan","mode":"ap","ssid":"Home","encryption":"none","disabled":"0","hidden":"0"},
                "guest":{".type":"wifi-iface","device":radio,"mode":"ap","ssid":"Guest","disabled":"0"}
            }
        })).unwrap()
    }

    fn connect(s: &Snapshot, radio: &str) -> Snapshot {
        build("repeater", &json!({"enabled":true,"radio":radio,"channel":6,"ssid":"Upstream","security":"psk2","key":"fixture-credential"}),s,&[radio.into()]).unwrap().expected(s).unwrap()
    }

    #[test]
    fn remaps_the_band_and_round_trips_without_leaking_runtime_identifiers() {
        let old = connect(&fixture("radio0"), "radio0");
        let archived = serde_json::to_value(inspect(&old).unwrap()).unwrap();
        assert_eq!(
            archived,
            json!({"state":"configured","band":"2g","ssid":"Upstream","security":"psk2","key":"fixture-credential"})
        );
        let new = fixture("phy42");
        let staged = plan(
            &new,
            serde_json::from_value(archived.clone()).unwrap(),
            &["phy42".into()],
            None,
        )
        .unwrap()
        .expected(&new)
        .unwrap();
        assert_eq!(staged["wireless"][WIFI]["device"], "phy42");
        assert_eq!(staged["wireless"]["phy42"]["channel"], "auto");
        assert_eq!(staged["wireless"]["home"]["disabled"], "1");
        assert_eq!(staged["wireless"]["guest"]["disabled"], "1");
        assert_eq!(staged["firewall"]["foreign"], new["firewall"]["foreign"]);
        assert_eq!(
            serde_json::to_value(inspect(&staged).unwrap()).unwrap(),
            archived
        );
        let off = plan(&staged, RepeaterBackup::Off {}, &[], None)
            .unwrap()
            .expected(&staged)
            .unwrap();
        assert_eq!(off, new);
    }

    #[test]
    fn restores_ap_edits_while_the_radio_is_reserved() {
        let active = connect(&fixture("radio0"), "radio0");
        let mut stage = Plan::default();
        unreserve_ap_settings(&mut stage, &active);
        let logical = stage.expected(&active).unwrap();
        let profiles = crate::wireless::backup_profiles(&logical).unwrap().unwrap();
        assert!(profiles[0].enabled);
        let mut changed = profiles;
        changed[0].ssid = "Restored Home".into();
        stage.changes.extend(
            crate::wireless::restore_profiles(&logical, &changed)
                .unwrap()
                .changes,
        );
        let ap_edits = stage.expected(&active).unwrap();
        stage.changes.extend(
            plan(
                &ap_edits,
                inspect(&active).unwrap(),
                &["radio0".into()],
                Some(6),
            )
            .unwrap()
            .changes,
        );
        let final_state = stage.expected(&active).unwrap();
        assert_eq!(final_state["wireless"]["home"]["ssid"], "Restored Home");
        assert_eq!(final_state["wireless"]["home"]["disabled"], "1");
        assert_eq!(final_state["wireless"]["radio0"]["channel"], "6");
        assert_eq!(final_state["network"], active["network"]);
        assert_eq!(final_state["firewall"], active["firewall"]);
        let off = plan(&final_state, RepeaterBackup::Off {}, &[], None)
            .unwrap()
            .expected(&final_state)
            .unwrap();
        assert_eq!(off["wireless"]["home"]["ssid"], "Restored Home");
        assert_eq!(off["wireless"]["home"]["disabled"], "0");
        assert_eq!(off["wireless"]["guest"]["disabled"], "0");
        assert_eq!(off["wireless"]["radio0"]["channel"], "11");
        assert!(
            restore_repeater(&Snapshot::new(), &Snapshot::new(), None)
                .unwrap()
                .changes
                .is_empty()
        );
    }

    #[test]
    fn rejects_ambiguous_radio_foreign_station_and_malformed_archives() {
        let mut target = fixture("radio0");
        let upstream = || inspect(&connect(&target, "radio0")).unwrap();
        let db = target["wireless"]["radio0"].clone();
        let upstream = upstream();
        target.get_mut("wireless").unwrap()["another"] = db;
        assert!(
            plan(
                &target,
                upstream,
                &["radio0".into(), "another".into()],
                None
            )
            .is_err()
        );
        target.get_mut("wireless").unwrap()[WIFI] =
            json!({".type":"wifi-iface","mode":"sta","device":"radio0"});
        assert!(plan(&target, RepeaterBackup::Off {}, &[], None).is_err());
        assert!(serde_json::from_value::<RepeaterBackup>(json!({})).is_err());
        assert!(
            serde_json::from_value::<RepeaterBackup>(json!({"state":"off","radio":"radio0"}))
                .is_err()
        );
    }

    #[test]
    fn requires_association_to_the_exact_ssid() {
        assert!(associated(
            "Connected to 02:00:00:00:00:01 (on phy0-sta0)\n\tSSID: Exact \n",
            "Exact "
        ));
        assert!(!associated(
            "Connected to 02:00:00:00:00:01\n\tSSID: Previous\n",
            "Exact"
        ));
        assert!(!associated("Not connected.\n", "Exact"));
    }
}
