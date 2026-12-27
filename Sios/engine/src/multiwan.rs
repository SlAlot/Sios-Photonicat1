mod aggregate;
pub(crate) mod air6_nft;
mod backup;
mod order;
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, call, uci, valid_section},
};
pub(crate) use backup::{RoutingPolicy, backup, prepare_link_change, restore, validate_restore};
pub(crate) use order::{link_metric, primary};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    path::Path,
};

fn unsupported() -> Error {
    Error::new(
        "unsupported",
        "当前 IPv4 策略包含自定义规则、共享成员或无法确认归属的线路，已保留现有配置。",
    )
}
const POLICY: &str = "swrt_failover";
pub use aggregate::verify_restored;
pub fn installed() -> bool {
    air6_nft::installed() || Path::new("/etc/init.d/mwan3").is_file()
}
pub fn vendor_guard() -> Result<File> {
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/lock/swrt-mwan3.lock")
        .map_err(|_| Error::unavailable("多 WAN 配置锁"))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(Error::new("busy", "设备正在调整多 WAN 配置，请稍后重试。"));
        }
    }
    Ok(f)
}
struct Pair<'a> {
    cell: &'a str,
    member: &'a str,
    wired_metric: u16,
    cell_metric: u16,
}
fn backup_pair(s: &Snapshot) -> Result<Pair<'_>> {
    let m = s
        .get("mwan3")
        .and_then(Value::as_object)
        .ok_or_else(unsupported)?;
    let get = |id: &str| m.get(id).ok_or_else(unsupported);
    let rule = get("default_v4")?;
    if rule[".type"] != "rule"
        || rule["family"] != "ipv4"
        || rule["dest_ip"] != "0.0.0.0/0"
        || rule.as_object().is_none_or(|r| {
            r.keys()
                .any(|k| !matches!(k.as_str(), ".type" | "family" | "dest_ip" | "use_policy"))
        })
        || m.values().filter(|r| r[".type"] == "rule").count() != 1
    {
        return Err(unsupported());
    }
    let policy = get(POLICY)?;
    if policy[".type"] != "policy" || policy["last_resort"] != "default" {
        return Err(unsupported());
    }
    let members = policy["use_member"]
        .as_array()
        .filter(|v| v.contains(&json!("wired")))
        .ok_or_else(unsupported)?;
    let members: Vec<_> = members
        .iter()
        .filter(|id| !crate::extra_links::owned_member(s, id))
        .collect();
    if members.len() != 2 {
        return Err(unsupported());
    }
    let member = members
        .iter()
        .filter_map(|v| v.as_str())
        .find(|id| *id != "wired" && valid_section(id))
        .ok_or_else(unsupported)?;
    if m.iter().any(|(n, v)| {
        n != POLICY
            && v[".type"] == "policy"
            && v["use_member"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or(std::slice::from_ref(&v["use_member"]))
                .iter()
                .any(|id| id == member || id == "wired")
    }) {
        return Err(unsupported());
    }
    let wired = get("wired")?;
    let cellular = get(member)?;
    let cell = cellular["interface"]
        .as_str()
        .filter(|c| valid_section(c) && *c != "wan")
        .ok_or_else(unsupported)?;
    let network = s.get("network").ok_or_else(unsupported)?;
    if wired[".type"] != "member"
        || wired["interface"] != "wan"
        || cellular[".type"] != "member"
        || member.strip_prefix("swrt_") != Some(cell)
        || (network["wan"][".type"] != "interface" && !air6_nft::owns(s))
        || network[cell][".type"] != "interface"
        || !(cell == "modem5g" && air6_nft::owns(s)) && !network[cell]["modem_config"]
            .as_str()
            .is_some_and(valid_section)
    {
        return Err(unsupported());
    }
    for id in ["wan", cell] {
        let v = get(id)?;
        if v[".type"] != "interface" || v["enabled"] != "1" || v["family"] != "ipv4" {
            return Err(unsupported());
        }
    }
    let metric = |v: &Value| {
        v["metric"]
            .as_str()
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|m| *m > 0)
            .ok_or_else(unsupported)
    };
    let (wired_metric, cell_metric) = (metric(wired)?, metric(cellular)?);
    if wired_metric == cell_metric {
        return Err(Error::new(
            "unsupported",
            "两条线路使用相同优先级；保留已有负载均衡策略。",
        ));
    }
    Ok(Pair {
        cell,
        member,
        wired_metric,
        cell_metric,
    })
}
fn pair(s: &Snapshot) -> Result<Pair<'_>> {
    let rule = &s.get("mwan3").ok_or_else(unsupported)?["default_v4"]["use_policy"];
    if rule == aggregate::POLICY {
        return Err(Error::new(
            "conflict",
            "网络聚合已开启，请先关闭聚合再调整备用线路或接入新线路。",
        ));
    }
    if rule != POLICY {
        return Err(unsupported());
    }
    backup_pair(s)
}
fn ownership(s: &Snapshot, p: &Pair) -> bool {
    if air6_nft::installed() {
        return p.cell == "modem5g" && air6_nft::owns(s);
    }
    let owner = s["network"][p.cell]["modem_config"].as_str().unwrap_or("");
    let alias = uci("qmodem", owner, Some("alias"))
        .filter(|a| !a.is_empty() && a != "-")
        .unwrap_or_else(|| owner.to_owned());
    Path::new("/etc/hotplug.d/iface/14-swrt-qmodem-mwan").is_file()
        && alias == p.cell
        && uci("qmodem", owner, None).as_deref() == Some("modem-device")
        && uci("qmodem", owner, Some("data_interface")).as_deref() == Some("usb")
}
pub fn ready(s: &Snapshot) -> Result<()> {
    let p = pair(s)?;
    order::lines(s, &p)?;
    if !installed()
        || !ownership(s, &p)
        || live_status()?["interfaces"]
            .as_object()
            .is_none()
    {
        return Err(Error::new(
            "unsupported",
            "多 WAN 服务未运行或无法确认蜂窝接口归属。",
        ));
    }
    Ok(())
}
pub fn before_apply(kind: &str, s: &Snapshot) -> Result<()> {
    if kind == "aggregation" {
        aggregate::ready(s)
    } else {
        ready(s)
    }
}
fn requested(args: &Value, rows: &[order::Line]) -> Result<Plan> {
    if let Some(value) = args.get("order") {
        let order: Option<Vec<_>> = value
            .as_array()
            .and_then(|v| v.iter().map(Value::as_str).collect());
        return order::ordered_plan(
            rows,
            &order.ok_or_else(|| Error::new("invalid_input", "线路顺序无效。"))?,
        );
    }
    let preferred = crate::string(args, "preferred")?;
    if rows.len() == 2 && matches!(preferred, "wired" | "cellular") {
        return order::ordered_plan(
            rows,
            &[
                preferred,
                if preferred == "wired" {
                    "cellular"
                } else {
                    "wired"
                },
            ],
        );
    }
    Err(Error::new("invalid_input", "请提交完整线路顺序。"))
}
pub fn plan(args: &Value, s: &Snapshot) -> Result<Plan> {
    ready(s)?;
    requested(args, &order::lines(s, &pair(s)?)?)
}
pub fn aggregate_plan(args: &Value, s: &Snapshot) -> Result<Plan> {
    aggregate::ready(s)?;
    aggregate::plan(args, s)
}
pub fn aggregate_read(s: &Snapshot) -> Value {
    aggregate::read(s)
}
pub(crate) fn verify_policy(snapshot: &Snapshot) -> Result<()> {
    aggregate::verify(snapshot)?;
    if !aggregate::active(snapshot) {
        let rows = order::lines(snapshot, &pair(snapshot)?)?;
        let live = live_status()?;
        if !selected_primary(&rows, &live) {
            return Err(Error::new(
                "service_failed",
                "尚未核实优先级最高的在线线路已接管新连接。",
            ));
        }
    }
    Ok(())
}

