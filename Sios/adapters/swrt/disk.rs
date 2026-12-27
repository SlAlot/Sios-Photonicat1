use super::*;
use sha2::{Digest, Sha256};
fn request(method: &str, args: Value) -> Result<Value> {
    let raw = crate::platform::run(
        "ubus",
        &[
            "-t",
            "22",
            "call",
            "luci.swrt_disk_keepalive",
            method,
            &args.to_string(),
        ],
    )?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| offline())?;
    if v["ok"] != true {
        return Err(Error::new(
            "unconfirmed",
            "硬盘服务未确认操作，请重新读取。",
        ));
    }
    Ok(v)
}
fn id(s: &str) -> bool {
    s.strip_prefix("serial-")
        .or_else(|| s.strip_prefix("wwid-"))
        .is_some_and(|v| {
            v.len() == 64
                && v.bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}
fn normalize(v: Value) -> Result<Value> {
    let selected = v["selected"].as_array().ok_or_else(offline)?;
    if !v["enabled"].is_boolean()
        || !v["running"].is_boolean()
        || !v["usb_awake"].is_boolean()
        || !v["interval"]
            .as_u64()
            .is_some_and(|n| (10..=3600).contains(&n))
        || selected.iter().any(|s| !s.as_str().is_some_and(id))
    {
        return Err(offline());
    }
    let mut devices = vec![];
    for row in v["devices"].as_array().ok_or_else(offline)? {
        if row["selectable"] == true && row["id"].as_str().is_some_and(id) {
            devices.push(json!({"id":row["id"],"name":row["name"],"model":row["model"],"bytes":row["bytes"]}))
        }
    }
    let rev = format!(
        "{:x}",
        Sha256::digest(
            json!([
                v["enabled"],
                v["usb_awake"],
                v["interval"],
                selected,
                devices
            ])
            .to_string()
            .as_bytes()
        )
    );
    Ok(
        json!({"revision":rev,"enabled":v["enabled"],"running":v["running"],"usb_awake":v["usb_awake"],"interval":v["interval"],"selected":selected,"devices":devices}),
    )
}
pub fn read() -> Result<Value> {
    normalize(request("status", json!({}))?)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "action")]
enum Edit {
    Test {
        id: String,
    },
    Save {
        enabled: bool,
        usb_awake: bool,
        interval: u32,
        devices: Vec<String>,
    },
}
pub fn save(args: &Value) -> Result<Value> {
    let mut payload: Value = serde_json::from_str(args["payload"].as_str().ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let obj = payload.as_object_mut().ok_or_else(invalid)?;
    if obj.remove("section") != Some(json!("disk")) || obj.remove("confirm") != Some(json!(true)) {
        return Err(invalid());
    }
    let old = read()?;
    if obj.remove("revision").as_ref() != Some(&old["revision"]) {
        return Err(conflict());
    }
    let online = |s: &str| {
        old["devices"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == s)
    };
    match serde_json::from_value(payload).map_err(|_| invalid())? {
        Edit::Test { id } if online(&id) => {
            request("test", json!({"id":id}))?;
        }
        Edit::Save {
            enabled,
            usb_awake,
            interval,
            devices,
        } => {
            if !(10..=3600).contains(&interval)
                || enabled && devices.is_empty()
                || devices.len() > 16
                || devices.iter().enumerate().any(|(i, s)| {
                    !id(s)
                        || devices[..i].contains(s)
                        || (!online(s) && !old["selected"].as_array().unwrap().contains(&json!(s)))
                })
            {
                return Err(invalid());
            }
            request(
                "configure",
                json!({"enabled":enabled,"usb_awake":usb_awake,"interval":interval,"devices":devices}),
            )?;
            for _ in 0..6 {
                let v = read()?;
                if v["enabled"] == enabled
                    && v["running"] == enabled
                    && v["usb_awake"] == usb_awake
                    && v["interval"] == interval
                    && v["selected"] == json!(devices)
                {
                    return Ok(json!({"ok":true,"disk":v}));
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            return Err(Error::new(
                "verification",
                "硬盘配置或进程未确认，请刷新检查。",
            ));
        }
        _ => return Err(invalid()),
    }
    Ok(json!({"ok":true,"disk":read()?}))
}
#[test]
fn disk_filters_system_and_private_fields() {
    assert!(normalize(json!({})).is_err());
    let key = format!("wwid-{}", "b".repeat(64));
    assert!(id(&key) && !id("/dev/sda"));
    let v=normalize(json!({"enabled":false,"running":false,"usb_awake":true,"interval":60,"selected":[],"devices":[{"id":key,"selectable":true,"serial":"private"},{"selectable":false}]})).unwrap();
    assert_eq!(v["devices"].as_array().unwrap().len(), 1);
    assert!(!v.to_string().contains("private"))
}
