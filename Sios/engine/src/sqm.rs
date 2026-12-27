//! Fixed-rate SQM on a netifd uplink. rpcd owns the configuration transaction;
//! only sqm-scripts creates or removes kernel queues.
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, call, run, valid_section},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

const ID: &str = "sios_sqm";
const SCRIPT: &str = "piece_of_cake.qos";
type Lines = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Role {
    Wired,
    Cellular,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Backup {
    Unconfigured {},
    Configured {
        enabled: bool,
        uplink: Role,
        download: u64,
        upload: u64,
    },
}

fn role(id: &str, cfg: &Value) -> Option<Role> {
    if !valid_section(id) || cfg[".type"] != "interface" {
        return None;
    }
    match cfg["proto"].as_str()? {
        "dhcp" | "static" | "pppoe" if id == "wan" => Some(Role::Wired),
        "ql_datacall" if id == "modem5g" => Some(Role::Cellular),
        "qmodem_runtime" if cfg["modem_config"].as_str().is_some_and(valid_section) => {
            Some(Role::Cellular)
        }
        _ => None,
    }
}

fn resolve(s: &Snapshot, wanted: Role) -> Result<&str> {
    let mut rows = s
        .get("network")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::unavailable("网络配置"))?
        .iter()
        .filter(|(id, cfg)| role(id, cfg) == Some(wanted));
    let (id, _) = rows
        .next()
        .filter(|_| rows.next().is_none())
        .ok_or_else(|| reject("没有唯一匹配的 SQM 上联角色。"))?;
    Ok(id)
}
fn reject(msg: &str) -> Error {
    Error::new("unsupported", msg)
}
fn invalid() -> Error {
    Error::new(
        "invalid_input",
        "请选择可用上联，并填写 1 至 10000000 kbit/s 的整数速率。",
    )
}
fn dev_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 15
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && id != "lo"
        && !id.starts_with("br-")
        && !id.starts_with("ifb")
}
fn rate(v: &Value) -> Option<u64> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse().ok())
        .filter(|n| (1..=10_000_000).contains(n))
}
pub fn installed() -> bool {
    Path::new("/etc/init.d/sqm").is_file() && Path::new("/usr/lib/sqm/run.sh").is_file()
}
fn ready() -> Result<()> {
    if !installed() {
        return Err(reject("未安装 sqm-scripts。Sios 不会自动安装软件包。"));
    }
    if !Path::new("/usr/lib/sqm/piece_of_cake.qos").is_file() || run("tc", &["-V"]).is_err() {
        return Err(reject("缺少 CAKE 队列脚本或 tc 工具。"));
    }
    if !Path::new("/sys/module/sch_cake").is_dir() || !Path::new("/sys/module/ifb").is_dir() {
        return Err(reject("未检测到已就绪的 CAKE 与 IFB 内核模块。"));
    }
    if run("/etc/init.d/sqm", &["enabled"]).is_err() {
        return Err(reject("SQM 系统服务未启用，未更改其启动状态。"));
    }
    Ok(())
}
fn accelerated(s: &Snapshot) -> Result<bool> {
    let mut defs = s
        .get("firewall")
        .and_then(Value::as_object)
        .ok_or_else(|| reject("无法读取防火墙加速配置。"))?
        .values()
        .filter(|r| r[".type"] == "defaults");
    let d = defs
        .next()
        .filter(|_| defs.next().is_none())
        .ok_or_else(|| reject("无法识别唯一的防火墙默认配置。"))?;
    let mut on = false;
    for k in ["flow_offloading", "flow_offloading_hw"] {
        match d.get(k) {
            None => (),
            Some(v) => match v.as_str() {
                Some("0" | "off" | "false" | "no") => (),
                Some("1" | "on" | "true" | "yes") => on = true,
                _ => return Err(reject("无法识别流量卸载设置。")),
            },
        }
    }
    Ok(on)
}
fn lines(s: &Snapshot, dump: &Value) -> Result<Lines> {
    let rows = dump["interface"]
        .as_array()
        .ok_or_else(|| Error::unavailable("上联接口"))?;
    let net = s
        .get("network")
        .and_then(Value::as_object)
        .ok_or_else(|| Error::unavailable("网络配置"))?;
    let mut out = Lines::new();
    for row in rows {
        let (Some(id), Some(dev)) = (row["interface"].as_str(), row["l3_device"].as_str()) else {
            continue;
        };
        let cfg = &s["network"][id];
        if row["up"] != true || !dev_ok(dev) || role(id, cfg).is_none() {
            continue;
        }
        if rows
            .iter()
            .any(|r| r["interface"] == "lan" && (r["device"] == dev || r["l3_device"] == dev))
            || net.values().any(|r| {
                r[".type"] == "device"
                    && r["type"] == "bridge"
                    && (r["ports"]
                        .as_array()
                        .is_some_and(|p| p.contains(&json!(dev)))
                        || r["ports"]
                            .as_str()
                            .is_some_and(|p| p.split_whitespace().any(|v| v == dev)))
            })
        {
            continue;
        }
        out.insert(id.into(), dev.into());
    }
    let copy = out.clone();
    out.retain(|_, dev| copy.values().filter(|d| *d == dev).count() == 1);
    Ok(out)
}
fn live_lines(s: &Snapshot) -> Result<Lines> {
    lines(s, &call("network.interface", "dump", json!({}))?)
}
fn owned(s: &Snapshot) -> Result<Option<&Value>> {
    let rows = s
        .get("sqm")
        .and_then(Value::as_object)
        .ok_or_else(|| reject("未读取到 SQM 配置。"))?;
    for (id, r) in rows {
        if id != ID && (r[".type"] != "queue" || !matches!(r["enabled"].as_str(), Some("0") | None))
        {
            return Err(reject("已有其他队列或自定义配置；保留其带宽策略。"));
        }
    }
    let Some(r) = rows.get(ID) else {
        return Ok(None);
    };
    if r[".type"] != "queue"
        || r["script"] != SCRIPT
        || r["qdisc"] != "cake"
        || r["linklayer"] != "none"
        || !r["interface"].as_str().is_some_and(dev_ok)
        || !r["sios_uplink"].as_str().is_some_and(valid_section)
        || !matches!(r["enabled"].as_str(), Some("0" | "1"))
        || rate(&r["download"]).is_none()
        || rate(&r["upload"]).is_none()
        || r.as_object().is_none_or(|m| {
            m.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    ".type"
                        | "script"
                        | "qdisc"
                        | "linklayer"
                        | "interface"
                        | "sios_uplink"
                        | "enabled"
                        | "download"
                        | "upload"
                )
            })
        })
    {
        return Err(reject("同名队列不是可管理的 Sios 配置。"));
    }
    Ok(Some(r))
}
fn tc(args: &[&str]) -> Result<Vec<Value>> {
    let raw = run("tc", args)?;
    serde_json::from_str::<Vec<Value>>(&raw)
        .ok()
        .filter(|rows| rows.iter().all(Value::is_object))
        .ok_or_else(|| Error::unavailable("内核队列读数"))
}
fn qdiscs(dev: &str) -> Result<Vec<Value>> {
    tc(&["-j", "qdisc", "show", "dev", dev])
}
fn root_rate(rows: &[Value]) -> Option<u64> {
    rows.iter()
        .find(|r| r["root"] == true && r["kind"] == "cake")?["options"]["bandwidth"]
        .as_u64()?
        .checked_mul(8)
        .filter(|b| b % 1000 == 0)
        .map(|b| b / 1000)
}
fn redirect(rows: &[Value]) -> Option<&str> {
    rows.iter()
        .filter_map(|r| r["options"]["actions"].as_array())
        .flatten()
        .filter(|a| {
            a["kind"] == "mirred" && a["mirred_action"] == "redirect" && a["direction"] == "egress"
        })
        .find_map(|a| {
            a["to_dev"].as_str().filter(|v| {
                v.starts_with("ifb")
                    && v.len() <= 15
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            })
        })
}
fn statefile(dev: &str) -> bool {
    Path::new(&format!("/var/run/sqm/{dev}.state")).is_file()
}
fn measured(dev: &str) -> Result<(Option<u64>, Option<u64>)> {
    let rows = qdiscs(dev)?;
    let up = root_rate(&rows);
    if !rows.iter().any(|r| r["kind"] == "ingress") {
        return Ok((None, up));
    }
    let filters = tc(&["-j", "filter", "show", "dev", dev, "parent", "ffff:"])?;
    let down = match redirect(&filters) {
        Some(ifb) => root_rate(&qdiscs(ifb)?),
        None => None,
    };
    Ok((down, up))
}
fn queue_stats(dev: &str, rows: &[Value]) -> Option<Value> {
    let root = rows.iter().find(|r| r["root"] == true)?;
    let tins = root["tins"].as_array();
    let peak = tins.and_then(|ts| ts.iter().filter_map(|t| t["peak_delay_us"].as_u64()).max());
    let marks = tins.filter(|ts| !ts.is_empty()).and_then(|ts| {
        ts.iter().try_fold(0u64, |sum, t| sum.checked_add(t["ecn_mark"].as_u64()?))
    });
    Some(json!({"device":dev,"kind":root["kind"],"rate":root_rate(rows),
        "unlimited":root["options"]["bandwidth"]=="unlimited",
        "packets":root["packets"],"drops":root["drops"],"queued":root["qlen"],
        "backlog":root["backlog"],"peakUs":peak,"marks":marks}))
}

