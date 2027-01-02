//! Native IPv4 policy engine for the Sios-managed mwan3 configuration subset.
//! Netifd owns main-table routes. Only our tables, rule preferences and mark bits are changed.
use crate::{
    config::{self, Scope, Snapshot},
    platform::{Error, Result, call, run},
};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    net::Ipv4Addr,
    process::{Command, Stdio},
    time::Duration,
};

const TABLE: &str = "sios_native_wan";
const STATUS: &str = "/tmp/sios-multiwan.json";
const SERVICE: &str = "/etc/init.d/sios-multiwan";

const MASK: u32 = 0x00ff0000;
const MARKS: [u32; 4] = [0x00a10000, 0x00a20000, 0x00a30000, 0x00a40000];
const PREF: u32 = 11701;
const ROUTE_TABLE: u32 = 117;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Link {
    index: usize,
    device: String,
    source: Ipv4Addr,
    gateway: Option<Ipv4Addr>,
}

pub(super) fn installed() -> bool {
    std::path::Path::new(SERVICE).is_file() && !std::path::Path::new("/etc/init.d/mwan3").exists()
}

fn interfaces(s: &Snapshot) -> Result<[&str; 4]> {
    let pair = super::backup_pair(s)?;
    if !super::ownership(s, &pair) {
        return Err(unavailable());
    }
    super::aggregate::owned(s)?;
    let lines = super::order::lines(s, &pair)?;
    let mut ids = ["wan", pair.cell, "", ""];
    for row in lines {
        match row.interface {
            "sios_sta" => ids[2] = row.interface,
            "sios_usb" => ids[3] = row.interface,
            _ => (),
        }
    }
    Ok(ids)
}

fn unavailable() -> Error {
    Error::new("service_failed", "Sios 多线路路由尚未同步，请稍后确认。")
}

pub(super) fn status() -> Result<Value> {
    let fresh = fs::metadata(STATUS)
        .and_then(|m| m.modified())
        .and_then(|t| t.elapsed().map_err(std::io::Error::other))
        .is_ok_and(|age| age < Duration::from_secs(25));
    if !fresh {
        return Err(unavailable());
    }
    serde_json::from_slice(&fs::read(STATUS).map_err(|_| unavailable())?).map_err(|_| unavailable())
}

pub(super) fn verify(s: &Snapshot, require_two: bool) -> Result<()> {
    let policy = s["mwan3"]["default_v4"]["use_policy"]
        .as_str()
        .ok_or_else(unavailable)?;
    let live = status()?;
    if live["policy"] != policy || live["signature"] != signature(s, policy)? {
        return Err(unavailable());
    }
    let selected = live["policies"]["ipv4"][policy]
        .as_array()
        .ok_or_else(unavailable)?;
    if require_two && selected.len() < 2 {
        return Err(Error::new(
            "service_failed",
            "需要两条实测在线的线路才能启用聚合。",
        ));
    }
    if !selected.is_empty() && live["bypass"] != true {
        run("nft", &["list", "table", "inet", TABLE]).map_err(|_| unavailable())?;
    }
    Ok(())
}

pub(super) fn usb_policy(_: &Snapshot) -> Option<String> {
    None
}

fn signature(s: &Snapshot, policy: &str) -> Result<Value> {
    let ids = interfaces(s)?;
    let members = s["mwan3"][policy]["use_member"]
        .as_array()
        .ok_or_else(unavailable)?;
    if members.is_empty() || members.len() > MARKS.len() {
        return Err(unavailable());
    }
    let mut lines = Vec::new();
    for member in members {
        let m = &s["mwan3"][member.as_str().ok_or_else(unavailable)?];
        let iface = m["interface"]
            .as_str()
            .filter(|id| !id.is_empty() && ids.contains(id))
            .ok_or_else(unavailable)?;
        let metric = m["metric"]
            .as_str()
            .and_then(|m| m.parse::<u16>().ok())
            .filter(|m| *m > 0)
            .ok_or_else(unavailable)?;
        if lines.iter().any(|(id, _)| *id == iface) || s["mwan3"][iface]["enabled"] != "1" {
            return Err(unavailable());
        }
        lines.push((iface, metric));
    }
    if lines.len() != ids.iter().filter(|id| !id.is_empty()).count() {
        return Err(unavailable());
    }
    lines.sort_unstable_by_key(|&(_, metric)| metric);
    Ok(json!(lines))
}

