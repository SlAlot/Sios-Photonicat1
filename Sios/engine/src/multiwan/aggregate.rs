use super::*;
use crate::platform::run;
use std::collections::BTreeMap;

pub(super) const POLICY: &str = "sios_aggregate";
const IDS: [(&str, &str); 4] = [
    ("wired", "sios_agg_wan"),
    ("cellular", "sios_agg_cell"),
    ("repeater", "sios_agg_sta"),
    ("usb_tether", "sios_agg_usb"),
];

fn invalid(message: &str) -> Error {
    Error::new("invalid_input", message)
}

pub(super) fn active(s: &Snapshot) -> bool {
    s.get("mwan3")
        .is_some_and(|m| m["default_v4"]["use_policy"] == POLICY)
}

fn list(value: &Value) -> Option<Vec<&str>> {
    value.as_array()?.iter().map(Value::as_str).collect()
}

pub(super) fn metric(row: &Value) -> Option<u8> {
    row["metric"]
        .as_str()?
        .parse::<u8>()
        .ok()
        .filter(|x| (1..=5).contains(x))
}

pub(super) fn owned(s: &Snapshot) -> Result<Vec<&str>> {
    let m = &s["mwan3"];
    let policy = &m[POLICY];
    if !active(s) {
        return if policy.is_null() && IDS.iter().all(|(_, id)| m[id].is_null()) {
            Ok(vec![])
        } else {
            Err(unsupported())
        };
    }
    let ids = list(&policy["use_member"]).ok_or_else(unsupported)?;
    if policy[".type"] != "policy"
        || policy["sios_managed"] != "1"
        || policy["last_resort"] != "default"
        || !(2..=4).contains(&ids.len())
        || policy.as_object().unwrap().len() != 4
        || m.as_object().unwrap().iter().any(|(id, row)| {
            id != POLICY
                && row[".type"] == "policy"
                && IDS.iter().any(|(_, section)| {
                    row["use_member"] == *section
                        || list(&row["use_member"]).is_some_and(|items| items.contains(section))
                })
        })
    {
        return Err(unsupported());
    }
    for (key, id) in IDS {
        let row = &m[id];
        if row.is_null() && !ids.contains(&id) {
            continue;
        }
        if ids.iter().filter(|&&item| item == id).count() != 1
            || row[".type"] != "member"
            || row["sios_managed"] != "1"
            || row.as_object().unwrap().len() != 5
            || !row["interface"].as_str().is_some_and(valid_section)
            || match key {
                "wired" => row["interface"] != "wan",
                "repeater" => row["interface"] != "sios_sta",
                "usb_tether" => row["interface"] != "sios_usb",
                _ => false,
            }
            || metric(row).is_none()
            || row["weight"] != "1"
        {
            return Err(unsupported());
        }
    }
    if ids
        .iter()
        .any(|id| !IDS.iter().any(|(_, known)| id == known))
        || ids.iter().filter(|id| metric(&m[**id]) == Some(1)).count() < 2
    {
        return Err(unsupported());
    }
    Ok(ids)
}

pub(super) fn ready(s: &Snapshot) -> Result<()> {
    let p = backup_pair(s)?;
    if !matches!(
        s["mwan3"]["default_v4"]["use_policy"].as_str(),
        Some(POLICY | super::POLICY)
    ) || !installed()
        || !ownership(s, &p)
        || !super::live_status()?["interfaces"].is_object()
    {
        return Err(unsupported());
    }
    owned(s)?;
    Ok(())
}

