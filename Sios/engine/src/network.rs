use crate::platform::{call, run, valid_section};
use serde_json::{Value, json};
use std::fs;

fn default_outlet(raw: Option<&str>) -> (Option<String>, &'static str) {
    let Some(list) = raw.and_then(|s| serde_json::from_str::<Vec<Value>>(s).ok()) else {
        return (None, "unknown");
    };
    if list.iter().any(|v| !v.is_object()) {
        return (None, "unknown");
    }
    let Some(route) = list
        .iter()
        .filter(|v| v["type"].as_str().is_none_or(|t| t == "unicast"))
        .min_by_key(|v| v["metric"].as_u64().unwrap_or(0))
    else {
        return (None, "absent");
    };
    match route["dev"].as_str().filter(|id| !id.is_empty()) {
        Some(id) => (Some(id.into()), "known"),
        None => (None, "unknown"),
    }
}
pub fn routes() -> Value {
    let family = |flag| {
        default_outlet(
            run("ip", &["-j", flag, "route", "show", "default"])
                .ok()
                .as_deref(),
        )
    };
    let (ipv4, v4) = family("-4");
    let (ipv6, v6) = family("-6");
    json!({"ipv4":ipv4,"ipv6":ipv6,"status":{"ipv4":v4,"ipv6":v6}})
}
#[cfg(test)]
#[test]
fn absent_default_is_distinct_from_failed_or_unresolved_route_lookup() {
    assert_eq!(default_outlet(None), (None, "unknown"));
    assert_eq!(default_outlet(Some("invalid")), (None, "unknown"));
    assert_eq!(default_outlet(Some("[]")), (None, "absent"));
    assert_eq!(
        default_outlet(Some(r#"[{"nexthops":[]}]"#)),
        (None, "unknown")
    );
    assert_eq!(
        default_outlet(Some(
            r#"[{"dev":"wan","metric":20},{"dev":"wwan0","metric":5}]"#
        )),
        (Some("wwan0".into()), "known")
    );
}

pub fn wireless_overview(observed: &Value) -> Option<Vec<Value>> {
    // Reuse the panel's cached SSID; overview polling must not run another
    // wireless scan or publish the full configuration (including credentials).
    Some(
        observed
            .as_array()?
            .iter()
            .filter(|entry| entry["lanVerified"] == true)
            .filter_map(|entry| {
                let band = entry["band"].as_str()?;
                let active = (entry["stateKnown"] == true)
                    .then(|| entry["enabled"].as_bool())
                    .flatten();
                let ssid = entry["ssid"].as_str().filter(|name| !name.is_empty());
                let mut row = json!({"band":band,"active":active,"ssid":ssid});
                // Keep optional Wi-Fi 7/MLO markers when the status provider
                // exposes them. The overview must remain a small, safe
                // projection and must not publish arbitrary interface data.
                for key in ["mlo", "mld", "wifi7"] {
                    if let Some(value) = entry.get(key).and_then(Value::as_bool) {
                        row[key] = json!(value);
                    }
                }
                if let Some(mode) = entry["mode"]
                    .as_str()
                    .filter(|value| value.len() <= 24 && !value.is_empty())
                {
                    row["mode"] = json!(mode);
                }
                if let Some(id) = entry["id"].as_str().filter(|value| valid_section(value)) {
                    row["id"] = json!(id);
                }
                Some(row)
            })
            .collect(),
    )
}

// Only for the radio settings page. wlmb's configuredChannelWidth and display-only
// profiles are not observations; never pass arbitrary profile fields to the client.
pub fn observed_radios(input: &Value) -> Value {
    let rows = input.as_array().into_iter().flatten().filter(|r| r["lanVerified"] == true && r["enabled"] == true && r["stateKnown"] == true && matches!(r["source"].as_str(), Some("netifd-status"|"iwinfo-fallback"))).filter_map(|r| {
        let id=r["id"].as_str()?; let name=r["interface"].as_str()?; let mode=r["channelWidth"].as_str()?;
        let ch=r["channel"].as_u64()?;
        if !valid_section(id)||name.len()>15||name.is_empty()||!(1..=233).contains(&ch)||!matches!(mode,"HE20"|"HE40"|"HE80"|"HE160"|"HT20"|"HT40"|"VHT20"|"VHT40"|"VHT80"|"VHT160"){return None;}
        Some(json!({"id":id,"interface":name,"band":r["band"].as_str(),"channel":ch,"mode":mode}))
    }).collect::<Vec<_>>();
    json!(rows)
}

#[test]
fn wireless_overview_publishes_only_verified_names_and_known_state() {
    let observed = json!([
        {"lanVerified":true,"band":"2g","stateKnown":true,"enabled":true,
            "ssid":"家里的 Wi-Fi","key":"do-not-publish","config":{"password":"secret"}},
        {"lanVerified":true,"band":"5g","stateKnown":true,"enabled":false,"ssid":"Disabled AP"},
        {"lanVerified":true,"band":"6g","stateKnown":false,"enabled":true,"ssid":""},
        {"lanVerified":false,"band":"2g","stateKnown":true,"enabled":true,"ssid":"Unverified"},
        {"lanVerified":true,"ssid":"Missing band"}
    ]);
    assert_eq!(
        wireless_overview(&observed).unwrap(),
        vec![
            json!({"band":"2g","active":true,"ssid":"家里的 Wi-Fi"}),
            json!({"band":"5g","active":false,"ssid":"Disabled AP"}),
            json!({"band":"6g","active":null,"ssid":null})
        ]
    );
    assert!(wireless_overview(&Value::Null).is_none());
}

pub fn physical_ports(board: &str, observed: &Value) -> Value {
    // wlmb-server reports port traffic. The DSA link state and speed come from sysfs.
    let ports = match board {
        "nradio,wt9106" => vec!["lan1", "lan2", "lan3", "wan"],
        "softbank,air6-a775" => vec!["lan1", "lan2"],
        "softbank,air6" => vec!["lan", "wan"],
        _ => observed
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["interface"].as_str())
            .filter(|name| valid_section(name))
            .collect(),
    };
    let entries: Vec<_> = ports
        .into_iter()
        .map(|name| {
            let read = |field| fs::read_to_string(format!("/sys/class/net/{name}/{field}")).ok();
            let carrier = read("carrier").and_then(|value| match value.trim() {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            });
            let speed = read("speed")
                .and_then(|value| value.trim().parse::<u32>().ok())
                .filter(|&value| value > 0);
            let duplex = (carrier == Some(true)).then(|| read("duplex")).flatten()
                .and_then(|value| match value.trim() {
                    "full" => Some("full"),
                    "half" => Some("half"),
                    _ => None,
                });
            let label = match (board, name) {
                ("nradio,wt9106" | "softbank,air6-a775", "lan1") => "LAN 1",
                ("nradio,wt9106" | "softbank,air6-a775", "lan2") => "LAN 2",
                ("nradio,wt9106", "lan3") => "LAN 3",
                ("nradio,wt9106", "wan") => "WAN / LAN",
                ("softbank,air6", "lan") => "LAN",
                ("softbank,air6", "wan") => "WAN / LAN",
                _ => name,
            };
            let master = ((board == "nradio,wt9106" && matches!(name, "lan2" | "lan3")) || (board == "softbank,air6" && matches!(name, "lan" | "wan")))
                .then(|| fs::read_link(format!("/sys/class/net/{name}/master")).ok()).flatten();
            json!({"name":name,"label":label,"carrier":carrier,"speedMbps":speed,"duplex":duplex,"iptv":master.as_ref().is_some_and(|p|p.ends_with("br-sios-tv")),"lan_vlan":master.is_some_and(|p|p.ends_with("br-sios-vl"))})
        })
        .collect();
    json!(entries)
}

pub fn wan_status() -> Value {
    let wan = call("network.interface.wan", "status", json!({})).unwrap_or(Value::Null);
    let health = crate::multiwan::live_status().unwrap_or(Value::Null);
    let dump = call("network.interface", "dump", json!({})).unwrap_or(Value::Null);
    let connections = connection_states(&dump, &health);
    // The normal router overview stays on its existing three reads. DHCP alone
    // does not establish AP mode; also require the Sios-owned configuration.
    let ap = dump["interface"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|r| r["interface"] == "lan" && r["proto"] == "dhcp")
    }) && crate::platform::uci("network", "sios_ap_restore", None).as_deref()
        == Some("sios_ap");
    json!({
        "access_point":ap,
        "up":wan["up"],"protocol":wan["proto"],"device":wan["device"],
        "l3_device":wan["l3_device"],"interfaces":health["interfaces"],
        "connections":connections,"ipv4_failover":crate::multiwan::live_rows(&health),
        "ipv4_mode":crate::multiwan::live_mode(&health)
    })
}