fn dev(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty()
            && s.len() < 16
            && s.bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
    })
}

fn link(name: &str, index: usize) -> Option<Link> {
    // Reuse netifd metadata only. A cached route never substitutes for the marked ping.
    let info = call(&format!("network.interface.{name}"), "status", json!({})).ok()?;
    if info["up"] != true {
        return None;
    }
    let device = dev(&info["l3_device"])?;
    let source = info["ipv4-address"]
        .as_array()?
        .iter()
        .find_map(|a| a["address"].as_str()?.parse().ok())?;
    let def = info["route"]
        .as_array()?
        .iter()
        .find(|r| r["target"] == "0.0.0.0" && r["mask"] == 0)?;
    let gateway = def["nexthop"]
        .as_str()
        .and_then(|s| s.parse::<Ipv4Addr>().ok())
        .filter(|v| !v.is_unspecified());
    Some(Link {
        index,
        device: device.into(),
        source,
        gateway,
    })
}

// For our marks only, let the kernel use the live longest-prefix match in
// main. Suppress /0 so that health probes and Internet flows still use
// their selected WAN. This also covers the gap before the next nft refresh.
fn main_guard(index: usize, remove: bool) -> Result<()> {
    let pref = (PREF - MARKS.len() as u32 + index as u32).to_string();
    let mark = format!("{:#x}/{MASK:#x}", MARKS[index]);
    let rules = run("ip", &["-4", "rule", "show", "pref", &pref])?;
    let empty = rules.trim().is_empty();
    if !empty {
        let actual = rules.split_whitespace().collect::<Vec<_>>().join(" ");
        let ours = ["main", "254"].iter().any(|table| {
            actual
                == format!("{pref}: from all fwmark {mark} lookup {table} suppress_prefixlength 0")
        });
        if !ours {
            return Err(unavailable());
        }
    }
    if empty == remove {
        return Ok(());
    }
    let op = if remove { "del" } else { "add" };
    run(
        "ip",
        &[
            "-4",
            "rule",
            op,
            "pref",
            &pref,
            "fwmark",
            &mark,
            "lookup",
            "main",
            "suppress_prefixlength",
            "0",
        ],
    )?;
    Ok(())
}

fn route(link: &Link) -> Result<()> {
    let table = (ROUTE_TABLE + link.index as u32).to_string();
    let source = link.source.to_string();
    let mut args = vec![
        "-4",
        "route",
        "replace",
        "table",
        &table,
        "default",
        "dev",
        &link.device,
        "src",
        &source,
    ];
    let gateway = link.gateway.map(|ip| ip.to_string());
    if let Some(gateway) = &gateway {
        args.extend(["via", gateway, "onlink"]);
    }
    let pref = (PREF + link.index as u32).to_string();
    let mark = format!("{:#x}/{MASK:#x}", MARKS[link.index]);
    let rules = run("ip", &["-4", "rule", "show", "pref", &pref])?;
    if !rules.trim().is_empty()
        && (rules.lines().count() != 1
            || !rules
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .ends_with(&format!("fwmark {mark} lookup {table}")))
    {
        return Err(unavailable());
    }
    if rules.trim().is_empty()
        && run("ip", &["-4", "route", "show", "table", &table]).is_ok_and(|v| !v.trim().is_empty())
    {
        return Err(unavailable());
    }
    main_guard(link.index, false)?;
    run("ip", &args)?;
    if rules.trim().is_empty() {
        run(
            "ip",
            &[
                "-4", "rule", "add", "pref", &pref, "fwmark", &mark, "lookup", &table,
            ],
        )?;
    }
    Ok(())
}

