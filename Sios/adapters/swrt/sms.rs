// The network-panel executable checks the secondary ACL and binds a one-use
// confirmation to the current modem revision. Keep message bodies off argv.
use super::*;
fn panel(op: &str, args: Value, token: &str) -> Result<Value> {
    invoke("/usr/libexec/rpcd/network-panel", op, &args, token)
}
pub fn handle(m: &str, a: &Value, token: &str, can: impl Fn(&str) -> bool) -> Result<Value> {
    if !can("cellular") || !can("panel_read") {
        return Err(unsupported());
    }
    if m == "sms_forward_settings" {
        return panel(m, json!({}), token);
    }
    let modem = a["section"].as_str().unwrap_or("");
    let status = panel("status", json!({"modem":modem}), token)?;
    let active = status["selectedModem"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(offline)?;
    let caps = &status["capabilities"];
    if m == "sms_forward_configure" {
        if caps["smsForward"] != true || !can("sms_forward_settings") {
            return Err(unsupported());
        }
        let old = panel("sms_forward_settings", json!({}), token)?;
        let seconds = match a.get("interval") {
            Some(s) => s
                .as_str()
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|n| (10..=86400).contains(n))
                .ok_or_else(invalid)?,
            None => old["pollSeconds"].as_u64().ok_or_else(offline)? as u32,
        };
        return panel(
            m,
            json!({"modem":active,"enabled":a["enabled"].as_bool().ok_or_else(invalid)?,
            "receiveEnabled":a["receiveEnabled"].as_bool().or_else(||old["receiveEnabled"].as_bool()).ok_or_else(invalid)?,
            "clearToken":a["clearToken"].as_bool().unwrap_or(false),"token":a["token"].as_str().unwrap_or(""),"pollSeconds":seconds}),
            token,
        );
    }
    if active != modem || caps["sms"] != true {
        return Err(unsupported());
    }
    if m == "sms_list" {
        let v = panel(m, json!({"modem":modem}), token)?;
        if a["refresh"] == true || v["loaded"] != true || v["stale"] == true {
            if !can("panel_control") {
                return Err(offline());
            }
            return panel("sms_refresh", json!({"modem":modem}), token);
        }
        return Ok(v);
    }
    let operation = match m {
        "sms_send" if caps["smsSend"] == true => {
            json!({"type":"send","number":a["recipient"].as_str().ok_or_else(invalid)?,"content":a["content"].as_str().ok_or_else(invalid)?})
        }
        "sms_delete" if caps["smsDelete"] == true => {
            json!({"type":"delete","id":a["ids"].as_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit())).ok_or_else(invalid)?})
        }
        _ => return Err(unsupported()),
    };
    let mut body = json!({"modem":modem,"operation":operation.to_string()});
    let pre = panel("sms_prepare", body.clone(), token)?;
    body["confirmation"] = json!(
        pre["confirmation"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(offline)?
    );
    panel("sms_execute", body, token)
}