fn line_stats(dev: &str) -> Result<Value> {
    let read = |name: &str| tc(&["-j", "-s", "qdisc", "show", "dev", name]);
    let rows = read(dev)?;
    let ingress = rows.iter().any(|r| r["kind"] == "ingress" || r["kind"] == "clsact");
    let down = if ingress {
        tc(&["-j", "filter", "show", "dev", dev, "parent", "ffff:"]).ok()
            .and_then(|filters| {
                let ifb = redirect(&filters)?;
                queue_stats(ifb, &read(ifb).ok()?)
            })
    } else {
        None
    };
    Ok(json!({"up":queue_stats(dev, &rows),"down":down,"ingress":ingress}))
}

fn kernel_default_cake(row: &Value) -> bool {
    row["kind"] == "cake"
        && row["root"] == true
        && row["handle"] == "0:"
        && row["options"]["bandwidth"] == "unlimited"
        && std::fs::read_to_string("/proc/sys/net/core/default_qdisc")
            .is_ok_and(|kind| kind.trim() == "cake")
}

pub(crate) fn reload() -> Result<()> {
    run("/etc/init.d/sqm", &["reload"])?;
    Ok(())
}

fn clean_device(dev: &str) -> Result<()> {
    let rows = qdiscs(dev)?;
    if statefile(dev)
        || rows.iter().any(|r| {
            r["handle"] != "0:"
                || !(kernel_default_cake(r)
                    || matches!(
                        r["kind"].as_str(),
                        Some("noqueue" | "pfifo_fast" | "fq_codel" | "mq")
                    ))
        })
    {
        return Err(reject("接口已有流量控制策略，未接管其队列。"));
    }
    let ifb = format!("ifb4{}", &dev[..dev.len().min(11)]);
    if Path::new(&format!("/sys/class/net/{ifb}")).exists() {
        return Err(reject("下行整形接口已被占用。"));
    }
    Ok(())
}
// The upstream reload hook stops all state files, including ones left by hotplug.
fn check_states(dir: &Path, old: Option<&Value>) -> Result<()> {
    let entries = match std::fs::read_dir(dir) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(Error::unavailable("SQM 运行目录")),
    };
    let mine = old
        .filter(|r| r["enabled"] == "1")
        .and_then(|r| r["interface"].as_str())
        .map(|dev| format!("{dev}.state"));
    for e in entries {
        let e = e.map_err(|_| Error::unavailable("SQM 运行目录"))?;
        let name = e.file_name();
        if e.path().extension() == Some(std::ffi::OsStr::new("state"))
            && !mine
                .as_ref()
                .is_some_and(|expected| name == std::ffi::OsStr::new(expected))
        {
            return Err(reject("其他接口仍有活动队列，未重新加载 SQM。"));
        }
    }
    Ok(())
}
fn compatible(s: &Snapshot, lines: &Lines, row: &Value) -> Result<()> {
    if row["enabled"] != "1" {
        return Ok(());
    }
    if accelerated(s)? {
        return Err(reject("流量卸载已开启，不能启用 SQM。未修改加速设置。"));
    }
    if lines
        .get(row["sios_uplink"].as_str().unwrap_or(""))
        .map(String::as_str)
        != row["interface"].as_str()
    {
        return Err(reject("上联设备已变化或不在线，请重新选择。"));
    }
    Ok(())
}
fn checked_transition(before: &Snapshot, after: &Snapshot) -> Result<()> {
    ready()?;
    let old = owned(before)?;
    check_states(Path::new("/var/run/sqm"), old)?;
    let Some(next) = owned(after)?.filter(|row| row["enabled"] == "1") else {
        return Ok(());
    };
    compatible(after, &live_lines(after)?, next)?;
    let dev = next["interface"].as_str().ok_or_else(invalid)?;
    if old.is_some_and(|r| r["enabled"] == "1" && r["interface"] == dev) && statefile(dev) {
        return Ok(());
    }
    clean_device(dev)
}
pub fn before_apply(before: &Snapshot, after: &Snapshot) -> Result<()> {
    checked_transition(before, after)
}
pub fn confirm(before: &Snapshot, after: &Snapshot) -> Result<()> {
    verify_runtime(
        before,
        after,
        |dev| {
            if statefile(dev)
                || Path::new(&format!("/sys/class/net/{dev}"))
                    .try_exists()
                    .map_err(|_| Error::unavailable("接口运行状态"))?
                    && qdiscs(dev)?
                        .iter()
                        .any(|r| r["kind"] == "ingress" || r["kind"] == "cake" && !kernel_default_cake(r))
            {
                return Err(reject("旧队列尚未停止，暂未确认新配置生效。"));
            }
            Ok(())
        },
        |row, dev| {
            compatible(after, &live_lines(after)?, row)?;
            Ok((statefile(dev), measured(dev)?))
        },
    )
}
type Rates = (Option<u64>, Option<u64>);
fn verify_runtime(
    before: &Snapshot,
    after: &Snapshot,
    stopped: impl FnOnce(&str) -> Result<()>,
    running: impl FnOnce(&Value, &str) -> Result<(bool, Rates)>,
) -> Result<()> {
    let next = owned(after)?;
    if let Some(old) = owned(before)?.filter(|r| {
        r["enabled"] == "1"
            && next.is_none_or(|row| row["enabled"] != "1" || r["interface"] != row["interface"])
    }) {
        let dev = old["interface"].as_str().ok_or_else(invalid)?;
        stopped(dev)?;
    }
    if let Some(row) = next.filter(|r| r["enabled"] == "1") {
        let dev = row["interface"].as_str().ok_or_else(invalid)?;
        if running(row, dev)? != (true, (rate(&row["download"]), rate(&row["upload"]))) {
            return Err(Error::new(
                "service_failed",
                "上下行 CAKE 队列未匹配设定速率。可稍后再确认或恢复原配置。",
            ));
        }
    }
    Ok(())
}
fn build(s: &Snapshot, a: &Value, lines: &Lines) -> Result<Plan> {
    let old = owned(s)?;
    let mut p = Plan::default();
    let on = a["enabled"].as_bool().ok_or_else(invalid)?;
    if !on {
        if old.is_none() {
            return Err(Error::new("no_changes", "尚未配置队列。"));
        }
        p.set("sqm", ID, json!({"enabled":"0"}));
        p.summary
            .push("暂停 Sios 队列，保留接口和带宽设置。".into());
        return Ok(p);
    }
    let id = a["uplink"].as_str().ok_or_else(invalid)?;
    let dev = lines
        .get(id)
        .ok_or_else(|| reject("所选上联不在线或设备已改变。"))?;
    if a["device"] != dev.as_str() {
        return Err(reject("上联设备已变化，请刷新并重新核对。"));
    }
    let down = rate(&a["download"]).ok_or_else(invalid)?;
    let up = rate(&a["upload"]).ok_or_else(invalid)?;
    let row = json!({"enabled":"1","sios_uplink":id,"interface":dev,"download":down.to_string(),"upload":up.to_string(),"qdisc":"cake","script":SCRIPT,"linklayer":"none"});
    compatible(s, lines, &row)?;
    if old.is_some() {
        p.set("sqm", ID, row)
    } else {
        p.add("sqm", ID, "queue", row)
    }
    p.summary
        .push(format!("{id} · {dev}：下行 {down}、上行 {up} kbit/s。"));
    p.summary
        .push("仅调整此接口的队列，不更改上联、加速或防火墙。".into());
    Ok(p)
}
pub fn plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    ready()?;
    let lines = if a["enabled"] == true {
        live_lines(s)?
    } else {
        Lines::new()
    };
    let p = build(s, a, &lines)?;
    checked_transition(s, &p.expected(s)?)?;
    Ok(p)
}

