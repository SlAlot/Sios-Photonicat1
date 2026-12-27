use super::*;
use crate::settings_backup::{Guest, GuestProfile};

const NETWORK: &str = "sios_guest";
const BRIDGE: &str = "br-sios-guest";
const BANDS: [&str; 2] = ["2g", "5g"];
const ZONE: &str = "sios_guest_zone";
const RULES: [&str; 3] = ["sios_guest_dns", "sios_guest_dhcp", "sios_guest_internet"];

pub(super) fn infrastructure(
    subnet: Subnet,
    enabled: bool,
) -> [(&'static str, &'static str, &'static str, Value); 7] {
    [
        (
            "network",
            "sios_guest_bridge",
            "device",
            json!({"name":BRIDGE,"type":"bridge","bridge_empty":"1","ipv6":"0","sios_managed":"1"}),
        ),
        (
            "network",
            NETWORK,
            "interface",
            json!({"proto":"static","device":BRIDGE,"ipaddr":[subnet.cidr()],"delegate":"0","ipv6":"0","disabled":if enabled{"0"}else{"1"},"sios_managed":"1"}),
        ),
        (
            "dhcp",
            NETWORK,
            "dhcp",
            json!({"interface":NETWORK,"start":"100","limit":"100","leasetime":"4h","ignore":"0","ra":"disabled","dhcpv6":"disabled","ndp":"disabled","sios_managed":"1"}),
        ),
        (
            "firewall",
            ZONE,
            "zone",
            json!({"name":NETWORK,"network":[NETWORK],"input":"REJECT","output":"ACCEPT","forward":"REJECT","sios_managed":"1"}),
        ),
        (
            "firewall",
            RULES[0],
            "rule",
            json!({"name":"Sios guest DNS","src":NETWORK,"proto":["tcp","udp"],"dest_port":"53","family":"ipv4","target":"ACCEPT","sios_managed":"1"}),
        ),
        (
            "firewall",
            RULES[1],
            "rule",
            json!({"name":"Sios guest DHCP","src":NETWORK,"proto":"udp","src_port":"68","dest_port":"67","family":"ipv4","target":"ACCEPT","sios_managed":"1"}),
        ),
        (
            "firewall",
            RULES[2],
            "rule",
            json!({"name":"Sios guest Internet","src":NETWORK,"dest":"wan","proto":"all","family":"ipv4","target":"ACCEPT","sios_managed":"1"}),
        ),
    ]
}

fn custom() -> Error {
    unsupported("访客网络被其他配置接管或正在由中继暂停，无法安全备份或恢复。")
}

fn has_value(v: &Value, name: &str) -> bool {
    v.as_str()
        .is_some_and(|text| text.split_ascii_whitespace().any(|part| part == name))
        || v.as_array()
            .is_some_and(|values| values.iter().any(|value| value == name))
}

fn owned_section(r: &Value, ty: &str, keys: &[&str]) -> bool {
    r[".type"] == ty
        && managed(r)
        && r.as_object().is_some_and(|fields| {
            fields
                .keys()
                .all(|k| k.starts_with('.') || k == "sios_managed" || keys.contains(&k.as_str()))
        })
}

fn inspect_guest(s: &Snapshot) -> Result<Guest> {
    for package in ["network", "wireless", "dhcp", "firewall"] {
        if !s.contains_key(package) {
            return Err(Error::unavailable("访客网络配置"));
        }
    }
    // Reject references that the Sios-owned guest policy cannot recreate.
    if rows(s, "network", "device")
        .any(|(id, row)| row["name"] == BRIDGE && id != "sios_guest_bridge")
        || rows(s, "network", "interface").any(|(id, row)| id != NETWORK && row["device"] == BRIDGE)
        || rows(s, "dhcp", "dhcp").any(|(id, row)| id != NETWORK && row["interface"] == NETWORK)
        || s["firewall"]
            .as_object()
            .into_iter()
            .flatten()
            .any(|(id, row)| {
                if id == ZONE || RULES.contains(&id.as_str()) {
                    return false;
                }
                ["src", "dest", "name", "network"]
                    .iter()
                    .any(|key| has_value(&row[*key], NETWORK))
                    || has_value(&row["device"], BRIDGE)
            })
    {
        return Err(custom());
    }
    let mut profiles = Vec::new();
    for (id, r) in rows(s, "wireless", "wifi-iface")
        .filter(|(id, r)| id.starts_with("sios_guest_") || has_value(&r["network"], NETWORK))
    {
        let band = id
            .strip_prefix("sios_guest_")
            .filter(|b| BANDS.contains(b))
            .ok_or_else(custom)?;
        let radio = option(r, "device");
        if !owned_section(
            r,
            "wifi-iface",
            &[
                "device",
                "mode",
                "network",
                "ssid",
                "encryption",
                "key",
                "isolate",
                "bridge_isolate",
                "disabled",
            ],
        ) || r["isolate"] != "1"
            || r["bridge_isolate"] != "1"
            || s["wireless"][radio][".type"] != "wifi-device"
            || s["wireless"][radio]["band"] != band
            || crate::extra_links::reserved_radio(&s["wireless"], radio)
        {
            return Err(custom());
        }
        let ssid = option(r, "ssid");
        if !valid_ssid(ssid) {
            return Err(custom());
        }
        let enabled = explicit_enabled(r)?;
        let key = guest_saved_password(r).ok_or_else(custom)?;
        profiles.push(GuestProfile {
            band: band.into(),
            ssid: ssid.into(),
            key: key.into(),
            enabled,
        });
    }
    // A namesake of another UCI type must never be treated as an absent profile.
    if BANDS.iter().any(|band| {
        s["wireless"].get(format!("sios_guest_{band}")).is_some()
            && !profiles.iter().any(|r| r.band == *band)
    }) {
        return Err(custom());
    }
    let interface = &s["network"][NETWORK];
    let bridge = &s["network"]["sios_guest_bridge"];
    let dhcp = &s["dhcp"][NETWORK];
    let zone = &s["firewall"][ZONE];
    if interface.is_null()
        && bridge.is_null()
        && dhcp.is_null()
        && zone.is_null()
        && RULES.iter().all(|id| s["firewall"][id].is_null())
        && profiles.is_empty()
    {
        return Ok(Guest {
            gateway: None,
            profiles,
        });
    }
    let [subnet] = addresses(interface)?
        .try_into()
        .map_err(|_: Vec<Subnet>| custom())?;
    let gateway = Ipv4Addr::from(subnet.address);
    if gateway.octets()[3] != 1
        || subnet.mask != 0xffffff00
        || profiles.is_empty()
        || explicit_enabled(interface)? != profiles.iter().any(|p| p.enabled)
    {
        return Err(custom());
    }
    for (package, id, ty, expected) in infrastructure(subnet, explicit_enabled(interface)?) {
        let Some(fields) = s[package][id].as_object() else {
            return Err(custom());
        };
        if fields.get(".type") != Some(&json!(ty))
            || fields
                .iter()
                .any(|(key, v)| !key.starts_with('.') && expected.get(key) != Some(v))
            || expected
                .as_object()
                .is_none_or(|want| want.iter().any(|(k, v)| fields.get(k) != Some(v)))
        {
            return Err(custom());
        }
    }
    profiles.sort_unstable_by(|a, b| a.band.cmp(&b.band));
    Ok(Guest {
        gateway: Some(gateway),
        profiles,
    })
}

fn explicit_enabled(row: &Value) -> Result<bool> {
    match row["disabled"].as_str() {
        Some("0") => Ok(true),
        Some("1") => Ok(false),
        _ => Err(custom()),
    }
}

fn valid_ssid(ssid: &str) -> bool {
    (1..=32).contains(&ssid.len()) && !ssid.chars().any(char::is_control)
}

pub(crate) fn backup_guest(s: &Snapshot) -> Option<Guest> {
    if !guest_supported() {
        return None;
    }
    inspect_guest(s).ok()
}

pub(crate) fn restore_guest(s: &Snapshot, data: Guest) -> Result<Plan> {
    if !guest_supported() {
        return Err(unsupported("当前固件不支持访客网络隔离。"));
    }
    plan(s, data)
}

fn plan(s: &Snapshot, data: Guest) -> Result<Plan> {
    let old = inspect_guest(s)?;
    let bad = || invalid("备份中的访客网络设置无效。");
    let Some(gateway) = data.gateway else {
        if !data.profiles.is_empty() {
            return Err(bad());
        }
        // An unconfigured guest network restores to Off, without disturbing saved profiles.
        return guest_plan(&json!({"enabled":false}), s);
    };
    let mut bands = BTreeSet::new();
    for profile in &data.profiles {
        if !BANDS.contains(&profile.band.as_str())
            || !bands.insert(profile.band.as_str())
            || !valid_ssid(&profile.ssid)
            || !(8..=63).contains(&profile.key.len())
            || profile.key.chars().any(char::is_control)
        {
            return Err(bad());
        }
    }
    let first = data.profiles.first().ok_or_else(bad)?;
    // Use the destination firmware's business rules to rebuild the bridge, DHCP and firewall.
    // All intermediate values remain inside the same private UCI stage until final commit.
    let mut p = guest_plan(
        &json!({"enabled":true,"ipaddr":gateway,"bands":bands,"ssid":first.ssid,"key":first.key}),
        s,
    )?;
    for row in &data.profiles {
        p.set(
            "wireless",
            &format!("sios_guest_{}", row.band),
            json!({
                "ssid":row.ssid, "key":row.key, "disabled":if row.enabled {"0"} else {"1"}
            }),
        );
    }
    for previous in &old.profiles {
        if !bands.contains(previous.band.as_str()) {
            p.delete("wireless", &format!("sios_guest_{}", previous.band), None);
        }
    }
    if !data.profiles.iter().any(|r| r.enabled) {
        p.set("network", NETWORK, json!({"disabled":"1"}));
    }
    Ok(p)
}

pub(crate) fn guest_changed(before: &Snapshot, after: &Snapshot) -> bool {
    [
        ("network", NETWORK),
        ("network", "sios_guest_bridge"),
        ("dhcp", NETWORK),
        ("firewall", ZONE),
        ("wireless", "sios_guest_2g"),
        ("wireless", "sios_guest_5g"),
    ]
    .into_iter()
    .chain(RULES.map(|id| ("firewall", id)))
    .any(|(p, id)| {
        before.get(p).and_then(|config| config.get(id))
            != after.get(p).and_then(|config| config.get(id))
    })
}

fn runtime_matches(s: &Snapshot, interfaces: &Value, wireless: &Value) -> Result<bool> {
    let waiting = || Error::new("service_pending", "正在核对访客网关与无线接口状态。");
    let mut ap_settings = Plan::default();
    crate::extra_links::unreserve_ap_settings(&mut ap_settings, s);
    let state = inspect_guest(&ap_settings.expected(s)?)?;
    let rows = interfaces["interface"].as_array().ok_or_else(waiting)?;
    let radios = wireless.as_object().ok_or_else(waiting)?;
    let gateway = rows.iter().find(|row| row["interface"] == NETWORK);
    let active = state.profiles.iter().any(|p| p.enabled);
    if active {
        let g = gateway.ok_or_else(waiting)?;
        let address = state.gateway.ok_or_else(waiting)?.to_string();
        if g["up"] != true
            || g["l3_device"] != BRIDGE
            || !g["ipv4-address"].as_array().is_some_and(|entries| {
                entries.len() == 1 && entries[0]["address"] == address && entries[0]["mask"] == 24
            })
        {
            return Err(waiting());
        }
    } else if gateway.is_some_and(|g| g["up"] != false || g["pending"] == true) {
        return Err(waiting());
    }
    for band in BANDS {
        let id = format!("sios_guest_{band}");
        let want = state
            .profiles
            .iter()
            .find(|row| row.band == band && row.enabled && s["wireless"][&id]["disabled"] == "0");
        let mut seen = radios
            .iter()
            .filter(|(_, r)| r["up"] == true)
            .flat_map(|(name, r)| {
                r["interfaces"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(move |v| (name, v))
            })
            .filter(|(_, v)| {
                v["section"] == id && v["ifname"].as_str().is_some_and(|n| !n.is_empty())
            });
        match (want, seen.next()) {
            (None, None) => (),
            (Some(profile), Some((radio, iface)))
                if seen.next().is_none()
                    && s["wireless"][&id]["device"] == radio.as_str()
                    && iface["config"]["ssid"] == profile.ssid => {}
            _ => return Err(waiting()),
        }
    }
    // An enabled AP and bridge alone can't prove that a client gets a lease or is isolated.
    Ok(!active)
}

pub(crate) fn verify_guest(s: &Snapshot) -> Result<bool> {
    let interfaces = call("network.interface", "dump", json!({}))?;
    let wireless = call("network.wireless", "status", json!({}))?;
    runtime_matches(s, &interfaces, &wireless)
}

#[cfg(test)]
mod tests {
    use super::super::tests::full_fixture;
    use super::*;

    fn profile(band: &str, ssid: &str, key: &str, enabled: bool) -> GuestProfile {
        GuestProfile {
            band: band.into(),
            ssid: ssid.into(),
            key: key.into(),
            enabled,
        }
    }

    fn fixture() -> Guest {
        Guest {
            gateway: Some(Ipv4Addr::new(192, 168, 55, 1)),
            profiles: vec![
                profile("2g", "Guest 2G", "fixture-key-a", true),
                profile("5g", "Guest 5G", "fixture-key-b", false),
            ],
        }
    }

    #[test]
    fn restores_business_values_across_radio_names_without_modifying_other_sections() {
        let before = full_fixture();
        let after = plan(&before, fixture()).unwrap().expected(&before).unwrap();
        let data = inspect_guest(&after).unwrap();
        let encoded = serde_json::to_string(&data).unwrap();
        assert!(
            !encoded.contains("radio0")
                && !encoded.contains("sios_guest_")
                && !encoded.contains("firewall")
        );
        let mut target = full_fixture();
        let db = target.get_mut("wireless").unwrap().as_object_mut().unwrap();
        let radio = db.remove("radio0").unwrap();
        db.insert("phy42".into(), radio);
        let restored = plan(&target, serde_json::from_str(&encoded).unwrap())
            .unwrap()
            .expected(&target)
            .unwrap();
        assert_eq!(restored["wireless"]["sios_guest_2g"]["device"], "phy42");
        assert_eq!(restored["wireless"]["sios_guest_5g"]["disabled"], "1");
        assert_eq!(
            restored["wireless"]["sios_guest_5g"]["key"],
            "fixture-key-b"
        );
        assert_eq!(restored["firewall"][ZONE]["input"], "REJECT");
        assert_eq!(restored["firewall"][RULES[2]]["family"], "ipv4");
        assert_eq!(restored["dhcp"][NETWORK]["ra"], "disabled");
        assert_eq!(restored["network"]["lan"], target["network"]["lan"]);
        assert_eq!(restored["wireless"]["main"], target["wireless"]["main"]);
        assert_eq!(
            restored["firewall"]["openclash"],
            target["firewall"]["openclash"]
        );
        assert_eq!(
            serde_json::to_string(&inspect_guest(&restored).unwrap()).unwrap(),
            encoded
        );
        assert!(!guest_changed(
            &restored,
            &plan(&restored, fixture())
                .unwrap()
                .expected(&restored)
                .unwrap()
        ));
    }

    #[test]
    fn rejects_conflicts_and_keeps_disabled_profiles_disabled() {
        let mut before = full_fixture();
        let mut invalid = fixture();
        invalid.gateway = Some(Ipv4Addr::new(192, 168, 17, 1));
        assert!(plan(&before, invalid).is_err());
        before.get_mut("firewall").unwrap()["foreign_forward"] =
            json!({".type":"forwarding","src":"sios_guest","dest":"lan"});
        assert!(plan(&before, fixture()).is_err());
        let before = full_fixture();
        let mut disabled = fixture();
        disabled.profiles[0].enabled = false;
        let mut after = plan(&before, disabled).unwrap().expected(&before).unwrap();
        assert_eq!(after["network"][NETWORK]["disabled"], "1");
        assert!(
            inspect_guest(&after)
                .unwrap()
                .profiles
                .iter()
                .all(|p| !p.enabled)
        );
        assert!(runtime_matches(&after, &json!({"interface":[]}), &json!({})).unwrap());
        after.get_mut("wireless").unwrap()["sios_guest_2g"][crate::extra_links::PAUSED_AP] =
            json!("0");
        assert!(plan(&after, fixture()).is_err());
    }

    #[test]
    fn dns_restore_on_a_wired_only_device_does_not_touch_guest_state() {
        let mut before = full_fixture();
        before.remove("wireless");
        let mut after = before.clone();
        after.get_mut("dhcp").unwrap()["new_domain"] =
            json!({".type":"domain","name":"printer.lan","ip":"192.168.17.12"});
        assert!(!guest_changed(&before, &after));
        after.get_mut("dhcp").unwrap()[NETWORK] = json!({".type":"dhcp","interface":NETWORK});
        assert!(guest_changed(&before, &after));
    }

    #[test]
    fn wireless_and_gateway_readback_cannot_be_mistaken_for_end_to_end_isolation() {
        let before = full_fixture();
        let after = plan(&before, fixture()).unwrap().expected(&before).unwrap();
        let iface = json!({"interface":[{"interface":"sios_guest","up":true,"l3_device":"br-sios-guest","ipv4-address":[{"address":"192.168.55.1","mask":24}]}]});
        let wifi = json!({"radio0":{"up":true,"interfaces":[{"section":"sios_guest_2g","ifname":"phy0-ap1","config":{"ssid":"Guest 2G"}}]}});
        assert!(!runtime_matches(&after, &iface, &wifi).unwrap());
        assert!(runtime_matches(&after, &iface, &json!({})).is_err());
        assert!(runtime_matches(&after, &json!({"interface":[]}), &wifi).is_err());
    }

    #[test]
    fn guest_on_a_reserved_radio_remains_enabled_in_the_backup_but_does_not_broadcast() {
        let before = full_fixture();
        let mut after = plan(&before, fixture()).unwrap().expected(&before).unwrap();
        let db = after.get_mut("wireless").unwrap();
        db["sios_sta"] = json!({".type":"wifi-iface","sios_managed":"1","mode":"sta","device":"radio0","sios_repeater_channel":"6","sios_repeater_previous_channel":"auto"});
        db["radio0"]["channel"] = json!("6");
        db["sios_guest_2g"]["disabled"] = json!("1");
        db["sios_guest_2g"][crate::extra_links::PAUSED_AP] = json!("0");
        let mut logical = Plan::default();
        crate::extra_links::unreserve_ap_settings(&mut logical, &after);
        let saved = inspect_guest(&logical.expected(&after).unwrap()).unwrap();
        assert!(saved.profiles.iter().any(|p| p.band == "2g" && p.enabled));
        let lan = json!({"interface":[{"interface":"sios_guest","up":true,"l3_device":"br-sios-guest","ipv4-address":[{"address":"192.168.55.1","mask":24}]}]});
        assert!(!runtime_matches(&after, &lan, &json!({})).unwrap());
        let stale = json!({"radio0":{"up":true,"interfaces":[{"section":"sios_guest_2g","ifname":"phy0-ap1","config":{"ssid":"Guest 2G"}}]}});
        assert!(runtime_matches(&after, &lan, &stale).is_err());
    }
}