fn selected_primary(rows: &[order::Line], live: &Value) -> bool {
    let Some(tracked) = live["interfaces"].as_object() else {
        return false;
    };
    let Some(winner) = rows.iter().find(|row| {
        let line = &live["interfaces"][row.interface];
        line["up"] == true && line["status"] == "online"
    }) else {
        return false;
    };
    if rows
        .iter()
        .take_while(|row| row.key != winner.key)
        .any(|row| {
            tracked.get(row.interface).is_none_or(|line| {
                line["up"] != false
                    && !matches!(line["status"].as_str(), Some("offline" | "disabled"))
            })
        })
    {
        return false;
    }
    live["policies"]["ipv4"][POLICY]
        .as_array()
        .is_some_and(|selected| {
            selected.len() == 1
                && selected[0]["interface"] == winner.interface
                && selected[0]["percent"] == 100
        })
}
pub(crate) fn allocation(live: &Value, id: &str) -> Option<u64> {
    let policies = live["policies"]["ipv4"].as_object()?;
    let allocations = policies
        .get(aggregate::POLICY)
        .or_else(|| policies.get(POLICY))?
        .as_array();
    allocations.and_then(|rows| {
        if rows.iter().any(|r| {
            r["interface"].as_str().is_none() || r["percent"].as_u64().is_none_or(|n| n > 100)
        }) {
            None
        } else {
            Some(
                rows.iter()
                    .find(|r| r["interface"] == id)
                    .and_then(|r| r["percent"].as_u64())
                    .unwrap_or(0),
            )
        }
    })
}
pub(crate) fn live_status() -> Result<Value> {
    if air6_nft::installed() {
        return air6_nft::status();
    }
    let mut live = call("mwan3", "status", json!({}))?;
    aggregate::normalize_allocations(&mut live);
    Ok(live)
}
fn live_row(live: &Value, id: &str) -> Value {
    let row = &live["interfaces"][id];
    let percent = allocation(live, id);
    json!({"id":id,"up":row["up"].as_bool(),"health":row["status"].as_str(),"allocation":percent})
}
pub(crate) fn live_mode(live: &Value) -> Option<&'static str> {
    match live["policy"].as_str()? {
        POLICY => Some("failover"),
        aggregate::POLICY => Some("aggregate"),
        _ => None,
    }
}
pub fn live_rows(live: &Value) -> Value {
    let Some(interfaces) = live["interfaces"].as_object() else {
        return Value::Null;
    };
    Value::Object(
        interfaces
            .keys()
            .filter(|id| valid_section(id))
            .map(|id| (id.clone(), live_row(live, id)))
            .collect(),
    )
}
pub fn read(s: &Snapshot) -> Value {
    let live = live_status().unwrap_or_default();
    let aggregating = aggregate::active(s);
    let p = match if aggregating { backup_pair(s) } else { pair(s) } {
        Ok(p) => p,
        Err(e) => {
            return json!({"supported":false,"reason":if installed(){e.message()}else{"未安装 MWAN3。"}});
        }
    };
    let rows = match order::lines(s, &p) {
        Ok(r) => r,
        Err(e) => return json!({"supported":false,"reason":e.message()}),
    };
    let supported = installed() && ownership(s, &p) && live["interfaces"].is_object();
    let entries: Vec<_> = rows
        .iter()
        .map(|r| {
            let mut v = live_row(&live, r.interface);
            v["key"] = json!(r.key);
            v
        })
        .collect();
    let mut usb = Value::Null;
    if !rows.iter().any(|row| row.interface == "sios_usb") {
        if let Some(policy) = air6_nft::usb_policy(s) {
            let mut row = live_row(&live, "sios_usb");
            row["policy"] = json!(policy);
            usb = row;
        }
    }
    json!({"usb":usb,"supported":supported&&!aggregating,"aggregating":aggregating,"reason":if aggregating{"聚合正在使用。关闭聚合后可编辑主备顺序；未加入聚合的线路仍按此顺序接替。"}else if supported{""}else{"多 WAN 服务不可用或蜂窝接口归属未确认。"},"lines":entries,"preferred":rows[0].key,"wired":live_row(&live,"wan"),"cellular":live_row(&live,p.cell)})
}
#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn fixture() -> Snapshot {
        serde_json::from_value(json!({"network":{"wan":{".type":"interface"},"cell":{".type":"interface","modem_config":"c"}},"mwan3":{"default_v4":{".type":"rule","family":"ipv4","dest_ip":"0.0.0.0/0","use_policy":POLICY},"swrt_failover":{".type":"policy","use_member":["wired","swrt_cell"],"last_resort":"default"},"wired":{".type":"member","interface":"wan","metric":"3","weight":"4"},"swrt_cell":{".type":"member","interface":"cell","metric":"2","weight":"2"},"wan":{".type":"interface","enabled":"1","family":"ipv4"},"cell":{".type":"interface","enabled":"1","family":"ipv4"}}})).unwrap()
    }
    #[test]
    fn only_swaps_existing_metrics() {
        let s = fixture();
        let p = pair(&s).unwrap();
        let rows = order::lines(&s, &p).unwrap();
        assert!(
            requested(&json!({"preferred":"cellular"}), &rows)
                .unwrap()
                .changes
                .is_empty()
        );
        let after = requested(&json!({"order":["wired","cellular"]}), &rows)
            .unwrap()
            .expected(&s)
            .unwrap();
        let mut expect = s.clone();
        let m = expect.get_mut("mwan3").unwrap();
        m["wired"]["metric"] = json!("2");
        m["swrt_cell"]["metric"] = json!("3");
        assert_eq!(after, expect);
    }
    #[test]
    fn refuses_shared_or_custom_topologies() {
        for (k, v) in [
            ("other", json!({".type":"policy","use_member":["wired"]})),
            ("other", json!({".type":"rule"})),
            (
                "default_v4",
                json!({".type":"rule","family":"ipv4","dest_ip":"0.0.0.0/0","use_policy":POLICY,"proto":"tcp"}),
            ),
            (
                "swrt_failover",
                json!({".type":"policy","use_member":["wired","swrt_cell","third"]}),
            ),
            (
                "swrt_cell",
                json!({".type":"member","interface":"cell","metric":"3"}),
            ),
        ] {
            let mut s = fixture();
            s.get_mut("mwan3").unwrap()[k] = v;
            assert!(pair(&s).is_err());
        }
    }
    #[test]
    fn ignores_only_sios_owned_failover_links() {
        let mut s = fixture();
        let mwan = s.get_mut("mwan3").unwrap();
        mwan[POLICY]["use_member"] = json!(["wired", "swrt_cell", "swrt_sios_sta_m"]);
        mwan["swrt_sios_sta_m"] = json!({".type":"member","sios_managed":"1","interface":"sios_sta","metric":"4","weight":"1"});
        s.get_mut("network").unwrap()["sios_sta"] = json!({".type":"interface","sios_managed":"1"});
        let pair = pair(&s).unwrap();
        assert_eq!(pair.member, "swrt_cell");
        assert_eq!(pair.cell, "cell");
    }
    #[test]
    fn unknown_is_not_down_or_zero() {
        let empty = live_row(&Value::Null, "wan");
        assert!(empty["up"].is_null() && empty["allocation"].is_null());
        let r = live_row(
            &json!({"policies":{"ipv4":{"swrt_failover":[{"interface":"cell","percent":100}]}}}),
            "wan",
        );
        assert_eq!(r["allocation"], 0);
    }

    #[test]
    fn failover_reports_runtime_success_only_for_a_confirmed_primary() {
        let snapshot = fixture();
        let rows = order::lines(&snapshot, &pair(&snapshot).unwrap()).unwrap();
        let mut live = json!({
            "interfaces":{"wan":{"up":true,"status":"online"},"cell":{"up":true,"status":"online"}},
            "policies":{"ipv4":{"swrt_failover":[{"interface":"cell","percent":100}]}}
        });
        assert!(selected_primary(&rows, &live));
        live["policies"]["ipv4"][POLICY][0]["interface"] = json!("wan");
        assert!(!selected_primary(&rows, &live));
        live["interfaces"]["cell"]["status"] = json!("offline");
        assert!(selected_primary(&rows, &live));
        live["interfaces"]["cell"]["status"] = Value::Null;
        assert!(!selected_primary(&rows, &live));
        live["interfaces"]["wan"]["up"] = json!(false);
        assert!(!selected_primary(&rows, &live));
    }

    pub(super) fn add_link(s: &mut Snapshot, id: &str, metric: u16) {
        let member = format!("swrt_{id}_m");
        let m = s.get_mut("mwan3").unwrap();
        m[POLICY]["use_member"]
            .as_array_mut()
            .unwrap()
            .push(json!(member));
        m[&member] = json!({".type":"member","interface":id,"sios_managed":"1","metric":metric.to_string(),"weight":"1"});
        m[id] = json!({".type":"interface","family":"ipv4","sios_managed":"1","enabled":"1"});
        s.get_mut("network").unwrap()[id] = json!({".type":"interface","sios_managed":"1"});
    }
    #[test]
    fn four_lines_allow_every_permutation_but_not_partial_or_foreign_orders() {
        let mut s = fixture();
        add_link(&mut s, "sios_sta", 4);
        add_link(&mut s, "sios_usb", 5);
        let rows = order::lines(&s, &pair(&s).unwrap()).unwrap();
        let keys = ["cellular", "wired", "repeater", "usb_tether"];
        let mut valid = 0;
        for a in keys {
            for b in keys {
                for c in keys {
                    for d in keys {
                        let want = [a, b, c, d];
                        let plan = requested(&json!({"order":want}), &rows);
                        if keys.iter().all(|k| want.contains(k)) {
                            valid += 1;
                            let after = plan.unwrap().expected(&s).unwrap();
                            assert_eq!(
                                order::lines(&after, &pair(&after).unwrap())
                                    .unwrap()
                                    .iter()
                                    .map(|r| r.key)
                                    .collect::<Vec<_>>(),
                                want
                            );
                            assert_eq!(s["network"], after["network"]);
                            assert_eq!(s["mwan3"][POLICY], after["mwan3"][POLICY]);
                        } else {
                            assert!(plan.is_err());
                        }
                    }
                }
            }
        }
        assert_eq!(valid, 24);
        for invalid in [
            json!({"order":["wired"]}),
            json!({"preferred":"wired"}),
            json!({"order":["cellular","wired","repeater","usb_output"]}),
        ] {
            assert!(requested(&invalid, &rows).is_err());
        }
        for (section, option, value) in [
            ("swrt_sios_usb_m", "metric", json!("4")),
            ("sios_usb", "sios_managed", json!("0")),
            ("other", "use_member", json!(["swrt_sios_sta_m"])),
        ] {
            let mut bad = s.clone();
            let m = bad.get_mut("mwan3").unwrap();
            if section == "other" {
                m[section] = json!({".type":"policy"});
            }
            m[section][option] = value;
            assert!(order::lines(&bad, &pair(&bad).unwrap()).is_err());
        }
    }
    #[test]
    fn link_edits_keep_custom_order_and_new_links_get_distinct_metrics() {
        let mut s = fixture();
        s.get_mut("mwan3").unwrap()["swrt_cell"]["metric"] = json!("1");
        add_link(&mut s, "sios_usb", 2);
        let mut p = Plan::default();
        assert_eq!(link_metric(&mut p, &s, "repeater", Some(true)).unwrap(), 1);
        let mut promoted = p.expected(&s).unwrap();
        add_link(&mut promoted, "sios_sta", 1);
        assert_eq!(primary(&promoted).unwrap(), "repeater");
        let p = &mut Plan::default();
        assert_eq!(link_metric(p, &promoted, "usb_tether", None).unwrap(), 3);
        assert!(p.changes.is_empty());
        assert_eq!(link_metric(p, &s, "repeater", Some(false)).unwrap(), 4);
        add_link(&mut s, "sios_sta", 4);
        assert_eq!(link_metric(p, &s, "repeater", Some(false)).unwrap(), 4);
        assert!(p.changes.is_empty());
    }
}