fn connection_states(dump: &Value, health: &Value) -> Option<Vec<Value>> {
    // netifd includes every established uplink, including a higher-metric backup.
    // Publish only link/routing state; addresses and other interface data stay local.
    Some(
        dump["interface"]
            .as_array()?
            .iter()
            .filter_map(|entry| {
                let id = entry["interface"].as_str()?;
                let device = entry["l3_device"].as_str().or(entry["device"].as_str())?;
                let mut families = Vec::new();
                for route in entry["route"].as_array().into_iter().flatten() {
                    if route["mask"].as_u64() != Some(0) || route["valid"].as_u64() == Some(0) {
                        continue;
                    }
                    let family = match route["target"].as_str() {
                        Some("0.0.0.0") => "ipv4",
                        Some("::") => "ipv6",
                        _ => continue,
                    };
                    if !families.contains(&family) {
                        families.push(family);
                    }
                }
                Some(
                    json!({"id":id,"device":device,"up":entry["up"],"families":families,
            "health":health["interfaces"][id]["status"]}),
                )
            })
            .collect(),
    )
}

#[test]
fn uplinks_include_backup_routes_without_exposing_addresses() {
    let dump = json!({"interface":[
        {"interface":"wan","up":true,"l3_device":"pppoe-wan","ipv4-address":[{"address":"192.0.2.1"}],
            "route":[{"target":"0.0.0.0","mask":0,"metric":100}]},
        {"interface":"2_1","up":true,"device":"wwan0",
            "route":[{"target":"0.0.0.0","mask":0,"metric":200},{"target":"::","mask":0},
                {"target":"::","mask":0},{"target":"0.0.0.0","mask":0,"valid":0}]},
        {"interface":"lan","up":true,"device":"br-lan","route":[{"target":"192.0.2.0","mask":24}]},
        {"interface":"wan6","up":false},
        {"interface":"expired","up":true,"device":"eth3","route":[{"target":"::","mask":0,"valid":0}]}
    ]});
    let result =
        connection_states(&dump, &json!({"interfaces":{"2_1":{"status":"online"}}})).unwrap();
    assert_eq!(result.len(), 4);
    assert_eq!(
        result[0],
        json!({"id":"wan","device":"pppoe-wan","up":true,"families":["ipv4"],"health":null})
    );
    assert_eq!(result[1]["families"], json!(["ipv4", "ipv6"]));
    assert_eq!(result[1]["health"], "online");
    assert_eq!(result[2]["families"], json!([]));
    assert_eq!(result[3]["families"], json!([]));
    assert!(connection_states(&Value::Null, &Value::Null).is_none());
}
