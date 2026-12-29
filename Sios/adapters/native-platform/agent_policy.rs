// Model-generated calls are untrusted, including calls parsed from plain text.
pub fn specs() -> Vec<ToolSpec> {
    let mut tools = inventory_specs();
    tools.retain(|s| matches!(s.name, "sios_overview" | "sios_call"));
    for t in &mut tools {
        if t.name == "sios_call" {
            t.description = "只读诊断。配置变更须由用户在管理页面确认。";
            if let Some(m) = t.parameters["properties"]["module"]["enum"].as_array_mut() {
                m.retain(|v| matches!(v.as_str(), Some("overview" | "radio_diagnostics" |
                    "cellular_quota_status" | "wired" | "multiwan" | "aggregation" |
                    "flow_acceleration" | "hnat_qos" | "sqm" | "wireless" | "cellular")));
            }
        }
    }
    tools
}

fn sanitize(mut value: Value) -> Value {
    match &mut value {
        Value::Object(map) => {
            map.retain(|k, _| {
                let key = k.to_ascii_lowercase();
                !["pass","token","secret","key","credential","session","cookie","imsi","imei",
                    "iccid","phone","sms","pin","puk","auth","username","psk","private","url",
                    "payload","raw","log","message"].iter().any(|s| key.contains(s))
            });
            for v in map.values_mut() { *v = sanitize(v.take()); }
        }
        Value::Array(items) => for v in items { *v = sanitize(v.take()); },
        _ => {}
    }
    value
}

#[test]
fn model_cannot_invoke_privileged_tools() {
    assert_eq!(specs().len(), 2);
    for name in ["uci_manage","system_exec","file_manage","hardware_control",
        "modem_sms_and_at","schedule_manage","memory_manage","sios_notify_push","unknown"] {
        assert!(dispatch_tool(name, &json!({})).is_err());
    }
    for module in ["notifications_clear","cellular_quota_save","client_alias_set","system_log","wireguard"] {
        assert!(dispatch_tool("sios_call", &json!({"module": module})).is_err());
    }
    assert_eq!(sanitize(json!([{"apiKey":1,"nested":{"passwd":2,"up":true}}])),
               json!([{"nested":{"up":true}}]));
}
