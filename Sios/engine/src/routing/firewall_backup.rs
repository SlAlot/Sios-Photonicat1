use super::*;
use crate::config::Change;
use crate::settings_backup::{FirewallKind, FirewallRule, ForwardTarget};
use std::collections::BTreeMap;

const MAX_RULES: usize = 64;

fn owns(id: &str, row: &Value) -> bool {
    (id.starts_with("sios_redirect_") || id.starts_with("sios_rule_")) && managed(row)
}

fn unavailable() -> Error {
    unsupported("部分 Sios 防火墙规则包含无法按用户设置恢复的自定义参数。")
}

fn payload(rule: &FirewallRule) -> Result<Value> {
    let (kind, ipaddr, target_port) = match (&rule.kind, &rule.forward) {
        (FirewallKind::Redirect, Some(target)) => {
            ("redirect", target.address.as_str(), target.port.as_str())
        }
        (FirewallKind::Rule, None) => ("rule", "", ""),
        _ => return Err(invalid("备份中的防火墙转发目标无效。")),
    };
    Ok(
        json!({"id":"","kind":kind,"name":rule.name,"proto":rule.protocol,"port":rule.port,
        "source":rule.source,"enabled":rule.enabled,"ipaddr":ipaddr,"target_port":target_port}),
    )
}

pub(super) fn owned_rules(s: &Snapshot) -> Result<Vec<(&str, FirewallRule)>> {
    let entries = package(s, "firewall")?
        .as_object()
        .ok_or_else(unavailable)?;
    let mut basis = Snapshot::new();
    if let Some(network) = s.get("network") {
        basis.insert("network".into(), network.clone());
    }
    basis.insert(
        "firewall".into(),
        Value::Object(
            entries
                .iter()
                .filter(|(_, row)| row[".type"] == "zone")
                .map(|(id, row)| (id.clone(), row.clone()))
                .collect(),
        ),
    );
    let mut rules = Vec::new();
    for (id, row) in entries.iter().filter(|(id, row)| owns(id, row)) {
        if rules.len() >= MAX_RULES {
            return Err(invalid("防火墙规则数量超过备份支持的上限。"));
        }
        let kind = match row[".type"].as_str() {
            Some("redirect") if id.starts_with("sios_redirect_") => FirewallKind::Redirect,
            Some("rule") if id.starts_with("sios_rule_") => FirewallKind::Rule,
            _ => return Err(unavailable()),
        };
        let protocol = row["proto"]
            .as_array()
            .and_then(|values| values.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
            .ok_or_else(unavailable)?
            .join(" ");
        let redirect = kind == FirewallKind::Redirect;
        let rule = FirewallRule {
            kind,
            name: option(row, "name").into(),
            protocol,
            source: option(row, "src_ip").into(),
            port: option(row, if redirect { "src_dport" } else { "dest_port" }).into(),
            forward: redirect.then(|| ForwardTarget {
                address: option(row, "dest_ip").into(),
                port: option(row, "dest_port").into(),
            }),
            enabled: row["enabled"] == "1",
        };
        // Accept only shapes that Sios can rebuild, including default isolation flags.
        let plan = firewall_plan(&payload(&rule)?, &basis).map_err(|_| unavailable())?;
        let [Change::Add { values, .. }] = plan.changes.as_slice() else {
            return Err(unavailable());
        };
        let mut rebuilt = values.clone();
        rebuilt[".type"] = row[".type"].clone();
        if rebuilt != *row {
            return Err(unavailable());
        }
        rules.push((id.as_str(), rule));
    }
    Ok(rules)
}

pub(crate) fn backup_firewall(s: &Snapshot) -> Option<Vec<FirewallRule>> {
    Path::new("/sbin/fw4")
        .is_file()
        .then(|| export(s).ok())
        .flatten()
}

fn export(s: &Snapshot) -> Result<Vec<FirewallRule>> {
    let mut rules: Vec<_> = owned_rules(s)?.into_iter().map(|(_, rule)| rule).collect();
    rules.sort_unstable();
    if rules.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(unavailable());
    }
    Ok(rules)
}

pub(crate) fn restore_firewall(
    before: &Snapshot,
    target: &Snapshot,
    rules: Vec<FirewallRule>,
) -> Result<Plan> {
    if !Path::new("/sbin/fw4").is_file() {
        return Err(unsupported("当前固件没有 firewall4，无法恢复防火墙规则。"));
    }
    plan(before, target, rules)
}

