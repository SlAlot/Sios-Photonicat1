use super::{WIFI, err, owned};
use crate::{
    config::Plan,
    platform::{Result, valid_section},
};
use serde_json::{Value, json};

pub(crate) const PAUSED_AP: &str = "sios_repeater_paused";
const ORIGINAL_CHANNEL: &str = "sios_repeater_previous_channel";
const RESERVED_CHANNEL: &str = "sios_repeater_channel";
const ABSENT: &str = "unset";

pub(crate) fn band_label(band: &str) -> &str {
    match band {
        "2g" => "2.4 GHz",
        "5g" => "5 GHz",
        _ => "当前频段",
    }
}

pub(crate) fn reserved_radio(wireless: &Value, id: &str) -> bool {
    let station = &wireless[WIFI];
    owned(station, "wifi-iface")
        && station["mode"] == "sta"
        && station["device"] == id
        && station[RESERVED_CHANNEL].is_string()
        && station[ORIGINAL_CHANNEL].is_string()
}

fn interfaces<'a>(
    wireless: &'a Value,
    id: &'a str,
) -> impl Iterator<Item = (&'a String, &'a Value)> {
    wireless
        .as_object()
        .into_iter()
        .flatten()
        .filter(move |(_, value)| value[".type"] == "wifi-iface" && value["device"] == id)
}

fn enabled_value(value: &Value) -> Option<&str> {
    match value.as_str() {
        Some(value @ ("0" | "off" | "no" | "false")) => Some(value),
        None if value.is_null() => Some(ABSENT),
        _ => None,
    }
}

pub(super) fn can_reserve(wireless: &Value, radio: &str) -> bool {
    let has_reservation = reserved_radio(wireless, radio);
    interfaces(wireless, radio).all(|(name, profile)| {
        if name == WIFI {
            return owned(profile, "wifi-iface") && profile["mode"] == "sta";
        }
        valid_section(name)
            && profile["mode"] == "ap"
            && profile["mld"].is_null()
            && profile["default_disabled"].is_null()
            && (profile[PAUSED_AP].is_null() || has_reservation && profile["disabled"] == "1")
            && (enabled_value(&profile["disabled"]).is_some()
                || matches!(
                    profile["disabled"].as_str(),
                    Some("1" | "on" | "yes" | "true")
                ))
    })
}

fn restore_option(plan: &mut Plan, section: &str, option: &str, value: &str) {
    if value == ABSENT {
        plan.delete("wireless", section, Some(option));
    } else {
        plan.set("wireless", section, json!({(option):value}));
    }
}

pub(super) fn release(plan: &mut Plan, wireless: &Value, next: Option<&str>) -> bool {
    let station = &wireless[WIFI];
    let Some(radio) = station["device"].as_str().filter(|id| valid_section(id)) else {
        return false;
    };
    if next == Some(radio) || !reserved_radio(wireless, radio) {
        return false;
    }
    if wireless[radio][".type"] == "wifi-device"
        && wireless[radio]["channel"] == station[RESERVED_CHANNEL]
        && let Some(channel) = station[ORIGINAL_CHANNEL].as_str()
    {
        restore_option(plan, radio, "channel", channel);
    }
    for (name, ap) in interfaces(wireless, radio) {
        if !valid_section(name) || ap["mode"] != "ap" {
            continue;
        }
        if let Some(previous @ (ABSENT | "0" | "off" | "no" | "false")) = ap[PAUSED_AP].as_str() {
            if ap["disabled"] == "1" {
                restore_option(plan, name, "disabled", previous);
            }
            plan.delete("wireless", name, Some(PAUSED_AP));
        }
    }
    true
}

pub(super) fn unreserve(plan: &mut Plan, wireless: &Value) {
    if release(plan, wireless, None) {
        for option in [RESERVED_CHANNEL, ORIGINAL_CHANNEL] {
            plan.delete("wireless", WIFI, Some(option));
        }
    }
}

pub(super) fn reservation_channel(wireless: &Value) -> Option<u16> {
    wireless[WIFI][RESERVED_CHANNEL].as_str()?.parse().ok()
}