fn projection(s: &Snapshot) -> Result<Backup> {
    let Some(row) = owned(s)? else {
        return Ok(Backup::Unconfigured {});
    };
    let id = row["sios_uplink"].as_str().ok_or_else(invalid)?;
    let uplink = s
        .get("network")
        .and_then(|n| role(id, &n[id]))
        .ok_or_else(invalid)?;
    if resolve(s, uplink)? != id {
        return Err(invalid());
    }
    Ok(Backup::Configured {
        enabled: row["enabled"] == "1",
        uplink,
        download: rate(&row["download"]).ok_or_else(invalid)?,
        upload: rate(&row["upload"]).ok_or_else(invalid)?,
    })
}

pub(crate) fn backup(s: &Snapshot) -> Option<Backup> {
    if !installed() {
        return None;
    }
    let value = projection(s).ok()?;
    ready().ok()?;
    check_states(Path::new("/var/run/sqm"), owned(s).ok()?).ok()?;
    Some(value)
}

fn build_restore(before: &Snapshot, s: &Snapshot, value: Backup, links: &Lines) -> Result<Plan> {
    let old = owned(s)?;
    let mut plan = Plan::default();
    let Backup::Configured {
        enabled,
        uplink,
        download,
        upload,
    } = value
    else {
        if old.is_some() {
            plan.delete("sqm", ID, None);
        }
        plan.summary
            .push("队列管理：清除 Sios 队列，保留其他配置。".into());
        return Ok(plan);
    };
    if !(1..=10_000_000).contains(&download) || !(1..=10_000_000).contains(&upload) {
        return Err(invalid());
    }
    let id = resolve(s, uplink)?;
    let port_mode = |snapshot: &Snapshot| {
        snapshot
            .get("swrt_uplink")
            .map(|cfg| cfg["main"]["port_mode"].clone())
    };
    if enabled
        && (["proto", "device"].iter().any(|field| {
            before.get("network").and_then(|n| n[id].get(*field)) != s["network"][id].get(*field)
        }) || uplink == Role::Wired && port_mode(before) != port_mode(s))
    {
        return Err(reject(
            "此次恢复会改变 SQM 上联的设备或协议，请先应用上联设置，再恢复队列。",
        ));
    }
    let dev = links
        .get(id)
        .map(String::as_str)
        .or_else(|| {
            old.filter(|r| !enabled && r["sios_uplink"] == id)
                .and_then(|r| r["interface"].as_str())
        })
        .ok_or_else(|| reject("SQM 所选上联不在线，无法识别当前队列接口。"))?;
    let row = json!({"enabled":if enabled {"1"} else {"0"},"sios_uplink":id,"interface":dev,"download":download.to_string(),"upload":upload.to_string(),"qdisc":"cake","script":SCRIPT,"linklayer":"none"});
    if enabled {
        compatible(s, links, &row)?;
    }
    if old.is_some() {
        plan.set("sqm", ID, row);
    } else {
        plan.add("sqm", ID, "queue", row);
    }
    plan.summary.push(format!(
        "队列管理：{id} · 下行 {download}、上行 {upload} kbit/s · {}。",
        if enabled { "开启" } else { "暂停" }
    ));
    Ok(plan)
}

