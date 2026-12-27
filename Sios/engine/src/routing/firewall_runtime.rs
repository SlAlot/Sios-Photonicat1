use super::{Error, Result, Snapshot, ports};
use crate::settings_backup::{FirewallKind, FirewallRule};
use serde_json::{Value, json};
use std::{collections::BTreeSet, net::Ipv4Addr};

fn range(value: &Value) -> Option<(u16, u16)> {
    let port = |v: &Value| u16::try_from(v.as_u64()?).ok();
    if let Some(single) = port(value) {
        return Some((single, single));
    }
    let [start, end] = value["range"].as_array()?.as_slice() else {
        return None;
    };
    Some((port(start)?, port(end)?))
}

fn prefix(addr: &str, width: u8) -> Option<(u32, u8)> {
    let ip = addr.parse::<Ipv4Addr>().ok()?;
    (1..=32)
        .contains(&width)
        .then(|| (u32::from(ip) & (u32::MAX << (32 - width)), width))
}

fn wanted_prefix(source: &str) -> Option<(u32, u8)> {
    let (addr, width) = source.split_once('/').unwrap_or((source, "32"));
    prefix(addr, width.parse().ok()?)
}

fn kernel_prefix(value: &Value) -> Option<(u32, u8)> {
    if let Some(addr) = value.as_str() {
        return prefix(addr, 32);
    }
    let p = &value["prefix"];
    prefix(p["addr"].as_str()?, u8::try_from(p["len"].as_u64()?).ok()?)
}

fn chains(kind: &FirewallKind) -> (&'static str, &'static str) {
    match kind {
        FirewallKind::Redirect => ("dstnat", "dstnat_wan"),
        FirewallKind::Rule => ("input", "input_wan"),
    }
}

fn matches(row: &Value, wanted: &FirewallRule, proto: &str) -> bool {
    let Some((last, conditions)) = row["expr"].as_array().and_then(|e| e.split_last()) else {
        return false;
    };
    let mut found_port = false;
    let mut found_source = false;
    let mut ipv4 = false;
    let mut counter = false;
    for expr in conditions {
        if expr.get("counter").is_some() && !counter {
            counter = true;
            continue;
        }
        let check = &expr["match"];
        if check["op"] != "==" {
            return false;
        }
        let left = &check["left"];
        let right = &check["right"];
        if !found_port
            && left["payload"]["field"] == "dport"
            && left["payload"]["protocol"] == proto
            && range(right).is_some_and(|r| ports(&wanted.port).ok() == Some(r))
        {
            found_port = true;
        } else if !found_source
            && left["payload"] == json!({"protocol":"ip","field":"saddr"})
            && kernel_prefix(right).is_some_and(|r| wanted_prefix(&wanted.source) == Some(r))
        {
            found_source = true;
        } else if !ipv4 && left["meta"]["key"] == "nfproto" && right == "ipv4" {
            ipv4 = true;
        } else {
            return false;
        }
    }
    let ipv4_nat = last["dnat"]["family"] == "ip";
    if !found_port
        || found_source == wanted.source.is_empty()
        || !(ipv4 || found_source || ipv4_nat)
    {
        return false;
    }
    match (&wanted.kind, &wanted.forward) {
        (FirewallKind::Rule, None) => last == &json!({"accept":null}),
        (FirewallKind::Redirect, Some(target)) => {
            let nat = &last["dnat"];
            matches!(nat["family"].as_str(), None | Some("ip"))
                && nat["flags"].is_null()
                && nat["addr"] == target.address
                && range(&nat["port"]).is_some_and(|r| ports(&target.port).ok() == Some(r))
        }
        _ => false,
    }
}

