//! Reconcile main-LAN IPv4 DHCP against the running dnsmasq instance.
use super::{lan_dhcp, lan_subnet, option, rows};
use crate::{
    config::Snapshot,
    platform::{Error, Result, call, run, valid_section},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs,
    io::Read,
    net::Ipv4Addr,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn hosts(s: &Snapshot) -> impl Iterator<Item = (&str, &Value)> {
    rows(s, "dhcp", "host").map(|(key, row)| (key.as_str(), row))
}

pub(crate) fn changed(before: &Snapshot, after: &Snapshot) -> bool {
    let address = |s: &Snapshot| lan_subnet(s).ok().map(|n| (n.address, n.mask));
    address(before) != address(after)
        || match (lan_dhcp(before), lan_dhcp(after)) {
            (Ok((a, prior)), Ok((b, next))) => {
                a != b
                    || ["start", "limit", "leasetime", "ignore"]
                        .iter()
                        .any(|key| prior.get(key) != next.get(key))
            }
            (Err(_), Err(_)) => false,
            _ => true,
        }
        || !hosts(before).eq(hosts(after))
}

fn pending() -> Error {
    Error::new(
        "service_pending",
        "尚未核实 dnsmasq 已加载新的 LAN DHCP 配置。",
    )
}

pub(crate) fn reload(s: &Snapshot, previous: Option<u64>) -> Result<()> {
    let Some(id) = dnsmasq_id(s) else {
        return Ok(());
    };
    let until = Instant::now() + Duration::from_secs(8);
    while crate::wired::verify_lan(s).is_err() {
        if Instant::now() >= until {
            return Err(pending());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    // Updating the generated file and signalling the daemon can leave the
    // old IPv4 pool in memory, particularly across variants of ujail/procd.
    // The init script reopens the configuration and preserves the lease file.
    // Another verified restart may already have loaded the right file;
    // the caller still checks the actual LAN settings and changed hosts.
    if let Some(previous) = previous
        && let Ok(Some(current)) = service_pid(id)
        && current != previous
        && let Ok(text) = runtime_config(id, current)
        && expected_range(s).is_some_and(|range| matches_range(&text, range.as_deref()))
    {
        return Ok(());
    }
    let mut child = Command::new("/etc/init.d/dnsmasq")
        .args(["restart", id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| pending())?;
    let until = Instant::now() + Duration::from_secs(12);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(pending()),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(150)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(pending());
            }
        }
    }
}

fn dnsmasq_id(s: &Snapshot) -> Option<&str> {
    let mut all = rows(s, "dhcp", "dnsmasq");
    let (id, _) = all.next()?;
    (all.next().is_none() && valid_section(id) && super::dns_external_config(id).is_ok())
        .then_some(id)
}

fn service_pid(id: &str) -> Result<Option<u64>> {
    let state = call("service", "list", json!({"name":"dnsmasq"}))?;
    let service = &state["dnsmasq"]["instances"][id];
    Ok(service["pid"]
        .as_u64()
        .filter(|n| *n > 1 && service["running"] == true))
}

pub(crate) fn previous_instance(s: &Snapshot) -> Option<u64> {
    Some(service_pid(dnsmasq_id(s)?).ok()?.unwrap_or(0))
}

fn runtime_config(id: &str, pid: u64) -> Result<String> {
    let config = format!("/var/etc/dnsmasq.conf.{id}");
    // Some OpenWrt kernels omit /proc/PID/task/PID/children. pidof also
    // sees the jail and forked helpers; accept only procd's direct worker.
    let processes = run("pidof", &["dnsmasq"]).map_err(|_| pending())?;
    for process in std::iter::once(pid).chain(
        processes
            .split_whitespace()
            .filter_map(|v| v.parse::<u64>().ok()),
    ) {
        let proc = format!("/proc/{process}");
        if process != pid
            && fs::read_to_string(format!("{proc}/stat"))
                .ok()
                .and_then(|s| {
                    s.rsplit_once(')')?
                        .1
                        .split_whitespace()
                        .nth(1)?
                        .parse::<u64>()
                        .ok()
                })
                != Some(pid)
        {
            continue;
        }
        let Ok(cmd) = fs::read(format!("{proc}/cmdline")) else {
            continue;
        };
        let args: Vec<_> = cmd.split(|b| *b == 0).collect();
        if args.first() != Some(&b"/usr/sbin/dnsmasq".as_slice())
            || !args
                .windows(2)
                .any(|pair| pair == [b"-C", config.as_bytes()])
        {
            continue;
        }
        let mut text = String::new();
        fs::File::open(format!("{proc}/root{config}"))
            .map_err(|_| pending())?
            .take(256 * 1024 + 1)
            .read_to_string(&mut text)
            .map_err(|_| pending())?;
        if text.len() <= 256 * 1024
            && fs::read(format!("{proc}/cmdline")).ok().as_ref() == Some(&cmd)
        {
            return Ok(text);
        }
    }
    Err(pending())
}

fn expected_range(s: &Snapshot) -> Option<Option<String>> {
    let (_, row) = lan_dhcp(s).ok()?;
    if row["ignore"] == "1" {
        return Some(None);
    }
    if ["networkid", "netmask", "options", "tag", "instance"]
        .iter()
        .any(|k| row.get(*k).is_some())
        || row["dynamicdhcp"] == "0"
        || row["dynamicdhcpv4"] == "0"
        || row["dhcpv4"] == "disabled"
    {
        return None;
    }
    let subnet = lan_subnet(s).ok()?;
    let field = |k, default| row.get(k).map_or(Some(default), Value::as_str);
    let start = field("start", "100")?.parse::<u32>().ok()?;
    let limit = field("limit", "150")?.parse::<u32>().ok()?;
    let end = start.checked_add(limit.checked_sub(1)?)?;
    if start == 0 || end >= !subnet.mask {
        return None;
    }
    let network = subnet.address & subnet.mask;
    Some(Some(format!(
        "set:lan,{},{},{},{}",
        Ipv4Addr::from(network + start),
        Ipv4Addr::from(network + end),
        Ipv4Addr::from(subnet.mask),
        field("leasetime", "12h")?
    )))
}

fn changed_hosts(s: &Snapshot, other: &Snapshot) -> Option<BTreeSet<String>> {
    hosts(s)
        .filter(|(id, row)| other["dhcp"].get(id) != Some(*row))
        .map(|(_, row)| {
            // Only describe the plain single-MAC bindings Sios can edit reliably.
            if [
                "tag",
                "match_tag",
                "instance",
                "duid",
                "hostid",
                "leasetime",
            ]
            .iter()
            .any(|k| row.get(*k).is_some())
            {
                return None;
            }
            let mac = row["mac"].as_str().or_else(|| {
                let list = row["mac"].as_array().filter(|v| v.len() == 1)?;
                list[0].as_str()
            })?;
            if mac.len() != 17
                || !mac
                    .split(':')
                    .all(|p| p.len() == 2 && u8::from_str_radix(p, 16).is_ok())
            {
                return None;
            }
            let ip: Ipv4Addr = option(row, "ip").parse().ok()?;
            let name = option(row, "name");
            let mut entry = format!("{mac},{ip}").to_ascii_lowercase();
            if !name.is_empty() {
                entry.push(',');
                entry.push_str(name);
            }
            Some(entry)
        })
        .collect()
}

fn matches_range(config: &str, range: Option<&str>) -> bool {
    let mut ranges = config.lines().filter_map(|line| {
        line.strip_prefix("dhcp-range=set:lan,")
            .filter(|rest| !rest.split(',').next().unwrap_or_default().contains(':'))
    });
    let current = ranges.next();
    let disabled = config
        .lines()
        .any(|line| line == "no-dhcp-interface=br-lan");
    let wanted = range.and_then(|value| value.strip_prefix("set:lan,"));
    current == wanted && ranges.next().is_none() && disabled == wanted.is_none()
}

pub(crate) fn verify(before: &Snapshot, after: &Snapshot, previous: Option<u64>) -> Result<bool> {
    crate::wired::verify_lan(after)?;
    let (Some(id), Some(range), Some(prior), Some(next)) = (
        dnsmasq_id(after),
        expected_range(after),
        changed_hosts(before, after),
        changed_hosts(after, before),
    ) else {
        return Ok(false);
    };
    let pid = service_pid(id)?
        .filter(|current| previous.is_some_and(|old| old != *current))
        .ok_or_else(pending)?;
    let config = runtime_config(id, pid)?;
    let active: BTreeSet<_> = config
        .lines()
        .filter_map(|line| line.strip_prefix("dhcp-host="))
        .collect();
    if !matches_range(&config, range.as_deref())
        || next.iter().any(|entry| !active.contains(entry.as_str()))
        || prior
            .difference(&next)
            .any(|entry| active.contains(entry.as_str()))
    {
        return Err(pending());
    }
    Ok(true)
}
