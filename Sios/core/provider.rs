// The adapter is a local device service. The manifest is compiled with the
// rpcd executable so the registration, staged ACL and web UI agree.
use crate::platform::{Error, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    sync::OnceLock,
    time::Duration,
};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Profile {
    pub methods: Vec<String>,
    pub kinds: Vec<String>,
    pub features: Vec<String>,
    pub bands: Vec<String>,
}
pub fn profile() -> &'static Profile {
    static CONFIG: OnceLock<Profile> = OnceLock::new();
    CONFIG.get_or_init(|| {
        serde_json::from_str(include_str!("../adapters/provider.json"))
            .expect("invalid provider manifest")
    })
}
pub fn handles(m: &str) -> bool {
    profile().methods.iter().any(|s| s == m)
}
pub fn extend(data: &mut Value, allowed: &[&str]) {
    merge(data, allowed, profile());
}

fn merge(data: &mut Value, allowed: &[&str], cfg: &Profile) {
    let handles = |m: &str| cfg.methods.iter().any(|name| name == m);
    let list = data["methods"].as_array_mut().unwrap();
    for &m in allowed {
        if handles(m) && !list.iter().any(|name| name == m) {
            list.push(json!(m));
        }
    }
    if handles("wireless") && allowed.contains(&"wireless") {
        data["bands"] = json!(cfg.bands);
    }
    // A provider may coexist with a native adapter. Keep native discoveries
    // and restrict battery grants after combining both sources.
    let mut flags = data["features"].as_array().cloned().unwrap_or_default();
    for flag in &cfg.features {
        if !flags.iter().any(|f| f.as_str() == Some(flag.as_str())) {
            flags.push(json!(flag));
        }
    }
    flags.retain(|flag| match flag.as_str() {
        Some("lock_schedule") => ["cellular", "panel_read", "panel_control"]
            .iter().all(|m| handles(m) && allowed.contains(m)),
        Some("battery") => allowed.contains(&"hardware_status"),
        Some("battery_policy") => allowed.contains(&"hardware_status") && allowed.contains(&"hardware_save"),
        Some(_) => true,
        None => false,
    });
    data["features"] = Value::Array(flags);
    if !allowed.contains(&"config_submit") || !allowed.contains(&"config_status") {
        data["kinds"] = json!([]);
    } else if handles("config_submit") {
        data["kinds"] = json!(cfg.kinds);
    }
}
pub fn invoke(method: &str, args: &Value, token: &str, grants: &[&str]) -> Result<Value> {
    let invalid = || Error::new("invalid_input", "请检查接口参数。");
    match method {
        "hardware_save" if args["section"] == "power" => {
            let enabled = |name| profile().features.iter().any(|flag| flag == name);
            if !enabled("battery") || !enabled("battery_policy") || !grants.contains(&"hardware_status") {
                return Err(Error::new("unsupported", "未启用电源策略。"));
            }
            let payload: Value = serde_json::from_str(args["payload"].as_str().ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            if payload["section"] != "power" || payload["confirm"] != true
                || payload["revision"].as_str().is_none_or(str::is_empty) {
                return Err(invalid());
            }
        }
        "config_submit" | "config_status" => {
            if (method == "config_submit" || args.get("id").is_some())
                && !args["id"]
                    .as_str()
                    .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                return Err(invalid());
            }
            if method == "config_submit" {
                if !profile().kinds.iter().any(|k| args["kind"] == *k) {
                    return Err(Error::new("unsupported", "未注册该配置类型。"));
                }
                let payload: Value =
                    serde_json::from_str(args["payload"].as_str().ok_or_else(invalid)?)
                        .map_err(|_| invalid())?;
                if !payload.is_object() {
                    return Err(invalid());
                }
            }
        }
        "panel_read" => {
            if !matches!(
                args["method"].as_str(),
                Some(
                    "settings"
                        | "control_result"
                        | "lock_status"
                        | "sms_list"
                        | "wifi_pairing_status"
                        | "network_mode_status"
                )
            ) {
                return Err(invalid());
            }
        }
        "panel_control" => {
            if !matches!(
                args["method"].as_str(),
                Some(
                    "configure"
                        | "refresh"
                        | "sms_refresh"
                        | "at_prepare"
                        | "at_execute"
                        | "lock_prepare"
                        | "lock_execute"
                        | "lock_schedule_save"
                        | "host_prepare"
                        | "host_execute"
                        | "network_mode_prepare"
                        | "network_mode_execute"
                        | "sms_settings_prepare"
                        | "sms_settings_execute"
                        | "sms_prepare"
                        | "sms_execute"
                )
            ) {
                return Err(invalid());
            }
            let payload: Value =
                serde_json::from_str(args["payload"].as_str().ok_or_else(invalid)?)
                    .map_err(|_| invalid())?;
            if args["method"] == "lock_schedule_save" {
                if !profile().features.iter().any(|flag| flag == "lock_schedule")
                    || !grants.contains(&"cellular")
                    || !grants.contains(&"panel_read")
                {
                    return Err(Error::new("unsupported", "未启用定时锁定。"));
                }
                if !crate::lock_schedule::valid_request(&payload) {
                    return Err(invalid());
                }
            }
            if !payload.is_object() {
                return Err(invalid());
            }
        }
        "signaling_start"
            if !matches!(
                args["filter"].as_str(),
                Some("standard" | "slim" | "ps_only")
            ) || !matches!(
                args["duration"].as_str(),
                Some("0" | "30" | "60" | "120" | "300")
            ) =>
        {
            return Err(invalid());
        }
        "signaling_packets" => {
            for (k, max) in [("offset", u32::MAX), ("limit", 200)] {
                if let Some(v) = args.get(k) {
                    let n = v
                        .as_str()
                        .and_then(|s| s.parse::<u32>().ok())
                        .ok_or_else(invalid)?;
                    if n > max || (k == "limit" && n == 0) {
                        return Err(invalid());
                    }
                }
            }
        }
        _ => {}
    }
    // Give jobs a stable owner without disclosing the bearer session to the adapter.
    let owner = format!("{:x}", Sha256::digest(token.as_bytes()));
    let request = json!({"api":1,"method":method,"args":args,"owner":owner,"grants":grants});
    let path = option_env!("SIOS_PROVIDER_SOCKET").unwrap_or("/var/run/sios/provider.sock");
    let unavailable = |_| Error::unavailable("设备适配服务");
    let mut socket = UnixStream::connect(path).map_err(unavailable)?;
    let timeout = Some(Duration::from_secs(4));
    socket.set_read_timeout(timeout).map_err(unavailable)?;
    socket.set_write_timeout(timeout).map_err(unavailable)?;
    writeln!(socket, "{request}").map_err(unavailable)?;
    let mut line = Vec::new();
    BufReader::new(socket)
        .take(2 * 1024 * 1024 + 1)
        .read_until(b'\n', &mut line)
        .map_err(unavailable)?;
    if line.last() != Some(&b'\n') || line.len() > 2 * 1024 * 1024 {
        return Err(Error::unavailable("设备响应"));
    }
    let response: Value =
        serde_json::from_slice(&line).map_err(|_| Error::unavailable("设备响应"))?;
    if response["ok"] == true && response.get("data").is_some() {
        return Ok(response["data"].clone());
    }
    let err = &response["error"];
    let code = match err["code"].as_str() {
        Some("invalid_input") => "invalid_input",
        Some("unsupported") => "unsupported",
        Some("incorrect") => "incorrect",
        Some("permission") => "permission",
        Some("unconfirmed") => "unconfirmed",
        Some("not_found") => "not_found",
        Some("verification") => "verification",
        Some("conflict") => "conflict",
        Some("busy") => "busy",
        Some("forbidden") => "forbidden",
        _ => "unavailable",
    };
    Err(Error::new(
        code,
        err["message"]
            .as_str()
            .unwrap_or("适配服务未返回有效结果。"),
    ))
}

