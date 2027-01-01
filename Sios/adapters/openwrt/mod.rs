// The stock port only reads netifd and system state. Never forward a UCI
// wireless object: it contains keys, RADIUS secrets and sometimes WPS PINs.
use crate::platform::{Error, Result, call};
use serde_json::{Value, json};

pub const METHODS: &[&str] = &[
    "overview",
    "wireless",
    "wired",
    "device_identity",
    "system_time",
];

fn networks(raw: &Value) -> Vec<Value> {
    let mut rows = Vec::new();
    for (name, radio) in raw.as_object().into_iter().flatten() {
        for iface in radio["interfaces"].as_array().into_iter().flatten() {
            let config = &iface["config"];
            if config["mode"] != "ap" || !config["ssid"].is_string() {
                continue;
            }
            let band = radio["config"]["band"].as_str().unwrap_or("unknown");
            let mut row = json!({"radio":name,"section":iface["section"],"ssid":config["ssid"],
                "security":config["encryption"],"band":band,"channel":radio["config"]["channel"],
                "active":radio["up"]==true && config["disabled"]!=true,"editable":false});
            // Some netifd builds omit credentials. Omission is not proof of an open AP.
            if let Some(key) = config["key"].as_str() {
                row["has_key"] = json!(!key.is_empty());
            }
            rows.push(row);
        }
    }
    rows
}

fn wireless() -> Result<Vec<Value>> {
    Ok(networks(&call("network.wireless", "status", json!({}))?))
}
fn wan() -> Result<Value> {
    let raw = call("network.interface.wan", "status", json!({}))?;
    if !raw["up"].is_boolean() {
        return Err(Error::unavailable("WAN"));
    }
    Ok(
        json!({"device":raw["device"],"up":raw["up"],"protocol":raw["proto"],"editable":false,
        "runtime":{"known":true,"up":raw["up"],"device":raw["l3_device"],"protocol":raw["proto"],
        "addresses":raw["ipv4-address"],"dns":raw["dns-server"]}}),
    )
}
fn board() -> Result<Value> {
    let b = call("system", "board", json!({}))?;
    Ok(
        json!({"model":b["model"],"hostname":b["hostname"],"kernel":b["kernel"],"release":b["release"]}),
    )
}
pub fn discover(allowed: &[&str]) -> Value {
    let mut enabled = allowed.to_vec();
    let mut bands = Vec::new();
    if allowed.contains(&"wireless") {
        for row in wireless().unwrap_or_default() {
            if !bands.contains(&row["band"]) {
                bands.push(row["band"].clone())
            }
        }
        if bands.is_empty() {
            enabled.retain(|m| *m != "wireless")
        }
    }
    if allowed.contains(&"wired") && wan().is_err() {
        enabled.retain(|m| *m != "wired")
    }
    json!({"methods":enabled,"bands":bands,"kinds":[],"features":[]})
}
pub fn handle(method: &str, args: &Value, can: impl Fn(&str) -> bool) -> Result<Value> {
    match method {
        "wireless" => Ok(json!(wireless()?)),
        "wired" => wan(),
        "device_identity" => board(),
        "system_time" => {
            let info = call("system", "info", json!({}))?;
            Ok(json!({"localtime":info["localtime"],"uptime":info["uptime"]}))
        }
        "overview" => {
            let info = call("system", "info", json!({}))?;
            let memory = &info["memory"];
            let used = match (memory["total"].as_u64(), memory["available"].as_u64()) {
                (Some(total), Some(free)) if total > 0 && free <= total => {
                    Some(100.0 * (total - free) as f64 / total as f64)
                }
                _ => None,
            };
            let profiles = if can("wireless") {
                wireless().ok()
            } else {
                None
            };
            let lan = json!({"wireless":profiles.as_deref().unwrap_or_default(),"stale":profiles.is_none()});
            if args["clients_only"] == "1" {
                return Ok(lan);
            }
            let uplink = if can("wired") { wan().ok() } else { None };
            Ok(json!({"version":env!("CARGO_PKG_VERSION"),"board":board()?,
                "system":{"uptime":info["uptime"],"memory":{"usedPercent":used}},
                "lan":lan,"wan":uplink,"routes":{"status":{"ipv4":"unknown","ipv6":"unknown"}},
                "radio":{"stale":true,"serving":[]},"wlmb_available":false}))
        }
        _ => Err(Error::new("unsupported", "设备不支持此功能。")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ap_only_no_secrets() {
        let rows = networks(
            &json!({"radio0":{"up":true,"config":{"band":"5g"},"interfaces":[
 {"section":"main","config":{"mode":"ap","ssid":"Home","key":"private","auth_secret":"private"}},
 {"config":{"mode":"sta","ssid":"Private upstream"}}]}}),
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["has_key"], true);
        assert_eq!(rows[0]["band"], "5g");
        assert!(!json!(rows).to_string().contains("private"));
    }
}
