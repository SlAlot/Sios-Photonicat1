use super::*;

const MAC: &str = "02:00:00:00:00:10";

fn fixture() -> Snapshot {
    serde_json::from_value(json!({
        "network": {
            "loopback": {".type":"interface", "device":"lo"},
            "br": {".type":"device", "name":"br-lan", "type":"bridge", "ports":["lan3","lan1","lan2"]},
            "lan": {".type":"interface", "device":"br-lan", "proto":"static", "ipaddr":["192.0.2.1/24"], "ip6assign":"60"},
            "wan": {".type":"interface", "device":"wan", "proto":"pppoe", "username":"fixture"},
            "wan6": {".type":"interface", "device":"wan", "proto":"dhcpv6"}},
        "dhcp": {"lan":{".type":"dhcp", "interface":"lan", "ra":"server"}, "keep":{".type":"host", "name":"printer"}},
        "wireless":{"ssid":{".type":"wifi-iface", "mode":"ap", "network":"lan", "ssid":"Office"}},
        "firewall":{"base":{".type":"defaults","flow_offloading":"1","flow_offloading_hw":"0"}},
        "swrt_uplink":{"main":{".type":"settings","port_mode":"wan"}},
        "mwan3":{"default_v4":{".type":"rule","family":"ipv4","dest_ip":"0.0.0.0/0","use_policy":"swrt_failover"}}
    })).unwrap()
}

#[test]
fn forward_and_restore_match_all_packages_and_keep_unrelated_edits() {
    let original = fixture();
    let plan = make_plan(&original, "ap", MAC).unwrap();
    assert!(plan.management_address.is_none());
    assert!(plan.summary[2].contains(MAC) && plan.summary[2].contains("重新登录"));
    assert!(
        !plan
            .summary
            .iter()
            .any(|line| line.contains("超时") || line.contains("回滚"))
    );
    let mut ap = plan.expected(&original).unwrap();
    assert_eq!(ap["network"]["br"]["macaddr"], MAC);
    assert_eq!(ap["firewall"]["base"]["flow_offloading"], "0");
    assert_eq!(ap["mwan3"]["default_v4"]["use_policy"], "default");
    for (id, kind) in GUARDS {
        assert_eq!(ap["network"][id][".type"], kind);
        assert_eq!(ap["network"][id]["in"], "loopback");
    }
    assert!(make_plan(&ap, "ap", MAC).is_err());
    assert!(make_plan(&original, "router", MAC).is_err());
    let restore = make_plan(&ap, "router", MAC).unwrap();
    assert_eq!(
        restore.management_address.as_deref(),
        Some("http://192.0.2.1/sios/")
    );
    assert_eq!(restore.expected(&ap).unwrap(), original);
    ap.get_mut("wireless").unwrap()["ssid"]["ssid"] = json!("Studio");
    let mut expected = original;
    expected.get_mut("wireless").unwrap()["ssid"]["ssid"] = json!("Studio");
    assert_eq!(
        make_plan(&ap, "router", MAC)
            .unwrap()
            .expected(&ap)
            .unwrap(),
        expected
    );
}

#[test]
fn reject_changed_managed_values_and_invalid_recovery_records() {
    let original = fixture();
    let ap = make_plan(&original, "ap", MAC)
        .unwrap()
        .expected(&original)
        .unwrap();
    for (package, section, key, value) in [
        ("firewall", "base", "flow_offloading", json!("1")),
        ("network", "br", "ports", json!(["lan1"])),
        ("network", "sios_ap_guard6", "priority", json!("3")),
        ("network", SAVED, "bridge_mac", json!("02:00:00:00:00:01")),
        ("network", SAVED, "unexpected", json!("value")),
        ("network", SAVED, "edits", json!("[]")),
    ] {
        let mut altered = ap.clone();
        altered.get_mut(package).unwrap()[section][key] = value;
        assert!(make_plan(&altered, "router", MAC).is_err());
    }
    let mut altered = ap;
    let marker = &mut altered.get_mut("network").unwrap()[SAVED];
    let mut edits: Vec<Edit> = serde_json::from_str(marker["edits"].as_str().unwrap()).unwrap();
    edits.push(Edit {
        package: "wireless".into(),
        section: "ssid".into(),
        key: "ssid".into(),
        old: Some(json!("Other")),
        new: Some(json!("Office")),
    });
    let record = serde_json::to_string(&edits).unwrap();
    marker["checksum"] = json!(record_checksum(MAC, &record));
    marker["edits"] = json!(record);
    assert!(make_plan(&altered, "router", MAC).is_err());
}

#[test]
fn require_complete_local_and_inverted_transit_rules() {
    let local = json!({"priority":0,"src":"all","table":"local"});
    let guard = json!({"priority":1,"not":null,"src":"all","iif":"lo","action":"prohibit"});
    assert!(validate_rules(std::slice::from_ref(&local), false).is_ok());
    assert!(validate_rules(std::slice::from_ref(&local), true).is_err());
    assert!(validate_rules(&[local.clone(), guard.clone()], true).is_ok());
    for (key, value) in [
        ("priority", json!(3)),
        ("iif", json!("br-lan")),
        ("not", json!(false)),
        ("dst", json!("192.0.2.0/24")),
    ] {
        let mut wrong = guard.clone();
        wrong[key] = value;
        assert!(validate_rules(&[local.clone(), wrong], true).is_err());
    }
    assert!(validate_rules(&[local, guard.clone(), guard], true).is_err());
}

#[test]
fn refuse_ambiguous_addresses_and_routing_only_writes() {
    let mut snapshot = fixture();
    for value in [
        json!("0.0.0.0"),
        json!("169.254.1.1"),
        json!("192.0.2.1/33"),
        json!(["192.0.2.1/24", "192.0.2.2/24"]),
    ] {
        snapshot.get_mut("network").unwrap()["lan"]["ipaddr"] = value;
        assert!(make_plan(&snapshot, "ap", MAC).is_err());
    }
    for kind in [
        "binding",
        "local_dns",
        "firewall",
        "client_access",
        "ddns",
        "wan",
        "port",
        "guest",
        "multiwan",
        "",
    ] {
        assert!(requires_router(kind));
    }
    for kind in [
        "access_point",
        "wifi",
        "wifi_power",
        "wifi_radio",
        "timezone",
    ] {
        assert!(!requires_router(kind));
    }
}
