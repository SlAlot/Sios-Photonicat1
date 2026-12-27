//! OpenWrt miniupnpd-nftables owns dynamic rules. Sios only stages a bounded LAN policy.
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, call, run, valid_section},
    routing::main_lan_cidr,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, io::Read, net::Ipv4Addr, path::Path};

const LEASES: &str = "/var/run/miniupnpd.leases";
const CONF: &str = "/var/etc/miniupnpd.conf";
const CHAINS: [&str; 3] = ["upnp_forward", "upnp_prerouting", "upnp_postrouting"];
type Lines = BTreeMap<String, String>;
fn reject(msg: &str) -> Error {
    Error::new("unsupported", msg)
}
fn unverified() -> Error {
    Error::new(
        "service_failed",
        "尚未核实服务、监听范围或防火墙规则，请刷新后查看实际状态。",
    )
}
pub fn installed() -> bool {
    Path::new("/usr/sbin/miniupnpd").is_file()
        && Path::new("/etc/init.d/miniupnpd").is_file()
        && Path::new("/usr/share/nftables.d/table-post/20-miniupnpd.nft").is_file()
}
fn ready() -> Result<()> {
    if !installed() {
        return Err(reject(
            "未安装兼容的 miniupnpd-nftables。使用设备对应版本的签名软件源安装，或在编译固件时选入。",
        ));
    }
    for asset in [
        "table-post",
        "chain-post/dstnat",
        "chain-post/forward",
        "chain-post/srcnat",
    ] {
        if !Path::new(&format!("/usr/share/nftables.d/{asset}/20-miniupnpd.nft")).is_file() {
            return Err(reject(
                "缺少 firewall4 专用规则；不接管 iptables 或自定义实现。",
            ));
        }
    }
    run("/etc/init.d/miniupnpd", &["enabled"])
        .map_err(|_| reject("系统未启用 miniupnpd 启动服务。"))?;
    Ok(())
}
fn uuid(v: &str) -> bool {
    v.len() == 36
        && v.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}
