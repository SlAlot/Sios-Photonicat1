use super::{Mac, client_name, mac};
use crate::platform::{Result, run};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::net::Ipv6Addr;
use std::path::Path;

const IPV6_CACHE: &str = "/var/run/sios-client-dhcpv6-names.json";
const MAX_ADDRESSES: usize = 256;

#[derive(Deserialize, Serialize)]
struct Ipv6Name {
    mac: Mac,
    address: Ipv6Addr,
    name: String,
    expires: u64,
}

fn unique<K: Eq + std::hash::Hash, V: PartialEq>(
    rows: &mut HashMap<K, Option<V>>,
    key: K,
    value: V,
) {
    use std::collections::hash_map::Entry;
    match rows.entry(key) {
        Entry::Vacant(entry) => {
            entry.insert(Some(value));
        }
        Entry::Occupied(mut entry) if entry.get().as_ref() != Some(&value) => {
            entry.insert(None);
        }
        Entry::Occupied(_) => {}
    }
}

fn observed_ipv6(report: &Value) -> HashMap<Ipv6Addr, Option<Mac>> {
    let mut owners = HashMap::new();
    for row in report.as_array().into_iter().flatten() {
        if !row["state"].as_array().is_some_and(|states| {
            states.iter().any(|state| {
                matches!(
                    state.as_str(),
                    Some("REACHABLE" | "STALE" | "DELAY" | "PROBE")
                )
            })
        }) {
            continue;
        }
        if let (Some(address), Some(owner)) = (
            row["dst"]
                .as_str()
                .and_then(|raw| raw.parse::<Ipv6Addr>().ok()),
            row["lladdr"].as_str().and_then(mac),
        ) {
            unique(&mut owners, address, owner);
        }
    }
    owners
}

fn matching_names(report: &Value, bridge: &str, neighbors: &Value, now: u64) -> Vec<Ipv6Name> {
    let owners = observed_ipv6(neighbors);
    let mut matches = Vec::new();
    for lease in report["device"][bridge]["leases"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let Some(valid) = lease["valid"].as_u64().filter(|age| *age > 0) else {
            continue;
        };
        if !lease["flags"]
            .as_array()
            .is_some_and(|flags| flags.iter().any(|flag| flag == "bound"))
        {
            continue;
        }
        // Include unnamed leases when checking ownership so an address with
        // multiple reports cannot borrow a hostname from a different client.
        let name = lease["hostname"]
            .as_str()
            .and_then(client_name)
            .unwrap_or_default();
        for addr in lease["ipv6-addr"].as_array().into_iter().flatten() {
            let Some(address) = addr["address"]
                .as_str()
                .and_then(|raw| raw.parse::<Ipv6Addr>().ok())
            else {
                continue;
            };
            let Some(lifetime) = addr["valid-lifetime"].as_u64().filter(|age| *age > 0) else {
                continue;
            };
            if address.is_unspecified()
                || address.is_loopback()
                || address.is_multicast()
                || address.is_unicast_link_local()
            {
                continue;
            }
            // The DUID can outlive a network interface. Correlate this lease
            // with the observed MAC of its IPv6 address on the same bridge.
            let Some(Some(owner)) = owners.get(&address) else {
                continue;
            };
            if matches.len() >= MAX_ADDRESSES {
                return Vec::new();
            }
            matches.push(Ipv6Name {
                mac: *owner,
                address,
                name: name.to_owned(),
                expires: now.saturating_add(valid.min(lifetime)),
            });
        }
    }
    matches
}

fn names_by_mac(entries: &[Ipv6Name], now: u64) -> HashMap<Mac, String> {
    let mut addresses = HashMap::new();
    for entry in entries.iter().filter(|entry| entry.expires > now) {
        unique(
            &mut addresses,
            entry.address,
            (entry.mac, entry.name.as_str()),
        );
    }
    let mut names = HashMap::new();
    for (owner, name) in addresses
        .into_values()
        .flatten()
        .filter(|(_, name)| !name.is_empty())
    {
        unique(&mut names, owner, name);
    }
    names
        .into_iter()
        .filter_map(|(owner, name)| Some((owner, name?.to_owned())))
        .collect()
}

pub(super) fn dhcpv6_names(bridge: &str, now: u64) -> HashMap<Mac, String> {
    let entries = super::fingerprints::sample_cached(Path::new(IPV6_CACHE), now, 15, || {
        let Some(report) = run("ubus", &["-t", "1", "call", "dhcp", "ipv6leases"])
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        else {
            return Vec::new();
        };
        let has_names = report["device"][bridge]["leases"]
            .as_array()
            .is_some_and(|leases| {
                leases
                    .iter()
                    .any(|lease| lease["hostname"].as_str().and_then(client_name).is_some())
            });
        if !has_names {
            return Vec::new();
        }
        let neighbors = run("ip", &["-j", "-6", "neigh", "show", "dev", bridge])
            .ok()
            .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
            .unwrap_or_default();
        matching_names(&report, bridge, &neighbors, now)
    });
    names_by_mac(&entries, now)
}

