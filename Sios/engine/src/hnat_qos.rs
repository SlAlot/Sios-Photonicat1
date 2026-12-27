//! Vendor-independent HNAT QoS v1. The platform owns policy persistence.
use crate::platform::{Error, Result, run};
use serde_json::{Value, json};
use std::path::Path;

const PROVIDER: &str = "/usr/libexec/sios/hnat-qos";

fn invalid() -> Error {
    Error::new("hnat_qos", "未能确认硬件队列状态，请刷新后重试。")
}

fn profile(value: &Value) -> Result<&str> {
    match value.as_str() {
        Some(id @ ("0" | "1" | "2" | "3")) => Ok(id),
        _ => Err(Error::new("invalid_input", "无效的调度模式。")),
    }
}

fn peer(v: &Value) -> Result<&str> {
    let s = v.as_str().ok_or_else(invalid)?;
    if s == "auto"
        || (s.len() == 17
            && s != "00:00:00:00:00:00"
            && matches!(
                s.as_bytes()[1],
                b'0' | b'2' | b'4' | b'6' | b'8' | b'a' | b'c' | b'e'
            )
            && s.split(':').all(|part| {
                part.len() == 2 && part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            }))
    {
        return Ok(s);
    }
    Err(invalid())
}

fn snapshot(raw: &str) -> Result<Value> {
    if raw.len() > 4096 {
        return Err(invalid());
    }
    let v: Value = serde_json::from_str(raw).map_err(|_| invalid())?;
    if v["version"] != 1 {
        return Err(invalid());
    }
    if v["available"] == false {
        return Ok(if v["reason"] == "driver" {
            json!({"available":false,"reason":"driver"})
        } else {
            json!({"available":false})
        });
    }
    if v["available"] != true
        || !v["enabled"].is_boolean()
        || !v["active"].is_boolean()
        || (v["active"] == true && v["enabled"] != true)
    {
        return Err(invalid());
    }
    let mut out = json!({"available":true,"enabled":v["enabled"],"active":v["active"]});
    if v.get("profile").is_some() {
        if let Some(mac) = v.get("peer") {
            out["peer"] = json!(peer(mac)?);
        }
        if let Some(mac) = v.get("game_peer") {
            let player = peer(mac)?;
            if player == "auto" {
                return Err(invalid());
            }
            out["game_peer"] = json!(player);
        }
        out["profile"] = json!(profile(&v["profile"])?);
        out["interactive"] = json!(v["interactive"].as_bool().ok_or_else(invalid)?);
    }
    for key in ["backend", "scope"] {
        let text = v[key]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 192)
            .ok_or_else(invalid)?;
        out[key] = json!(text);
    }
    if !v["bindings"].is_null() {
        for key in ["priority", "normal", "bulk"] {
            out["bindings"][key] = json!(v["bindings"][key].as_u64().ok_or_else(invalid)?);
        }
    }
    if let Some(protocol) = v.get("usb_protocol") {
        if !matches!(protocol.as_str(), Some("ncm" | "ecm" | "rndis")) {
            return Err(invalid());
        }
        out["usb_protocol"] = protocol.clone();
    }
    for key in ["wed_rx", "wed_rx_hif2", "usb_egress_qos", "usb_flowtable", "usb_attached", "usb_carrier"] {
        if let Some(value) = v.get(key) {
            out[key] = json!(value.as_bool().ok_or_else(invalid)?);
        }
    }
    if !v["paths"].is_null() {
        let paths = v["paths"].as_object().ok_or_else(invalid)?;
        for key in [
            "cellular",
            "wifi",
            "wired",
            "wifi_to_cellular",
            "cellular_to_wifi",
            "modem_priority_packets",
        ] {
            if let Some(count) = paths.get(key) {
                out["paths"][key] = json!(count.as_u64().ok_or_else(invalid)?);
            }
        }
    }
    if !v["metrics"].is_null() {
        let metrics = v["metrics"].as_object().ok_or_else(invalid)?;
        for name in [
            "v4_up",
            "v4_down",
            "v6_up",
            "v6_down",
            "band2_up",
            "band2_down",
            "band5_up",
            "band5_down",
            "band6_up",
            "band6_down",
            "bulk_bytes",
            "normal_bytes",
            "priority_bytes",
            "recoveries",
            "failures",
            "rebuilds",
            "usb_up_binds",
            "usb_inject",
            "usb_inject_busy",
            "usb_inject_lock_busy",
            "usb_inject_queue_busy",
            "usb_inject_ring_busy",
            "usb_inject_retry_ok",
            "usb_inject_err",
            "usb_miss_drop",
            "usb_tuple_miss",
            "usb_tag_miss",
            "usb_parse_miss",
            "usb_mac_miss",
            "usb_l4_miss",
            "usb_no_return",
            "usb_bad_path",
            "usb_mdma_rx",
            "usb_wired_binds",
            "usb_wired_sent",
            "usb_wired_drops",
            "usb_cell_up",
            "usb_cell_down",
            "usb_wired_up",
            "usb_wired_down",
            "usb_rx_bytes",
            "usb_tx_bytes",
            "usb_binds",
            "usb_sent",
            "usb_drops",
            "length_events",
            "fallbacks",
            "tx_busy",
            "dma_fail",
            "other",
            "dns",
            "web",
            "live",
            "rtc",
            "small",
            "tx",
            "rx",
            "idle_ms",
            "handshake_ms",
            "handshake_samples",
            "delay_high",
            "fair_up",
            "fair_down",
            "queue_moves",
            "queue_deferred",
            "game_flows",
            "game",
            "game_up",
            "game_down",
            "video",
            "download",
            "cap_up",
            "cap_down",
            "sampled",
            "idle",
            "loaded",
            "rtt",
            "jitter",
            "loss",
            "up_kbps",
            "down_kbps",
        ] {
            if let Some(value) = metrics.get(name) {
                out["metrics"][name] = json!(value.as_u64().ok_or_else(invalid)?);
            }
        }
    }
    Ok(out)
}