pub(super) fn reserve(
    plan: &mut Plan,
    wireless: &Value,
    radio: &str,
    channel: Option<u16>,
    station: &mut Value,
) -> Result<()> {
    if !can_reserve(wireless, radio) {
        return Err(err(
            "该频段有 Sios 无法安全暂停的无线配置。请选择其他频段。",
        ));
    }
    release(plan, wireless, Some(radio));
    let current = &wireless[radio]["channel"];
    let previous = &wireless[WIFI];
    let original = if reserved_radio(wireless, radio) && *current == previous[RESERVED_CHANNEL] {
        previous[ORIGINAL_CHANNEL].as_str()
    } else if current.is_null() {
        Some(ABSENT)
    } else {
        current.as_str()
    }
    .ok_or_else(|| err("无法确认该频段原来的信道。"))?;
    let desired = channel.map_or_else(|| "auto".into(), |n| n.to_string());
    station[ORIGINAL_CHANNEL] = json!(original);
    station[RESERVED_CHANNEL] = json!(desired);
    if *current != desired {
        plan.set("wireless", radio, json!({"channel":desired}));
    }
    for (name, ap) in interfaces(wireless, radio) {
        if ap["mode"] == "ap"
            && let Some(before) = enabled_value(&ap["disabled"])
        {
            plan.set("wireless", name, json!({"disabled":"1",(PAUSED_AP):before}));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Snapshot;

    fn reserve_and_apply(before: &Snapshot, radio: &str, channel: u16) -> Snapshot {
        let mut plan = Plan::default();
        let mut sta = json!({"sios_managed":"1","mode":"sta","device":radio});
        reserve(
            &mut plan,
            &before["wireless"],
            radio,
            Some(channel),
            &mut sta,
        )
        .unwrap();
        if before["wireless"].get(WIFI).is_some() {
            plan.set("wireless", WIFI, sta);
        } else {
            plan.add("wireless", WIFI, "wifi-iface", sta);
        }
        plan.expected(before).unwrap()
    }

    #[test]
    fn only_selected_radio_pauses_and_switch_or_disconnect_restores_exact_settings() {
        let initial = Snapshot::from([(
            "wireless".into(),
            json!({
                "radio0": {".type":"wifi-device","channel":"auto"},
                "radio1": {".type":"wifi-device"},
                "main0": {".type":"wifi-iface","device":"radio0","mode":"ap"},
                "guest0": {".type":"wifi-iface","device":"radio0","mode":"ap","disabled":"0"},
                "alreadyOff": {".type":"wifi-iface","device":"radio0","mode":"ap","disabled":"1"},
                "main1": {".type":"wifi-iface","device":"radio1","mode":"ap","disabled":"0"}
            }),
        )]);
        let first = reserve_and_apply(&initial, "radio0", 1);
        assert_eq!(first["wireless"]["main0"]["disabled"], "1");
        assert_eq!(first["wireless"]["guest0"]["disabled"], "1");
        assert_eq!(
            first["wireless"]["alreadyOff"],
            initial["wireless"]["alreadyOff"]
        );
        assert_eq!(first["wireless"]["main1"], initial["wireless"]["main1"]);
        let same_band = reserve_and_apply(&first, "radio0", 6);
        assert_eq!(same_band["wireless"][WIFI][ORIGINAL_CHANNEL], "auto");
        let switched = reserve_and_apply(&same_band, "radio1", 36);
        for section in ["radio0", "main0", "guest0", "alreadyOff"] {
            assert_eq!(switched["wireless"][section], initial["wireless"][section]);
        }
        assert_eq!(switched["wireless"]["main1"]["disabled"], "1");
        let mut stop = Plan::default();
        assert!(release(&mut stop, &switched["wireless"], None));
        stop.delete("wireless", WIFI, None);
        assert_eq!(stop.expected(&switched).unwrap(), initial);
    }

    #[test]
    fn protects_foreign_station_and_multi_link_profiles() {
        for profile in [json!({"mode":"sta"}), json!({"mode":"ap","mld":"ml0"})] {
            let mut row = profile;
            row[".type"] = json!("wifi-iface");
            row["device"] = json!("radio0");
            assert!(!can_reserve(&json!({"foreign":row}), "radio0"));
        }
    }
}