fn plan(before: &Snapshot, target: &Snapshot, mut rules: Vec<FirewallRule>) -> Result<Plan> {
    rules.sort_unstable();
    if rules.len() > MAX_RULES || rules.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid("备份中有重复的防火墙规则或规则数量超出上限。"));
    }
    let mut plan = Plan::default();
    let mut retained = BTreeMap::new();
    // Ownership is checked against the old LAN; new targets use the restored LAN.
    for (id, rule) in owned_rules(before)? {
        if rules.binary_search(&rule).is_ok()
            && let std::collections::btree_map::Entry::Vacant(entry) = retained.entry(rule)
        {
            entry.insert(id);
            continue;
        }
        plan.delete("firewall", id, None);
    }
    let mut staged = plan.expected(target)?;
    for rule in rules {
        let mut values = payload(&rule)?;
        if let Some(id) = retained.get(&rule) {
            // Revalidate even retained rules against the restored LAN and third-party policy.
            values["id"] = json!(id);
            firewall_plan(&values, &staged)?;
        } else {
            let next = firewall_plan(&values, &staged)?;
            staged = next.expected(&staged)?;
            plan.changes.extend(next.changes);
        }
    }
    Ok(plan)
}

pub(crate) fn firewall_rules_changed(before: &Snapshot, after: &Snapshot) -> bool {
    let owned = |s: &Snapshot| {
        s.get("firewall")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .filter(|(id, row)| owns(id, row))
            .map(|(id, row)| (id.clone(), row.clone()))
            .collect::<serde_json::Map<String, Value>>()
    };
    owned(before) != owned(after)
}

#[cfg(test)]
mod tests {
    use super::super::tests::full_fixture;
    use super::*;

    fn fixture_rule() -> FirewallRule {
        FirewallRule {
            kind: FirewallKind::Redirect,
            name: "Fixture camera".into(),
            protocol: "tcp".into(),
            source: "198.51.100.0/24".into(),
            port: "8400-8401".into(),
            forward: Some(ForwardTarget {
                address: "192.168.17.71".into(),
                port: "4400-4401".into(),
            }),
            enabled: true,
        }
    }

    #[test]
    fn round_trip_has_no_uci_identifiers_and_never_writes_foreign_rows() {
        let mut before = full_fixture();
        let untouched = json!({".type":"rule","src":"lan","target":"REJECT","sios_managed":"1"});
        before.get_mut("firewall").unwrap()["sios_guest_dns"] = untouched.clone();
        before.get_mut("firewall").unwrap()["sios_client_pause_abc"] = untouched;
        before.get_mut("firewall").unwrap()["sios_redirect_8400"] =
            json!({".type":"redirect","name":"other owner","enabled":"0"});
        let mut inactive = fixture_rule();
        inactive.enabled = false;
        inactive.name = "Standby camera".into();
        let rules = vec![fixture_rule(), inactive];
        let applied = plan(&before, &before, rules.clone()).unwrap();
        let after = applied.expected(&before).unwrap();
        assert!(firewall_rules_changed(&before, &after));
        for id in [
            "sios_redirect_8400",
            "openclash",
            "sios_guest_dns",
            "sios_client_pause_abc",
        ] {
            assert_eq!(after["firewall"][id], before["firewall"][id]);
        }
        assert_eq!(export(&after).unwrap(), rules);
        let file = serde_json::to_string(&export(&after).unwrap()).unwrap();
        assert!(!file.contains("sios_") && !file.contains("openclash"));
        assert!(plan(&after, &after, rules).unwrap().changes.is_empty());
        let empty = plan(&after, &after, vec![])
            .unwrap()
            .expected(&after)
            .unwrap();
        assert_eq!(empty, before);
    }

    #[test]
    fn rejects_ports_taken_by_other_owners_duplicates_and_custom_owned_rows() {
        let mut before = full_fixture();
        let rule = fixture_rule();
        before.get_mut("firewall").unwrap()["foreign"] = json!({".type":"rule","name":"other owner","src":"wan","proto":["tcp"],"dest_port":"8401"});
        assert!(plan(&before, &before, vec![rule.clone()]).is_err());
        assert!(plan(&before, &before, vec![rule.clone(), rule.clone()]).is_err());
        before.get_mut("firewall").unwrap()["foreign"]["enabled"] = json!("0");
        let applied = plan(&before, &before, vec![rule]).unwrap();
        let mut after = applied.expected(&before).unwrap();
        after.get_mut("firewall").unwrap()["sios_redirect_8400"]["reflection"] = json!("1");
        assert!(export(&after).is_err());
        assert!(plan(&after, &after, vec![]).is_err());
    }

    #[test]
    fn checks_forward_target_against_the_lan_being_restored() {
        let before = full_fixture();
        let mut target = before.clone();
        target.get_mut("network").unwrap()["lan"]["ipaddr"] = json!(["192.168.23.1/24"]);
        assert!(plan(&before, &target, vec![fixture_rule()]).is_err());
        let mut rule = fixture_rule();
        rule.forward.as_mut().unwrap().address = "192.168.23.71".into();
        assert!(plan(&before, &target, vec![rule]).is_ok());
    }
}
