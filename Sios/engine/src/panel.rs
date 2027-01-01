use crate::{
    modem,
    platform::{Error, Result, call},
    string,
};
use serde_json::{Value, json};

const OBJECT: &str = "network-panel";

pub fn request(session: &str, method: &str, mut params: Value) -> Result<Value> {
    params["ubus_rpc_session"] = json!(session);
    let value = call(OBJECT, method, params)?;
    if value["ok"] == true {
        return Ok(value["data"].clone());
    }
    Err(Error::new(
        "panel",
        value["error"]["message"]
            .as_str()
            .unwrap_or("网络面板未返回可用结果。")
            .chars()
            .take(240)
            .collect::<String>(),
    ))
}

pub fn cellular(session: &str, args: &Value) -> Result<Value> {
    let modem = args["modem"].as_str().unwrap_or("");
    let data = request(session, "status", json!({"modem":modem}))?;
    let radio = &data["radio"];
    let active = data["selectedModem"].as_str().unwrap_or("");
    let devices = data["modems"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| json!({"id":row["id"],"model":row["model"]}))
        .collect::<Vec<_>>();
    let mut qmodem = modem::list().unwrap_or_else(|_| json!([]));
    let allowed = crate::maintenance::permit(session, "ubus", "sios", "config_submit")
        .unwrap_or(false)
        && crate::maintenance::permit(session, "ubus", "sios", "modem_profile").unwrap_or(false);
    let mut profile = qmodem
        .as_array_mut()
        .into_iter()
        .flatten()
        .find(|row| row["section"] == active);
    if let Some(row) = profile.as_deref_mut() {
        row["can_apply"] = json!(allowed);
    }
    // SMS and AT replies are separate, explicit requests.
    Ok(json!({
        "modem":active, "modems":devices, "profile":profile,
        "capabilities":data["capabilities"],
        "radio":{
            "operator":radio["operator"],"pending":radio["pending"],"stale":radio["stale"],
            "serving":radio["serving"],"carriers":radio["carriers"],"neighbors":radio["neighbors"],
            "neighborState":radio["neighborState"],"model":radio["modem"]["model"],
            "temperature":radio["temperature"]["celsius"],
            "temperature_stale":radio["temperature"]["stale"],
            "subscription":radio["subscription"],"sessionQos":radio["sessionQos"]
        }
    }))
}

pub fn read(session: &str, args: &Value) -> Result<Value> {
    let method = string(args, "method")?;
    if method == "wifi_pairing_status" {
        crate::platform::access(session, "wireless")?;
        return crate::wireless::pairing_status();
    }
    let modem = || string(args, "modem");
    let payload = match method {
        "lock_status" => json!({"modem":modem()?,"force":args["force"] == true}),
        "sms_list" => json!({"modem":modem()?}),
        "settings" => json!({}),
        "control_result" => json!({"job":string(args,"job")?}),
        _ => return Err(Error::new("invalid_input", "未知的蜂窝读取操作。")),
    };
    request(session, method, payload)
}

pub fn control(session: &str, args: &Value) -> Result<Value> {
    let method = string(args, "method")?;
    let values: Value = serde_json::from_str(string(args, "payload")?)
        .map_err(|_| Error::new("invalid_input", "设备操作参数无效。"))?;
    let modem = || string(&values, "modem");
    let payload = match method {
        "lock_schedule_save" => {
            crate::platform::access(session, "panel_read")?;
            crate::platform::access(session, "cellular")?;
            json!({"payload": values.to_string()})
        }
        "lock_prepare" | "lock_execute" => {
            let operation = &values["operation"];
            if !operation.is_object() {
                return Err(Error::new("invalid_input", "缺少锁定参数。"));
            }
            let mut payload = json!({"modem":modem()?,"operation":operation.to_string()});
            if method == "lock_execute" {
                payload["revision"] = json!(string(&values, "revision")?);
                payload["confirmation"] = json!(string(&values, "confirmation")?);
            }
            payload
        }
        "at_prepare" | "at_execute" => {
            let command = string(&values, "command")?;
            let mut payload = json!({"modem":modem()?,"command":command});
            if method == "at_execute" {
                payload["confirmation"] = json!(string(&values, "confirmation")?);
            }
            payload
        }
        "host_prepare" | "host_execute" => {
            let enabled = values["enabled"]
                .as_bool()
                .ok_or_else(|| Error::new("invalid_input", "缺少双频合一状态。"))?;
            let operation = json!({"kind":"wifi_unify","enabled":enabled});
            let mut payload = json!({"operation":operation.to_string()});
            if method == "host_execute" {
                payload["revision"] = json!(string(&values, "revision")?);
                payload["confirmation"] = json!(string(&values, "confirmation")?);
            }
            payload
        }
        "configure" => {
            let enabled = values["enabled"]
                .as_bool()
                .ok_or_else(|| Error::new("invalid_input", "缺少自定义 AT 权限设置。"))?;
            let settings = request(session, "settings", json!({}))?;
            let interval = settings["interval"]
                .as_u64()
                .ok_or_else(|| Error::unavailable("网络面板配置"))?;
            json!({"interval":interval,"allowUnsafeAt":enabled})
        }
        "refresh" | "sms_refresh" => json!({"modem":modem()?}),
        _ => return Err(Error::new("invalid_input", "未知的设备控制操作。")),
    };
    request(session, method, payload)
}