pub(crate) fn restore(before: &Snapshot, s: &Snapshot, value: Backup) -> Result<Plan> {
    ready()?;
    let links = match value {
        Backup::Unconfigured {} => Lines::new(),
        Backup::Configured { .. } => live_lines(s)?,
    };
    build_restore(before, s, value, &links)
}
pub fn read(s: &Snapshot) -> Value {
    let result = (|| -> Result<Value> {
        ready()?;
        let row = owned(s)?;
        check_states(Path::new("/var/run/sqm"), row)?;
        let links = live_lines(s)?;
        let accel = accelerated(s)?;
        let current = row.and_then(|r| r["interface"].as_str());
        let rates = current.and_then(|dev| measured(dev).ok());
        let options: Vec<_> = links
            .iter()
            .map(|(id, dev)| json!({"id":id,"device":dev,"queues":line_stats(dev).ok()}))
            .collect();
        Ok(
            json!({"supported":true,"configured":row.is_some(),"enabled":row.is_some_and(|r|r["enabled"]=="1"),"accelerated":accel,"lines":options,"uplink":row.map(|r|&r["sios_uplink"]),"device":current,"download":row.and_then(|r|rate(&r["download"])),"upload":row.and_then(|r|rate(&r["upload"])),"live":rates.map(|(d,u)|json!({"download":d,"upload":u,"statefile":current.is_some_and(statefile)}))}),
        )
    })();
    result.unwrap_or_else(
        |e| json!({"supported":false,"reason":e.message(),"accelerated":accelerated(s).ok()}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot() -> Snapshot {
        serde_json::from_value(json!({"network":{"wan":{".type":"interface","proto":"pppoe"},"cell":{".type":"interface","proto":"qmodem_runtime","modem_config":"2_1"},"lan":{".type":"interface","proto":"static"}},"sqm":{"factory":{".type":"queue","enabled":"0","interface":"eth1"}},"firewall":{"defaults":{".type":"defaults"}}})).unwrap()
    }
    fn args() -> Value {
        json!({"enabled":true,"uplink":"wan","device":"pppoe-wan","download":"95000","upload":"24500"})
    }
    fn links() -> Lines {
        Lines::from([("wan".into(), "pppoe-wan".into())])
    }
    #[test]
    fn plan_only_owns_one_section_and_pause_keeps_settings() {
        let s = snapshot();
        let after = build(&s, &args(), &links()).unwrap().expected(&s).unwrap();
        let r = owned(&after).unwrap().unwrap();
        assert_eq!(r["upload"], "24500");
        assert_eq!(r["qdisc"], "cake");
        let mut expected = s.clone();
        expected.get_mut("sqm").unwrap()[ID] = r.clone();
        assert_eq!(after, expected);
        let paused = build(&after, &json!({"enabled":false}), &Lines::new())
            .unwrap()
            .expected(&after)
            .unwrap();
        expected.get_mut("sqm").unwrap()[ID]["enabled"] = json!("0");
        assert_eq!(paused, expected);
    }
    #[test]
    fn cannot_replace_foreign_queue_or_enable_through_offload() {
        let mut s = snapshot();
        s.get_mut("sqm").unwrap()["factory"]["enabled"] = json!("1");
        assert!(owned(&s).is_err());
        let mut s = snapshot();
        s.get_mut("sqm").unwrap()[ID] = json!({".type":"queue"});
        assert!(owned(&s).is_err());
        for v in [json!("1"), json!("custom")] {
            let mut s = snapshot();
            s.get_mut("firewall").unwrap()["defaults"]["flow_offloading_hw"] = v;
            assert!(build(&s, &args(), &links()).is_err());
        }
    }
    #[test]
    fn reject_moved_uplink_and_bad_limits() {
        for (k, v) in [
            ("enabled", json!("yes")),
            ("download", json!("0")),
            ("upload", json!("1.5")),
            ("upload", json!("10000001")),
            ("device", json!("br-lan")),
            ("uplink", json!("lan")),
        ] {
            let mut a = args();
            a[k] = v;
            assert!(build(&snapshot(), &a, &links()).is_err());
        }
    }
    #[test]
    fn only_resolved_exclusive_wan_devices_are_selectable() {
        let mut s = snapshot();
        let wan = json!({"interface":"wan","l3_device":"pppoe-wan","up":true});
        let cell = json!({"interface":"cell","l3_device":"wwan0","up":true});
        let lan = json!({"interface":"lan","l3_device":"br-lan","up":true});
        let mut dump = json!({"interface":[wan,cell,lan]});
        assert_eq!(lines(&s, &dump).unwrap().len(), 2);
        dump["interface"][0]["l3_device"] = json!("wwan0");
        assert!(lines(&s, &dump).unwrap().is_empty());
        dump["interface"][0]["l3_device"] = json!("eth1");
        s.get_mut("network").unwrap()["bridge"] =
            json!({".type":"device","type":"bridge","ports":["eth1"]});
        dump["interface"][1]["up"] = json!(false);
        assert!(lines(&s, &dump).unwrap().is_empty());
    }
    #[test]
    fn portable_queue_backup_uses_role_and_new_kernel_device() {
        let s = snapshot();
        let cell = json!({"enabled":true,"uplink":"cell","device":"wwan0","download":"95000","upload":"24500"});
        let live = Lines::from([("cell".into(), "wwan0".into())]);
        let active = build(&s, &cell, &live).unwrap().expected(&s).unwrap();
        let portable = projection(&active).unwrap();
        assert_eq!(
            serde_json::to_value(&portable).unwrap(),
            json!({"state":"configured","enabled":true,"uplink":"cellular","download":95000,"upload":24500})
        );
        let mut target = s.clone();
        let n = target.get_mut("network").unwrap().as_object_mut().unwrap();
        let value = n.remove("cell").unwrap();
        n.insert("cell_v2".into(), value);
        let live = Lines::from([("cell_v2".into(), "wwan7".into())]);
        let restored = build_restore(&target, &target, portable, &live)
            .unwrap()
            .expected(&target)
            .unwrap();
        assert_eq!(restored["sqm"][ID]["interface"], "wwan7");
        assert_eq!(restored["sqm"][ID]["sios_uplink"], "cell_v2");
        assert_eq!(restored["sqm"]["factory"], target["sqm"]["factory"]);
        let cleared = build_restore(&restored, &restored, Backup::Unconfigured {}, &Lines::new())
            .unwrap()
            .expected(&restored)
            .unwrap();
        assert_eq!(cleared, target);
    }
    #[test]
    fn queue_restore_checks_offload_unique_role_and_concurrent_link_changes() {
        let s = snapshot();
        let config = |uplink| Backup::Configured {
            enabled: true,
            uplink,
            download: 95000,
            upload: 24500,
        };
        let mut target = s.clone();
        target.get_mut("network").unwrap()["wan"]["proto"] = json!("dhcp");
        assert!(build_restore(&s, &target, config(Role::Wired), &links()).is_err());
        let mut target = s.clone();
        target.get_mut("firewall").unwrap()["defaults"]["flow_offloading_hw"] = json!("1");
        assert!(build_restore(&s, &target, config(Role::Wired), &links()).is_err());
        let mut target = s.clone();
        target.get_mut("network").unwrap()["other_cell"] = s["network"]["cell"].clone();
        let live = Lines::from([("cell".into(), "wwan0".into())]);
        assert!(build_restore(&target, &target, config(Role::Cellular), &live).is_err());
        assert!(build_restore(&s, &s, config(Role::Wired), &Lines::new()).is_err());
    }
    #[test]
    fn actual_rates_and_previous_device_gate_confirm_and_rollback() {
        let empty = snapshot();
        let active = build(&empty, &args(), &links())
            .unwrap()
            .expected(&empty)
            .unwrap();
        for runtime in [
            (true, (None, Some(24500))),
            (false, (Some(95000), Some(24500))),
            (true, (Some(95000), Some(10000))),
        ] {
            assert!(verify_runtime(&empty, &active, |_| panic!(), |_, _| Ok(runtime)).is_err());
        }
        assert!(
            verify_runtime(
                &empty,
                &active,
                |_| panic!(),
                |_, _| Ok((true, (Some(95000), Some(24500))))
            )
            .is_ok()
        );
        assert!(
            verify_runtime(
                &active,
                &empty,
                |dev| {
                    assert_eq!(dev, "pppoe-wan");
                    Err(reject("still running"))
                },
                |_, _| panic!()
            )
            .is_err()
        );
        assert!(verify_runtime(&active, &empty, |_| Ok(()), |_, _| panic!()).is_ok());
    }
    #[test]
    fn queue_counters_keep_missing_values_and_use_only_the_root() {
        let rows = [json!({"kind":"ingress","drops":82}), json!({"root":true,"kind":"cake",
            "options":{"bandwidth":12500000},"drops":4,"qlen":2,
            "tins":[{"peak_delay_us":150,"ecn_mark":3},{"peak_delay_us":75,"ecn_mark":2}]})];
        let v = queue_stats("wan", &rows).unwrap();
        assert_eq!(v["drops"], 4);
        assert_eq!(v["rate"], 100000);
        assert_eq!(v["peakUs"], 150);
        assert_eq!(v["marks"], 5);
        assert!(v["backlog"].is_null());
        assert!(queue_stats("wan", &rows[..1]).is_none());
    }

    #[test]
    fn kernel_rate_and_redirect_are_not_inferred_from_settings() {
        let q = json!({"kind":"cake","root":true,"options":{"bandwidth":3062500}});
        assert_eq!(root_rate(&[q]), Some(24500));
        assert_eq!(
            root_rate(&[json!({"kind":"cake","options":{"bandwidth":3062500}})]),
            None
        );
        let mut a = json!({"kind":"mirred","direction":"egress","mirred_action":"redirect","to_dev":"ifb4wwan0"});
        let f = |a: &Value| json!({"options":{"actions":[a]}});
        assert_eq!(redirect(&[f(&a)]), Some("ifb4wwan0"));
        a["mirred_action"] = json!("mirror");
        assert_eq!(redirect(&[f(&a)]), None);
    }
}