pub(super) fn build(args: &Value, s: &Snapshot, live: Option<&Value>) -> Result<Plan> {
    let p = backup_pair(s)?;
    let old = owned(s)?;
    let enabled = args["enabled"]
        .as_bool()
        .ok_or_else(|| invalid("聚合开关无效。"))?;
    let m = &s["mwan3"];
    let mut plan = Plan::default();
    if !enabled {
        if !active(s) {
            return Err(invalid("网络聚合已经关闭。"));
        }
        plan.set("mwan3", "default_v4", json!({"use_policy":super::POLICY}));
        plan.delete("mwan3", POLICY, None);
        for id in old {
            plan.delete("mwan3", id, None);
        }
        plan.summary
            .push("关闭网络聚合，恢复已保存的 IPv4 网络备份顺序。已有连接可能需要重连。".into());
        return Ok(plan);
    }
    let rows = order::lines(s, &p)?;
    let wanted = list(&args["lines"])
        .filter(|v| {
            (2..=4).contains(&v.len())
                && v.iter().all(|k| {
                    rows.iter().any(|r| &r.key == k)
                        && v.iter().filter(|other| *other == k).count() == 1
                })
        })
        .ok_or_else(|| invalid("请选择至少两条已接入且不重复的上网线路。"))?;
    let mut online = 0;
    let mut members = Vec::new();
    let mut names = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let id = IDS.iter().find(|(k, _)| *k == row.key).unwrap().1;
        let selected = wanted.contains(&row.key);
        if selected {
            names.push(row.title);
            if live.is_some_and(|live| {
                live["interfaces"][row.interface]["up"] == true
                    && live["interfaces"][row.interface]["status"] == "online"
            }) {
                online += 1;
            }
        }
        let values = json!({"sios_managed":"1","interface":row.interface,"metric":if selected {1} else {i+2}.to_string(),"weight":"1"});
        if m[id].is_null() {
            plan.add("mwan3", id, "member", values);
        } else {
            plan.set("mwan3", id, values);
        }
        members.push(id);
    }
    if live.is_some() && online < 2 {
        return Err(invalid("至少两条所选线路须已联网且健康检测在线。"));
    }
    for id in old.into_iter().filter(|id| !members.contains(id)) {
        plan.delete("mwan3", id, None);
    }
    let values = json!({"sios_managed":"1","use_member":members,"last_resort":"default"});
    if active(s) {
        plan.set("mwan3", POLICY, values);
    } else {
        plan.add("mwan3", POLICY, "policy", values);
        plan.set("mwan3", "default_v4", json!({"use_policy":POLICY}));
    }
    plan.summary.push(format!(
        "IPv4 网络聚合：{}。只分配新连接；未选线路仍按主备顺序接替。已有连接可能需要重连。",
        names.join("、")
    ));
    Ok(plan)
}

pub(super) fn plan(args: &Value, s: &Snapshot) -> Result<Plan> {
    build(args, s, Some(&super::live_status()?))
}

fn installed_rule(output: &str, policy: &str) -> bool {
    let target = format!("mwan3_policy_{policy}");
    output.lines().any(|line| {
        line.starts_with("-A mwan3_rules ")
            && line
                .split_whitespace()
                .collect::<Vec<_>>()
                .ends_with(&["-j", target.as_str()])
    })
}

pub fn verify(s: &Snapshot) -> Result<()> {
    verify_runtime(s, true)
}

pub fn verify_restored(s: &Snapshot) -> Result<()> {
    verify_runtime(s, false)
}

fn rules(chain: &str) -> Result<String> {
    run("iptables", &["-w", "2", "-t", "mangle", "-S", chain])
}

// MWAN3 2.12 can report 0/100 for an actual 50/50 policy. Each statistic
// match applies only to the unmarked traffic left by the preceding rules.
fn kernel_allocations(output: &str) -> Option<BTreeMap<&str, u64>> {
    let mut remaining = 1.0;
    let mut shares = BTreeMap::new();
    let mut marks = std::collections::BTreeSet::new();
    for line in output.lines() {
        if line == "-N mwan3_policy_sios_aggregate" {
            continue;
        }
        let rule = line.strip_prefix("-A mwan3_policy_sios_aggregate -m mark --mark 0x0/")?;
        let (condition, action) = rule.split_once(" -m comment --comment ")?;
        let (mask, statistic) = condition.split_once(' ').unwrap_or((condition, ""));
        let (comment, target) = action
            .strip_prefix('"')?
            .split_once("\" -j MARK --set-xmark ")?;
        let (set_mark, set_mask) = target.split_once('/')?;
        let to_mask = |value: &str| u32::from_str_radix(value.strip_prefix("0x")?, 16).ok();
        let mark = to_mask(set_mark)?;
        let mut description = comment.split_ascii_whitespace();
        let interface = description.next().filter(|id| valid_section(id))?;
        let weight = description.next()?.parse::<u32>().ok()?;
        let total = description.next()?.parse::<u32>().ok()?;
        if set_mask != mask
            || mark == 0
            || mark & !to_mask(mask)? != 0
            || weight == 0
            || weight > total
            || description.next().is_some()
            || !marks.insert(mark)
            || shares.contains_key(interface)
        {
            return None;
        }
        let probability = if statistic.is_empty() {
            1.0
        } else {
            statistic
                .strip_prefix("-m statistic --mode random --probability ")?
                .parse::<f64>()
                .ok()?
        };
        if !(0.0..=1.0).contains(&probability) {
            return None;
        }
        let share: f64 = remaining * probability * 100.0;
        shares.insert(interface, share.round() as u64);
        remaining *= 1.0 - probability;
        if remaining == 0.0 {
            return Some(shares);
        }
    }
    None
}

