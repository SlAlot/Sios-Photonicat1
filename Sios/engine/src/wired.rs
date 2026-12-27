use crate::platform::{Error, Result, call, uci};
use crate::settings_backup::{Wired, WiredConnection};
use crate::string;
use serde_json::{Value, json};
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    net::Ipv4Addr,
};

struct Config(Value);

impl Config {
    fn read() -> Result<Self> {
        let data = call("uci", "get", json!({"config":"network"}))?;
        if !data["values"].is_object() {
            return Err(Error::unavailable("网络配置"));
        }
        Ok(Self(data["values"].clone()))
    }
    fn get(&self, section: &str, name: &str) -> String {
        let value = &self.0[section][name];
        value.as_str().map(str::to_owned).unwrap_or_else(|| {
            value
                .as_array()
                .map(|rows| {
                    rows.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default()
        })
    }
    fn option(&self, name: &str) -> String {
        self.get("wan", name)
    }
}

fn air6_bridge(network: &Value) -> Option<(&str, Vec<&str>)> {
    if network["lan"]["device"] != "br-lan" {
        return None;
    }
    let mut devices = network.as_object()?.iter().filter(|(_, row)| row["name"] == "br-lan");
    let (id, row) = devices.next()?;
    if devices.next().is_some() || row[".type"] != "device" || row["type"] != "bridge" {
        return None;
    }
    let ports: Vec<_> = match &row["ports"] {
        Value::Array(values) => values.iter().map(Value::as_str).collect::<Option<_>>()?,
        Value::String(value) => value.split_whitespace().collect(),
        _ => return None,
    };
    if !ports.contains(&"lan") || !ports.iter().all(|port| matches!(*port, "lan" | "wan"))
        || network.as_object()?.values().any(|row| row[".type"] == "bridge-vlan" && row["device"] == "br-lan")
    {
        return None;
    }
    Some((id, ports))
}

fn air6_mode(network: &Value) -> Option<&'static str> {
    let (_, ports) = air6_bridge(network)?;
    let wan = &network["wan"];
    let standard_wan = wan[".type"] == "interface" && wan["device"] == "wan"
        && matches!(wan["proto"].as_str(), Some("dhcp" | "pppoe" | "static"));
    match (ports.contains(&"wan"), wan.is_null(), standard_wan, wan["auto"].as_str()) {
        (true, true, _, _) | (true, false, true, Some("0")) => Some("lan"),
        (false, false, true, None | Some("1")) => Some("wan"),
        (false, false, true, Some("0"))
            if network["sios_air6_port"][".type"] == "sios_port"
                && network["sios_air6_port"]["mode"] == "auto"
                && matches!(wan["proto"].as_str(), Some("dhcp" | "pppoe"))
                && network["wan6"]["proto"] == "dhcpv6"
                && network["wan6"]["device"] == "@wan"
                && network["wan6"]["auto"] == "0" => Some("auto"),
        _ => None,
    }
}

pub(crate) fn air6_uplink() -> Value {
    let network = Config::read().ok();
    let mode = network.as_ref().and_then(|config| air6_mode(&config.0));
    let carrier = crate::ap_mode::carrier("wan");
    let state = fs::read_to_string("/tmp/sios-air6-port/state").unwrap_or_default();
    let member = std::path::Path::new("/sys/class/net/br-lan/brif/wan").exists();
    let (role, detection) = if mode == Some("auto") {
        match (carrier, member, state.trim()) {
            (Some(false), _, _) => (None, "unplugged"),
            (Some(true), true, "lan") => (Some("lan"), "lan"),
            (Some(true), false, "dhcp") => (Some("wan"), "dhcp"),
            (Some(true), false, "pppoe") => (Some("wan"), "pppoe"),
            (Some(true), false, "protocol_mismatch") => (Some("wan"), "protocol_mismatch"),
            (Some(true), false, "loop") => (None, "loop"),
            (Some(true), _, "error") => (None, "error"),
            (Some(true), _, _) => (None, "detecting"),
            _ => (None, "unknown"),
        }
    } else {
        (mode, "")
    };
    let adaptive_available = network.as_ref().is_some_and(|config| {
        config.option("proto") != "static" && config.get("lan", "proto") == "static"
            && std::path::Path::new("/usr/sbin/sios-air6-port").exists()
    });
    json!({"port_mode":mode,"role":role,"port_label":"WAN / LAN","carrier":carrier,
           "direct_gmac":true,"adaptive_available":adaptive_available,"detection":detection})
}

fn air6_port(mode: &str, s: &crate::config::Snapshot, plan: &mut crate::config::Plan) -> Result<()> {
    let network = &s["network"];
    let (bridge, _) = air6_bridge(network)
        .filter(|_| air6_mode(network).is_some())
        .ok_or_else(|| invalid("无法确认 AIR6 的 LAN 网桥和可切换网口。"))?;
    if !matches!(mode, "lan" | "wan" | "auto") {
        return Err(invalid("请选择固定 WAN、固定 LAN 或 WAN/LAN 自适应。"));
    }
    let auto = mode == "auto";
    if auto {
        if network["lan"]["proto"] != "static" || network["wan"]["proto"] == "static" {
            return Err(invalid("自适应模式需要路由模式和 DHCP 或 PPPoE 上网方式。"));
        }
        if network["sios_air6_port"].is_null() {
            plan.add("network", "sios_air6_port", "sios_port", json!({"mode":"auto"}));
        } else if network["sios_air6_port"][".type"] == "sios_port" {
            plan.set("network", "sios_air6_port", json!({"mode":"auto"}));
        } else {
            return Err(invalid("自适应网口配置名称已被占用。"));
        }
    } else if network["sios_air6_port"][".type"] == "sios_port" {
        plan.delete("network", "sios_air6_port", None);
    }
    let active = if mode == "wan" { "1" } else { "0" };
    plan.set("network", bridge, json!({"ports": if mode == "lan" { vec!["lan", "wan"] } else { vec!["lan"] }}));
    if network["wan"].is_null() && mode != "lan" {
        plan.add("network", "wan", "interface", json!({"device":"wan","proto":"dhcp","auto":active,"metric":"10"}));
    } else if !network["wan"].is_null() {
        plan.set("network", "wan", json!({"auto":active}));
    }
    if network["wan6"].is_null() && mode != "lan" {
        plan.add("network", "wan6", "interface", json!({"device":"@wan","proto":"dhcpv6","auto":active,"metric":"10"}));
    } else if !network["wan6"].is_null() {
        if network["wan6"]["proto"] != "dhcpv6" || network["wan6"]["device"] != "@wan" {
            return Err(invalid("有线 IPv6 接口已有自定义配置。"));
        }
        plan.set("network", "wan6", json!({"auto":active}));
    }
    if mode != "lan" {
        let firewall = s.get("firewall").and_then(Value::as_object)
            .ok_or_else(|| Error::unavailable("防火墙配置"))?;
        let mut zones = firewall.iter().filter(|(_, zone)| zone[".type"] == "zone" && zone["name"] == "wan");
        let (id, zone) = zones.next().filter(|_| zones.next().is_none())
            .ok_or_else(|| invalid("需要一个明确的 WAN 防火墙区域。"))?;
        let mut networks = match &zone["network"] {
            Value::String(row) => row.split_whitespace().collect::<Vec<_>>(),
            Value::Array(rows) => rows.iter().filter_map(Value::as_str).collect(),
            _ => return Err(invalid("无法核对 WAN 防火墙区域的接口。")),
        };
        let before = networks.len();
        for name in ["wan", "wan6"] {
            if !networks.contains(&name) { networks.push(name); }
        }
        if networks.len() != before { plan.set("firewall", id, json!({"network":networks})); }
    }
    Ok(())
}

pub(crate) fn air6_port_plan(args: &Value, s: &crate::config::Snapshot) -> Result<crate::config::Plan> {
    let mode = string(args, "mode")?;
    let mut plan = crate::config::Plan::default();
    air6_port(mode, s, &mut plan)?;
    let label = match mode {
        "auto" => "自适应",
        "wan" => "固定 WAN",
        _ => "固定 LAN",
    };
    plan.summary = vec![format!("WAN/LAN 网口设为{label}。")];
    Ok(plan)
}

fn supported(config: &Config) -> bool {
    if crate::air6::firmware() {
        return config.0.get("sios_tv_tag").is_none() && air6_mode(&config.0).is_some();
    }
    if config.0.get("sios_tv_tag").is_some() {
        return false;
    }
    fs::read_to_string("/tmp/sysinfo/board_name")
        .unwrap_or_default()
        .trim()
        == "nradio,wt9106"
        && config.get("wan", ".type") == "interface"
        && (config.option("device") == "wan"
            || crate::wan_vlan::configured(&config.0).is_ok_and(|id| id.is_some()))
        && matches!(config.option("proto").as_str(), "dhcp" | "pppoe" | "static")
}

fn revision(config: &Config) -> String {
    let mut hash = DefaultHasher::new();
    for key in [
        "proto", "device", "username", "ipaddr", "netmask", "gateway", "dns", "disabled", "metric",
        "peerdns",
    ] {
        config.option(key).hash(&mut hash);
    }
    // Include file revision, never the password or a client-visible password hash.
    fs::metadata("/etc/config/network")
        .and_then(|m| m.modified())
        .ok()
        .hash(&mut hash);
    uci("swrt_uplink", "main", Some("port_mode")).hash(&mut hash);
    format!("{:016x}", hash.finish())
}

pub(crate) fn backup(s: &crate::config::Snapshot) -> Option<Wired> {
    let config = Config(s.get("network")?.clone());
    let air6 = crate::air6::firmware();
    let port_mode = if air6 {
        air6_mode(&config.0)?
    } else {
        s.get("swrt_uplink")?["main"]["port_mode"].as_str()?
    };
    if !supported(&config) || !matches!(port_mode, "wan" | "lan" | "auto") {
        return None;
    }
    let vlan = if air6 { None } else { crate::wan_vlan::configured(&config.0).ok()? };
    if vlan.is_some() && port_mode != "wan" {
        return None;
    }
    let connection = match config.option("proto").as_str() {
        "" if air6 && port_mode == "lan" => WiredConnection::Dhcp,
        "dhcp" => WiredConnection::Dhcp,
        "pppoe" => WiredConnection::Pppoe {
            username: config.option("username"),
            password: config.option("password"),
        },
        "static" => WiredConnection::Static {
            ipaddr: config.option("ipaddr"),
            netmask: config.option("netmask"),
            gateway: config.option("gateway"),
            dns: config.option("dns"),
        },
        _ => return None,
    };
    Some(Wired {
        port_mode: port_mode.into(),
        vlan_id: vlan.map_or_else(String::new, |v| v.to_string()),
        connection,
    })
}

pub(crate) fn restore(s: &crate::config::Snapshot, entry: Wired) -> Result<crate::config::Plan> {
    let config = Config(
        s.get("network")
            .ok_or_else(|| Error::unavailable("网络配置"))?
            .clone(),
    );
    let mut args =
        serde_json::to_value(entry.connection).map_err(|_| invalid("备份中的有线配置无效。"))?;
    args["vlan_id"] = json!(entry.vlan_id);
    args["revision"] = json!(revision(&config));
    if args["protocol"] == "pppoe" {
        // A restore must not silently keep a destination credential.
        credentials(&args, false, "")?;
    }
    let mut plan = crate::routing::plan("wan", &args, s)?;
    if entry.port_mode != "wan" {
        let staged = plan.expected(s)?;
        plan.changes.extend(
            crate::routing::plan("port", &json!({"mode":entry.port_mode}), &staged)?.changes,
        );
    }
    Ok(plan)
}

pub(crate) fn verify_port(s: &crate::config::Snapshot) -> Result<()> {
    if crate::air6::firmware() {
        let want = air6_mode(&s["network"]);
        let member = std::path::Path::new("/sys/class/net/br-lan/brif/wan").exists();
        let ready = match (want, member) {
            (Some("lan"), true) | (Some("wan"), false) => true,
            (Some("auto"), _) => fs::read_to_string("/tmp/sios-air6-port/state").is_ok_and(|state| {
                matches!((state.trim(), member), ("lan", true)
                    | ("waiting" | "detecting" | "dhcp" | "pppoe" | "protocol_mismatch" | "loop", false))
            }),
            _ => false,
        };
        return if std::path::Path::new("/sys/class/net/br-lan/brif/lan").exists() && ready {
            Ok(())
        } else {
            Err(Error::new("service_pending", "尚未核实 AIR6 物理网口角色。"))
        };
    }
    let port = s
        .get("swrt_uplink")
        .and_then(|v| v["main"]["port_mode"].as_str());
    let runtime = call("luci.swrt_advanced", "uplink", json!({}))?;
    if port.is_some() && port == runtime["port_mode"].as_str() {
        Ok(())
    } else {
        Err(Error::new(
            "service_pending",
            "尚未核实物理网口的工作模式。",
        ))
    }
}

pub fn status() -> Result<Value> {
    // Read the network package once; page polling must not fork UCI per field.
    let config = Config::read()?;
    let runtime = call("network.interface.wan", "status", json!({})).unwrap_or(Value::Null);
    let air6 = crate::air6::firmware();
    let uplink = if air6 { air6_uplink() } else { call("luci.swrt_advanced", "uplink", json!({})).unwrap_or(Value::Null) };
    let protocol = config.option("proto");
    Ok(json!({
        "editable":supported(&config), "pppoe_supported":pppoe_available(), "revision":revision(&config), "config_revision":crate::config::revision().ok(),
        "fixed_wan_required":if air6 { !supported(&config) } else { crate::wan_vlan::uses_tag(&config.0) },"iptv_reserved":config.0.get("sios_tv_tag").is_some(),
        "protocol":if air6 && protocol.is_empty() { "dhcp" } else { &protocol }, "vlan":if air6 { json!({"supported":false,"reason":"AIR6 当前支持未标记的有线 WAN。"}) } else { crate::wan_vlan::info(&config.0) }, "username":config.option("username"), "has_password":!config.option("password").is_empty(),
        "ipaddr":config.option("ipaddr"), "netmask":config.option("netmask"), "gateway":config.option("gateway"),
        "dns":config.option("dns"), "device":config.option("device"), "uplink":uplink,
        "runtime":{"known":!runtime.is_null(),"up":runtime["up"],"pending":runtime["pending"],"protocol":runtime["proto"],"device":runtime["device"],
            "addresses":runtime["ipv4-address"],"routes":runtime["route"],"dns":runtime["dns-server"],"errors":runtime["errors"]}
    }))
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
pub(crate) enum PreviousPppoe {
    Down,
    Interface(u32),
    Unknown,
}

fn pppoe_interface(status: &Value) -> Option<u32> {
    let dev = status["l3_device"].as_str()?;
    if dev.is_empty()
        || dev.len() >= 16
        || dev == "."
        || dev == ".."
        || !dev
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        return None;
    }
    fs::read_to_string(format!("/sys/class/net/{dev}/ifindex"))
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
}

pub(crate) fn previous_pppoe(
    before: &crate::config::Snapshot,
    after: &crate::config::Snapshot,
) -> Option<PreviousPppoe> {
    let old = &before.get("network")?["wan"];
    let new = after.get("network")?.get("wan")?;
    if old == new || new["proto"] != "pppoe" {
        return None;
    }
    Some(match call("network.interface.wan", "status", json!({})) {
        Ok(status) if status["up"] == false || status["proto"] != "pppoe" => PreviousPppoe::Down,
        Ok(status) => {
            pppoe_interface(&status).map_or(PreviousPppoe::Unknown, PreviousPppoe::Interface)
        }
        Err(_) => PreviousPppoe::Unknown,
    })
}

fn pppoe_reconnected(previous: Option<PreviousPppoe>, current: Option<u32>) -> bool {
    match previous {
        None => true,
        Some(PreviousPppoe::Down) => current.is_some(),
        Some(PreviousPppoe::Interface(old)) => current.is_some_and(|new| new != old),
        Some(PreviousPppoe::Unknown) => false,
    }
}

pub(crate) fn verify_config(
    s: &crate::config::Snapshot,
    previous_pppoe: Option<PreviousPppoe>,
) -> Result<()> {
    let wan = &s["network"]["wan"];
    let air6 = crate::air6::firmware();
    if air6 {
        verify_port(s)?;
        if crate::ap_mode::carrier("wan") == Some(false) {
            return Ok(());
        }
    }
    let status = call("network.interface.wan", "status", json!({}))?;
    let role = if air6 { air6_uplink() } else { call("luci.swrt_advanced", "uplink", json!({}))? };
    let address = status["ipv4-address"].as_array().is_some_and(|rows| {
        rows.iter().any(|r| {
            if wan["proto"] == "static" {
                r["address"] == wan["ipaddr"]
            } else {
                r["address"]
                    .as_str()
                    .and_then(|a| a.parse::<Ipv4Addr>().ok())
                    .is_some()
            }
        })
    });
    if role["port_mode"] == "wan"
        && status["proto"] == wan["proto"]
        && status["up"] == true
        && status["pending"] != true
        && address
        && (previous_pppoe.is_none() || pppoe_reconnected(previous_pppoe, pppoe_interface(&status)))
    {
        Ok(())
    } else {
        let rejected = status["errors"].as_array().is_some_and(|errors| {
            errors
                .iter()
                .any(|error| error["code"] == "AUTH_TOPEER_FAILED")
        });
        Err(Error::new(
            "service_pending",
            if rejected {
                "PPPoE 认证失败，请检查拨号帐号和密码。"
            } else {
                "尚未核实有线 WAN 地址和链路；请检查接线、上游或拨号参数。"
            },
        ))
    }
}

pub(crate) fn verify_lan(s: &crate::config::Snapshot) -> Result<()> {
    let lan = call("network.interface.lan", "status", json!({}))?;
    if lan["up"] == true
        && lan["ipv4-address"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|entry| crate::routing::main_lan_matches(s, entry))
        })
    {
        Ok(())
    } else {
        Err(Error::new("service_pending", "尚未核实新的 LAN 管理地址。"))
    }
}

