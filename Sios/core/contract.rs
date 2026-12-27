use serde_json::{Value, json};
pub const METHODS: &[(&str, &[(&str, &str)])] = &[
    ("capabilities", &[]),
    ("signaling_status", &[]),
    (
        "signaling_packets",
        &[("offset", ""), ("limit", ""), ("generation", "")],
    ),
    ("signaling_start", &[("filter", ""), ("duration", "")]),
    ("signaling_stop", &[]),
    ("signaling_clear", &[]),
    ("signaling_renegotiate", &[]),
    (
        "modem_profile",
        &[("section", ""), ("apn", ""), ("pdp", ""), ("revision", "")],
    ),
    (
        "wan_save",
        &[
            ("protocol", ""),
            ("username", ""),
            ("password", ""),
            ("ipaddr", ""),
            ("netmask", ""),
            ("gateway", ""),
            ("dns", ""),
            ("revision", ""),
        ],
    ),
    (
        "wifi_save",
        &[
            ("section", ""),
            ("ssid", ""),
            ("security", ""),
            ("key", ""),
            ("revision", ""),
            ("peer_revision", ""),
        ],
    ),
    ("port_set", &[("mode", "")]),
    ("hardware_status", &[]),
    ("hardware_save", &[("section", ""), ("payload", "")]),
    ("lan", &[("device_names", "")]),
    ("dns", &[]),
    ("ipv6", &[]),
    ("multiwan", &[]),
    ("aggregation", &[]),
    ("repeater", &[]),
    ("repeater_scan", &[("radio", "")]),
    ("usb_tether", &[]),
    ("usb_output", &[]),
    ("multicast", &[]),
    ("iptv", &[]),
    ("lan_vlan", &[]),
    ("network_mode", &[]),
    ("hnat_qos", &[]),
    ("flow_acceleration", &[]),
    (
        "hnat_qos_save",
        &[
            ("mode", ""),
            ("expected", ""),
            ("profile", ""),
            ("expected_profile", ""),
            ("peer", ""),
            ("expected_peer", ""),
        ],
    ),
    ("sqm", &[]),
    ("upnp", &[]),
    ("ddns", &[]),
    ("wireguard", &[]),
    ("diagnostics", &[]),
    ("diagnostic_run", &[("id", "")]),
    ("backup_info", &[]),
    (
        "settings_backup_export",
        &[("action", ""), ("download", ""), ("offset", "")],
    ),
    ("settings_backup_inspect", &[("file", ""), ("upload", "")]),
    (
        "settings_backup_upload",
        &[
            ("action", ""),
            ("upload", ""),
            ("offset", ""),
            ("total", ""),
            ("chunk", ""),
        ],
    ),
    ("agent_status", &[]),
    (
        "agent_action",
        &[
            ("action", ""),
            ("vendor", ""),
            ("format", ""),
            ("url", ""),
            ("key", ""),
            ("model", ""),
            ("thinking", ""),
            ("pin", ""),
            ("prompt", ""),
            ("id", ""),
            ("category", ""),
            ("content", ""),
            ("payload", ""),
            ("enabled", ""),
        ],
    ),
    ("system_log", &[]),
    ("system_time", &[]),
    ("device_identity", &[]),
    ("guest", &[]),
    ("firewall", &[]),
    (
        "service_power",
        &[
            ("service", ""),
            ("action", ""),
            ("expected", ""),
            ("ticket", ""),
        ],
    ),
    ("client_access", &[]),
    ("client_platform_set", &[("mac", ""), ("platform", "")]),
    ("client_alias_set", &[("mac", ""), ("alias", "")]),
    (
        "config_submit",
        &[("id", ""), ("kind", ""), ("payload", ""), ("revision", "")],
    ),
    ("config_status", &[("id", "")]),
    ("overview", &[("wifi_observed", ""), ("clients_only", "")]),
    ("logout", &[]),
    ("admin_info", &[]),
    ("setup_status", &[]),
    (
        "setup_progress",
        &[
            ("expected", ""),
            ("step", ""),
            ("password_mode", ""),
            ("skip", ""),
        ],
    ),
    (
        "admin_change",
        &[("action", ""), ("current", ""), ("value", "")],
    ),
    ("wireless", &[]),
    ("wifi_power", &[]),
    ("wifi_radios", &[]),
    ("wifi_share", &[("section", ""), ("revision", "")]),
    ("wired", &[]),
    ("modems", &[]),
    (
        "cellular_quota_save",
        &[
            ("daily_bytes", ""),
            ("monthly_bytes", ""),
            ("daily_unit", ""),
            ("monthly_unit", ""),
            ("daily_mb", ""),
            ("monthly_mb", ""),
            ("reset_day", ""),
            ("reset_minute", ""),
        ],
    ),
    ("cellular", &[("modem", "")]),
    (
        "panel_read",
        &[
            ("method", ""),
            ("modem", ""),
            ("force", "bool"),
            ("job", ""),
        ],
    ),
    ("panel_control", &[("method", ""), ("payload", "")]),
    ("modem_action", &[("section", ""), ("action", "")]),
    ("modem_at", &[("section", ""), ("command", "")]),
    ("sms_list", &[("section", ""), ("refresh", "bool")]),
    (
        "sms_send",
        &[("section", ""), ("recipient", ""), ("content", "")],
    ),
    ("sms_delete", &[("section", ""), ("ids", "")]),
    ("ota_status", &[]),
    ("packages_list", &[("tab", ""), ("query", ""), ("page", "")]),
    ("packages_action", &[("action", ""), ("package", "")]),
    ("packages_status", &[]),
    ("plugins_list", &[("menus", "")]),
    (
        "plugin_service",
        &[("package", ""), ("service", ""), ("action", "")],
    ),
    ("system_reboot", &[]),
    ("sms_forward_settings", &[]),
    (
        "sms_forward_configure",
        &[
            ("enabled", "bool"),
            ("token", ""),
            ("clearToken", "bool"),
            ("receiveEnabled", "bool"),
            ("interval", ""),
        ],
    ),
    ("reboot_schedule", &[]),
    (
        "reboot_schedule_save",
        &[("enabled", "bool"), ("time", ""), ("days", "")],
    ),
    (
        "notifications_status",
        &[("latest_id", ""), ("revision", "")],
    ),
    (
        "notifications_action",
        &[("action", ""), ("id", ""), ("payload", "")],
    ),
    ("modem_flash_status", &[]),
    ("mobile_network_status", &[]),
    (
        "mobile_network_save",
        &[
            ("action", ""),
            ("rat", ""),
            ("apn", ""),
            ("automatic", "bool"),
            ("iptype", ""),
            ("flight", "bool"),
        ],
    ),
    (
        "modem_flash_action",
        &[("action", ""), ("slots", ""), ("stage", "")],
    ),
    (
        "ota",
        &[
            ("action", ""),
            ("source", ""),
            ("sha256", ""),
            ("keep", "bool"),
        ],
    ),
];

pub fn describe() -> Value {
    let mut list = serde_json::Map::new();
    for (method, fields) in METHODS {
        let mut schema = serde_json::Map::new();
        schema.insert("ubus_rpc_session".into(), json!(""));
        for (key, kind) in *fields {
            schema.insert(
                (*key).into(),
                if *kind == "bool" {
                    json!(false)
                } else {
                    json!("")
                },
            );
        }
        list.insert((*method).into(), Value::Object(schema));
    }
    Value::Object(list)
}