struct Policy<'a> {
    cfg: &'a Value,
    allow: &'a str,
    managed: bool,
    on: bool,
}
fn policy(s: &Snapshot) -> Result<Policy<'_>> {
    let p = s
        .get("upnpd")
        .and_then(Value::as_object)
        .ok_or_else(|| reject("没有读取到 upnpd 配置。"))?;
    let bad = || reject("已有自定义监听、权限或服务配置，Sios 不接管。");
    let c = p.get("config").ok_or_else(bad)?;
    let managed = c["sios_managed"] == "1";
    if p.len() != 3
        || c[".type"] != "upnpd"
        || c["internal_iface"] != "lan"
        || c["secure_mode"] != "1"
        || c["enable_upnp"] != "1"
        || c["upnp_lease_file"] != LEASES
        || c.get("upnp_lease_file6")
            .is_some_and(|v| v != "/var/run/miniupnpd.leases6")
        || c.get("uuid").is_some_and(|v| !v.as_str().is_some_and(uuid))
        || !matches!(c["enabled"].as_str(), Some("0" | "1"))
        || (!managed
            && (c["enabled"] != "0"
                || c.get("sios_managed").is_some()
                || c.get("external_iface").is_some()))
        || (managed
            && (!c["external_iface"].as_str().is_some_and(valid_section)
                || c["enable_natpmp"] != "0"
                || c["ipv6_disable"] != "1"
                || c["uuid"].as_str().is_none()))
        || c.as_object().is_none_or(|o| {
            o.iter().any(|(k, v)| match k.as_str() {
                ".type" | "enabled" | "enable_upnp" | "internal_iface" | "secure_mode" | "uuid"
                | "external_iface" | "sios_managed" | "upnp_lease_file" | "upnp_lease_file6" => {
                    false
                }
                "port" => v != "5000",
                "use_stun" => v != "0",
                "stun_host" => v != "stun.miwifi.com",
                "stun_port" => v != "3478",
                "force_forwarding" | "ext_allow_private_ipv4" => !matches!(v.as_str(), Some("0" | "1")),
                "enable_natpmp" | "log_output" | "igdv1" | "ipv6_disable" => {
                    !matches!(v.as_str(), Some("0" | "1"))
                }
                "upload" | "download" => !v.as_str().is_some_and(|n| {
                    n.parse::<u32>().is_ok() && n.bytes().all(|b| b.is_ascii_digit())
                }),
                _ => true,
            })
        })
    {
        return Err(bad());
    }
    let mut allow = None;
    let mut deny = false;
    for (id, r) in p.iter().filter(|(id, _)| id.as_str() != "config") {
        if r[".type"] != "perm_rule"
            || !valid_section(id)
            || r.as_object().is_none_or(|o| {
                o.keys().any(|k| {
                    !matches!(
                        k.as_str(),
                        ".type" | "action" | "int_addr" | "int_ports" | "ext_ports" | "comment"
                    )
                })
            })
        {
            return Err(bad());
        }
        if r["action"] == "deny"
            && r["ext_ports"] == "0-65535"
            && r["int_ports"] == "0-65535"
            && r["int_addr"] == "0.0.0.0/0"
            && r["comment"] == "Default deny"
        {
            deny = true;
        } else if r["action"] == "allow"
            && r["ext_ports"] == "1024-65535"
            && r["int_ports"] == "1024-65535"
            && r["comment"] == "Allow high ports"
            && if managed {
                r["int_addr"].as_str().is_some_and(|v| {
                    v.split_once('/').is_some_and(|(a, b)| {
                        a.parse::<Ipv4Addr>().is_ok()
                            && b.parse::<u8>().is_ok_and(|n| (1..=30).contains(&n))
                    })
                })
            } else {
                r["int_addr"] == "0.0.0.0/0"
            }
        {
            allow = Some(id.as_str());
        } else {
            return Err(bad());
        }
    }
    if !deny {
        return Err(bad());
    }
    Ok(Policy {
        cfg: c,
        allow: allow.ok_or_else(bad)?,
        managed,
        on: c["enabled"] == "1",
    })
}
fn members(v: &Value) -> Vec<&str> {
    match v {
        Value::String(s) => s.split_whitespace().collect(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    }
}
fn links(s: &Snapshot, dump: &Value) -> Result<Lines> {
    links_for(s, dump, true)
}
fn links_for(s: &Snapshot, dump: &Value, check_live_lan_address: bool) -> Result<Lines> {
    let zone = s
        .get("firewall")
        .and_then(Value::as_object)
        .ok_or_else(|| reject("无法核对防火墙区域。"))?;
    let zones = zone
        .values()
        .filter(|z| z[".type"] == "zone")
        .collect::<Vec<_>>();
    let fetch = |id| {
        let mut all = zones.iter().copied().filter(|z| z["name"] == id);
        all.next()
            .filter(|_| all.next().is_none())
            .ok_or_else(|| reject("无法确定唯一的主 LAN 或 WAN 区域。"))
    };
    let lan = fetch("lan")?;
    let wan = fetch("wan")?;
    if members(&lan["network"]) != ["lan"]
        || zones.iter().any(|z| {
            z.get("device").is_some()
                || z["name"] != "lan" && members(&z["network"]).contains(&"lan")
        })
    {
        return Err(reject("主网络与其他区域未独立划分。"));
    }
    let network = s
        .get("network")
        .and_then(Value::as_object)
        .ok_or_else(|| reject("无法读取接口配置。"))?;
    let entries = dump["interface"]
        .as_array()
        .ok_or_else(|| Error::unavailable("接口状态"))?;
    let lan = network
        .get("lan")
        .ok_or_else(|| reject("未找到主 LAN 配置。"))?;
    let mut main = entries.iter().filter(|r| r["interface"] == "lan");
    if !main.next().is_some_and(|r| {
        r["up"] == true
            && r["l3_device"] == "br-lan"
            && (!check_live_lan_address
                || r["ipv4-address"]
                    .as_array()
                    .is_some_and(|a| a.len() == 1 && crate::routing::main_lan_matches(s, &a[0])))
    }) || main.next().is_some()
        || lan["device"] != "br-lan"
    {
        return Err(reject("主 LAN 接口或地址未就绪。"));
    }
    let mut lines = Lines::new();
    for r in entries {
        let (Some(id), Some(dev)) = (r["interface"].as_str(), r["l3_device"].as_str()) else {
            continue;
        };
        if !valid_section(id)
            || !members(&wan["network"]).contains(&id)
            || r["up"] != true
            || !matches!(
                network.get(id).and_then(|n| n["proto"].as_str()),
                Some("static" | "dhcp" | "pppoe" | "qmodem_runtime" | "ql_datacall")
            )
            || dev == "lo"
            || dev.starts_with("br-")
            || dev.is_empty()
            || dev.len() > 15
            || !dev
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
            || zones
                .iter()
                .any(|z| z["name"] != "wan" && members(&z["network"]).contains(&id))
            || network
                .values()
                .any(|n| n["type"] == "bridge" && members(&n["ports"]).contains(&dev))
        {
            continue;
        }
        if !r["ipv4-address"].as_array().is_some_and(|a| {
            a.iter().any(|v| {
                v["address"]
                    .as_str()
                    .and_then(|ip| ip.parse::<Ipv4Addr>().ok())
                    .is_some_and(|ip| {
                        !ip.is_unspecified() && !ip.is_loopback() && !ip.is_multicast()
                    })
            })
        }) || entries.iter().any(|other| {
            other["interface"] != id
                && other["l3_device"] == dev
                && other["up"] == true
                && !members(&wan["network"]).contains(&other["interface"].as_str().unwrap_or(""))
                // netifd creates an IPv6-only sibling over the AIR6 modem's
                // same device. It cannot claim the selected IPv4 UPnP scope.
                && !(id == "modem5g"
                    && network[id]["proto"] == "ql_datacall"
                    && other["interface"] == "modem5g_6"
                    && other["proto"] == "dhcpv6"
                    && other["dynamic"] == true
                    && other["ipv4-address"].as_array().is_some_and(Vec::is_empty))
        }) {
            continue;
        }
        lines.insert(id.into(), dev.into());
    }
    Ok(lines)
}
fn live_links(s: &Snapshot) -> Result<Lines> {
    links(s, &call("network.interface", "dump", json!({}))?)
}
fn build(s: &Snapshot, a: &Value, lines: &Lines, id: &str) -> Result<Plan> {
    let p = policy(s)?;
    let on = a["enabled"]
        .as_bool()
        .ok_or_else(|| Error::new("invalid_input", "请选择开启或关闭。"))?;
    let mut plan = Plan::default();
    if !on {
        if !p.managed || !p.on {
            return Err(Error::new("no_changes", "未启用 Sios 自动映射。"));
        }
        plan.set("upnpd", "config", json!({"enabled":"0"}));
        plan.summary
            .push("停止自动映射并撤销动态规则；应用可能需要重新申请。".into());
        return Ok(plan);
    }
    let uplink = a["uplink"]
        .as_str()
        .filter(|u| lines.contains_key(*u))
        .ok_or_else(|| reject("所选上联不在线或不属于 WAN 区域。"))?;
    if p.on && p.cfg["external_iface"] != uplink {
        return Err(reject("请先关闭并确认自动映射，再更换上联。"));
    }
    let cidr = main_lan_cidr(s)?;
    let id = p.cfg["uuid"].as_str().unwrap_or(id);
    if !uuid(id) {
        return Err(Error::unavailable("服务标识"));
    }
    plan.set("upnpd","config",json!({"sios_managed":"1","uuid":id,"enabled":"1","secure_mode":"1","external_iface":uplink,"enable_natpmp":"0","ipv6_disable":"1"}));
    plan.set("upnpd", p.allow, json!({"int_addr":cidr}));
    plan.summary = vec![
        format!("只允许主 LAN {cidr} 的应用通过 {uplink} 为自身申请 IPv4 高位端口。"),
        "不启用访客监听、NAT-PMP 或 IPv6 开孔；公网可达性取决于上游网络。".into(),
    ];
    Ok(plan)
}
fn bounded(path: &str, limit: u64) -> Result<String> {
    let mut out = String::new();
    let f = fs::File::open(path).map_err(|_| Error::unavailable("服务记录"))?;
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return Err(unverified());
    }
    f.take(limit + 1)
        .read_to_string(&mut out)
        .map_err(|_| unverified())?;
    if out.len() as u64 > limit {
        return Err(unverified());
    }
    Ok(out)
}
fn running(data: &Value) -> Result<bool> {
    let obj = data.as_object().ok_or_else(unverified)?;
    let Some(s) = obj.get("miniupnpd") else {
        return Ok(false);
    };
    let instances = match s.get("instances") {
        None if s.is_object() => return Ok(false),
        Some(v) => v.as_object().ok_or_else(unverified)?,
        _ => return Err(unverified()),
    };
    let mut count = 0;
    for r in instances.values() {
        if r["running"].as_bool().ok_or_else(unverified)? {
            if !matches!(r["command"].as_array(),Some(a) if (a.len()==3||a.len()==4&&a[3]=="-d")&&a[0]=="/usr/sbin/miniupnpd"&&a[1]=="-f"&&a[2]==CONF)
            {
                return Err(unverified());
            }
            count += 1;
        }
    }
    if count > 1 {
        Err(unverified())
    } else {
        Ok(count == 1)
    }
}
fn service() -> Result<bool> {
    running(&call(
        "service",
        "list",
        json!({"name":"miniupnpd","verbose":true}),
    )?)
}
fn nft(args: &[&str]) -> Result<Vec<Value>> {
    let data: Value = serde_json::from_str(&run("nft", args)?).map_err(|_| unverified())?;
    match data {
        Value::Object(mut m) => match m.remove("nftables") {
            Some(Value::Array(a)) => Ok(a),
            _ => Err(unverified()),
        },
        _ => Err(unverified()),
    }
}
fn in_fw4(row: &Value) -> bool {
    row["family"] == "inet" && row["table"] == "fw4"
}
fn named(rows: &[Value], name: &str) -> bool {
    rows.iter()
        .any(|r| in_fw4(&r["chain"]) && r["chain"]["name"] == name)
}
fn check_chain(rows: &[Value], name: &str, hook: Option<&str>) -> bool {
    if !named(rows, name) {
        return false;
    }
    let mut rules = rows
        .iter()
        .filter_map(|r| r.get("rule"))
        .filter(|r| in_fw4(r) && r["chain"] == name);
    match hook {
        None => rules.next().is_none(),
        Some(target) => {
            rules
                .filter(|r| {
                    r["expr"]
                        .as_array()
                        .is_some_and(|a| a.len() == 1 && a[0]["jump"]["target"] == target)
                })
                .count()
                == 1
        }
    }
}
fn firewall(on: bool) -> Result<()> {
    let inventory = nft(&["-j", "list", "chains", "inet"])?;
    if !named(&inventory, "forward") {
        return Err(unverified());
    }
    for (child, parent) in CHAINS.iter().zip(["forward", "dstnat", "srcnat"]) {
        if !named(&inventory, child) {
            if on {
                return Err(unverified());
            }
            continue;
        }
        let chain = if on { parent } else { child };
        let rows = nft(&["-j", "list", "chain", "inet", "fw4", chain])?;
        if !check_chain(&rows, chain, on.then_some(*child)) {
            return Err(unverified());
        }
    }
    Ok(())
}
fn generated(conf: &str, dev: &str, lan: &str) -> bool {
    let rows: Vec<_> = conf
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .collect();
    for (key, expected) in [
        ("listening_ip", "br-lan"),
        ("ext_ifname", dev),
        ("secure_mode", "yes"),
        ("enable_upnp", "yes"),
        ("ipv6_disable", "yes"),
        ("upnp_table_name", "fw4"),
        ("upnp_nat_table_name", "fw4"),
        ("upnp_forward_chain", CHAINS[0]),
        ("upnp_nat_chain", CHAINS[1]),
        ("upnp_nat_postrouting_chain", CHAINS[2]),
    ] {
        let mut values = rows
            .iter()
            .filter_map(|r| r.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v));
        if values.next() != Some(expected) || values.next().is_some() {
            return false;
        }
    }
    // OpenWrt packages use the legacy NAT-PMP or the combined PCP/PMP option.
    let pmp: Vec<_> = rows
        .iter()
        .copied()
        .filter(|r| r.starts_with("enable_natpmp=") || r.starts_with("enable_pcp_pmp="))
        .collect();
    if !matches!(pmp.as_slice(), ["enable_natpmp=no" | "enable_pcp_pmp=no"]) {
        return false;
    }
    let lease_files: Vec<_> = rows
        .iter()
        .filter_map(|r| r.strip_prefix("lease_file="))
        .collect();
    if lease_files != [LEASES] {
        return false;
    }
    let acl: Vec<_> = rows.into_iter().filter(|r| !r.contains('=')).collect();
    acl == [
        format!("allow 1024-65535 {lan} 1024-65535"),
        "deny 0-65535 0.0.0.0/0 0-65535".into(),
    ]
}
fn check_runtime(
    s: &Snapshot,
    p: &Policy<'_>,
    state: Option<bool>,
    lines: Option<&Lines>,
) -> Result<()> {
    if state != Some(p.on) {
        return Err(unverified());
    }
    firewall(p.on)?;
    if p.on {
        let dev = lines
            .and_then(|l| l.get(p.cfg["external_iface"].as_str().unwrap_or("")))
            .ok_or_else(unverified)?;
        if !generated(&bounded(CONF, 16384)?, dev, &main_lan_cidr(s)?) {
            return Err(unverified());
        }
    }
    Ok(())
}
pub fn verify(s: &Snapshot) -> Result<()> {
    let p = policy(s)?;
    let lines = if p.on { Some(live_links(s)?) } else { None };
    check_runtime(s, &p, Some(service()?), lines.as_ref())
}
fn lease_rows(text: &str) -> Result<Value> {
    let mut rows = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let mut parts = line.splitn(6, ':');
        let proto = parts
            .next()
            .filter(|p| matches!(*p, "TCP" | "UDP"))
            .ok_or_else(unverified)?;
        let port = |p: Option<&str>| {
            p.and_then(|s| s.parse::<u16>().ok())
                .filter(|v| *v != 0)
                .ok_or_else(unverified)
        };
        let external = port(parts.next())?;
        let ip = parts
            .next()
            .and_then(|s| s.parse::<Ipv4Addr>().ok())
            .ok_or_else(unverified)?;
        let internal = port(parts.next())?;
        let expires = parts
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .ok_or_else(unverified)?;
        parts.next().ok_or_else(unverified)?;
        if rows.len() >= 256 {
            return Err(reject("租约数量超出读取上限。"));
        }
        rows.push(json!({"protocol":proto,"external":external,"address":ip.to_string(),"internal":internal,"expires":expires}));
    }
    Ok(json!(rows))
}
fn lease_text() -> Result<String> {
    match Path::new(LEASES).try_exists() {
        Ok(true) => bounded(LEASES, 65536),
        Ok(false) => Ok(String::new()),
        Err(_) => Err(unverified()),
    }
}
fn replay_allowed(s: &Snapshot, text: &str) -> Result<()> {
    for row in lease_rows(text)?.as_array().ok_or_else(unverified)? {
        let ok = row["external"].as_u64().is_some_and(|p| p >= 1024)
            && row["internal"].as_u64().is_some_and(|p| p >= 1024)
            && row["address"]
                .as_str()
                .and_then(|a| a.parse().ok())
                .is_some_and(|a| crate::routing::main_lan_client(s, a).is_ok());
        if !ok {
            return Err(reject(
                "已有租约超出主 LAN 或高位端口范围，未重新启用或改写这些映射。",
            ));
        }
    }
    Ok(())
}
pub fn before_apply(before: &Snapshot, after: &Snapshot) -> Result<()> {
    ready()?;
    let old = policy(before)?;
    let next = policy(after)?;
    if old.on && !next.on {
        service()?;
    }
    if next.on {
        verify(before)?;
        let leases = lease_text()?;
        if !old.managed && !leases.trim().is_empty() {
            return Err(reject("发现其他服务遗留的租约，未接管。"));
        }
        replay_allowed(after, &leases)?;
        let dump = call("network.interface", "dump", json!({}))?;
        if !transition_links(before, after, &dump)?
            .contains_key(next.cfg["external_iface"].as_str().unwrap_or(""))
        {
            return Err(reject("上联已变化，请重新读取后再应用。"));
        }
    }
    Ok(())
}

