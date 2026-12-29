use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, run},
};
use serde_json::{Value, json};
use std::path::Path;

fn defaults(snapshot: &Snapshot) -> Result<(&str, &Value)> {
    let mut rows = snapshot
        .get("firewall")
        .unwrap_or(&Value::Null)
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, row)| row[".type"] == "defaults");
    rows.next()
        .filter(|_| rows.next().is_none())
        .map(|(id, row)| (id.as_str(), row))
        .ok_or_else(|| Error::new("unsupported", "无法识别防火墙默认配置。"))
}

fn enabled(value: Option<&Value>) -> Result<bool> {
    match value {
        None => Ok(false),
        Some(v) => match v.as_str() {
            Some("1" | "on" | "true" | "yes") => Ok(true),
            Some("0" | "off" | "false" | "no") => Ok(false),
            _ => Err(Error::new("unsupported", "无法识别当前流量卸载配置。")),
        },
    }
}

fn configured(row: &Value) -> Result<&'static str> {
    let software = enabled(row.get("flow_offloading"))?;
    let hardware = enabled(row.get("flow_offloading_hw"))?;
    Ok(match (software, hardware) {
        (true, true) => "hardware",
        (true, false) => "software",
        _ => "off",
    })
}

fn runtime() -> Result<&'static str> {
    let out = run("nft", &["-j", "list", "flowtables", "inet"])?;
    let state: Value = serde_json::from_str(&out).map_err(|_| Error::unavailable("流表状态"))?;
    let tables = state["nftables"]
        .as_array()
        .ok_or_else(|| Error::unavailable("流表状态"))?;
    if !tables.iter().any(|entry| {
        let table = &entry["flowtable"];
        table["table"] == "fw4" && table["name"] == "ft"
    }) {
        return Ok("off");
    }
    let out = run("nft", &["list", "flowtable", "inet", "fw4", "ft"])?;
    Ok(
        if out.lines().any(|line| {
            let mut words = line.split_whitespace();
            words.next() == Some("flags")
                && words.any(|word| word.trim_end_matches(',') == "offload")
        }) {
            "hardware"
        } else {
            "software"
        },
    )
}

fn sqm_enabled(snapshot: &Snapshot) -> Result<bool> {
    for queue in snapshot
        .get("sqm")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(_, q)| q)
    {
        if queue[".type"] == "queue" && enabled(queue.get("enabled"))? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn read(snapshot: &Snapshot) -> Result<Value> {
    let (_, row) = defaults(snapshot)?;
    Ok(json!({
        "supported": Path::new("/sbin/fw4").exists(),
        "hardware_flow_supported": false,
        "ethernet_offload": run("/usr/libexec/sios-gmac", &[]).ok()
            .and_then(|s| serde_json::from_str::<Vec<Value>>(&s).ok()),
        "mode": configured(row)?,
        "running_mode": runtime().ok(),
        "proxy_policy": {
            "openclash": Path::new("/etc/init.d/openclash").exists(),
            "passwall": Path::new("/etc/init.d/passwall").exists(),
            "passwall2": Path::new("/etc/init.d/passwall2").exists(),
            "protected":run("nft",&["list","chain","inet","fw4","forward"]).ok()
                .is_some_and(|s|s.lines().any(|l| l.contains("Sios direct offload") && l.contains("flow add @ft")))
        },
        "sqm_enabled": sqm_enabled(snapshot)?,
    }))
}

pub fn plan(args: &Value, snapshot: &Snapshot) -> Result<Plan> {

    let (mode, software, hardware) = match args["mode"].as_str() {
        Some("off") => ("off", "0", "0"),
        Some("software") => ("software", "1", "0"),
        Some("hardware") => return Err(Error::new("unsupported", "当前网卡驱动不支持硬件流卸载。")),
        _ => return Err(Error::new("invalid_input", "请选择有效的流量卸载模式。")),
    };
    if !Path::new("/sbin/fw4").exists() {
        return Err(Error::unavailable("firewall4"));
    }
    let (id, row) = defaults(snapshot)?;
    if args["expected"] != configured(row)? {
        return Err(Error::new("conflict", "加速模式已变更，请重新读取。"));
    }
    if mode != "off" && sqm_enabled(snapshot)? {
        return Err(Error::new("conflict", "SQM 正在使用，请先暂停队列管理。"));
    }
    let mut plan = Plan::default();
    if configured(row)? != mode {
        plan.set(
            "firewall",
            id,
            json!({
                "flow_offloading": software,
                "flow_offloading_hw": hardware,
            }),
        );
    }
    Ok(plan)
}

pub fn verify(snapshot: &Snapshot) -> Result<()> {
    let (_, row) = defaults(snapshot)?;
    if runtime()? != configured(row)? {
        return Err(Error::new("unavailable", "防火墙流表正在更新。"));
    }
    Ok(())
}

#[test]
fn reject_unavailable_hardware_even_on_direct_rpc() {
    let err = plan(&json!({"mode":"hardware","expected":"software"}),&Snapshot::default()).err().unwrap();
    assert!(err.message().contains("不支持硬件流卸载"));
}