#[cfg(test)]
#[test]
fn native_capabilities_survive_empty_provider() {
    let native = json!({
        "methods":["hardware_status","config_submit","config_status"],
        "features":["battery","battery_policy","topology"],"kinds":["wifi"]
    });
    let mut read = native.clone();
    merge(&mut read, &["hardware_status","config_submit","config_status"], &Profile::default());
    assert_eq!(read["features"],json!(["battery","topology"]));
    assert_eq!(read["kinds"],json!(["wifi"]));
    let mut denied = native;
    merge(&mut denied, &[], &Profile::default());
    assert_eq!(denied["features"],json!(["topology"]));
    assert_eq!(denied["kinds"],json!([]));
}

#[cfg(test)]
#[test]
fn provider_owns_only_its_registered_operations() {
    let cfg = Profile {
        methods: vec!["config_submit".into(), "wireless".into()],
        features: vec!["battery".into(), "clients".into()],
        kinds: vec!["ddns".into()],
        bands: vec!["5g".into()],
    };
    let mut caps = json!({"methods":[],"features":["battery"],"kinds":["wifi"],"bands":[]});
    merge(&mut caps, &["hardware_status","config_submit","config_status"], &cfg);
    assert_eq!(caps["features"],json!(["battery","clients"]));
    assert_eq!(caps["bands"],json!([]));
    assert_eq!(caps["kinds"],json!(["ddns"]));
}