pub(crate) fn stop_after_commit(before: &Snapshot, after: &Snapshot) -> Result<()> {
    if policy(before)?.on && !policy(after)?.on {
        service()?;
        run("/etc/init.d/miniupnpd", &["stop"])?;
    }
    Ok(())
}

fn transition_links(before: &Snapshot, after: &Snapshot, dump: &Value) -> Result<Lines> {
    let current = links(before, dump)?;
    main_lan_cidr(after)?;
    let mut planned = links_for(after, dump, false)?;
    planned.retain(|id, dev| current.get(id) == Some(dev));
    Ok(planned)
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Uplink {
    Wired,
    Cellular,
    Repeater,
    UsbTether,
}

impl Uplink {
    fn matches(self, id: &str, row: &Value) -> bool {
        if !valid_section(id) || row[".type"] != "interface" {
            return false;
        }
        match self {
            Self::Wired => id == "wan",
            Self::Cellular => {
                id != "wan"
                    && row["modem_config"].as_str().is_some_and(valid_section)
                    && matches!(
                        row["proto"].as_str(),
                        Some("qmodem_runtime" | "dhcp" | "static")
                    )
            }
            Self::Repeater => id == "sios_sta" && row["sios_managed"] == "1",
            Self::UsbTether => id == "sios_usb" && row["sios_managed"] == "1",
        }
    }

    fn resolve(self, snapshot: &Snapshot) -> Result<&str> {
        let mut options = snapshot["network"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(id, row)| self.matches(id, row))
            .map(|(id, _)| id.as_str());
        options
            .next()
            .filter(|_| options.next().is_none())
            .ok_or_else(|| reject("无法在当前设备上唯一匹配 UPnP 上联角色。"))
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Backup {
    Disabled {},
    Enabled { uplink: Uplink },
}

fn project(snapshot: &Snapshot) -> Result<Backup> {
    let existing = policy(snapshot)?;
    if !existing.on {
        return Ok(Backup::Disabled {});
    }
    if snapshot["upnpd"][existing.allow]["int_addr"] != main_lan_cidr(snapshot)? {
        return Err(reject("UPnP 监听范围不是当前主 LAN，无法备份。"));
    }
    let uplink = [
        Uplink::Wired,
        Uplink::Repeater,
        Uplink::UsbTether,
        Uplink::Cellular,
    ]
    .into_iter()
    .find(|role| {
        role.resolve(snapshot)
            .is_ok_and(|id| existing.cfg["external_iface"] == id)
    })
    .ok_or_else(|| reject("当前 UPnP 上联不能匹配已知线路角色。"))?;
    Ok(Backup::Enabled { uplink })
}

pub(crate) fn backup(snapshot: &Snapshot) -> Option<Backup> {
    ready().and_then(|_| project(snapshot)).ok()
}

fn restore_policy(
    snapshot: &Snapshot,
    archived: Backup,
    lines: &Lines,
    uuid: &str,
) -> Result<Plan> {
    let existing = policy(snapshot)?;
    match archived {
        Backup::Disabled {} if !existing.on => Ok(Plan {
            summary: vec!["UPnP 自动端口映射保持关闭。".into()],
            ..Plan::default()
        }),
        Backup::Disabled {} => build(snapshot, &json!({"enabled":false}), lines, uuid),
        Backup::Enabled { uplink } => {
            let id = uplink.resolve(snapshot)?;
            build(snapshot, &json!({"enabled":true,"uplink":id}), lines, uuid)
        }
    }
}

pub(crate) fn restore(before: &Snapshot, after: &Snapshot, archived: Backup) -> Result<Plan> {
    ready()?;
    if matches!(archived, Backup::Disabled {}) {
        return restore_policy(after, archived, &Lines::new(), "");
    }
    crate::service_power::allow_firewall_edit()?;
    let dump = call("network.interface", "dump", json!({}))?;
    let lines = transition_links(before, after, &dump)?;
    let uuid = fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(|_| unverified())?;
    restore_policy(after, archived, &lines, uuid.trim())
}

pub fn plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    ready()?;
    let enabling = a["enabled"] == true;
    let links = if enabling {
        live_links(s)?
    } else {
        Lines::new()
    };
    let id = if enabling {
        fs::read_to_string("/proc/sys/kernel/random/uuid").map_err(|_| unverified())?
    } else {
        String::new()
    };
    let plan = build(s, a, &links, id.trim())?;
    before_apply(s, &plan.expected(s)?)?;
    Ok(plan)
}
pub fn read(s: &Snapshot) -> Value {
    let result = (|| -> Result<Value> {
        ready()?;
        let p = policy(s)?;
        let lines = live_links(s);
        let state = service().ok();
        let verified = check_runtime(s, &p, state, lines.as_ref().ok()).is_ok();
        let leases = if verified && p.on {
            lease_text().and_then(|v| lease_rows(&v)).ok()
        } else {
            None
        };
        Ok(
            json!({"supported":true,"enabled":p.on,"uplink":p.cfg["external_iface"],"cidr":main_lan_cidr(s).ok(),"lines":lines.as_ref().ok(),"line_reason":lines.err().map(|e|e.message().to_string()),"running":state,"verified":verified,"leases":leases}),
        )
    })();
    result.unwrap_or_else(|e| json!({"supported":false,"reason":e.message()}))
}

#[cfg(test)]
mod tests {
    use super::*;
    const UUID: &str = "aabbccdd-1234-4567-8123-111111111111";
    fn stock() -> Snapshot {
        serde_json::from_value(json!({"upnpd":{"config":{".type":"upnpd","enabled":"0","enable_natpmp":"1","enable_upnp":"1","secure_mode":"1","internal_iface":"lan","port":"5000","upnp_lease_file":LEASES,"upnp_lease_file6":"/var/run/miniupnpd.leases6","igdv1":"1","log_output":"0","download":"20480","upload":"2048","ipv6_disable":"1","use_stun":"0","stun_host":"stun.miwifi.com","stun_port":"3478","ext_allow_private_ipv4":"1"},"cfgz":{".type":"perm_rule","action":"allow","int_addr":"0.0.0.0/0","ext_ports":"1024-65535","int_ports":"1024-65535","comment":"Allow high ports"},"cfga":{".type":"perm_rule","action":"deny","int_addr":"0.0.0.0/0","ext_ports":"0-65535","int_ports":"0-65535","comment":"Default deny"}},"network":{"lan":{".type":"interface","device":"br-lan","proto":"static","ipaddr":"192.168.17.1/24"},"wan":{".type":"interface","proto":"dhcp"},"guest":{".type":"interface","proto":"static"}},"firewall":{"l":{".type":"zone","name":"lan","network":["lan"]},"w":{".type":"zone","name":"wan","network":["wan"]},"g":{".type":"zone","name":"guest","network":["guest"]}}})).unwrap()
    }
    fn dump() -> Value {
        json!({"interface":[{"interface":"lan","l3_device":"br-lan","up":true,"ipv4-address":[{"address":"192.168.17.1","mask":24}]},{"interface":"wan","up":true,"l3_device":"eth1","ipv4-address":[{"address":"198.51.100.5","mask":24}]},{"interface":"guest","up":true,"l3_device":"br-guest"}]})
    }
    fn enabled(s: &Snapshot, id: &str) -> Result<Snapshot> {
        build(
            s,
            &json!({"enabled":true,"uplink":"wan"}),
            &links(s, &dump())?,
            id,
        )?
        .expected(s)
    }
    #[test]
    fn stock_to_managed_and_off_preserves_other_packages() {
        let s = stock();
        let on = enabled(&s, UUID).unwrap();
        assert!(policy(&on).unwrap().on);
        assert_eq!(on["upnpd"]["config"]["uuid"], UUID);
        assert_eq!(on["upnpd"]["cfgz"]["int_addr"], "192.168.17.0/24");
        assert_eq!(on["network"], s["network"]);
        assert_eq!(on["firewall"], s["firewall"]);
        assert!(enabled(&s, "garbage").is_err());
        let mut changed = on.clone();
        changed.remove("network");
        let off = build(&changed, &json!({"enabled":false}), &Lines::new(), "")
            .unwrap()
            .expected(&changed)
            .unwrap();
        assert!(!policy(&off).unwrap().on);
        assert_eq!(off["upnpd"]["config"]["uuid"], UUID);
        assert_eq!(enabled(&on, "").unwrap()["upnpd"], on["upnpd"]);
    }

    #[test]
    fn backup_remaps_renamed_cellular_and_uses_target_lan_without_importing_leases() {
        fn with_cellular(mut snapshot: Snapshot, interface: &str) -> Snapshot {
            snapshot.get_mut("network").unwrap()[interface] =
                json!({".type":"interface","proto":"qmodem_runtime","modem_config":"modem0"});
            snapshot.get_mut("firewall").unwrap()["w"]["network"] = json!(["wan", interface]);
            snapshot
        }
        let source = with_cellular(stock(), "old_cellular");
        let source = build(
            &source,
            &json!({"enabled":true,"uplink":"old_cellular"}),
            &Lines::from([("old_cellular".into(), "wwan0".into())]),
            UUID,
        )
        .unwrap()
        .expected(&source)
        .unwrap();
        let archived = serde_json::to_string(&project(&source).unwrap()).unwrap();
        assert_eq!(archived, r#"{"mode":"enabled","uplink":"cellular"}"#);
        let target = with_cellular(stock(), "new_cellular");
        let mut planned = target.clone();
        planned.get_mut("network").unwrap()["lan"]["ipaddr"] = json!("192.168.42.1/24");
        let mut live = dump();
        live["interface"].as_array_mut().unwrap().push(json!({"interface":"new_cellular","up":true,"l3_device":"wwan0","ipv4-address":[{"address":"198.51.100.6","mask":24}]}));
        assert!(links(&planned, &live).is_err());
        let ready = transition_links(&target, &planned, &live).unwrap();
        let backup = serde_json::from_str(&archived).unwrap();
        let plan = restore_policy(
            &planned,
            backup,
            &ready,
            "aabbccdd-1234-4567-8123-222222222222",
        )
        .unwrap();
        let restored = plan.expected(&planned).unwrap();
        assert_eq!(
            restored["upnpd"]["config"]["external_iface"],
            "new_cellular"
        );
        assert_ne!(
            restored["upnpd"]["config"]["uuid"],
            source["upnpd"]["config"]["uuid"]
        );
        assert_eq!(restored["upnpd"]["cfgz"]["int_addr"], "192.168.42.0/24");
        assert_eq!(restored["network"], planned["network"]);
        let blocked = restore_policy(
            &target,
            serde_json::from_str(&archived).unwrap(),
            &Lines::new(),
            UUID,
        );
        assert!(blocked.is_err());
        assert!(serde_json::from_str::<Backup>(r#"{"mode":"disabled","leases":[]}"#).is_err());
    }

    #[test]
    fn backup_cannot_claim_foreign_policy_or_move_an_active_service_to_another_uplink() {
        let mut snapshot = stock();
        assert!(
            restore_policy(&snapshot, Backup::Disabled {}, &Lines::new(), "")
                .unwrap()
                .changes
                .is_empty()
        );
        snapshot = enabled(&snapshot, UUID).unwrap();
        snapshot.get_mut("network").unwrap()["cell"] =
            json!({".type":"interface","proto":"qmodem_runtime","modem_config":"modem0"});
        let online = Lines::from([("cell".into(), "wwan0".into())]);
        assert!(
            restore_policy(
                &snapshot,
                Backup::Enabled {
                    uplink: Uplink::Cellular
                },
                &online,
                UUID
            )
            .is_err()
        );
        snapshot.get_mut("upnpd").unwrap()["config"]["internal_iface"] = json!("guest");
        assert!(project(&snapshot).is_err());
        assert!(restore_policy(&snapshot, Backup::Disabled {}, &online, UUID).is_err());
    }
    #[test]
    fn foreign_policies_are_never_adopted() {
        for (section, key, v) in [
            ("config", "enabled", "1"),
            ("config", "config_file", "custom"),
            ("config", "internal_iface", "guest"),
            ("config", "secure_mode", "0"),
            ("cfgz", "int_ports", "0-65535"),
            ("cfga", "action", "allow"),
        ] {
            let mut s = stock();
            s.get_mut("upnpd").unwrap()[section][key] = json!(v);
            assert!(policy(&s).is_err());
        }
    }
    #[test]
    fn only_online_unique_ipv4_wan_with_verified_lan_is_selectable() {
        let s = stock();
        let mut d = dump();
        assert_eq!(
            links(&s, &d).unwrap(),
            Lines::from([("wan".into(), "eth1".into())])
        );
        d["interface"][1]["ipv4-address"] = json!([]);
        assert!(links(&s, &d).unwrap().is_empty());
        d["interface"][0]["ipv4-address"][0]["mask"] = json!(16);
        assert!(links(&s, &d).is_err());
        let mut d = dump();
        d["interface"][2]["l3_device"] = json!("eth1");
        assert!(links(&s, &d).unwrap().is_empty());
    }
    #[test]
    fn bounded_lease_replay_checks_destination_and_both_ports() {
        let s = stock();
        let valid = "TCP:5000:192.168.17.40:6000:0:desc:with:colons\n";
        assert!(replay_allowed(&s, valid).is_ok());
        for record in [
            valid.replace("5000", "80"),
            valid.replace("6000", "22"),
            valid.replace(".40:", ".1:"),
            valid.replace(".40:", ".255:"),
            valid.replace("17.40", "20.40"),
            valid.replace("TCP", "OTHER"),
            valid.repeat(257),
        ] {
            assert!(replay_allowed(&s, &record).is_err());
        }
        assert_eq!(lease_rows("").unwrap(), json!([]));
    }
    #[test]
    fn generated_file_requires_acl_order_and_single_listener() {
        let base = "listening_ip=br-lan\next_ifname=eth1\nsecure_mode=yes\nenable_upnp=yes\nenable_natpmp=no\nipv6_disable=yes\nupnp_table_name=fw4\nupnp_nat_table_name=fw4\nupnp_forward_chain=upnp_forward\nupnp_nat_chain=upnp_prerouting\nupnp_nat_postrouting_chain=upnp_postrouting\nlease_file=/var/run/miniupnpd.leases\n";
        let allow = "allow 1024-65535 192.168.17.0/24 1024-65535 #Allow high ports\n";
        let deny = "deny 0-65535 0.0.0.0/0 0-65535 #Default deny\n";
        let ok = |c: String| generated(&c, "eth1", "192.168.17.0/24");
        assert!(ok(format!("{base}{allow}{deny}")));
        assert!(!ok(format!("{base}{deny}{allow}")));
        assert!(!ok(format!("{base}{allow}{deny}listening_ip=br-guest")));
    }
    #[test]
    fn runtime_needs_known_process_and_unconditional_hook() {
        assert!(!running(&json!({})).unwrap());
        assert!(running(&json!({"miniupnpd":{"instances":{"i":{"running":true}}}})).is_err());
        assert!(running(&json!({"miniupnpd":{"instances":{"i":{"running":true,"command":["/usr/sbin/miniupnpd","-f",CONF]}}}})).unwrap());
        let base = json!({"chain":{"name":"forward","table":"fw4","family":"inet"}});
        let jump = json!({"rule":{"chain":"forward","table":"fw4","family":"inet","expr":[{"jump":{"target":"upnp_forward"}}]}});
        assert!(check_chain(
            &[base.clone(), jump.clone()],
            "forward",
            Some("upnp_forward")
        ));
        assert!(!check_chain(
            &[base.clone(), jump.clone(), jump],
            "forward",
            Some("upnp_forward")
        ));
        assert!(!check_chain(&[base], "forward", Some("upnp_forward")));
        let s = enabled(&stock(), UUID).unwrap();
        assert!(check_runtime(&s, &policy(&s).unwrap(), Some(false), None).is_err());
    }
}
