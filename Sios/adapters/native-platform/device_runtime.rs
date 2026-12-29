// Small, local observations only. No serial port, synthetic RPC session or second dialer.
use crate::platform::{Error, Result, call};
use serde_json::{Value, json};
use std::{fs, path::Path};

pub fn json_file(path: &str) -> Option<Value> {
    if fs::metadata(path).ok()?.len() > 65536 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}
pub fn modem() -> Option<Value> {
    let result = call(
        "uci",
        "get",
        json!({"config":"qmodem","type":"modem-device"}),
    )
    .ok()?;
    let mut rows = result["values"]
        .as_object()?
        .iter()
        .filter(|(_, v)| v["state"] == "enabled");
    let (id, v) = rows.next()?;
    if rows.next().is_some() || !crate::platform::valid_section(id) {
        return None;
    }
    let alias = v["alias"]
        .as_str()
        .filter(|s| !s.is_empty() && *s != "-")
        .unwrap_or(id);
    if !crate::platform::valid_section(alias) {
        return None;
    }
    let model = v["name"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| v["model"].as_str());
    let mut data = json!({"section":id,"model":model,"bus":v["data_interface"],"interface":alias,"dial_enabled":v["enable_dial"]=="1"});
    if crate::platform::uci("network", alias, Some("modem_config")).as_deref() == Some(id.as_str())
        && let Ok(link) = call(&format!("network.interface.{alias}"), "status", json!({}))
    {
        data["up"] = link["up"].clone();
        data["device"] = link["l3_device"].clone();
    }
    Some(data)
}
pub fn radio() -> Option<Value> {
    let device = modem()?;
    let sample = json_file("/var/run/sios-observe/radio")?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    valid_sample(&sample, &device, now).then_some(sample)
}
fn valid_sample(s: &Value, m: &Value, now: u64) -> bool {
    s["id"].is_string()
        && s["model"] != "unknown"
        && s["id"] == m["section"]
        && s["model"]
            .as_str()
            .zip(m["model"].as_str())
            .is_some_and(|(a, b)| !a.is_empty() && a.eq_ignore_ascii_case(b))
        && s["at"]
            .as_u64()
            .and_then(|t| now.checked_sub(t))
            .is_some_and(|age| age < 90000)
}
pub fn temperature() -> Option<f64> {
    let v = radio()?;
    let temp = &v["temperature"];
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis() as u64;
    if temp["stale"] != false || now.checked_sub(temp["observedAtMs"].as_u64()?)? > 90000 {
        return None;
    }
    temp["celsius"]
        .as_f64()
        .filter(|v| (-40.0..=150.0).contains(v))
}
pub fn soc() -> Option<f64> {
    fs::read_dir("/sys/class/thermal")
        .ok()?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let t = fs::read_to_string(p.join("type")).ok()?.to_lowercase();
            if !["cpu", "soc", "ap-thermal"]
                .iter()
                .any(|name| t.starts_with(name))
            {
                return None;
            }
            let v = fs::read_to_string(p.join("temp"))
                .ok()?
                .trim()
                .parse::<f64>()
                .ok()?
                / 1000.;
            (-40.0..=150.).contains(&v).then_some(v)
        })
        .max_by(f64::total_cmp)
}
pub fn inventory() -> Value {
    let model = fs::read_to_string("/tmp/sysinfo/model")
        .ok()
        .map(|m| m.trim().to_string());
    let ports=fs::read_dir("/sys/class/net").into_iter().flatten().flatten().filter_map(|d|{
        let name=d.file_name().into_string().ok()?;
        if !(name=="wan"||name.starts_with("lan")||name.starts_with("eth")){return None}
        Some(json!({"name":name,"carrier":fs::read_to_string(d.path().join("carrier")).ok().and_then(|v|match v.trim(){"0"=>Some(false),"1"=>Some(true),_=>None})}))
    }).collect::<Vec<_>>();
    json!({"model":model,"version":json_file("/etc/swrt-release.json").and_then(|v|v["version"].as_str().map(String::from)).or_else(||fs::read_to_string("/etc/swrt-release").ok()?.trim().strip_prefix("SWRT_RELEASE=").map(|s|s.trim_matches(char::from(39)).to_owned())),"ports":ports,"modem":modem(),
        "hardware":Path::new("/usr/sbin/swrt-leds").is_file(),"queues":Path::new("/usr/libexec/sios/hnat-qos").is_file(),
        "nativeRouting":Path::new("/etc/init.d/sios-multiwan").is_file()})
}
pub fn overview() -> Value {
    json!({"device":inventory(),"radio":radio(),"temperature":soc(),"uplinks":crate::multiwan::live_status().ok(),"traffic":crate::air6_traffic::status()})
}
pub fn unsupported() -> Error {
    Error::new(
        "unsupported",
        "没有已授权的设备接口，请使用 Sios 对应的管理页面。",
    )
}
pub fn cellular() -> Result<Value> {
    Ok(json!({"device":modem().ok_or_else(unsupported)?,"radio":radio()}))
}
#[test]
fn radio_identity_and_age() {
    let d = json!({"model":"abc","section":"slot"});
    let s = json!({"model":"ABC","id":"slot","at":10});
    assert!(valid_sample(&s, &d, 11));
    assert!(!valid_sample(&s, &d, 9));
    assert!(!valid_sample(&s, &d, 90010));
    assert!(!valid_sample(
        &s,
        &json!({"model":"abc","section":"other"}),
        12
    ));
}