// TCP handshake only, no HTTP, DNS or proxy settings. The socket must use
// the same device and routing mark as this interface's ICMP checks.
// A local error (including a missing rule or unsupported option) is unknown.
fn tcp_check(link: &Link, dst: Ipv4Addr) -> Option<bool> {
    use std::os::fd::{FromRawFd, OwnedFd};
    let device = std::ffi::CString::new(link.device.as_bytes()).ok()?;
    let mark = MARKS[link.index];
    let remote = libc::sockaddr_in {
        sin_family: libc::AF_INET as _,
        sin_port: 443u16.to_be(),
        sin_addr: libc::in_addr { s_addr: u32::from_ne_bytes(dst.octets()) },
        sin_zero: [0; 8],
    };
    // SAFETY: fd is owned until scope exit. Option buffers and sockaddr
    // remain live throughout each syscall and use their actual byte sizes.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 { return None; }
        let _owned = OwnedFd::from_raw_fd(fd);
        let timeout = libc::timeval { tv_sec: 1, tv_usec: 0 };
        if libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_BINDTODEVICE,
            device.as_ptr().cast(), device.as_bytes_with_nul().len() as _) != 0
            || libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_MARK,
                (&mark as *const u32).cast(), std::mem::size_of_val(&mark) as _) != 0
            || libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_SNDTIMEO,
                (&timeout as *const libc::timeval).cast(), std::mem::size_of_val(&timeout) as _) != 0
        { return None; }
        if libc::connect(fd, (&remote as *const libc::sockaddr_in).cast(),
            std::mem::size_of_val(&remote) as _) == 0 { return Some(true); }
        match std::io::Error::last_os_error().raw_os_error()? {
            libc::EINPROGRESS | libc::ETIMEDOUT => Some(false),
            _ => None,
        }
    }
}

// Result: displayed target, usable path, confirmed timeout on all probes.
fn verify_cell(icmp_timeouts: bool, mut check: impl FnMut(Ipv4Addr) -> Option<bool>) -> (&'static str, bool, bool) {
    let mut failed = icmp_timeouts;
    for (target, ip) in [("119.29.29.29", [119,29,29,29]), ("1.0.0.1", [1,0,0,1])] {
        match check(Ipv4Addr::from(ip)) {
            Some(true) => return (target, true, false),
            Some(false) => (),
            None => failed = false,
        }
    }
    ("223.5.5.5", false, failed)
}

fn probe(link: &Link) -> (&'static str, bool, bool) {
    let mut timeouts = true;
    let mark = MARKS[link.index].to_string();
    for target in ["223.5.5.5", "1.1.1.1"] {
        let args = [
            "-4",
            "-n",
            "-q",
            "-c",
            "1",
            "-W",
            "1",
            "-m",
            &mark,
            "-I",
            &link.device,
            target,
        ];
        match Command::new("/usr/bin/ping")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok().and_then(|s| s.code())
        {
            Some(0) => return (target, true, false),
            Some(1) => (),
            _ => timeouts = false,
        }
    }
    if link.index == 1 {
        return verify_cell(timeouts, |ip| tcp_check(link, ip));
    }
    ("223.5.5.5", false, false)
}

fn cidr(s: &str) -> bool {
    if let Some((ip, bits)) = s.split_once('/') {
        ip.parse::<Ipv4Addr>().is_ok() && bits.parse::<u8>().is_ok_and(|p| (1..=32).contains(&p))
    } else {
        s.parse::<Ipv4Addr>().is_ok()
    }
}

