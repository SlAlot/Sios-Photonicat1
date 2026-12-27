use crate::platform::{Error, Result};
use serde_json::{Value, json};
use std::fs;
const CONFIG: &str = "/etc/sios/sms-forward.json";
const TEST_REQUEST: &str = "/run/sios-sms-forward-test-request.json";
const TEST_RESULT: &str = "/run/sios-sms-forward-test-result.json";
const STATE: &str = "/run/sios-sms-forward-state.json";
fn config() -> Result<Value> {
    match fs::read(CONFIG) {
        Ok(b) => serde_json::from_slice(&b).map_err(|_| Error::unavailable("短信转发设置")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(json!({"token":"","enabled":false,"pollSeconds":10}))
        }
        _ => Err(Error::unavailable("短信转发设置")),
    }
}
pub(crate) fn valid(token: &str) -> bool {
    (16..=128).contains(&token.len())
        && token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
pub fn status() -> Result<Value> {
    let c = config()?;
    let token = c["token"].as_str().unwrap_or("");
    let enabled = c["enabled"] == true && valid(token);
    let mut runtime = json!({"state":if enabled{"starting"}else{"disabled"}});
    if enabled
        && let Ok(raw) = fs::read(STATE)
        && let Ok(s) = serde_json::from_slice::<Value>(&raw)
        && s["generation"] == c["generation"]
    {
        for key in [
            "state", "accepted", "rejected", "unknown", "pending", "error",
        ] {
            runtime[key] = s[key].clone();
        }
    }
    let test = [TEST_REQUEST, TEST_RESULT].into_iter().find_map(|path| {
        let state: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
        (state["generation"].is_u64() && state["generation"] == c["generation"])
            .then(|| state["status"].clone())
    });
    Ok(
        json!({"test":test,"enabled":enabled,"supported":true,"provider":"pushplus","modem":"air6","receiveEnabled":true,"tokenSet":!token.is_empty(),"pollSeconds":c["pollSeconds"],"minimumPollSeconds":5,"runtime":runtime}),
    )
}
pub fn configure(args: &Value) -> Result<Value> {
    let _lock = crate::air6_cellular::lock_path("/var/lock/sios-sms-forward.lock")?;
    let old = config()?;
    let invalid = || Error::new("invalid_input", "请检查 PushPlus 密钥和转发设置。");
    let clear = args["clearToken"].as_bool().unwrap_or(false);
    let enable = args["enabled"].as_bool().ok_or_else(invalid)? && !clear;
    let input = args["token"].as_str().unwrap_or("").trim();
    let token = if clear {
        ""
    } else if input.is_empty() {
        old["token"].as_str().unwrap_or("")
    } else {
        input
    };
    if (enable || !token.is_empty()) && !valid(token) {
        return Err(invalid());
    }
    let interval = args["interval"]
        .as_str()
        .filter(|x| !x.is_empty())
        .map(|s| s.parse::<u64>().unwrap_or(0))
        .unwrap_or(old["pollSeconds"].as_u64().unwrap_or(10));
    if !(5..=300).contains(&interval) {
        return Err(invalid());
    }
    let changed = old["enabled"] != enable || old["token"] != token;
    if changed && enable {
        crate::air6_cellular::sync_modem_cache()?;
    }
    let generation = old["generation"].as_u64().unwrap_or(0) + u64::from(changed);
    let next =
        json!({"enabled":enable,"token":token,"generation":generation,"pollSeconds":interval});
    if old != next {
        crate::air6_notify::write_atomic(CONFIG, next.to_string().as_bytes())
            .map_err(|_| Error::unavailable("短信转发设置"))?;
    }
    let mut response = status()?;
    if !token.is_empty() && old["token"] != token {
        let request = json!({"generation":generation,"status":"pending"});
        let queued = crate::air6_notify::write_atomic(TEST_REQUEST, request.to_string().as_bytes());
        response["test"] = json!(if queued.is_ok() {
            "pending"
        } else {
            "unavailable"
        });
    }
    Ok(response)
}
#[test]
fn token_filter() {
    assert!(valid("1234567890abcde_"));
    assert!(!valid("short"));
    assert!(!valid("1234567890abcde "));
    assert!(!valid(&"a".repeat(129)));
}