pub fn pppoe_available() -> bool {
    // Generic PPP can be installed without the PPPoE plugin. Ask netifd which
    // protocol it actually registered instead of inferring from pppd alone.
    fs::metadata("/usr/sbin/pppd").is_ok()
        && call("network", "get_proto_handlers", json!({}))
            .is_ok_and(|handlers| handlers["pppoe"].is_object())
}

// Update wan6 only when it already follows the old WAN; leave independent IPv6 interfaces alone.
pub(crate) fn wan_devices(
    p: &mut crate::config::Plan,
    s: &crate::config::Snapshot,
    tag: Option<&Value>,
    protocol: &str,
) -> Result<()> {
    let n = &s["network"];
    if let Some(value) = tag {
        crate::wan_vlan::extend(p, n, value)?;
    }
    let w6 = &n["wan6"];
    if w6["proto"] == "dhcpv6" && (w6["device"] == n["wan"]["device"] || w6["device"] == "@wan") {
        let dev = if protocol == "pppoe" || w6["device"] == "@wan" {
            json!("@wan")
        } else {
            p.expected(s)?["network"]["wan"]["device"].clone()
        };
        if dev != w6["device"] {
            p.set("network", "wan6", json!({"device":dev}));
        }
    }
    Ok(())
}

fn invalid(message: &str) -> Error {
    Error::new("invalid_input", message)
}