fn local_hosts(report: &Value) -> HashMap<std::net::Ipv4Addr, String> {
    let mut hosts = HashMap::new();
    for (domain, record) in report.as_object().into_iter().flatten().take(MAX_ADDRESSES) {
        let Some((label, suffix)) = domain.trim_end_matches('.').rsplit_once('.') else {
            continue;
        };
        if !suffix.eq_ignore_ascii_case("local") || label.contains('.')
            || label.len() > 63 || client_name(label) != Some(label)
        {
            continue;
        }
        for addr in record["ipv4"].as_array().into_iter().flatten().take(16) {
            if let Some(ip) = addr.as_str().and_then(|v| v.parse().ok()) {
                unique(&mut hosts, ip, label);
            }
        }
    }
    hosts.into_iter().filter_map(|(ip, name)| Some((ip, name?.to_owned()))).collect()
}

pub(super) fn mdns_names(
    now: u64,
    neighbors: &HashMap<super::Address, super::Neighbor>,
) -> HashMap<std::net::Ipv4Addr, (Mac, String)> {
    super::fingerprints::sample_cached(Path::new("/var/run/sios-client-mdns.json"), now, 15, || {
        let mut hosts = run("ubus", &["-t", "1", "call", "umdns", "hosts", r#"{"array":true}"#])
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .map(|report| local_hosts(&report))
            .unwrap_or_default();
        let mut owners = HashMap::new();
        for (&(ip, addr), state) in neighbors {
            if let std::net::IpAddr::V4(ip) = ip
                && *state != super::Neighbor::Failed && hosts.contains_key(&ip)
            {
                unique(&mut owners, ip, addr);
            }
        }
        owners.into_iter().filter_map(|(ip, addr)| Some((ip, (addr?, hosts.remove(&ip)?)))).collect()
    })
}

#[test]
fn only_unique_local_names_are_usable() {
    let hosts = local_hosts(&serde_json::json!({
        "小明的手机.local.":{"ipv4":["192.0.2.1","192.0.2.2"]},
        "other.local":{"ipv4":["192.0.2.2"]},
        "bad.example":{"ipv4":["192.0.2.3"]},
        "bad\nname.local":{"ipv4":["192.0.2.4"]},
        "_service._tcp.local":{"ipv4":["192.0.2.5"]}
    }));
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[&std::net::Ipv4Addr::new(192,0,2,1)], "小明的手机");
}

pub(super) fn panel_alias(raw: &str) -> Result<Option<&str>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    client_name(trimmed)
        .filter(|name| name.chars().count() <= 40)
        .map(Some)
        .ok_or_else(|| {
            crate::platform::Error::new(
                "invalid_input",
                "显示名称须为 1 至 40 个字符，且不能包含控制字符。",
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bound_names_require_matching_identity_and_unexpired_addresses() {
        let ip = "2001:db8::20";
        let addr = mac("02:00:00:00:00:01").unwrap();
        let lease = json!({"duid":"00010001abcdef01eeeeeeeeeeee","hostname":"Tablet","valid":90,"flags":["bound"],
            "ipv6-addr":[{"address":ip,"valid-lifetime":20}]});
        let report = json!({"device":{"br-lan":{"leases":[lease.clone()]}}});
        let neighbors = json!([{"dst":ip,"lladdr":"02:00:00:00:00:01","state":["STALE"]}]);
        let entries = matching_names(&report, "br-lan", &neighbors, 100);
        assert_eq!(names_by_mac(&entries, 101)[&addr], "Tablet");
        assert!(names_by_mac(&entries, 120).is_empty());
        assert!(matching_names(&report, "br-guest", &neighbors, 100).is_empty());
        assert!(matching_names(&report, "br-lan", &Value::Null, 100).is_empty());
        let mut conflict = lease.clone();
        conflict["hostname"] = json!("");
        let duplicate = json!({"device":{"br-lan":{"leases":[lease,conflict]}}});
        assert!(
            names_by_mac(&matching_names(&duplicate, "br-lan", &neighbors, 100), 101).is_empty()
        );
        assert!(panel_alias("phone\u{202e}").is_err());
        assert_eq!(panel_alias("  客厅手机  ").unwrap(), Some("客厅手机"));
    }
}
