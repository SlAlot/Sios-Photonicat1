// Offline exercise only. Reuse the stock network readers without forking their code.
#[path = "../openwrt/mod.rs"]
mod base;
use crate::platform::{Error, Result, call};
use serde_json::{Value, json};

pub const METHODS: &[&str] = &[
    "overview",
    "wireless",
    "wired",
    "device_identity",
    "system_time",
    "hardware_status",
];

fn power() -> Result<Value> {
    let invalid = || Error::unavailable("battery");
    if !crate::BOARD.power() {
        return Err(invalid());
    }
    let v = call("luci.swrt_power", "battery", json!({}))?;
    if v["ok"] != true {
        return Err(invalid());
    }
    let number = |key: &str, lo, hi| {
        v[key]
            .as_i64()
            .filter(|n| (lo..=hi).contains(n))
            .ok_or_else(invalid)
    };
    Ok(json!({
        "raw":number("percentage",0,100)?,
        "percent":number("display_percentage",0,100)?,
        "batteryMv":number("battery_mv",2500,5000)?,
        "supplyMv":number("supply_mv",0,24000)?,
        "boardC":number("temperature",-40,125)?,
        "external":v["external_power"].as_bool().ok_or_else(invalid)?
    }))
}

pub fn discover(allowed: &[&str]) -> Value {
    let mut result = base::discover(allowed);
    if allowed.contains(&"hardware_status") && power().is_ok() {
        result["features"] = json!(["battery"]);
    } else {
        result["methods"]
            .as_array_mut()
            .unwrap()
            .retain(|m| m != "hardware_status");
    }
    result
}

pub fn handle(method: &str, args: &Value, can: impl Fn(&str) -> bool) -> Result<Value> {
    if method == "hardware_status" {
        return Ok(json!({"ok":true,"power":power()?}));
    }
    if !base::METHODS.contains(&method) {
        return Err(Error::unavailable("method"));
    }
    let mut result = base::handle(method, args, &can)?;
    if method == "overview" && args["clients_only"] != "1" && can("hardware_status") {
        if let Ok(value) = power() {
            result["power"] = value;
        }
    }
    Ok(result)
}