fn nft_script(
    lan: &str,
    links: &[Link],
    selected: &[usize],
    routes: &Value,
    policy: &str,
) -> String {
    let mut body = format!("destroy table inet {TABLE}\n");
    if selected.is_empty() {
        return body;
    }
    // Avoid marking known local connections. main_guard handles newly
    // added routes, including packets that already carry a WAN mark.
    let connected = routes
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["dst"].as_str())
        .filter(|s| cidr(s))
        .collect::<Vec<_>>();
    let exclude = if connected.is_empty() {
        String::new()
    } else {
        format!("ip daddr {{ {} }} return\n", connected.join(", "))
    };
    // A policy owner may match all 32 bits (e.g. TUN, TPROXY, SO_MARK).
    // Even OR-ing our reserved byte changes that lookup. Leave marked
    // packets and foreign conntrack marks alone, including reply flows.
    let keep = !MASK;
    // Unrelated proxies may also use bits in the reserved byte.
    let owned = MARKS.map(|mark| format!("{mark:#x}")).join(", ");
    body.push_str(&format!("table inet {TABLE} {{\n chain choose {{\n meta nfproto != ipv4 return\n meta mark != 0 return\n ct mark & {keep:#x} != 0 return\n ct mark != {{ 0, {owned} }} return\n fib daddr type != unicast return\n ip daddr {{ 0.0.0.0/8, 127.0.0.0/8, 169.254.0.0/16, 224.0.0.0/3 }} return\n {exclude}"));
    // Keep connections pinned to a healthy uplink. Removed paths can acquire a
    // new route, but existing NAT sessions may still need to reconnect.
    for link in links {
        let index = link.index;
        let mark = MARKS[index];
        body.push_str(&format!(
            " ct mark & {MASK:#x} == {mark:#x} goto path{index}\n"
        ));
    }
    if let [index] = selected {
        body.push_str(&format!(" goto path{index}\n"));
    } else {
        let map = selected
            .iter()
            .enumerate()
            .map(|(slot, index)| format!("{slot} : goto path{index}"))
            .collect::<Vec<_>>()
            .join(", ");
        body.push_str(&format!(
            " numgen random mod {} vmap {{ {map} }}\n",
            selected.len()
        ));
    }
    body.push_str(" }\n");
    for link in links {
        let index = link.index;
        let mark = MARKS[index];
        body.push_str(&format!(" chain path{index} {{\n meta mark set meta mark & {keep:#x} | {mark:#x}\n ct mark set ct mark & {keep:#x} | {mark:#x}\n }}\n"));
    }
    body.push_str(&format!(" chain incoming {{\n type filter hook prerouting priority -149; policy accept;\n iifname \"{lan}\" jump choose comment \"{policy}\"\n"));
    for link in links {
        body.push_str(&format!(" iifname \"{}\" meta nfproto ipv4 ct state new meta mark 0 ct mark 0 ct mark set {:#x}\n", link.device, MARKS[link.index]));
    }
    body.push_str(" }\n chain local_output {\n type route hook output priority -149; policy accept;\n jump choose\n }\n}\n");
    body
}