fn address(value: &str) -> Result<u32> {
    let ip = value
        .parse::<Ipv4Addr>()
        .map_err(|_| invalid("请输入有效的 IPv4 地址。"))?;
    if ip.is_unspecified()
        || ip.is_loopback()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.octets()[0] == 0
        || ip.octets()[0] >= 224
    {
        return Err(invalid("请输入有效的单播 IPv4 地址。"));
    }
    Ok(u32::from(ip))
}

fn static_settings(args: &Value) -> Result<(u32, u32)> {
    let ip = address(string(args, "ipaddr")?)?;
    let mask = string(args, "netmask")?
        .parse::<Ipv4Addr>()
        .map(u32::from)
        .map_err(|_| invalid("子网掩码无效。"))?;
    if mask.leading_ones() == 0
        || mask.leading_ones() > 30
        || mask.count_ones() != mask.leading_ones()
    {
        return Err(invalid("请输入连续的 IPv4 子网掩码，前缀长度为 1 至 30。"));
    }
    let gateway = address(string(args, "gateway")?)?;
    if ip & !mask == 0
        || ip & !mask == !mask
        || gateway == ip
        || gateway & mask != ip & mask
        || gateway & !mask == 0
        || gateway & !mask == !mask
    {
        return Err(invalid(
            "地址和网关须位于同一子网，且不能使用网络地址或广播地址。",
        ));
    }
    let dns: Vec<_> = string(args, "dns")?.split_whitespace().collect();
    if dns.is_empty() || dns.len() > 3 {
        return Err(invalid("请输入 1 至 3 个 DNS 地址，以空格分隔。"));
    }
    for value in dns {
        address(value)?;
    }
    Ok((ip, mask))
}