fn verified_allocations() -> Option<Value> {
    let chain = rules("mwan3_policy_sios_aggregate").ok()?;
    let shares = kernel_allocations(&chain)?;
    Some(Value::Array(
        shares
            .into_iter()
            .map(|(interface, percent)| json!({"interface":interface,"percent":percent}))
            .collect(),
    ))
}

pub(super) fn normalize_allocations(live: &mut Value) {
    let Some(policies) = live["policies"]["ipv4"].as_object_mut() else {
        return;
    };
    if !policies.contains_key(POLICY) {
        return;
    }
    match rules("mwan3_rules") {
        Ok(jumps) if installed_rule(&jumps, POLICY) && !installed_rule(&jumps, super::POLICY) => {
            policies.insert(POLICY.into(), verified_allocations().unwrap_or(Value::Null));
        }
        Ok(jumps) if installed_rule(&jumps, super::POLICY) && !installed_rule(&jumps, POLICY) => {
            policies.remove(POLICY);
        }
        _ => {
            policies.insert(POLICY.into(), Value::Null);
        }
    }
}

fn verify_runtime(s: &Snapshot, require_two_online: bool) -> Result<()> {
    if super::air6_nft::installed() {
        return super::air6_nft::verify(s, active(s) && require_two_online);
    }
    let policy = if active(s) { POLICY } else { super::POLICY };
    let missing = || {
        Error::new(
            "service_failed",
            "MWAN3 生效规则尚未核实，请稍后确认或恢复原配置。",
        )
    };
    let jumps = rules("mwan3_rules").map_err(|_| missing())?;
    if !installed_rule(&jumps, policy)
        || installed_rule(&jumps, if active(s) { super::POLICY } else { POLICY })
    {
        return Err(missing());
    }
    if active(s) && require_two_online {
        let mut live = call("mwan3", "status", json!({})).map_err(|_| missing())?;
        live["policies"]["ipv4"][POLICY] = verified_allocations().ok_or_else(missing)?;
        if participants(s, &live) < 2 {
            return Err(Error::new(
                "service_failed",
                "还没有两条所选线路实际分到新连接，请检查线路或恢复原配置。",
            ));
        }
    }
    Ok(())
}

fn participants(s: &Snapshot, live: &Value) -> usize {
    let m = &s["mwan3"];
    live["policies"]["ipv4"][POLICY]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|line| {
            let interface = line["interface"].as_str()?;
            let percent = line["percent"].as_u64()?;
            ((1..=100).contains(&percent)
                && live["interfaces"][interface]["up"] == true
                && live["interfaces"][interface]["status"] == "online"
                && IDS
                    .iter()
                    .any(|(_, id)| metric(&m[id]) == Some(1) && m[id]["interface"] == interface))
            .then_some(interface)
        })
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