fn apply_nft(script: &str) -> Result<()> {
    let mut job = Command::new("/usr/sbin/nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|_| unavailable())?;
    job.stdin
        .take()
        .ok_or_else(unavailable)?
        .write_all(script.as_bytes())
        .map_err(|_| unavailable())?;
    if !job.wait().map_err(|_| unavailable())?.success() {
        return Err(unavailable());
    }
    Ok(())
}

#[derive(Default)]
struct Health {
    identity: Option<Link>,
    online: bool,
    streak: u8,
    timeout_since: Option<u64>,
}
impl Health {
    fn observe(&mut self, link: &Link, success: bool) -> bool {
        if self.identity.as_ref() != Some(link) {
            *self = Self {
                identity: Some(link.clone()),
                online: success,
                streak: 0,
                timeout_since: None,
            };
        } else if success == self.online {
            self.streak = 0;
        } else {
            self.streak += 1;
            if self.streak >= if success { 2 } else { 3 } {
                self.online = success;
                self.streak = 0;
            }
        }
        self.online
    }
}

fn choose(signature: &Value, alive: &[Link], ids: &[&str; 4]) -> Result<Vec<usize>> {
    let chosen = signature
        .as_array()
        .ok_or_else(unavailable)?
        .iter()
        .filter_map(|pair| {
            let link = alive.iter().find(|l| pair[0] == ids[l.index])?;
            Some((link.index, pair[1].as_u64()?))
        })
        .collect::<Vec<_>>();
    let selected: Vec<_> = chosen
        .first()
        .map(|(_, metric)| {
            chosen
                .iter()
                .take_while(|(_, m)| m == metric)
                .map(|(i, _)| *i)
                .collect()
        })
        .unwrap_or_default();
    Ok(selected)
}

fn tick(previous: &mut String, health: &mut [Health; 4]) -> Result<()> {
    let s = config::snapshot_for(Scope::Multiwan, None)?;
    let ids = interfaces(&s)?;
    let policy = s["mwan3"]["default_v4"]["use_policy"]
        .as_str()
        .filter(|p| [super::POLICY, super::aggregate::POLICY].contains(p))
        .ok_or_else(unavailable)?;
    let signature = signature(&s, policy)?;

    let lan = dev(&s["network"]["lan"]["device"]).ok_or_else(unavailable)?;
    let links: Vec<_> = ids
        .iter()
        .enumerate()
        .filter_map(|(i, name)| {
            (!name.is_empty() && s["mwan3"][*name]["enabled"] == "1")
                .then(|| link(name, i))
                .flatten()
        })
        .filter(|l| l.device != lan)
        .collect();
    for (i, state) in health.iter_mut().enumerate() {
        if !links.iter().any(|l| l.index == i) {
            *state = Health::default();
        }
    }
    if links
        .iter()
        .enumerate()
        .any(|(i, l)| links[..i].iter().any(|other| other.device == l.device))
    {
        return Err(unavailable());
    }
    let ready: Vec<_> = links.iter().filter(|l| route(l).is_ok()).collect();
    let results = std::thread::scope(|scope| {
        ready
            .iter()
            .map(|l| (l.index, scope.spawn(|| probe(l))))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|(i, worker)| (i, worker.join().unwrap_or(("223.5.5.5", false, false))))
            .collect::<std::collections::BTreeMap<_, _>>()
    });
    let alive: Vec<_> = links
        .iter()
        .filter(|l| {
            results
                .get(&l.index)
                .is_some_and(|(_, up, _)| health[l.index].observe(l, *up))
        })
        .cloned()
        .collect();
    let selected = choose(&signature, &alive, &ids)?;
    let routes: Value =
        serde_json::from_str(&run("ip", &["-j", "-4", "route", "show", "table", "main"])?)
            .map_err(|_| unavailable())?;
    let bypass = links.len() <= 1;
    let next = nft_script(
        lan,
        &alive,
        if bypass { &[] } else { &selected },
        &routes,
        policy,
    );
    if *previous != next
        || !bypass && !selected.is_empty() && run("nft", &["list", "table", "inet", TABLE]).is_err()
    {
        apply_nft(&next)?;
        *previous = next;
    }
    let mut status = json!({"bypass":bypass,"policy":policy,"signature":signature,"interfaces":{},"policies":{"ipv4":{}}});
    for (index, iface) in ids.iter().enumerate() {
        if iface.is_empty() || s["mwan3"][*iface]["enabled"] != "1" {
            continue;
        }
        let online = alive.iter().any(|l| l.index == index);
        let (target, success, timeout) = results.get(&index).copied().unwrap_or(("223.5.5.5", false, false));
        if !timeout {
            health[index].timeout_since = None;
        }
        let reason = if !links.iter().any(|l| l.index == index) { "no_link" }
            else if !results.contains_key(&index) { "no_route" }
            else if !success && online { "debouncing" }
            else if !success { "probe_failed" }
            else if !online { "recovering" }
            else if bypass { "single_link" }
            else if selected.contains(&index) { "selected" } else { "standby" };
        status["interfaces"][*iface] = json!({"reason":reason,"up":links.iter().any(|l| l.index == index),"status":if online {"online"} else {"offline"},"track_ip":[{"address":target,"status":if success {"up"} else {"down"}}]});
        // The dialer only consumes samples from the current cellular path.
        if index == 1 && let Some(link) = ready.iter().find(|l| l.index == index)
            && let Some(stamp) = fs::read_to_string("/proc/uptime").ok()
                .and_then(|s| s.split('.').next()?.parse::<u64>().ok()) {
            if timeout {
                health[index].timeout_since.get_or_insert(stamp);
            }
            status["interfaces"][*iface]["cell_probe"] = json!({
                "device":link.device, "source":link.source, "stamp":stamp,
                "timeout":timeout, "success":success, "since":health[index].timeout_since
            });
        }
    }
    let count = selected.len();
    let allocations: Vec<_> = selected.iter().enumerate().map(|(i, &index)| {
        json!({"interface":ids[index],"percent":100 / count + usize::from(i < 100 % count)})
    }).collect();
    status["policies"]["ipv4"][policy] = json!(allocations);
    let temp = format!("{STATUS}.new");
    // Never follow a pre-existing path in the shared temporary directory.
    use std::os::unix::fs::OpenOptionsExt;
    let _ = fs::remove_file(&temp);
    let mut output = fs::OpenOptions::new().create_new(true).write(true).mode(0o600)
        .open(&temp).map_err(|_| unavailable())?;
    output.write_all(status.to_string().as_bytes())
        .and_then(|()| fs::rename(&temp, STATUS))
        .map_err(|_| unavailable())
}