fn credentials(args: &Value, has_password: bool, old_user: &str) -> Result<()> {
    let user = string(args, "username")?;
    let password = string(args, "password")?;
    if user.trim().is_empty()
        || user.len() > 128
        || user.chars().any(char::is_control)
        || password.len() > 128
        || password.chars().any(char::is_control)
    {
        return Err(invalid(
            "宽带账号须为 1 至 128 字节，账号和密码不能包含控制字符。",
        ));
    }
    if password.is_empty() && (!has_password || old_user != user) {
        return Err(invalid("首次配置或更换宽带账号时请输入宽带密码。"));
    }
    Ok(())
}

fn check_lan_overlap(ip: u32, mask: u32, addresses: &str, netmask: &str) -> Result<()> {
    let unknown = || {
        Error::new(
            "unsupported",
            "无法确认当前 LAN 子网，请先在 LuCI 核对接口配置。",
        )
    };
    if addresses.trim().is_empty() {
        return Err(unknown());
    }
    for entry in addresses.split_whitespace() {
        let (address, prefix) = entry
            .split_once('/')
            .map_or((entry, None), |(a, p)| (a, Some(p)));
        let lan_ip = address
            .parse::<Ipv4Addr>()
            .map(u32::from)
            .map_err(|_| unknown())?;
        let lan_mask = if let Some(prefix) = prefix {
            let bits = prefix
                .parse::<u32>()
                .ok()
                .filter(|n| (1..=32).contains(n))
                .ok_or_else(unknown)?;
            u32::MAX << (32 - bits)
        } else {
            netmask
                .parse::<Ipv4Addr>()
                .map(u32::from)
                .map_err(|_| unknown())?
        };
        if lan_mask.leading_ones() == 0 || lan_mask.leading_ones() != lan_mask.count_ones() {
            return Err(unknown());
        }
        let common = mask & lan_mask;
        if ip & common == lan_ip & common {
            return Err(invalid("WAN 子网与当前 LAN 子网重叠，请使用不同子网。"));
        }
    }
    Ok(())
}

