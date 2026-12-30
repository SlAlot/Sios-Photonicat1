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

// Check nft's numeric rendering, not just the comment or the presence of ft.
// A second unguarded admission rule in forward would bypass the first one.
fn direct_policy_loaded() -> bool {
    run("nft", &["-n", "list", "chain", "inet", "fw4", "forward"])
        .is_ok_and(|chain| guarded_forward(&chain))
}

fn guarded_forward(chain: &str) -> bool {
    let mut found = false;
    let mut paused = false;
    for line in chain.lines() {
        let (rule, comment) = line.trim().split_once(" comment ").unwrap_or((line, ""));
        if comment.starts_with("\"!fw4: Sios early pause ") {
            if found { return false; }
            paused = true;
        }
        let Some((before, target)) = rule.split_once("flow add ") else { continue };
        if found || target.trim() != "@ft" || comment != r#""Sios direct offload""# {
            return false;
        }
        let words: Vec<_> = before.split_whitespace().collect();
        let body = match words.as_slice() {
            ["ct", "direction", "0" | "original", rest @ ..] => rest,
            _ if paused => return false,
            rest => rest,
        };
        let Some(rest) = body.strip_prefix(&[
            "iifname", "!=", r#""utun*""#, "oifname", "!=", r#""utun*""#,
            "iifname", "!=", r#""tun*""#, "oifname", "!=", r#""tun*""#,
        ]) else { return false };
        let ["meta", "mark", packet, "ct", "mark", connection, "meta", "l4proto", ..] = rest
            else { return false };
        if ![packet, connection].iter().all(|v| matches!(**v, "0" | "0x00000000" | "0x0")) {
            return false;
        }
        found = true;
    }
    found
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
            "protected": direct_policy_loaded()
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
    let mode = configured(row)?;
    if runtime()? != mode {
        return Err(Error::new("unavailable", "防火墙流表正在更新。"));
    }
    if mode == "software" && !direct_policy_loaded() {
        return Err(Error::new("unavailable", "未能确认流量卸载的分流保护规则。"));
    }
    Ok(())
}

#[test]
fn reject_unavailable_hardware_even_on_direct_rpc() {
    let err = plan(&json!({"mode":"hardware","expected":"software"}),&Snapshot::default()).err().unwrap();
    assert!(err.message().contains("不支持硬件流卸载"));
}

#[test]
fn direct_policy_requires_guards_and_single_admission() {
    let rule = r#"iifname != "utun*" oifname != "utun*" iifname != "tun*" oifname != "tun*" meta mark 0x00000000 ct mark 0x00000000 meta l4proto { 6, 17 } counter packets 0 bytes 0 flow add @ft comment "Sios direct offload""#;
    let pause = r#"iifname "br-lan" counter jump reject_to_wan comment "!fw4: Sios early pause example""#;
    assert!(guarded_forward(rule));
    assert!(guarded_forward(&format!("{pause}\nct direction 0 {rule}")));
    assert!(guarded_forward(&format!("{pause}\nct direction original {rule}")));
    assert!(!guarded_forward(&format!("{pause}\n{rule}")));
    assert!(!guarded_forward(&format!("{rule}\n{pause}")));
    assert!(!guarded_forward(&format!("{rule}\nflow add @ft")));
    assert!(!guarded_forward(&rule.replace("meta mark 0x00000000", "meta mark & 0xff00ffff 0")));
    assert!(!guarded_forward(&rule.replace("ct mark 0x00000000", "ct mark 0xa10000")));
    assert!(!guarded_forward(&rule.replace("utun*", "other*")));
    assert!(!guarded_forward("flow add @ft comment \"Sios direct offload\""));
    assert!(!guarded_forward(""));
}
