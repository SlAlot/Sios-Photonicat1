// Resolve the only managed QModem uplink, never the system default route.
fn quota_link(config: &Value, network: &Value) -> Option<(String, Vec<String>)> {
    let mut modems = config
        .as_object()?
        .iter()
        .filter(|(_, row)| row[".type"] == "modem-device" && row["state"] == "enabled");
    let (id, row) = modems.next()?;
    if modems.next().is_some()
        || !crate::platform::valid_section(id)
        || row["bridge_enabled"] == "1"
    {
        return None;
    }
    let alias = row["alias"]
        .as_str()
        .filter(|v| !v.is_empty() && *v != "-")
        .unwrap_or(id);
    if !crate::platform::valid_section(alias) {
        return None;
    }
    let mut links = Vec::new();
    let mut device = None;
    for key in [alias.to_string(), format!("{alias}v6")] {
        let link = &network[&key];
        if link.is_null() {
            continue;
        }
        if link[".type"] != "interface"
            || link["modem_config"] != *id
            || !matches!(link["proto"].as_str(), Some("dhcp" | "dhcpv6"))
        {
            return None;
        }
        // QModem makes the DHCPv6 child refer to its IPv4 parent by name.
        let dev = if key != alias && link["device"] == format!("@{alias}") {
            device?
        } else {
            name(&link["device"]).ok()?
        };
        if device.replace(dev).is_some_and(|v| v != dev) {
            return None;
        }
        links.push(key);
    }
    Some((device?.to_string(), links))
}

pub fn quota_target() -> Option<(String, Vec<String>)> {
    let configs = |config: &str| call("uci", "get", json!({"config":config})).ok();
    let (dev, links) = quota_link(
        &configs("qmodem")?["values"],
        &configs("network")?["values"],
    )?;
    let path = Path::new("/sys/class/net").join(&dev);
    if !path.join("statistics/rx_bytes").is_file() || path.join("bridge").exists() {
        return None;
    }
    Some((dev, links))
}

#[test]
fn swrt_quota_isolates_owned_network() {
    let mut q = json!({"slot":{".type":"modem-device","state":"enabled","alias":"sim"}});
    let mut n = json!({"sim":{".type":"interface","modem_config":"slot","device":"data0","proto":"dhcp"},
        "simv6":{".type":"interface","modem_config":"slot","device":"data0","proto":"dhcpv6"},
        "wan":{".type":"interface","proto":"dhcp","device":"wired0"}});
    assert_eq!(
        quota_link(&q, &n),
        Some(("data0".into(), vec!["sim".into(), "simv6".into()]))
    );
    n["simv6"]["device"] = json!("@sim");
    assert_eq!(quota_link(&q, &n).unwrap().0, "data0");
    n["simv6"]["modem_config"] = json!("other");
    assert!(quota_link(&q, &n).is_none());
    n["simv6"] = Value::Null;
    assert_eq!(quota_link(&q, &n).unwrap().1.len(), 1);
    q["second"] = q["slot"].clone();
    assert!(quota_link(&q, &n).is_none());
}