pub fn plan(args: &Value, s: &crate::config::Snapshot) -> Result<crate::config::Plan> {
    let protocol = string(args, "protocol")?;
    if !matches!(protocol, "dhcp" | "pppoe" | "static") {
        return Err(invalid("请选择有效的有线上网方式。"));
    }
    let config = Config(
        s.get("network")
            .cloned()
            .ok_or_else(|| Error::unavailable("网络配置"))?,
    );
    if !supported(&config) {
        return Err(Error::new(
            "unsupported",
            "当前 WAN 结构需要在 LuCI 中配置。",
        ));
    }
    if string(args, "revision")? != revision(&config) {
        return Err(Error::new(
            "conflict",
            "有线配置已变化，请核对最新配置后重试。",
        ));
    }
    if protocol == "pppoe" {
        if !pppoe_available() {
            return Err(Error::new("unsupported", "设备尚未安装 PPPoE 组件。"));
        }
        credentials(
            args,
            config.option("proto") == "pppoe" && !config.option("password").is_empty(),
            &config.option("username"),
        )?;
    }
    if protocol == "static" {
        let (ip, mask) = static_settings(args)?;
        check_lan_overlap(
            ip,
            mask,
            &config.get("lan", "ipaddr"),
            &config.get("lan", "netmask"),
        )?;
    }
    let mut p = crate::config::Plan::default();
    let air6 = crate::air6::firmware();
    if air6 {
        if args["vlan_id"].as_str().is_some_and(|value| !value.is_empty()) {
            return Err(invalid("当前 AIR6 有线 WAN 仅支持未标记接入。"));
        }
        air6_port("wan", s, &mut p)?;
    }
    p.set(
        "network",
        "wan",
        json!({"proto":protocol,"disabled":"0","auto":"1"}),
    );
    for key in ["ipaddr", "netmask", "gateway", "dns", "peerdns"] {
        if config.0["wan"].get(key).is_some() {
            p.delete("network", "wan", Some(key));
        }
    }
    if protocol == "pppoe" {
        let mut values = json!({"username":string(args,"username")?,"ipv6":if config.0.get("wan6").is_some(){"1"}else{"auto"}});
        if !string(args, "password")?.is_empty() {
            values["password"] = json!(string(args, "password")?);
        }
        p.set("network", "wan", values);
    } else {
        for key in ["username", "password", "ipv6"] {
            if config.0["wan"].get(key).is_some() {
                p.delete("network", "wan", Some(key));
            }
        }
    }
    if protocol == "static" {
        p.set("network","wan",json!({"ipaddr":string(args,"ipaddr")?,"netmask":string(args,"netmask")?,"gateway":string(args,"gateway")?,
            "peerdns":"0","dns":string(args,"dns")?.split_whitespace().collect::<Vec<_>>()}));
    }
    if !air6 {
        p.set("swrt_uplink", "main", json!({"port_mode":"wan"}));
    }
    p.summary = vec![
        format!("有线上网方式：{protocol}"),
        "WAN/LAN 网口同时设为 WAN。".into(),
    ];
    if !air6 {
        wan_devices(&mut p, s, args.get("vlan_id"), protocol)?;
        crate::wan_vlan::before_apply(s, &p.expected(s)?)?;
    }
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adaptive_port_prepares_an_isolated_probe_and_retains_manual_modes() {
        let network = json!({
            "bridge":{".type":"device","name":"br-lan","type":"bridge","ports":["lan","wan"]},
            "lan":{".type":"interface","device":"br-lan","proto":"static"},
        });
        let before: crate::config::Snapshot = serde_json::from_value(json!({
            "network":network,
            "firewall":{"wan_zone":{".type":"zone","name":"wan","network":["modem5g"]}}
        })).unwrap();
        let auto = air6_port_plan(&json!({"mode":"auto"}), &before).unwrap().expected(&before).unwrap();
        assert_eq!(air6_mode(&auto["network"]), Some("auto"));
        assert_eq!(auto["network"]["bridge"]["ports"], json!(["lan"]));
        assert_eq!(auto["network"]["wan"]["auto"], "0");
        assert_eq!(auto["network"]["wan6"]["auto"], "0");
        assert_eq!(auto["firewall"]["wan_zone"]["network"], json!(["modem5g", "wan", "wan6"]));
        for mode in ["lan", "wan"] {
            let fixed = air6_port_plan(&json!({"mode":mode}), &auto).unwrap().expected(&auto).unwrap();
            assert_eq!(air6_mode(&fixed["network"]), Some(mode));
            assert!(fixed["network"]["sios_air6_port"].is_null());
        }
        let mut static_wan = auto;
        static_wan.get_mut("network").unwrap()["wan"]["proto"] = json!("static");
        assert!(air6_port_plan(&json!({"mode":"auto"}), &static_wan).is_err());
    }

    #[test]
    fn old_pppoe_interface_cannot_verify_changed_settings() {
        assert!(!pppoe_reconnected(
            Some(PreviousPppoe::Interface(7)),
            Some(7)
        ));
        assert!(!pppoe_reconnected(Some(PreviousPppoe::Unknown), Some(8)));
        assert!(!pppoe_reconnected(Some(PreviousPppoe::Down), None));
        assert!(pppoe_reconnected(
            Some(PreviousPppoe::Interface(7)),
            Some(8)
        ));
        assert!(pppoe_reconnected(Some(PreviousPppoe::Down), Some(8)));
    }
    #[test]
    fn rejects_ambiguous_or_invalid_static_networks() {
        let mut args = json!({"ipaddr":"192.0.2.10","netmask":"255.255.255.0","gateway":"192.0.2.1","dns":"1.1.1.1 8.8.8.8"});
        assert!(static_settings(&args).is_ok());
        for (key, value) in [
            ("netmask", "255.0.255.0"),
            ("ipaddr", "192.0.2.0"),
            ("gateway", "198.51.100.1"),
            ("gateway", "192.0.2.10"),
            ("dns", "8.8.8.8;reboot"),
        ] {
            let old = args[key].clone();
            args[key] = json!(value);
            assert!(static_settings(&args).is_err(), "{key}: {value}");
            args[key] = old;
        }
    }
    #[test]
    fn password_retention_requires_the_existing_account() {
        let args = json!({"username":"user@example","password":""});
        assert!(credentials(&args, true, "user@example").is_ok());
        assert!(credentials(&args, false, "user@example").is_err());
        assert!(credentials(&args, true, "different").is_err());
        assert!(credentials(&json!({"username":"user","password":"\nsecret"}), false, "").is_err());
    }
    #[test]
    fn static_wan_checks_all_lan_subnets_and_fails_closed_when_unknown() {
        let ip = u32::from(Ipv4Addr::new(192, 168, 17, 10));
        let mask = 0xffffff00;
        assert!(check_lan_overlap(ip, mask, "192.168.17.1", "255.255.255.0").is_err());
        assert!(check_lan_overlap(ip, mask, "10.0.0.1/24 192.168.0.1/16", "").is_err());
        assert!(check_lan_overlap(ip, mask, "10.0.0.1/24", "").is_ok());
        assert!(check_lan_overlap(ip, mask, "", "").is_err());
        assert!(check_lan_overlap(ip, mask, "10.0.0.1", "255.0.255.0").is_err());
    }
}

