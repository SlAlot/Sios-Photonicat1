//! Native netifd interface with legacy split-tunnel compatibility.
mod standard;
use standard::inspect;
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, call, run},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::Write,
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
    path::Path,
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const IFACE: &str = "sioswg0";
const PEER: &str = "sios_wg_peer";
const PEER_TYPE: &str = "wireguard_sioswg0";
const ZONE: &str = "sios_wg_zone";
const WG: &str = "/usr/bin/wg";
const HELPERS: [&str; 2] = [
    "/lib/netifd/proto/wireguard.sh",
    "/lib/netifd/proto/wireguard.uc",
];
const PROFILE_LIMIT: usize = 8192;
fn invalid(msg: &str) -> Error {
    Error::new("invalid_input", msg)
}
fn unsupported(msg: &str) -> Error {
    Error::new("unsupported", msg)
}
fn collision() -> Error {
    unsupported("已有接口、对端或防火墙配置占用此隧道。请在原管理工具中维护。")
}
fn ready() -> Result<()> {
    let missing: Vec<_> = [
        (Path::new(WG).is_file(), "wireguard-tools（wg）"),
        (
            HELPERS.iter().any(|p| Path::new(p).is_file()),
            "netifd WireGuard 协议处理器",
        ),
        (Path::new("/sbin/fw4").is_file(), "firewall4"),
    ]
    .into_iter()
    .filter_map(|(available, name)| (!available).then_some(name))
    .collect();
    if !missing.is_empty() {
        return Err(unsupported(&format!("缺少{}。", missing.join("、"))));
    }
    if !Path::new("/sys/module/wireguard").is_dir() {
        return Err(unsupported(
            "尚未检测到已加载的 WireGuard 内核支持。请核对当前固件的内核组件。",
        ));
    }
    Ok(())
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Net {
    ip: u32,
    mask: u32,
}
impl Net {
    fn parse(text: &str) -> Option<Self> {
        let (ip, bits) = text.split_once('/').unwrap_or((text, "32"));
        let bits = bits.parse::<u32>().ok().filter(|v| *v <= 32)?;
        Some(Self {
            ip: u32::from(ip.parse::<Ipv4Addr>().ok()?),
            mask: u32::MAX.checked_shl(32 - bits).unwrap_or(0),
        })
    }
    fn overlaps(self, other: Self) -> bool {
        (self.ip ^ other.ip) & self.mask & other.mask == 0
    }
    fn private(self) -> bool {
        Ipv4Addr::from(self.ip & self.mask).is_private()
            && Ipv4Addr::from(self.ip | !self.mask).is_private()
    }
}
fn entries(v: &Value) -> Vec<&str> {
    match v {
        Value::String(v) => v.split_whitespace().collect(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    }
}
fn valid_key(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 44
        && b[43] == b'='
        && b[..43]
            .iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/'))
        && b"AEIMQUYcgkosw048".contains(&b[42])
        && b[..43].iter().any(|c| *c != b'A')
}
fn zone() -> Value {
    json!({".type":"zone","name":IFACE,"network":[IFACE],"input":"REJECT","forward":"REJECT","output":"ACCEPT","sios_managed":"1"})
}

// Read wg-quick profiles as data, within the managed tunnel's routing scope.
fn import_profile(profile: &str, automatic: bool) -> Result<Value> {
    let malformed = || invalid("配置文件需要一个 [Interface] 和一个 [Peer]，且每项只能填写一次。");
    if profile.len() > PROFILE_LIMIT || profile.contains('\0') || profile.contains('\u{fffd}') {
        return Err(invalid("请选择不超过 8 KB 的 UTF-8 WireGuard 配置文件。"));
    }
    let mut entries = BTreeMap::new();
    let (mut section, mut interface, mut peer) = (0, false, false);
    for raw in profile.trim_start_matches('\u{feff}').lines() {
        let line = raw.split('#').next().unwrap_or_default().trim();
        match line.to_ascii_lowercase().as_str() {
            "" => continue,
            "[interface]" if !interface && !peer => {
                interface = true;
                section = 1;
                continue;
            }
            "[peer]" if interface && !peer => {
                peer = true;
                section = 2;
                continue;
            }
            _ => {}
        }
        let (key, value) = line.split_once('=').ok_or_else(malformed)?;
        let key = key.trim().to_ascii_lowercase();
        match (section, key.as_str()) {
            (1, "privatekey" | "address")
            | (
                2,
                "publickey" | "presharedkey" | "allowedips" | "endpoint" | "persistentkeepalive",
            ) => {}
            _ => {
                return Err(invalid(
                    "配置项超出当前隧道支持范围。请使用单对端 IPv4 私网配置，仅填写地址、密钥、端点、允许网段与保活间隔。",
                ));
            }
        }
        if value.trim().is_empty() || entries.insert(key, value.trim()).is_some() {
            return Err(malformed());
        }
    }
    if !interface || !peer {
        return Err(malformed());
    }
    let required = |key: &str| entries.get(key).copied().ok_or_else(malformed);
    let private = required("privatekey")?;
    let psk = entries.get("presharedkey").copied().unwrap_or_default();
    if !valid_key(private) || (!psk.is_empty() && !valid_key(psk)) {
        return Err(invalid("配置中的本机私钥或预共享密钥格式无效。"));
    }
    let (host, port) = required("endpoint")?
        .rsplit_once(':')
        .ok_or_else(|| invalid("端点应包含域名或 IPv4 地址及 UDP 端口，例如 vpn.example.com:51820。"))?;
    let keepalive = match entries.get("persistentkeepalive").copied() {
        None => 0,
        Some(value) if value.eq_ignore_ascii_case("off") => 0,
        Some(value) => value
            .parse::<u16>()
            .map_err(|_| invalid("保活间隔须为 0–65535 秒。"))?,
    };
    let profile = json!({
        "address":required("address")?, "remote":required("allowedips")?,
        "host":host, "port":port, "peer_key":required("publickey")?, "automatic":automatic,
        "private_key":private, "psk":psk, "keepalive":keepalive.to_string()
    });
    fields(&profile)?;
    Ok(profile)
}
fn same_shape(row: &Value, kind: &str, allowed: &[&str]) -> bool {
    row[".type"] == kind
        && row["sios_managed"] == "1"
        && row.as_object().is_some_and(|m| {
            m.keys().all(|k| {
                matches!(k.as_str(), ".type" | "sios_managed") || allowed.contains(&k.as_str())
            })
        })
}
fn legacy_inspect(s: &Snapshot) -> Result<Value> {
    let net = s
        .get("network")
        .and_then(Value::as_object)
        .ok_or_else(|| unsupported("无法读取网络配置。"))?;
    let fw = s
        .get("firewall")
        .and_then(Value::as_object)
        .ok_or_else(|| unsupported("无法读取防火墙配置。"))?;
    for (id, row) in net {
        if id != PEER && row[".type"] == PEER_TYPE
            || id != IFACE
                && ["device", "ifname", "name", "ports"]
                    .iter()
                    .flat_map(|k| entries(&row[k]))
                    .any(|v| v.trim_start_matches('@') == IFACE)
        {
            return Err(collision());
        }
    }
    for (id, row) in fw {
        if id != ZONE
            && (row["name"] == IFACE
                || ["network", "device", "src", "dest"]
                    .iter()
                    .flat_map(|k| entries(&row[k]))
                    .any(|v| {
                        v == IFACE
                            || v.strip_suffix('+')
                                .is_some_and(|prefix| IFACE.starts_with(prefix))
                    }))
        {
            return Err(collision());
        }
    }
    let (Some(i), Some(p), Some(z)) = (net.get(IFACE), net.get(PEER), fw.get(ZONE)) else {
        if [net.get(IFACE), net.get(PEER), fw.get(ZONE)]
            .iter()
            .all(|v| v.is_none())
        {
            return Ok(json!({"configured":false}));
        }
        return Err(collision());
    };
    if !same_shape(
        i,
        "interface",
        &["proto", "private_key", "addresses", "auto"],
    ) || !same_shape(
        p,
        PEER_TYPE,
        &[
            "public_key",
            "endpoint_host",
            "endpoint_port",
            "allowed_ips",
            "route_allowed_ips",
            "persistent_keepalive",
            "preshared_key",
        ],
    ) || *z != zone()
        || i["proto"] != "wireguard"
        || !matches!(i["auto"].as_str(), Some("0" | "1"))
        || !valid_key(i["private_key"].as_str().unwrap_or(""))
        || p.get("preshared_key")
            .is_some_and(|v| !valid_key(v.as_str().unwrap_or("")))
        || p["route_allowed_ips"] != "1"
        || p["persistent_keepalive"]
            .as_str()
            .and_then(|value| value.parse::<u16>().ok())
            .is_none()
        || !i["addresses"].as_array().is_some_and(|v| v.len() == 1)
        || !p["allowed_ips"].as_array().is_some_and(|v| v.len() == 1)
    {
        return Err(collision());
    }
    let public = json!({"configured":true,"address":i["addresses"][0],"remote":p["allowed_ips"][0],"peer_key":p["public_key"],"host":p["endpoint_host"],"port":p["endpoint_port"],"automatic":i["auto"]=="1","has_psk":p.get("preshared_key").is_some(),"keepalive":p["persistent_keepalive"]});
    fields(&public).map_err(|_| collision())?;
    Ok(public)
}

fn valid_endpoint_name(host: &str) -> bool {
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253 && name.contains('.')
        && name.rsplit('.').next().is_some_and(|label| label.bytes().any(|b| b.is_ascii_alphabetic()))
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len()) && !label.starts_with('-') && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn usable_endpoint(ip: IpAddr, ranges: [Net; 2]) -> bool {
    match ip {
        IpAddr::V4(host) => !matches!(host.octets()[0], 0 | 127 | 224..=255)
            && !host.is_link_local()
            && !ranges.iter().any(|n| n.overlaps(Net { ip: host.into(), mask: u32::MAX })),
        IpAddr::V6(host) => match host.to_ipv4_mapped() {
            Some(v4) => usable_endpoint(v4.into(), ranges),
            None => !host.is_loopback() && !host.is_unspecified() && !host.is_multicast()
                && !host.is_unicast_link_local(),
        },
    }
}

fn resolved_endpoints(desired: &Value, ranges: [Net; 2]) -> Result<Vec<SocketAddr>> {
    let host = crate::string(desired, "host")?;
    let port = crate::string(desired, "port")?.parse::<u16>()
        .map_err(|_| invalid("端点端口无效。"))?;
    let answers: Vec<_> = (host, port).to_socket_addrs()
        .map_err(|_| pending("无法解析 WireGuard 端点，请检查域名和 DNS 设置。"))?
        .collect();
    if answers.is_empty() {
        return Err(pending("WireGuard 端点没有可用的地址记录。"));
    }
    if answers.iter().any(|a| !usable_endpoint(a.ip(), ranges)) {
        return Err(invalid("端点解析到了无效地址或隧道内的地址。"));
    }
    Ok(answers)
}

fn fields(a: &Value) -> Result<[Net; 2]> {
    let local = crate::string(a, "address")?;
    let addr = Net::parse(local)
        .filter(|n| n.private() && n.mask == u32::MAX && local.ends_with("/32"))
        .ok_or_else(|| invalid("本机隧道地址须为私网 IPv4 /32。"))?;
    let prefix = crate::string(a, "remote")?;
    let remote = Net::parse(prefix)
        .filter(|n| n.private() && prefix.contains('/') && n.ip & !n.mask == 0)
        .ok_or_else(|| invalid("请输入远端私网网段，例如 10.40.0.0/24。"))?;
    let host = crate::string(a, "host")?;
    let valid = match host.parse::<Ipv4Addr>() {
        Ok(ip) => usable_endpoint(ip.into(), [addr, remote]),
        Err(_) => valid_endpoint_name(host),
    };
    if !valid || addr.overlaps(remote) {
        return Err(invalid("请输入有效域名或 IPv4 地址，并确保端点、本机地址和远端网段互不冲突。"));
    }
    if crate::string(a, "port")?
        .parse::<u16>()
        .ok()
        .is_none_or(|n| n == 0)
        || !valid_key(crate::string(a, "peer_key")?)
        || !a["automatic"].is_boolean()
    {
        return Err(invalid("请检查端口、对端公钥和启动方式。"));
    }
    Ok([addr, remote])
}
pub fn protect_local_subnet(s: &Snapshot, address: u32, mask: u32) -> Result<()> {
    let local = Net { ip: address, mask };
    let Some(rows) = s.get("network").and_then(Value::as_object) else {
        return Ok(());
    };
    for row in rows.values() {
        let values = if row[".type"] == "interface" && row["proto"] == "wireguard" {
            &row["addresses"]
        } else if row[".type"]
            .as_str()
            .is_some_and(|t| t.starts_with("wireguard_"))
            && row["route_allowed_ips"] == "1"
        {
            &row["allowed_ips"]
        } else {
            continue;
        };
        for addr in entries(values).into_iter().filter(|v| !v.contains(':')) {
            let net =
                Net::parse(addr).ok_or_else(|| unsupported("无法核对现有 WireGuard 网段。"))?;
            if net.mask != 0 && local.overlaps(net) {
                return Err(invalid("网段与现有 WireGuard 地址或路由重叠。"));
            }
        }
    }
    Ok(())
}
fn check_ranges(s: &Snapshot, targets: [Net; 2], routes: &str) -> Result<()> {
    let check = |text: &str| -> Result<()> {
        let n =
            Net::parse(text).ok_or_else(|| unsupported("现有 IPv4 地址或路由格式无法核对。"))?;
        if n.mask != 0 && targets.iter().any(|t| t.overlaps(n)) {
            return Err(invalid("隧道与现有接口、对端或路由网段重叠。"));
        }
        Ok(())
    };
    for (id, row) in s["network"].as_object().ok_or_else(collision)? {
        if id == IFACE || id == PEER {
            continue;
        }
        let kind = row[".type"].as_str().unwrap_or("");
        let keys: &[&str] = match kind {
            "interface" => &["ipaddr", "addresses"],
            "route" => &["target"],
            t if t.starts_with("wireguard_") => &["allowed_ips"],
            _ => &[],
        };
        for k in keys {
            for value in entries(&row[k]) {
                if value.contains(':') || value == "default" {
                    continue;
                }
                if value.contains('/') || !matches!(*k, "ipaddr" | "target") {
                    check(value)?;
                    continue;
                }
                let default = if *k == "ipaddr" {
                    "255.255.255.0"
                } else {
                    "255.255.255.255"
                };
                let mask = u32::from(
                    row["netmask"]
                        .as_str()
                        .unwrap_or(default)
                        .parse::<Ipv4Addr>()
                        .map_err(|_| unsupported("现有 IPv4 掩码无法核对。"))?,
                );
                if mask.leading_ones() != mask.count_ones() {
                    return Err(unsupported("现有 IPv4 掩码不连续。"));
                }
                check(&format!("{value}/{}", mask.leading_ones()))?;
            }
        }
    }
    for line in routes.lines().filter(|l| !l.trim().is_empty()) {
        let words: Vec<_> = line.split_whitespace().collect();
        if words.windows(2).any(|w| w == ["dev", IFACE]) {
            continue;
        }
        let dest = match words[0] {
            "broadcast" | "local" | "unicast" | "throw" | "unreachable" | "blackhole"
            | "prohibit" | "multicast" | "anycast" | "nat" => *words
                .get(1)
                .ok_or_else(|| unsupported("无法核对系统路由。"))?,
            _ => words[0],
        };
        if dest != "default" {
            check(dest)?;
        }
    }
    Ok(())
}
fn put(plan: &mut Plan, s: &Snapshot, package: &str, id: &str, mut wanted: Value) {
    let obj = wanted.as_object_mut().unwrap();
    let kind = obj.remove(".type").unwrap();
    if let Some(old) = s[package].get(id) {
        obj.retain(|k, v| old.get(k) != Some(v));
        if !obj.is_empty() {
            plan.set(package, id, wanted);
        }
    } else {
        plan.add(package, id, kind.as_str().unwrap(), wanted);
    }
}
fn make_plan(
    s: &Snapshot,
    a: &Value,
    routes: &str,
    keygen: impl FnOnce() -> Result<String>,
) -> Result<Plan> {
    let state = inspect(s)?;
    if a.get("peers").is_some() || state.get("peers").is_some() && a==&json!({"remove":true}) {
        return standard::plan(s,a,routes,keygen);
    }
    if state.get("peers").is_some(){return Err(invalid("请在标准隧道配置中编辑对端。"));}
    if a == &json!({"remove":true}) {
        if state["configured"] != true {
            return Err(invalid("没有可移除的 Sios 隧道。"));
        }
        let mut plan = Plan::default();
        plan.delete("network", PEER, None);
        plan.delete("network", IFACE, None);
        plan.delete("firewall", ZONE, None);
        plan.summary.push("移除此隧道、专属防火墙区域及本机密钥。对端已有配置不会删除；应用后重新设置将生成新密钥。".into());
        return Ok(plan);
    }
    let imported = if let Some(profile) = a.get("profile") {
        let automatic = a["automatic"]
            .as_bool()
            .filter(|_| a.as_object().is_some_and(|m| m.len() == 2))
            .ok_or_else(|| invalid("请选择导入后的启动方式。"))?;
        let profile = profile
            .as_str()
            .ok_or_else(|| invalid("请提供配置文件内容。"))?;
        Some(import_profile(profile, automatic)?)
    } else {
        None
    };
    if imported.is_none()
        && a.as_object().is_none_or(|m| {
            m.keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "address" | "remote" | "peer_key" | "host" | "port" | "psk" | "automatic"
                )
            })
        })
    {
        return Err(invalid("未知的隧道参数。"));
    }
    let a = imported.as_ref().unwrap_or(a);
    check_ranges(s, fields(a)?, routes)?;
    let old = &s["network"][PEER];
    let psk = crate::string(a, "psk")?;
    let psk = if psk.is_empty() && imported.is_none() {
        old["preshared_key"].as_str()
    } else if psk.is_empty() {
        None
    } else {
        Some(psk)
    };
    if psk.is_some_and(|v| !valid_key(v)) {
        return Err(invalid("预共享密钥格式无效。"));
    }
    let private = if let Some(profile) = &imported {
        crate::string(profile, "private_key")?.to_owned()
    } else if state["configured"] == true {
        s["network"][IFACE]["private_key"]
            .as_str()
            .unwrap()
            .to_owned()
    } else {
        keygen()?
    };
    if !valid_key(&private) {
        return Err(Error::unavailable("设备密钥生成"));
    }
    let mut plan = Plan::default();
    put(
        &mut plan,
        s,
        "network",
        IFACE,
        json!({".type":"interface","proto":"wireguard","sios_managed":"1","addresses":[a["address"]],"private_key":private,"auto":if a["automatic"]==true{"1"}else{"0"}}),
    );
    let keepalive = a["keepalive"]
        .as_str()
        .or_else(|| old["persistent_keepalive"].as_str())
        .unwrap_or("25");
    let mut peer = json!({".type":PEER_TYPE,"sios_managed":"1","public_key":a["peer_key"],"endpoint_host":a["host"],"endpoint_port":a["port"],"allowed_ips":[a["remote"]],"route_allowed_ips":"1","persistent_keepalive":keepalive});
    if let Some(key) = psk {
        peer["preshared_key"] = json!(key);
    } else if old.get("preshared_key").is_some() {
        plan.delete("network", PEER, Some("preshared_key"));
    }
    put(&mut plan, s, "network", PEER, peer);
    put(&mut plan, s, "firewall", ZONE, zone());
    plan.summary.push(format!(
        "本机经 WireGuard 访问 {}，端点 {}:{}。启动方式为{}。",
        crate::string(a, "remote")?,
        crate::string(a, "host")?,
        crate::string(a, "port")?,
        if a["automatic"] == true {
            "自动"
        } else {
            "手动"
        }
    ));
    if imported.is_some() {
        let action = if state["configured"] == true {
            "替换当前隧道的地址、对端和密钥。"
        } else {
            "建立隧道并使用文件中的本机密钥。"
        };
        let interval = if keepalive == "0" {
            "关闭".to_owned()
        } else {
            format!("{keepalive} 秒")
        };
        plan.summary.push(format!(
            "{action} 本机地址 {}，保活间隔{interval}。此隧道供路由器访问上述网段。",
            crate::string(a, "address")?
        ));
    }
    Ok(plan)
}
fn runtime_guard(s: &Snapshot) -> Result<String> {
    ready()?;
    if s.get("network").and_then(|n| n.get(IFACE)).is_none()
        && Path::new(&format!("/sys/class/net/{IFACE}")).exists()
    {
        return Err(collision());
    }
    run("ip", &["-4", "route", "show", "table", "all"])
}
pub fn plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    let routes = runtime_guard(s)?;
    make_plan(s, a, &routes, || {
        run(WG, &["genkey"]).map(|v| v.trim().into())
    })
}
pub fn before_apply(before: &Snapshot, after: &Snapshot) -> Result<()> {
    let routes = runtime_guard(before)?;
    let desired = inspect(after)?;
    if desired["configured"] == false {
        return Ok(());
    }
    if desired.get("peers").is_some() {return standard::check(after,&routes);}
    let ranges = fields(&desired)?;
    check_ranges(after, ranges, &routes)?;
    if desired["automatic"] == true {
        resolved_endpoints(&desired, ranges)?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Backup {
    Standard { tunnel: Value },
    Unconfigured {},
    Configured { automatic: bool, profile: String },
}

fn project(s: &Snapshot) -> Result<Backup> {
    let state = inspect(s)?;
    if state["configured"] == false {
        return Ok(Backup::Unconfigured {});
    }
    if state.get("peers").is_some(){return Ok(Backup::Standard{tunnel:standard::backup(s)});}
    let field = |key: &str| crate::string(&state, key);
    let peer = &s["network"][PEER];
    let mut profile = format!(
        "[Interface]\nPrivateKey = {}\nAddress = {}\n\n[Peer]\nPublicKey = {}\nAllowedIPs = {}\nEndpoint = {}:{}\nPersistentKeepalive = {}\n",
        crate::string(&s["network"][IFACE], "private_key")?,
        field("address")?,
        field("peer_key")?,
        field("remote")?,
        field("host")?,
        field("port")?,
        field("keepalive")?
    );
    if let Some(psk) = peer["preshared_key"].as_str() {
        use std::fmt::Write as _;
        let _ = writeln!(profile, "PresharedKey = {psk}");
    }
    let automatic = state["automatic"] == true;
    import_profile(&profile, automatic)?;
    Ok(Backup::Configured { automatic, profile })
}

pub(crate) fn backup(s: &Snapshot) -> Option<Backup> {
    ready().ok()?;
    let value = project(s).ok()?;
    if matches!(value, Backup::Unconfigured {})
        && Path::new(&format!("/sys/class/net/{IFACE}")).exists()
    {
        return None;
    }
    Some(value)
}

fn restore_profile(s: &Snapshot, value: Backup, routes: &str) -> Result<Plan> {
    let args = match value {
        Backup::Standard{tunnel} if tunnel["peers"].is_array() && tunnel["private_key"].as_str().is_some_and(valid_key)=>tunnel,
        Backup::Standard{..}=>return Err(invalid("隧道备份不完整。")),
        Backup::Unconfigured {} if inspect(s)?["configured"] == false => {
            return Ok(Plan {
                summary: vec!["WireGuard：无 Sios 隧道。".into()],
                ..Plan::default()
            });
        }
        Backup::Unconfigured {} => json!({"remove":true}),
        Backup::Configured { automatic, profile } if inspect(s)?.get("peers").is_some() => {
            let p=import_profile(&profile,automatic)?;
            json!({"addresses":[p["address"]],"listen_port":0,"private_key":p["private_key"],"automatic":automatic,
                "inbound":false,"lan":false,"wan":false,"from_lan":false,
                "peers":[{"description":"","peer_key":p["peer_key"],"psk":p["psk"],"clear_psk":p["psk"]=="",
                    "host":p["host"],"port":crate::string(&p,"port")?.parse::<u16>().ok(),
                    "allowed_ips":[p["remote"]],"route":true,"keepalive":crate::string(&p,"keepalive")?.parse::<u16>().ok()}]})
        }
        Backup::Configured { automatic, profile } => {
            json!({"profile":profile,"automatic":automatic})
        }
    };
    make_plan(s, &args, routes, || {
        Err(Error::unavailable("WireGuard 备份密钥"))
    })
}

pub(crate) fn restore(before: &Snapshot, staged: &Snapshot, value: Backup) -> Result<Plan> {
    restore_profile(staged, value, &runtime_guard(before)?)
}

pub(crate) fn changed(before: &Snapshot, after: &Snapshot) -> bool {
    standard::changed(before,after)
}

fn pending(message: &str) -> Error {
    Error::new("service_pending", message)
}

fn verify_device(
    desired: &Value,
    psk: Option<&str>,
    local_key: &str,
    dump: &str,
    now: u64,
) -> Result<bool> {
    let endpoints = resolved_endpoints(desired, fields(desired)?)?;
    verify_peer(desired, psk, local_key, dump, now, &endpoints)
}

fn verify_peer(
    desired: &Value,
    psk: Option<&str>,
    local_key: &str,
    dump: &str,
    now: u64,
    endpoints: &[SocketAddr],
) -> Result<bool> {
    let mismatch = || pending("内核隧道的密钥、对端、允许网段或保活设置尚未匹配。");
    let mut lines = dump.lines();
    let header: Vec<_> = lines.next().ok_or_else(mismatch)?.split('\t').collect();
    let peer: Vec<_> = lines.next().ok_or_else(mismatch)?.split('\t').collect();
    let keepalive = match peer.get(7) {
        Some(&"off") => Some(0),
        Some(v) => v.parse::<u16>().ok(),
        None => None,
    };
    if header.len() != 4
        || peer.len() != 8
        || lines.next().is_some()
        || header[1] != local_key
        || desired["peer_key"].as_str() != Some(peer[0])
        || peer[1] != psk.unwrap_or("(none)")
        || !peer[2].parse::<SocketAddr>().is_ok_and(|actual| endpoints.contains(&actual))
        || !Net::parse(peer[3]).is_some_and(|net| {
            crate::string(desired, "remote").ok().and_then(Net::parse) == Some(net)
        })
        || !keepalive.is_some_and(|interval| {
            crate::string(desired, "keepalive")
                .ok()
                .and_then(|v| v.parse().ok())
                == Some(interval)
        })
    {
        return Err(mismatch());
    }
    let handshake: u64 = peer[4].parse().map_err(|_| mismatch())?;
    Ok(handshake > 0 && now.checked_sub(handshake).is_some_and(|age| age < 180))
}

fn verify_address_and_route(desired: &Value, addresses: &str, routes: &str) -> Result<()> {
    let address = crate::string(desired, "address").ok().and_then(Net::parse);
    let remote = crate::string(desired, "remote").ok().and_then(Net::parse);
    if address.is_none()
        || !addresses.lines().any(|line| {
            let mut fields = line.split_whitespace();
            fields.next() == Some("inet") && fields.next().and_then(Net::parse) == address
        })
        || remote.is_none()
        || !routes.lines().any(|line| {
            let mut fields = line.split_whitespace();
            fields.next().and_then(Net::parse) == remote
                && fields
                    .collect::<Vec<_>>()
                    .windows(2)
                    .any(|pair| pair == ["dev", IFACE])
        })
    {
        return Err(pending("尚未核实 WireGuard 地址和远端路由已生效。"));
    }
    Ok(())
}

pub(crate) fn verify(s: &Snapshot) -> Result<bool> {
    let desired = inspect(s)?;
    let device = Path::new(&format!("/sys/class/net/{IFACE}"))
        .try_exists()
        .map_err(|_| Error::unavailable("WireGuard 设备"))?;
    if desired["configured"] == false {
        return if device {
            Err(pending("WireGuard 设备尚未移除。"))
        } else {
            Ok(true)
        };
    }
    let state = call(&format!("network.interface.{IFACE}"), "status", json!({}))?;
    if state["up"] != true || state["pending"] == true || state["l3_device"] != IFACE || !device {
        return if state["up"] == false
            && state["pending"] == false
            && !device
            && desired["automatic"] == false
        {
            Ok(false)
        } else {
            Err(pending("WireGuard 隧道尚未启动。"))
        };
    }
    let key = public_key(crate::string(&s["network"][IFACE], "private_key")?)
        .ok_or_else(|| Error::unavailable("WireGuard 公钥"))?;
    let dump = run(WG, &["show", IFACE, "dump"])?;
    if desired.get("peers").is_some(){
        return standard::verify_dump(s,&key,&dump,&run("ip",&["addr","show","dev",IFACE])?);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::unavailable("系统时钟"))?
        .as_secs();
    let handshake = verify_device(
        &desired,
        s["network"][PEER]["preshared_key"].as_str(),
        &key,
        &dump,
        now,
    )?;
    verify_address_and_route(
        &desired,
        &run("ip", &["-4", "addr", "show", "dev", IFACE])?,
        &run("ip", &["-4", "route", "show", "table", "main"])?,
    )?;
    if !handshake {
        return Err(pending("本机隧道和路由已核实，尚未检测到近期的对端握手。"));
    }
    Ok(true)
}
fn public_key(private: &str) -> Option<String> {
    let mut child = Command::new(WG)
        .arg("pubkey")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let sent = writeln!(child.stdin.take()?, "{private}").is_ok();
    let output = child.wait_with_output().ok()?;
    let key = std::str::from_utf8(&output.stdout).ok()?.trim();
    (sent && output.status.success() && valid_key(key)).then(|| key.to_owned())
}
fn handshake(text: &str, peer: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut cols = line.split_whitespace();
        (cols.next()? == peer)
            .then(|| cols.next()?.parse().ok())
            .flatten()
    })
}
pub fn read(s: &Snapshot) -> Value {
    let mut data = match inspect(s) {
        Ok(v) => v,
        Err(e) => return json!({"supported":false,"reason":e.message()}),
    };
    if let Err(e) = ready() {
        data["supported"] = json!(false);
        data["reason"] = json!(e.message());
        return data;
    }
    data["supported"] = json!(true);
    if data["configured"] == true {
        let status = call(&format!("network.interface.{IFACE}"), "status", json!({})).ok();
        data["up"] = json!(status.and_then(|v| v["up"].as_bool()));
        data["local_public"] = json!(public_key(
            s["network"][IFACE]["private_key"].as_str().unwrap()
        ));
        if let Some(peers)=data["peers"].as_array_mut(){
            let latest=run(WG,&["show",IFACE,"latest-handshakes"]).unwrap_or_default();
            for p in peers {p["handshake"]=json!(handshake(&latest,p["peer_key"].as_str().unwrap_or("")));}
            return data;
        }
        if data["up"] == true {
            data["handshake"] = json!(
                run(WG, &["show", IFACE, "latest-handshakes"])
                    .ok()
                    .and_then(|v| handshake(&v, data["peer_key"].as_str().unwrap()))
            );
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(symbol: &str) -> String {
        format!("{}A=", symbol.repeat(42))
    }
    fn snapshot() -> Snapshot {
        serde_json::from_value(json!({"network":{"lan":{".type":"interface","ipaddr":"192.168.17.1","netmask":"255.255.255.0"},"other":{".type":"wireguard_other","allowed_ips":["172.20.0.0/16"]}},"firewall":{"foreign":{".type":"zone","name":"wan"}}})).unwrap()
    }
    fn args() -> Value {
        json!({"address":"10.7.0.2/32","remote":"10.40.0.0/24","host":"203.0.113.10","port":"51820","psk":key("P"),"peer_key":key("Y"),"automatic":false})
    }
    fn fresh(s: &Snapshot) -> Plan {
        make_plan(s, &args(), "default via 192.168.17.1 dev wan", || {
            Ok(key("K"))
        })
        .unwrap()
    }
    fn profile() -> String {
        format!(
            "\u{feff}# Export from peer\r\n[Interface]\r\nAddress = 10.7.0.2/32\r\nPrivateKey = {}\r\n\r\n[Peer]\r\nPublicKey = {}\r\nEndpoint = 203.0.113.10:51820 # UDP\r\nAllowedIPs = 10.40.0.0/24\r\n",
            key("S"),
            key("Y")
        )
    }
    #[test]
    fn imports_and_replaces_the_owned_tunnel_without_exposing_secrets() {
        let before = snapshot();
        let configured = fresh(&before).expected(&before).unwrap();
        let plan = make_plan(
            &configured,
            &json!({"profile":profile(),"automatic":true}),
            "",
            || panic!("import keeps its key"),
        )
        .unwrap();
        let after = plan.expected(&configured).unwrap();
        assert_eq!(after["network"][IFACE]["private_key"], key("S"));
        assert_eq!(after["network"][IFACE]["auto"], "1");
        assert_eq!(after["network"][PEER]["persistent_keepalive"], "0");
        assert!(after["network"][PEER].get("preshared_key").is_none());
        assert_eq!(after["firewall"], configured["firewall"]);
        assert_eq!(after["network"]["lan"], before["network"]["lan"]);
        let public = inspect(&after).unwrap();
        assert_eq!(public["has_psk"], false);
        assert!(!format!("{public} {:?}", plan.summary).contains(&key("S")));

        let profile = format!(
            "{}PresharedKey = {}\nPersistentKeepalive = 30\n",
            profile(),
            key("J")
        );
        let plan = make_plan(
            &before,
            &json!({"profile":profile,"automatic":false}),
            "",
            || panic!(),
        )
        .unwrap();
        let imported = plan.expected(&before).unwrap();
        assert_eq!(imported["network"][PEER]["preshared_key"], key("J"));
        let mut manual = args();
        manual["psk"] = json!("");
        assert!(
            make_plan(&imported, &manual, "", || panic!())
                .unwrap()
                .changes
                .is_empty()
        );
        assert_eq!(inspect(&imported).unwrap()["keepalive"], "30");
    }
    #[test]
    fn legacy_restore_replaces_standard_rules() {
        let base=snapshot();
        let old=fresh(&base).expected(&base).unwrap();
        let server=json!({"addresses":["10.7.0.1/24"],"listen_port":51820,"automatic":true,
            "inbound":true,"lan":true,"wan":false,"from_lan":false,"peers":[]});
        let next=make_plan(&old,&server,"",||panic!()).unwrap().expected(&old).unwrap();
        assert_eq!(old["network"][IFACE]["private_key"],next["network"][IFACE]["private_key"]);
        let restored=restore_profile(&next,project(&old).unwrap(),"").unwrap().expected(&next).unwrap();
        assert_eq!(old["network"][PEER],restored["network"][PEER]);
        assert_eq!(old["firewall"],restored["firewall"]);
    }

    #[test]
    fn domain_endpoint_roundtrip() {
        let before = snapshot();
        let mut manual = args();
        manual["host"] = json!("vpn-2.example.com");
        let after = make_plan(&before, &manual, "", || Ok(key("K"))).unwrap()
            .expected(&before).unwrap();
        assert_eq!(inspect(&after).unwrap()["host"], manual["host"]);
        let Backup::Configured { profile: text, .. } = project(&after).unwrap() else { panic!() };
        assert!(text.contains("Endpoint = vpn-2.example.com:51820"));
        assert_eq!(import_profile(&text, true).unwrap()["host"], manual["host"]);
        for bad in ["", "a..com", "a.-com", "a-.org", "bad name.com", "a.com:123",
                    "https://a.org", "a.com/path", "a.org\\n", "127.0.0.1", "10.40.0.2",
                    "256.255.1.2", "a.org#comment", "vpn.example.com;cmd", "999.12", "a.b.1"] {
            manual["host"] = json!(bad);
            assert!(fields(&manual).is_err(), "{bad}");
        }
        let ranges = fields(&args()).unwrap();
        assert!(usable_endpoint("2001:db8::12".parse().unwrap(), ranges));
        assert!(!usable_endpoint("::1".parse().unwrap(), ranges));
        assert!(!usable_endpoint("::ffff:10.40.0.2".parse().unwrap(), ranges));
        assert!(!valid_endpoint_name(&format!("{}.net", "a".repeat(64))));
    }

    #[test]
    fn rejects_unrepresentable_profiles_and_route_collisions_as_a_unit() {
        let valid = profile();
        let before = snapshot();
        for candidate in [
            format!("{valid}PostUp = ignored\n"),
            format!("{valid}[Peer]\n"),
            format!("{valid}PersistentKeepalive = 65536\n"),
            format!("{valid}AllowedIPs = 10.20.0.0/16\n"),
            format!("{valid}#{}", "x".repeat(PROFILE_LIMIT)),
            valid.replace("[Peer]", "DNS = 10.7.0.1\r\n[Peer]"),
            valid.replace("10.40.0.0/24", "0.0.0.0/0"),
            valid.replace("10.40.0.0/24", "192.168.17.0/24"),
            valid.replace("10.40.0.0/24", "10.40.0.0/24, fd00::/64"),
            valid.replace("203.0.113.10", "https://example.com"),
            valid.replace(&key("S"), "malformed-key"),
        ] {
            let error = make_plan(
                &before,
                &json!({"profile":candidate,"automatic":false}),
                "",
                || panic!(),
            )
            .unwrap_err();
            assert!(!error.message().contains(&key("S")));
        }
        assert!(
            make_plan(
                &before,
                &json!({"profile":valid,"automatic":false}),
                "10.40.0.0/24 dev wwan0",
                || panic!()
            )
            .is_err()
        );
    }
    #[test]
    fn owned_changes_and_public_readings() {
        let s = snapshot();
        let p = fresh(&s);
        let after = p.expected(&s).unwrap();
        assert_eq!(after["firewall"]["foreign"], s["firewall"]["foreign"]);
        assert_eq!(after["network"]["other"], s["network"]["other"]);
        assert_eq!(after["firewall"][ZONE], zone());
        assert!(
            protect_local_subnet(&after, u32::from(Ipv4Addr::new(10, 40, 0, 1)), 0xffffff00)
                .is_err()
        );
        let public = format!("{} {:?}", inspect(&after).unwrap(), p.summary);
        for secret in [key("P"), key("K")] {
            assert!(!public.contains(&secret));
        }
        let mut a = args();
        a["psk"] = json!("");
        assert!(
            make_plan(&after, &a, "", || panic!())
                .unwrap()
                .changes
                .is_empty()
        );
        a["automatic"] = json!(true);
        let edit = make_plan(&after, &a, "", || panic!()).unwrap();
        assert_eq!(edit.changes.len(), 1);
        assert_eq!(
            edit.expected(&after).unwrap()["network"][PEER]["preshared_key"],
            key("P")
        );
    }
    #[test]
    fn backup_restores_identity_and_only_removes_owned_objects() {
        let base = snapshot();
        let configured = fresh(&base).expected(&base).unwrap();
        let value = serde_json::to_value(project(&configured).unwrap()).unwrap();
        assert_eq!(value["state"], "configured");
        assert_eq!(value["automatic"], false);
        assert!(!value.to_string().contains(IFACE));
        let restore = || serde_json::from_value(value.clone()).unwrap();
        let p = restore_profile(&base, restore(), "").unwrap();
        assert_eq!(p.expected(&base).unwrap(), configured);
        assert!(!p.summary.join(" ").contains(&key("K")));
        assert!(!p.summary.join(" ").contains(&key("P")));
        let removed = restore_profile(&configured, project(&base).unwrap(), "")
            .unwrap()
            .expected(&configured)
            .unwrap();
        assert_eq!(removed, base);
        let mut conflicting = base.clone();
        conflicting.get_mut("network").unwrap()["lan"]["ipaddr"] = json!("10.40.0.1");
        assert!(restore_profile(&conflicting, restore(), "").is_err());
        conflicting.get_mut("network").unwrap()[IFACE] =
            json!({".type":"interface","proto":"wireguard"});
        assert!(restore_profile(&conflicting, project(&base).unwrap(), "").is_err());
        assert!(!changed(&base, &base));
        assert!(changed(&base, &configured));
    }
    #[test]
    fn running_settings_and_recent_handshake_are_independent_checks() {
        let before = snapshot();
        let configured = fresh(&before).expected(&before).unwrap();
        let desired = inspect(&configured).unwrap();
        let pubkey = key("Q");
        let psk = key("P");
        let dump = |host: &str, handshake: u64, keepalive: u16| {
            format!(
                "{}\t{pubkey}\t57123\toff\n{}\t{psk}\t{host}\t10.40.0.0/24\t{handshake}\t100\t200\t{keepalive}\n",
                key("K"),
                key("Y")
            )
        };
        let mut named = desired.clone();
        named["host"] = json!("vpn.example.com");
        let answers = ["203.0.113.12:51820".parse().unwrap(), "[2001:db8::1]:51820".parse().unwrap()];
        for actual in ["203.0.113.12:51820", "[2001:db8::1]:51820", "203.0.113.13:51820", "203.0.113.12:53"] {
            let result = verify_peer(&named, Some(&psk), &pubkey, &dump(actual, 990, 25), 1000, &answers);
            assert_eq!(matches!(result, Ok(true)), answers.contains(&actual.parse().unwrap()));
        }
        for (timestamp, fresh) in [(990, true), (1001, false), (0, false), (800, false)] {
            assert_eq!(
                verify_device(
                    &desired,
                    Some(&psk),
                    &pubkey,
                    &dump("203.0.113.10:51820", timestamp, 25),
                    1000
                )
                .unwrap(),
                fresh
            );
        }
        for bad in [
            dump("203.0.113.10:51821", 990, 25),
            dump("203.0.113.10:51820", 990, 10),
            dump("203.0.113.10:51820", 990, 25).replace(&psk, "(none)"),
        ] {
            let error = verify_device(&desired, Some(&psk), &pubkey, &bad, 1000).unwrap_err();
            assert!(!error.message().contains(&psk));
        }
        let address = "    inet 10.7.0.2/32 scope global sioswg0\n";
        assert!(
            verify_address_and_route(&desired, address, "10.40.0.0/24 dev sioswg0 scope link")
                .is_ok()
        );
        assert!(verify_address_and_route(&desired, address, "10.40.0.0/24 dev br-lan").is_err());
        assert!(verify_address_and_route(&desired, "", "10.40.0.0/24 dev sioswg0").is_err());
    }
    #[test]
    fn rejects_conflicting_routes_and_foreign_ownership() {
        let s = snapshot();
        for remote in [
            "192.168.17.0/24",
            "172.20.2.0/24",
            "10.7.0.0/24",
            "0.0.0.0/0",
            "10.40.0.1/24",
            "203.0.113.0/24",
        ] {
            let mut a = args();
            a["remote"] = json!(remote);
            assert!(make_plan(&s, &a, "", || panic!()).is_err());
        }
        for live in [
            "10.40.0.0/25 dev wwan0 table 10",
            "local 10.7.0.2 dev eth0 table local",
            "unknown output",
        ] {
            assert!(make_plan(&s, &args(), live, || panic!()).is_err());
        }
        for (pkg, id, row) in [
            ("network", PEER, json!({".type":"interface"})),
            ("network", "foreign_peer", json!({".type":PEER_TYPE})),
            (
                "firewall",
                "old_zone",
                json!({".type":"zone","device":["sioswg+"]}),
            ),
            (
                "firewall",
                "fwd",
                json!({".type":"forwarding","src":"lan","dest":IFACE}),
            ),
        ] {
            let mut other = s.clone();
            other.get_mut(pkg).unwrap()[id] = row;
            assert!(inspect(&other).is_err());
        }
        let mut after = fresh(&s).expected(&s).unwrap();
        after.get_mut("network").unwrap()[PEER]["custom"] = json!(true);
        assert!(inspect(&after).is_err());
    }
    #[test]
    fn removal_only_drops_managed_objects() {
        let s = snapshot();
        let with = fresh(&s).expected(&s).unwrap();
        let p = make_plan(&with, &json!({"remove":true}), "", || panic!()).unwrap();
        assert_eq!(p.expected(&with).unwrap(), s);
        assert!(make_plan(&s, &json!({"remove":true}), "", || panic!()).is_err());
    }
    #[test]
    fn handshake_matches_only_configured_peer() {
        assert_eq!(handshake("other 1700\npeer 0", "peer"), Some(0));
        assert_eq!(handshake("peer 1400", "peer"), Some(1400));
        assert_eq!(handshake("other 1400", "peer"), None);
        assert_eq!(handshake("peer invalid", "peer"), None);
        for bad in [
            "short".into(),
            format!("{}B=", "A".repeat(42)),
            "A".repeat(44),
            format!("{}=", "A".repeat(43)),
        ] {
            assert!(!valid_key(&bad));
        }
    }
}
