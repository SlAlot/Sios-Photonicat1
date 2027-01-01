mod contract;
#[path = "../adapters/openwrt/mod.rs"]
mod device;
mod platform;
mod policy;
use policy::BOARD;
mod provider;
mod lock_schedule;
#[cfg(feature = "swrt")]
#[path = "../adapters/swrt/mod.rs"]
mod swrt;
use platform::{Error, Result};
use serde_json::{Value, json};
use std::io::{self, Read};

fn allowed(method: &str) -> bool {
    if !BOARD.method(method) { return false; }
    #[cfg(feature = "swrt")]
    if swrt::METHODS.contains(&method) {
        return true;
    }
    matches!(method, "logout" | "capabilities")
        || device::METHODS.contains(&method)
        || provider::handles(method)
}

fn dispatch(method: &str, input: Value) -> Result<Value> {
    let mut data = invoke(method, input)?;
    if matches!(method, "overview" | "hardware_status" | "hardware_save") {
        BOARD.filter(method, &mut data);
    }
    Ok(data)
}

fn invoke(method: &str, mut input: Value) -> Result<Value> {
    let schema = contract::describe();
    let fields = schema
        .get(method)
        .and_then(Value::as_object)
        .filter(|_| allowed(method))
        .ok_or_else(|| Error::new("unsupported", "设备不支持此功能。"))?;
    let params = input.as_object_mut().ok_or_else(Error::session)?;
    let token = params
        .remove("ubus_rpc_session")
        .and_then(|v| v.as_str().map(str::to_owned))
        .ok_or_else(Error::session)?;
    platform::access(&token, method)?;
    if params.iter().any(|(key, v)| {
        !fields
            .get(key)
            .is_some_and(|t| (t.is_string() && v.is_string()) || (t.is_boolean() && v.is_boolean()))
    }) {
        return Err(Error::new("invalid_input", "参数类型不正确。"));
    }
    if !BOARD.request(method, &input) {
        return Err(Error::new("unsupported", "设备未开放此操作。"));
    }
    if method == "logout" {
        return platform::call("session", "destroy", json!({"ubus_rpc_session":token}));
    }
    if method == "capabilities" {
        let methods: Vec<_> = contract::METHODS
            .iter()
            .map(|(m, _)| *m)
            .filter(|m| allowed(m) && (*m == "capabilities" || platform::access(&token, m).is_ok()))
            .collect();
        let methods: Vec<_> = methods
            .iter()
            .copied()
            .filter(|m| *m != "agent_status" || methods.contains(&"agent_action"))
            .collect();
        let local: Vec<_> = methods
            .iter()
            .copied()
            .filter(|m| !provider::handles(m))
            .collect();
        let mut profile = device::discover(&local);
        provider::extend(&mut profile, &methods);
        #[cfg(feature = "swrt")]
        swrt::discover(&mut profile, &local);
        profile["api"] = json!(1);
        let exposed = profile["methods"]
            .as_array_mut()
            .ok_or_else(|| Error::unavailable("capabilities"))?;
        exposed.retain(|m| m.as_str().is_some_and(|m| methods.contains(&m)));
        BOARD.restrict(&mut profile);
        return Ok(profile);
    }
    if method == "agent_status" {
        platform::access(&token, "agent_action")?;
    }
    if provider::handles(method) {
        let mut grants: Vec<_> = ["wireless", "wired", "cellular", "client_access", "hardware_status"]
            .into_iter()
            .filter(|m| (method == "overview" || (method=="hardware_save" && *m=="hardware_status")) && allowed(m) && platform::access(&token, m).is_ok())
            .collect();
        if method == "panel_control" && input["method"] == "lock_schedule_save"
        {
            for read in ["cellular", "panel_read"] {
                if allowed(read) && provider::handles(read) {
                    platform::access(&token, read)?;
                    grants.push(read);
                }
            }
        }
        let mut result = provider::invoke(method, &input, &token, &grants)?;
        if method=="overview" || method=="hardware_status" || method=="hardware_save" {
            let read = method=="hardware_status" || grants.contains(&"hardware_status");
            if !read || !provider::profile().features.iter().any(|s|s=="battery") {
                if let Some(obj)=result.as_object_mut() { obj.remove("power"); }
            }
        }
        return Ok(result);
    }
    let can = |other: &str| {
        !provider::handles(other) && allowed(other) && platform::access(&token, other).is_ok()
    };
    #[cfg(feature = "swrt")]
    if swrt::METHODS.contains(&method)
        || matches!(method, "overview" | "wired" | "wireless" | "system_time")
    {
        return swrt::handle(method, &input, &token, can);
    }
    device::handle(method, &input, can)
}

fn run() -> Result<Value> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("contract") => Ok(contract::describe()),
        // Offline inventory only. Does not run hardware probes or grant RPCs.
        #[cfg(feature = "swrt")]
        Some("port-kinds") => {
            let mut kinds = serde_json::Map::new();
            for &(kind, source) in swrt::KINDS {
                if allowed(source) && BOARD.request("config_submit", &json!({"kind":kind})) {
                    kinds.insert(kind.to_owned(), json!(source));
                }
            }
            Ok(Value::Object(kinds))
        }
        Some("list") => {
            let mut api = contract::describe();
            api.as_object_mut().unwrap().retain(|m, _| allowed(m));
            Ok(api)
        }
        Some("call") => {
            let method = args.next().unwrap_or_default();
            let max = if matches!(
                method.as_str(),
                "settings_backup_inspect" | "settings_backup_upload" | "config_submit"
            ) {
                65536
            } else {
                16384
            };
            let mut bytes = Vec::new();
            io::stdin()
                .take(max + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| Error::unavailable("rpcd"))?;
            if bytes.len() as u64 > max {
                return Err(Error::new("invalid_input", "请求过长。"));
            }
            let args = serde_json::from_slice(&bytes)
                .map_err(|_| Error::new("invalid_input", "请求格式无效。"))?;
            dispatch(&method, args).map(|data| json!({"ok":true,"data":data}))
        }
        _ => Err(Error::new("invalid_input", "仅支持 list 和 call。")),
    }
}

fn main() {
    #[cfg(feature = "swrt")]
    if std::env::args().nth(1).as_deref() == Some("swrt-upload") {
        return swrt::ota::upload();
    }
    match run() {
        Ok(data) => println!("{data}"),
        Err(error) => println!("{}", json!({"ok":false,"error":error})),
    }
}

#[cfg(test)]
#[path = "../adapters/example/mod.rs"]
mod example;
#[test]
fn partial_device() {
    let data = example::handle("overview", &json!({}), |_| false).unwrap();
    assert_eq!(data["lan"]["wireless"], json!([]));
    let caps = example::discover(example::METHODS);
    assert_eq!(caps["bands"], json!(["5g"]));
    assert!(example::handle("sms_list", &json!({}), |_| true).is_err());
}
#[test]
fn registered_methods_are_known() {
    let schema = contract::describe();
    for method in device::METHODS {
        assert!(schema[*method].is_object());
    }
    assert!(!allowed("shell"));
}