// None means the snapshot is incomplete. Only an explicit null clears a live warning.
pub(crate) fn gateway_conflict() -> Option<Value> {
    if !crate::ap_mode::carrier("wan")?
        || std::path::Path::new("/sys/class/net/br-lan/brif/wan").exists()
    {
        return Some(Value::Null);
    }
    let state = fs::read_to_string("/tmp/sios-air6-port/state").unwrap_or_default();
    let snapshot = call("network.interface", "dump", json!({})).ok()?;
    let rows = snapshot["interface"].as_array()?;
    let find = |name: &str| rows.iter().find(|v| v["interface"] == name);
    let lan = find("lan")?;
    if lan["proto"].as_str()? != "static" {
        return Some(Value::Null);
    }
    if lan["up"] != true {
        return None;
    }
    let wan = find("wan")?;
    let same_server = state.trim() == "loop" && air6_mode(&Config::read().ok()?.0) == Some("auto");
    detect_overlap(lan, wan, same_server)
}

fn detect_overlap(lan: &Value, wan: &Value, same_server: bool) -> Option<Value> {
    let addr = |v: &Value| {
        v.as_str()?
            .parse::<Ipv4Addr>()
            .ok()
            .filter(|ip| !ip.is_unspecified())
    };
    let prefix = |v: &Value| v.as_u64().filter(|p| (1..=32).contains(p));
    let mut overlap = Value::Null;
    if lan["ipv4-address"].as_array()?.is_empty() {
        return None;
    }
    for local in lan["ipv4-address"].as_array()? {
        let ip = addr(&local["address"])?;
        let bits = prefix(&local["mask"])?;
        let warning = |kind: &str| json!({"kind":kind,"lan":ip,"prefix":bits});
        if same_server {
            return Some(warning("server"));
        }
        if !wan["up"].as_bool()? {
            if wan["pending"] == true {
                return None;
            }
            continue;
        }
        let same_net = |remote: Ipv4Addr, width: u64| {
            (u32::from(ip) ^ u32::from(remote)).leading_zeros() as u64 >= width
        };
        for route in wan["route"].as_array().into_iter().flatten() {
            if route["target"] == "0.0.0.0" && route["mask"] == 0 {
                if let Some(gw) = addr(&route["nexthop"]) {
                    if gw == ip {
                        return Some(warning("gateway"));
                    }
                    if same_net(gw, bits) {
                        overlap = warning("subnet");
                    }
                }
            }
        }
        if wan["proto"] == "dhcp" && addr(&wan["data"]["dhcpserver"]) == Some(ip) {
            return Some(warning("server"));
        }
        for remote in wan["ipv4-address"].as_array()? {
            let other = addr(&remote["address"])?;
            if other == ip {
                return Some(warning("address"));
            }
            if same_net(other, bits.min(prefix(&remote["mask"])?)) {
                overlap = warning("subnet");
            }
        }
    }
    Some(overlap)
}