pub(super) fn read(s: &Snapshot) -> Value {
    let enabled = active(s);
    let result = (|| -> Result<Value> {
        ready(s)?;
        let p = backup_pair(s)?;
        let rows = order::lines(s, &p)?;
        let live = super::live_status()?;
        let lines: Vec<_> = rows
            .iter()
            .map(|r| {
                let (_, id) = IDS.iter().find(|(k, _)| *k == r.key).unwrap();
                let mut info = live_row(&live, r.interface);
                info["key"] = json!(r.key);
                info["selected"] = json!(enabled && metric(&s["mwan3"][id]) == Some(1));
                info
            })
            .collect();
        Ok(
            json!({"supported":true,"enabled":enabled,"lines":lines,"participants":if enabled {participants(s,&live)} else {0},
                "usb":air6_nft::usb_policy(s).map(|policy| {
                    let mut row = live_row(&live, "sios_usb");
                    row["policy"] = json!(policy);
                    row
                })}),
        )
    })();
    result.unwrap_or_else(|e| json!({"supported":false,"enabled":enabled,"reason":e.message()}))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{add_link, fixture};
    use super::*;

    #[test]
    fn kernel_statistic_reports_allocations_even_when_mwan3_returns_zero_and_hundred() {
        const TWO: &str = concat!(
            "-N mwan3_policy_sios_aggregate\n",
            "-A mwan3_policy_sios_aggregate -m mark --mark 0x0/0x3f00 -m statistic --mode random --probability 0.50000000000 -m comment --comment \"wan 1 2\" -j MARK --set-xmark 0x100/0x3f00\n",
            "-A mwan3_policy_sios_aggregate -m mark --mark 0x0/0x3f00 -m comment --comment \"cell 1 1\" -j MARK --set-xmark 0x200/0x3f00\n",
        );
        assert_eq!(
            kernel_allocations(TWO),
            Some(BTreeMap::from([("cell", 50), ("wan", 50)]))
        );
        let three = TWO.replace("0.50000000000", "0.33333333333").replace("wan 1 2", "wan 1 3").replace(
            "-A mwan3_policy_sios_aggregate -m mark --mark 0x0/0x3f00 -m comment --comment \"cell",
            "-A mwan3_policy_sios_aggregate -m mark --mark 0x0/0x3f00 -m statistic --mode random --probability 0.50000000000 -m comment --comment \"sta 1 2\" -j MARK --set-xmark 0x300/0x3f00\n-A mwan3_policy_sios_aggregate -m mark --mark 0x0/0x3f00 -m comment --comment \"cell",
        );
        assert_eq!(
            kernel_allocations(&three),
            Some(BTreeMap::from([("cell", 33), ("sta", 33), ("wan", 33)]))
        );
        assert!(
            kernel_allocations(TWO.lines().take(2).collect::<Vec<_>>().join("\n").as_str())
                .is_none()
        );
        assert!(kernel_allocations(&TWO.replace("0x200/", "0x100/")).is_none());
        assert!(kernel_allocations(&TWO.replace("--mode random", "--mode nth")).is_none());
    }

    #[test]
    fn aggregation_requires_distinct_healthy_allocations() {
        let snapshot = fixture();
        let mut live = json!({
            "interfaces":{"wan":{"up":true,"status":"online"},"cell":{"up":true,"status":"online"}},
            "policies":{"ipv4":{"sios_aggregate":[{"interface":"wan","percent":50},{"interface":"cell","percent":50}]}}
        });
        let configured = build(
            &json!({"enabled":true,"lines":["wired","cellular"]}),
            &snapshot,
            Some(&live),
        )
        .unwrap()
        .expected(&snapshot)
        .unwrap();
        assert_eq!(participants(&configured, &live), 2);
        live["interfaces"]["cell"]["status"] = json!("offline");
        assert_eq!(participants(&configured, &live), 1);
        live["policies"]["ipv4"][POLICY][1]["interface"] = json!("wan");
        assert_eq!(participants(&configured, &live), 1);
    }

    #[test]
    fn every_subset_keeps_unselected_lines_and_restores_backup_exactly() {
        let mut s = fixture();
        add_link(&mut s, "sios_sta", 4);
        add_link(&mut s, "sios_usb", 5);
        let keys = ["wired", "cellular", "repeater", "usb_tether"];
        let live = json!({"interfaces":{"wan":{"up":true,"status":"online"},"cell":{"up":true,"status":"online"},"sios_sta":{"up":true,"status":"online"},"sios_usb":{"up":true,"status":"online"}}});
        let mut n = 0;
        for bits in 0u32..16 {
            let chosen: Vec<_> = keys
                .into_iter()
                .enumerate()
                .filter(|(i, _)| bits & (1 << i) != 0)
                .map(|(_, k)| k)
                .collect();
            let plan = build(&json!({"enabled":true,"lines":chosen}), &s, Some(&live));
            if bits.count_ones() < 2 {
                assert!(plan.is_err());
                continue;
            }
            n += 1;
            let after = plan.unwrap().expected(&s).unwrap();
            assert_eq!(
                after["mwan3"][super::super::POLICY],
                s["mwan3"][super::super::POLICY]
            );
            for (key, id) in IDS {
                assert_eq!(
                    metric(&after["mwan3"][id]) == Some(1),
                    chosen.contains(&key)
                );
            }
            assert!(pair(&after).is_err());
            assert_eq!(
                build(&json!({"enabled":false}), &after, None)
                    .unwrap()
                    .expected(&after)
                    .unwrap(),
                s
            );
        }
        assert_eq!(n, 11);
        for chosen in [
            json!(["wired", "cellular"]),
            json!(["wired", "wired"]),
            json!(["wired", "usb_output"]),
        ] {
            assert!(
                build(
                    &json!({"enabled":true,"lines":chosen}),
                    &s,
                    Some(&Value::Null)
                )
                .is_err()
            );
        }
        s.get_mut("mwan3").unwrap()[POLICY] = json!({".type":"policy","use_member":["wired"]});
        assert!(
            build(
                &json!({"enabled":true,"lines":["wired","cellular"]}),
                &s,
                Some(&live)
            )
            .is_err()
        );
        assert!(installed_rule(
            "-N mwan3_rules\n-A mwan3_rules -m mark --mark 0x0/0x3f0000 -j mwan3_policy_sios_aggregate",
            POLICY
        ));
        assert!(!installed_rule(
            "-A mwan3_rules -j mwan3_policy_sios_aggregate2",
            POLICY
        ));
    }
}