fn verify_table(
    before: &[(&str, FirewallRule)],
    after: &[(&str, FirewallRule)],
    table: &Value,
) -> bool {
    let Some(entries) = table["nftables"].as_array() else {
        return false;
    };
    if !entries
        .iter()
        .any(|e| e["table"]["family"] == "inet" && e["table"]["name"] == "fw4")
    {
        return false;
    }
    let rows: Vec<_> = entries.iter().filter_map(|e| e.get("rule")).collect();
    let kinds_and_names: BTreeSet<_> = before
        .iter()
        .chain(after)
        .filter_map(|(id, r)| {
            let old = before.iter().find(|(k, _)| k == id).map(|(_, r)| r);
            let new = after.iter().find(|(k, _)| k == id).map(|(_, r)| r);
            (old != new).then_some((&r.kind, r.name.as_str()))
        })
        .collect();
    kinds_and_names.into_iter().all(|(kind, name)| {
        let (base, target) = chains(kind);
        let comment = format!("!fw4: {name}");
        let mut live: Vec<_> = rows
            .iter()
            .copied()
            .filter(|r| r["chain"] == target && r["comment"] == comment)
            .collect();
        for (_, rule) in after
            .iter()
            .filter(|(_, r)| r.enabled && &r.kind == kind && r.name == name)
        {
            // A detached WAN chain does not make an enabled rule live.
            if !rows.iter().any(|r| {
                r["chain"] == base
                    && r["expr"]
                        .as_array()
                        .and_then(|exprs| exprs.last())
                        .is_some_and(|e| e["jump"]["target"] == target)
            }) {
                return false;
            }
            for proto in rule.protocol.split_whitespace() {
                let Some(index) = live.iter().position(|r| matches(r, rule, proto)) else {
                    return false;
                };
                live.swap_remove(index);
            }
        }
        live.is_empty()
    })
}

pub(crate) fn verify_firewall(before: &Snapshot, after: &Snapshot) -> Result<()> {
    let old = super::firewall_backup::owned_rules(before)?;
    let new = super::firewall_backup::owned_rules(after)?;
    if old == new {
        return Ok(());
    }
    let raw = crate::platform::run("nft", &["-j", "list", "table", "inet", "fw4"])?;
    let live = serde_json::from_str(&raw).map_err(|_| Error::unavailable("防火墙运行规则"))?;
    if !verify_table(&old, &new, &live) {
        return Err(Error::new(
            "service_failed",
            "尚未在运行中的 WAN 防火墙链核实规则。",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule() -> FirewallRule {
        serde_json::from_value(
            json!({"kind":"redirect","name":"Camera","protocol":"tcp udp",
            "source":"198.51.100.1/24","port":"18443-18444","enabled":true,
            "forward":{"address":"192.168.1.71","port":"443-444"}}),
        )
        .unwrap()
    }

    fn live_rule(protocol: &str) -> Value {
        json!({"rule":{"chain":"dstnat_wan","comment":"!fw4: Camera","expr":[
            {"match":{"op":"==","left":{"payload":{"protocol":"ip","field":"saddr"}},
                "right":{"prefix":{"addr":"198.51.100.0","len":24}}}},
            {"match":{"op":"==","left":{"payload":{"protocol":protocol,"field":"dport"}},
                "right":{"range":[18443,18444]}}}, {"counter":{"packets":1,"bytes":64}},
            {"dnat":{"family":"ip","addr":"192.168.1.71","port":{"range":[443,444]}}}]}})
    }

    #[test]
    fn proves_every_protocol_and_detects_stale_rules_or_a_detached_chain() {
        let expected = [("sios_redirect_18443", rule())];
        let mut table = json!({"nftables":[{"table":{"family":"inet","name":"fw4"}},
            {"rule":{"chain":"dstnat","expr":[{"jump":{"target":"dstnat_wan"}}]}},
            live_rule("tcp"), live_rule("udp")]});
        assert!(verify_table(&[], &expected, &table));
        assert!(!verify_table(&expected, &[], &table));
        let mut detached = table.clone();
        detached["nftables"].as_array_mut().unwrap().remove(1);
        assert!(!verify_table(&[], &expected, &detached));
        table["nftables"][2]["rule"]["expr"][3]["dnat"]["addr"] = json!("192.168.1.72");
        assert!(!verify_table(&[], &expected, &table));
        let entries = table["nftables"].as_array_mut().unwrap();
        entries.truncate(2);
        assert!(verify_table(&expected, &[], &table));
        table["nftables"]
            .as_array_mut()
            .unwrap()
            .push(live_rule("tcp"));
        assert!(!verify_table(&[], &expected, &table));
    }

    #[test]
    fn requires_the_exact_source_and_disallows_additional_predicates() {
        let mut row = live_rule("tcp")["rule"].clone();
        assert!(matches(&row, &rule(), "tcp"));
        row["expr"][0]["match"]["right"]["prefix"]["len"] = json!(16);
        assert!(!matches(&row, &rule(), "tcp"));
        row = live_rule("tcp")["rule"].clone();
        row["expr"]
            .as_array_mut()
            .unwrap()
            .insert(0, json!({"limit":{"rate":1}}));
        assert!(!matches(&row, &rule(), "tcp"));
    }
}