#[cfg(test)]
mod gateway_tests {
    use super::*;
    #[test]
    fn distinguishes_same_gateway_address_and_overlapping_ranges() {
        let lan = json!({"ipv4-address":[{"address":"192.168.17.1","mask":24}]});
        let mut wan = json!({"up":true,"ipv4-address":[{"address":"192.168.17.100","mask":24}],
            "route":[{"target":"0.0.0.0","mask":0,"nexthop":"192.168.17.1"}]});
        let check = |w: &Value| detect_overlap(&lan, w, false).unwrap();
        assert_eq!(check(&wan)["kind"], "gateway");
        assert!(detect_overlap(&json!({"ipv4-address":[]}), &wan, false).is_none());
        wan["route"] = json!([]);
        assert_eq!(check(&wan)["kind"], "subnet");
        wan["ipv4-address"][0]["address"] = json!("192.168.17.1");
        assert_eq!(check(&wan)["kind"], "address");
        wan["ipv4-address"][0] = json!({"address":"192.168.16.10","mask":23});
        assert_eq!(check(&wan)["kind"], "subnet");
        wan["ipv4-address"][0]["mask"] = json!(24);
        assert!(check(&wan).is_null());
        wan["proto"] = json!("dhcp");
        wan["data"] = json!({"dhcpserver":"192.168.17.1"});
        assert_eq!(check(&wan)["kind"], "server");
        wan["data"] = json!({});
        wan["ipv4-address"][0]["mask"] = json!(33);
        assert!(detect_overlap(&lan, &wan, false).is_none());
        wan["up"] = json!(false);
        assert!(check(&wan).is_null());
        assert_eq!(detect_overlap(&lan, &wan, true).unwrap()["kind"], "server");
    }
}