pub fn request(save: Option<&Value>) -> Result<Value> {
    if !Path::new(PROVIDER).is_file() && save.is_none() {
        return Ok(json!({"available":false}));
    }
    let mut args = vec!["-k", "1", "3", PROVIDER];
    if let Some(input) = save {
        args.push("apply");
        for k in ["mode", "expected"] {
            match input[k].as_str() {
                Some("on") => args.push("on"),
                Some("off") => args.push("off"),
                _ => return Err(Error::new("invalid_input", "无效的硬件队列开关。")),
            }
        }
        if input.get("profile").is_some() || input.get("expected_profile").is_some() {
            args.push(profile(&input["profile"])?);
            args.push(profile(&input["expected_profile"])?);
        }
        if input.get("peer").is_some() || input.get("expected_peer").is_some() {
            profile(&input["profile"])?;
            args.push(peer(&input["peer"])?);
            args.push(peer(&input["expected_peer"])?);
        }
    } else {
        args.push("status");
    }
    let raw = run("/usr/bin/timeout", &args).map_err(|_| invalid())?;
    let output = snapshot(&raw)?;
    if let Some(input) = save {
        if output["enabled"] != (input["mode"] == "on")
            || (input.get("peer").is_some() && output["peer"] != input["peer"])
            || (input.get("profile").is_some() && output["profile"] != input["profile"])
        {
            return Err(invalid());
        }
    }
    if save.is_some_and(|input| input["profile"] == "2" && input["expected_profile"] != "2")
        && output["enabled"] == true && output["profile"] == "2"
    {
        crate::air6_notify::suggest_backup();
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn peer_validation() {
        for bad in [
            "01:02:03:04:05:06",
            "00:00:00:00:00:00",
            "ff:ff:ff:ff:ff:ff",
            "auto;",
            "",
        ] {
            assert!(peer(&json!(bad)).is_err());
        }
        assert!(peer(&json!("0a:11:02:03:04:05")).is_ok());
    }
    #[test]
    fn game_snapshot() {
        let mut v = json!({"version":1,"available":true,"enabled":true,"active":true,
            "backend":"ppe","scope":"cellular","profile":"0","interactive":true,
            "game_peer":"02:ab:cd:ef:12:34","metrics":{"game":1234,"game_up":431,"game_down":803,"game_flows":1}});
        let s = snapshot(&v.to_string()).unwrap();
        assert_eq!(s["game_peer"], v["game_peer"]);
        assert_eq!(s["metrics"]["game_down"], 803);
        v["game_peer"] = json!("auto");
        assert!(snapshot(&v.to_string()).is_err());
    }
    #[test]
    fn checks_profiles() {
        let mut v = json!({"version":1,"available":true,"enabled":true,"active":true,
            "backend":"driver","scope":"test","profile":"0","interactive":true});
        assert_eq!(snapshot(&v.to_string()).unwrap()["interactive"], true);
        for bad in [json!(0), json!("4"), json!(""), json!("01")] {
            v["profile"] = bad;
            assert!(snapshot(&v.to_string()).is_err());
        }
    }
    #[test]
    fn retains_actual_link_states() {
        let mut v = json!({"version":1,"available":true,"enabled":true,"active":true,
            "backend":"driver","scope":"test","wed_rx":false,"wed_rx_hif2":true,
            "usb_flowtable":true,"usb_egress_qos":false});
        let status = snapshot(&v.to_string()).unwrap();
        assert_eq!(status["wed_rx"], false);
        assert_eq!(status["wed_rx_hif2"], true);
        assert_eq!(status["usb_flowtable"], true);
        assert_eq!(status["usb_egress_qos"], false);
        v["wed_rx"] = json!("true");
        assert!(snapshot(&v.to_string()).is_err());
    }

    #[test]
    fn validates_optional_path_counters() {
        let mut v = json!({"version":1,"available":true,"enabled":true,"active":true,
            "backend":"driver","scope":"test","paths":{"wifi":0,"cellular":45,
            "wifi_to_cellular":19,"cellular_to_wifi":3,"modem_priority_packets":312,
            "extra":"ignore"}});
        let out = snapshot(&v.to_string()).unwrap();
        assert_eq!(out["paths"]["wifi"], 0);
        assert_eq!(out["paths"]["modem_priority_packets"], 312);
        assert!(out["paths"].get("extra").is_none());
        assert!(out["paths"].get("wired").is_none());
        for bad in [json!({"cellular":-1}), json!({"wifi":"1"}), json!([])] {
            v["paths"] = bad;
            assert!(snapshot(&v.to_string()).is_err());
        }
    }
    #[test]
    fn validates_capabilities_and_counters() {
        assert_eq!(
            snapshot(r#"{"version":1,"available":false}"#).unwrap()["available"],
            false
        );
        let mut v = json!({"version":1,"available":true,"enabled":true,"active":true,
            "backend":"driver","scope":"LAN","bindings":{"priority":3,"normal":4,"bulk":0}});
        assert_eq!(snapshot(&v.to_string()).unwrap()["bindings"]["priority"], 3);
        v["enabled"] = json!(false);
        assert!(snapshot(&v.to_string()).is_err());
        v["active"] = json!(false);
        v["bindings"]["normal"] = json!(-1);
        assert!(snapshot(&v.to_string()).is_err());
        v["bindings"] = Value::Null;
        assert!(snapshot(&v.to_string()).is_ok());
        v["version"] = json!(2);
        assert!(snapshot(&v.to_string()).is_err());
    }
    #[test]
    fn usb_status_is_optional_and_typed() {
        let mut v = json!({"version":1,"available":true,"enabled":true,"active":true,
            "backend":"ppe","scope":"test","usb_attached":true,"usb_carrier":false,
            "metrics":{"usb_inject":33,"usb_tx_bytes":4294967301u64,"usb_tuple_miss":91,
                       "usb_inject_lock_busy":1,"usb_inject_queue_busy":2,"usb_inject_ring_busy":3,
                       "usb_inject_retry_ok":4,"usb_cell_down":243336,"usb_wired_sent":23,"usb_sent":0,"usb_tag_miss":0}});
        for protocol in ["ncm", "ecm", "rndis"] {
            v["usb_protocol"] = json!(protocol);
            let out = snapshot(&v.to_string()).unwrap();
            assert_eq!(out["metrics"], v["metrics"]);
            assert_eq!(out["usb_protocol"], protocol);
            assert_eq!(out["usb_carrier"], false);
        }
        v["usb_protocol"] = json!("unknown");
        assert!(snapshot(&v.to_string()).is_err());
        v["usb_protocol"] = json!("ecm");
        v["metrics"]["usb_sent"] = json!(-1);
        assert!(snapshot(&v.to_string()).is_err());
    }
    #[test]
    fn bounded_hardware_metrics() {
        let mut v = json!({"version":1,"available":true,"enabled":true,"active":true,
            "backend":"ppe","scope":"lan","metrics":{"usb_binds":3,"usb_sent":4294967295u64,"usb_drops":0,"v4_up":4294967297u64,"idle_ms":16,"handshake_ms":76,"handshake_samples":18,"delay_high":1,"fair_up":0,"fair_down":1,"queue_moves":7,"queue_deferred":0,"unexpected":2}});
        let out = snapshot(&v.to_string()).unwrap();
        assert_eq!(out["metrics"]["v4_up"], 4294967297u64);
        assert_eq!(out["metrics"]["usb_binds"], 3);
        assert_eq!(out["metrics"]["usb_sent"], 4294967295u64);
        assert_eq!(out["metrics"]["usb_drops"], 0);
        assert_eq!(out["metrics"]["queue_moves"], 7);
        assert_eq!(out["metrics"]["idle_ms"], 16);
        assert_eq!(out["metrics"]["fair_down"], 1);
        assert_eq!(out["metrics"]["queue_deferred"], 0);
        assert!(out["metrics"].get("unexpected").is_none());
        for bad in [json!({"v6_up":-1}), json!({"recoveries":"0"}), json!([])] {
            v["metrics"] = bad;
            assert!(snapshot(&v.to_string()).is_err());
        }
    }
}