pub(crate) fn service() -> Result<Value> {
    if !installed() {
        return Err(unavailable());
    }
    let mut previous = String::new();
    let mut health = std::array::from_fn(|_| Health::default());
    let mut failed = false;
    loop {
        if let Err(error) = tick(&mut previous, &mut health) {
            if !failed {
                eprintln!("{}", error.message());
            }
            let _ = fs::remove_file(STATUS);
            if !failed {
                failed = stop().is_ok();
            }
            health = std::array::from_fn(|_| Health::default());
            previous.clear();
        } else {
            failed = false;
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

pub(crate) fn stop() -> Result<Value> {
    if !installed() {
        return Err(unavailable());
    }
    apply_nft(&format!("destroy table inet {TABLE}\n"))?;
    let _ = fs::remove_file(STATUS);
    for i in 0..MARKS.len() {
        let pref = (PREF + i as u32).to_string();
        let table = (ROUTE_TABLE + i as u32).to_string();
        let mark = format!("{:#x}/{MASK:#x}", MARKS[i]);
        if run(
            "ip",
            &[
                "-4", "rule", "del", "pref", &pref, "fwmark", &mark, "lookup", &table,
            ],
        )
        .is_ok()
        {
            let _ = run("ip", &["-4", "route", "flush", "table", &table]);
        }
        let _ = main_guard(i, true);
    }
    Ok(Value::Null)
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    #[test]
    fn cellular_outage_requires_every_probe_to_time_out() {
        assert_eq!(verify_cell(true, |_| Some(false)), ("223.5.5.5", false, true));
        assert!(!verify_cell(false, |_| Some(false)).2);
        assert!(!verify_cell(true, |_| None).2);
        let mut replies = [None, Some(false)].into_iter();
        assert!(!verify_cell(true, |_| replies.next().unwrap()).2);
        assert_eq!(verify_cell(true, |ip| Some(ip.octets()[0] == 1)), ("1.0.0.1", true, false));
    }

    #[test]
    fn weak_signal_and_replacement() {
        let mut link = Link {
            index: 1,
            device: "wwan0".into(),
            source: "10.0.0.1".parse().unwrap(),
            gateway: None,
        };
        let mut h = Health::default();
        for ok in [true, false, false, true, false, false] {
            assert!(h.observe(&link, ok));
        }
        assert!(!h.observe(&link, false));
        assert!(!h.observe(&link, true));
        assert!(h.observe(&link, true));
        link.device = "wwan1".into();
        assert!(!h.observe(&link, false));
    }

    #[test]
    fn failover_and_aggregation_use_live_priority_only() {
        let ids = ["wan", "cell", "sios_sta", ""];
        let links: Vec<_> = (0..3)
            .map(|index| Link {
                index,
                device: format!("net{index}"),
                source: Ipv4Addr::LOCALHOST,
                gateway: None,
            })
            .collect();
        let order = json!([["wan", 1], ["cell", 2], ["sios_sta", 3]]);
        let agg = json!([["wan", 1], ["cell", 1], ["sios_sta", 3]]);
        assert_eq!(choose(&order, &links[1..], &ids).unwrap(), [1]);
        assert_eq!(choose(&order, &links, &ids).unwrap(), [0]);
        assert_eq!(choose(&agg, &links, &ids).unwrap(), [0, 1]);
        assert_eq!(choose(&agg, &links[2..], &ids).unwrap(), [2]);
        assert!(choose(&agg, &[], &ids).unwrap().is_empty());
        assert!(
            !nft_script("lan", &links[1..2], &[], &json!([]), "swrt_failover").contains("hook")
        );
    }

    // Fixture for tests/proxy-policy.sh. Use the release rule generator.
    #[test]
    #[ignore = "emit rules for isolated forwarding tests"]
    fn emit_proxy_policy() {
        let link = Link {
            index: 1,
            device: "wan1".into(),
            source: "10.76.2.1".parse().unwrap(),
            gateway: None,
        };
        let script = nft_script("net1", &[link], &[1], &json!([]), "swrt_failover");
        let second = Link {
            index: 0,
            device: "wan0".into(),
            source: Ipv4Addr::LOCALHOST,
            gateway: None,
        };
        let first = Link {
            index: 1,
            device: "wan1".into(),
            source: Ipv4Addr::LOCALHOST,
            gateway: None,
        };
        let restored = nft_script("net1", std::slice::from_ref(&second), &[0], &json!([]), "swrt_failover");
        println!("START_PRIMARY\n{restored}END_PRIMARY");
        let agg = nft_script(
            "net1",
            &[second, first],
            &[0, 1],
            &json!([]),
            "sios_aggregate",
        );
        println!("START_AGG\n{agg}END_AGG");
        println!("START_NFT\n{script}END_NFT");
    }

    // Export AIR6_PARENT_NETNS=$(readlink /proc/self/ns/net) before unshare.
    // Run only inside a new, empty user/network namespace. The release
    // binary never contains the synthetic interfaces or their addresses.
    #[test]
    #[ignore = "run with unshare -Urn and --ignored --exact"]
    fn live_main_before_marked_default() {
        assert_ne!(
            fs::read_link("/proc/self/ns/net").unwrap(),
            std::path::PathBuf::from(std::env::var("AIR6_PARENT_NETNS").unwrap())
        );
        let ip = |args: &str| run("ip", &args.split_whitespace().collect::<Vec<_>>()).unwrap();
        assert_eq!(ip("-o link show").lines().count(), 1);
        ip("link set lo up");
        let mut test_link = Link {
            index: 1, device: "lo".into(), source: Ipv4Addr::LOCALHOST, gateway: None,
        };
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST,443)).unwrap();
        assert_eq!(tcp_check(&test_link, Ipv4Addr::LOCALHOST), Some(true));
        drop(listener);
        assert_eq!(tcp_check(&test_link, Ipv4Addr::LOCALHOST), None);
        test_link.device = "missing0".into();
        assert_eq!(tcp_check(&test_link, Ipv4Addr::LOCALHOST), None);
        for dev in ["local0", "home0", "wan0", "wan1", "wan2", "wan3"] {
            ip(&format!("link add {dev} type dummy"));
            ip(&format!("link set {dev} up"));
        }
        ip("addr add 192.0.2.2/32 dev local0");
        ip("route add default dev home0");
        let mut links = Vec::new();
        for index in 0..4 {
            let addr = format!("10.{index}.0.1");
            let device = format!("wan{index}");
            ip(&format!("addr add {addr}/24 dev {device}"));
            let link = Link {
                index,
                device,
                source: addr.parse().unwrap(),
                gateway: None,
            };
            route(&link).unwrap();
            route(&link).unwrap();
            links.push(link);
        }
        let script = nft_script("home0", &links, &[0, 1, 2, 3], &json!([]), "swrt_failover");
        apply_nft(&script).unwrap();
        // Model a restored WAN mark at the forwarding lookup, after DNAT.
        // Run only in the empty private network namespace checked above.
        fs::write("/proc/sys/net/ipv4/ip_forward", "1").unwrap();
        ip("addr add 192.168.17.1/24 dev home0");
        ip("link add tailscale0 type dummy");
        ip("link set tailscale0 up");
        ip("route add 100.64.1.2/32 dev tailscale0 table 52");
        ip("rule add pref 5270 lookup 52");
        let reply = |dst: &str, proto: &str| {
            ip(&format!(
                "route get {dst} from 203.0.113.9 iif wan1 mark {} ipproto {proto} sport 443 dport 52000",
                MARKS[1]
            ))
        };
        main_guard(1, true).unwrap();
        for proto in ["tcp", "udp"] {
            assert!(reply("192.168.17.33", proto).contains("dev wan1 table 118"));
        }
        main_guard(1, false).unwrap();
        for proto in ["tcp", "udp"] {
            assert!(reply("192.168.17.33", proto).contains("dev home0"));
            assert!(reply("100.64.1.2", proto).contains("dev tailscale0"));
        }
        ip("addr add 192.168.18.1/24 dev home0");
        ip("addr del 192.168.17.1/24 dev home0");
        assert!(reply("192.168.18.33", "tcp").contains("dev home0"));
        let get =
            |dest: &str, mark: u32| ip(&format!("route get {dest} from 192.0.2.2 mark {mark}"));
        ip("route add 192.0.2.1/32 dev local0");
        main_guard(1, true).unwrap();
        assert!(get("192.0.2.1", MARKS[1]).contains("dev wan1"));
        main_guard(1, false).unwrap();
        for _ in 0..10 {
            ip("route del 192.0.2.1/32 dev local0");
            for i in 0..4 {
                assert!(get("192.0.2.1", MARKS[i]).contains(&format!("dev wan{i}")));
            }
            ip("route add 192.0.2.1/32 dev local0");
            for i in 0..4 {
                let mark = MARKS[i] | 0x01000007;
                assert!(get("192.0.2.1", mark).contains("dev local0"));
                assert!(get("198.51.100.1", mark).contains(&format!("dev wan{i}")));
                assert!(get("10.1.0.9", mark).contains("dev wan1"));
            }
        }
        assert!(get("198.51.100.1", 0).contains("dev home0"));
        assert!(get("198.51.100.1", 0x00a50000).contains("dev home0"));
        for i in 0..4 {
            main_guard(i, true).unwrap();
            main_guard(i, true).unwrap();
            assert!(ip(&format!("rule show pref {}", PREF - 4 + i as u32)).is_empty());
        }
        ip("rule add pref 11698 fwmark 0x34 lookup main");
        assert!(main_guard(1, false).is_err());
        assert!(main_guard(1, true).is_err());
        assert!(ip("rule show pref 11698").contains("fwmark 0x34"));
    }
}
