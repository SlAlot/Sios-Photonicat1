// Called only for candidates already checked against the external USB controller.
use super::*;
use crate::multiwan::{aggregate, primary};

fn protocol(name: &str) -> Option<&'static str> {
    if !valid_ifname(name) {
        return None;
    }
    let path = fs::read_link(Path::new("/sys/class/net").join(name).join("device/driver")).ok()?;
    match path.file_name()?.to_str()? {
        "rndis_host" => Some("rndis"),
        "cdc_ncm" => Some("ncm"),
        "cdc_ether" => Some("ecm"),
        "cdc_eem" => Some("eem"),
        "asix" | "ax88179_178a" | "r8152" => Some("ethernet"),
        _ => None,
    }
}

pub(super) fn describe(result: &mut Value, s: &Snapshot) {
    if let Some(rows) = result["devices"].as_array_mut() {
        for row in rows {
            row["protocol"] = json!(row["id"].as_str().and_then(protocol));
        }
    }
    let network = &s["network"][USB];
    result["protocol"] = json!(network["sios_protocol"].as_str().unwrap_or("auto"));
    result["policy"] = json!(
        if aggregate::active(s) && s["mwan3"]["sios_agg_usb"]["metric"] == "1" {
            "aggregate"
        } else if primary(s).ok() == Some("usb_tether") {
            "direct"
        } else {
            "backup"
        }
    );
}

pub(super) fn check(row: &Value) -> Result<()> {
    if let Some(p) = row["sios_protocol"].as_str() {
        if p != "auto" && row["device"].as_str().and_then(protocol) != Some(p) {
            return Err(err("上联协议与当前 USB 网卡不匹配，请刷新连接状态。"));
        }
    }
    Ok(())
}

pub(super) fn plan(a: &Value, s: &Snapshot, devices: &[String]) -> Result<Plan> {
    let live = if a["enabled"] == true && a["policy"] == "aggregate" {
        crate::multiwan::live_status()?
    } else {
        Value::Null
    };
    plan_with_status(a, s, devices, &live)
}

pub(super) fn plan_with_status(
    a: &Value,
    s: &Snapshot,
    devices: &[String],
    live: &Value,
) -> Result<Plan> {
    let on = a["enabled"]
        .as_bool()
        .ok_or_else(|| invalid("请选择工作模式。"))?;
    let mut plan = Plan::default();
    if aggregate::active(s) {
        if s["mwan3"]["sios_agg_usb"]["metric"] != "1" {
            return Err(err("请先在网络聚合中关闭现有聚合，保留原有线路选择。"));
        }
        plan = aggregate::build(&json!({"enabled":false}), s, None)?;
    }
    let base = plan.expected(s)?;
    let mut args = a.clone();
    if on {
        let p = string(a, "protocol")?;
        if !matches!(p, "auto" | "ecm" | "ncm" | "eem" | "rndis" | "ethernet") {
            return Err(invalid("上联协议无效。"));
        }
        let mut matching = devices
            .iter()
            .filter(|n| p == "auto" || protocol(n) == Some(p));
        let first = matching
            .next()
            .ok_or_else(|| err("请接入匹配的 USB 网卡或开启手机网络共享，再刷新连接状态。"))?;
        if matching.next().is_some() {
            return Err(err("检测到多张匹配网卡，请只保留一张。"));
        }
        args["device"] = json!(first);
    }
    let changes = build("usb_tether", &args, &base, devices)?;
    plan.changes.extend(changes.changes);
    plan.summary.extend(changes.summary);
    if on && a["policy"] == "aggregate" {
        let staged = plan.expected(s)?;
        // USB is still being staged. Only the existing partner can be online here.
        // The runtime verifier checks both allocations after applying the plan.
        let other = crate::multiwan::usb_peer(&staged, live)?;
        let agg = aggregate::build(
            &json!({"enabled":true,"lines":[other,"usb_tether"]}),
            &staged,
            None,
        )?;
        plan.changes.extend(agg.changes);
        plan.summary.extend(agg.summary);
    }
    Ok(plan)
}
