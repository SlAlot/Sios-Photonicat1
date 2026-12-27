use super::*;
pub fn request(method: &str, args: &Value) -> Result<Value> {
    if method == "ota" && args == &json!({"action":"discard"}) {
        let raw = crate::platform::run("/usr/libexec/swrt-upgrade", &["discard-local"])?;
        let v: Value = serde_json::from_str(&raw).map_err(|_| offline())?;
        if v["ok"] == true && v["state"]["phase"] == "idle" && v["release"].is_null() {
            return Ok(v);
        }
        return Err(conflict());
    }
    let (op, data) = match (method, args["action"].as_str()) {
        ("ota_status", None) => ("status", json!({})),
        ("ota", Some("source")) if matches!(args["source"].as_str(), Some("proxy" | "github")) => {
            ("set_source", json!({"source":args["source"]}))
        }
        ("ota", Some("check")) => ("check", json!({})),
        ("ota", Some("download")) => ("download", json!({})),
        ("ota", Some("install")) => {
            let digest = args["sha256"]
                .as_str()
                .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                .ok_or_else(invalid)?;
            let keep = args["keep"].as_bool().ok_or_else(invalid)?;
            let latest = request("ota_status", &json!({}))?;
            if latest["eligible"] != true
                || latest["state"]["phase"] != "ready"
                || latest["release"]["sha256"] != digest
            {
                return Err(conflict());
            }
            ("install", json!({"sha256":digest,"keep":u8::from(keep)}))
        }
        _ => return Err(invalid()),
    };
    let raw = crate::platform::run(
        "ubus",
        &[
            "-t",
            "22",
            "call",
            "luci.swrt_upgrade",
            op,
            &data.to_string(),
        ],
    )?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| offline())?;
    if v["ok"] != true || op == "status" && v["state"]["phase"].as_str().is_none() {
        return Err(offline());
    }
    Ok(v)
}

fn stage() -> Result<Value> {
    use std::env::var;
    if var("REQUEST_METHOD").as_deref() != Ok("POST") {
        return Err(invalid());
    }
    let header = var("HTTP_AUTHORIZATION").map_err(|_| Error::session())?;
    let token = header.strip_prefix("Bearer ").ok_or_else(Error::session)?;
    for m in ["ota", "ota_status"] {
        crate::platform::access(token, m)?;
    }
    let bytes = var("CONTENT_LENGTH")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|n| (1048576..=402653184).contains(n))
        .ok_or_else(invalid)?;
    let result = Command::new("/usr/libexec/swrt-upgrade")
        .args(["stage-local", &bytes.to_string()])
        .env_remove("HTTP_AUTHORIZATION")
        .stdin(Stdio::inherit())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| offline())?;
    let v: Value = serde_json::from_slice(&result.stdout).map_err(|_| offline())?;
    if !result.status.success()
        || v["ok"] != true
        || v["state"]["phase"] != "ready"
        || v["release"]["local"] != true
    {
        return Err(Error::new(
            "verification",
            v["message"].as_str().unwrap_or("固件预检失败。"),
        ));
    }
    Ok(v["release"].clone())
}
pub fn upload() {
    let reply = match stage() {
        Ok(v) => json!({"ok":true,"data":v}),
        Err(e) => json!({"ok":false,"error":e}),
    };
    println!("Content-Type: application/json\r\nCache-Control: no-store\r\n\r\n{reply}");
}
