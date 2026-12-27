use super::*;
use std::collections::HashSet;

const MAX: usize = 16;
const RULE: &str = "sios_wg_input";
const LAN: &str = "sios_wg_lan";
const WAN: &str = "sios_wg_wan";
const BACK: &str = "sios_wg_return";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tunnel {
    addresses: Vec<String>,
    listen_port: u16,
    mtu: Option<u16>,
    automatic: bool,
    inbound: bool,
    lan: bool,
    wan: bool,
    from_lan: bool,
    #[serde(default)]
    private_key: String,
    peers: Vec<Peer>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Peer {
    description: String,
    peer_key: String,
    allowed_ips: Vec<String>,
    host: String,
    port: u16,
    keepalive: u16,
    route: bool,
    #[serde(default)]
    psk: String,
    #[serde(default)]
    clear_psk: bool,
}

fn peer_id(n: usize) -> String {
    if n == 0 {
        PEER.into()
    } else {
        format!("{PEER}_{n}")
    }
}
fn slots() -> Vec<(&'static str, String)> {
    let mut ids = vec![("network", IFACE.into())];
    ids.extend((0..MAX).map(|n| ("network", peer_id(n))));
    ids.extend([ZONE, RULE, LAN, WAN, BACK].map(|id| ("firewall", id.into())));
    ids
}
pub(super) fn changed(a: &Snapshot, b: &Snapshot) -> bool {
    slots()
        .iter()
        .any(|(pkg, id)| a.get(*pkg).and_then(|p| p.get(id)) != b.get(*pkg).and_then(|p| p.get(id)))
}
fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}
fn num(v: &Value) -> u16 {
    text(v).parse().unwrap_or_default()
}
fn list(v: &Value) -> Vec<String> {
    entries(v).into_iter().map(String::from).collect()
}

fn load(s: &Snapshot) -> Tunnel {
    let i = &s["network"][IFACE];
    let f = &s["firewall"];
    let mut peers = vec![];
    for n in 0..MAX {
        let Some(p) = s["network"].get(peer_id(n)) else {
            continue;
        };
        peers.push(Peer {
            description: text(&p["description"]),
            peer_key: text(&p["public_key"]),
            psk: text(&p["preshared_key"]),
            clear_psk: false,
            allowed_ips: list(&p["allowed_ips"]),
            route: p["route_allowed_ips"] == "1",
            host: text(&p["endpoint_host"]),
            port: num(&p["endpoint_port"]),
            keepalive: num(&p["persistent_keepalive"]),
        });
    }
    Tunnel {
        addresses: list(&i["addresses"]),
        private_key: text(&i["private_key"]),
        listen_port: num(&i["listen_port"]),
        mtu: i.get("mtu").map(num),
        automatic: i["auto"] == "1",
        inbound: f.get(RULE).is_some(),
        lan: f.get(LAN).is_some(),
        wan: f.get(WAN).is_some(),
        from_lan: f.get(BACK).is_some(),
        peers,
    }
}
fn rows(t: &Tunnel) -> Snapshot {
    let mut s = Snapshot::from([
        ("network".into(), json!({})),
        ("firewall".into(), json!({})),
    ]);
    let i = &mut s.get_mut("network").unwrap()[IFACE];
    *i = json!({".type":"interface","proto":"wireguard","sios_managed":"1","addresses":t.addresses,"private_key":t.private_key,"auto":if t.automatic{"1"}else{"0"},"listen_port":t.listen_port.to_string()});
    if let Some(m) = t.mtu {
        i["mtu"] = json!(m.to_string());
    }
    for (n, p) in t.peers.iter().enumerate() {
        let v = &mut s.get_mut("network").unwrap()[peer_id(n)];
        *v = json!({".type":PEER_TYPE,"sios_managed":"1","public_key":p.peer_key,"allowed_ips":p.allowed_ips,"route_allowed_ips":if p.route{"1"}else{"0"},"persistent_keepalive":p.keepalive.to_string()});
        if !p.host.is_empty() {
            v["endpoint_host"] = json!(p.host);
            v["endpoint_port"] = json!(p.port.to_string());
        }
        if !p.psk.is_empty() {
            v["preshared_key"] = json!(p.psk);
        }
        if !p.description.is_empty() {
            v["description"] = json!(p.description);
        }
    }
    let f = s.get_mut("firewall").unwrap();
    f[ZONE] = zone();
    if t.inbound {
        f[RULE] = json!({".type":"rule","sios_managed":"1","name":"Sios-WireGuard","src":"wan","proto":"udp","dest_port":t.listen_port.to_string(),"target":"ACCEPT","enabled":if t.automatic{"1"}else{"0"}});
    }
    for (id, on, src, dest) in [
        (LAN, t.lan, IFACE, "lan"),
        (WAN, t.wan, IFACE, "wan"),
        (BACK, t.from_lan, "lan", IFACE),
    ] {
        if on {
            f[id] = json!({".type":"forwarding","sios_managed":"1","src":src,"dest":dest,"enabled":if t.automatic{"1"}else{"0"}});
        }
    }
    s
}
fn stripped(s: &Snapshot) -> Snapshot {
    let mut base = s.clone();
    for (pkg, id) in slots() {
        if let Some(m) = base.get_mut(pkg).and_then(Value::as_object_mut) {
            m.remove(&id);
        }
    }
    base
}
pub(super) fn inspect(s: &Snapshot) -> Result<Value> {
    if s.get("network")
        .and_then(|n| n.get(IFACE))
        .and_then(|i| i.get("listen_port"))
        .is_none()
    {
        for (pkg, id) in slots() {
            if ![IFACE, PEER, ZONE].contains(&id.as_str())
                && s.get(pkg).and_then(|p| p.get(&id)).is_some()
            {
                return Err(collision());
            }
        }
        return legacy_inspect(s);
    }
    legacy_inspect(&stripped(s))?;
    let t = load(s);
    if changed(s, &rows(&t)) || !valid_key(&t.private_key) {
        return Err(collision());
    }
    let mut v = json!(t);
    v.as_object_mut().unwrap().remove("private_key");
    for p in v["peers"].as_array_mut().unwrap() {
        let key = p.as_object_mut().unwrap().remove("psk").unwrap();
        p["has_psk"] = json!(key != "");
    }
    v["configured"] = json!(true);
    Ok(v)
}

fn cidr(raw: &str) -> Result<(IpAddr, u8)> {
    let bad = || invalid("地址需要有效的 IPv4 或 IPv6 CIDR 前缀。");
    let (a, n) = raw.split_once('/').ok_or_else(bad)?;
    let ip: IpAddr = a.parse().map_err(|_| bad())?;
    let bits: u8 = n.parse().map_err(|_| bad())?;
    if bits > if ip.is_ipv4() { 32 } else { 128 } || format!("{ip}/{bits}") != raw {
        return Err(bad());
    }
    Ok((ip, bits))
}
fn contains(net: (IpAddr, u8), addr: IpAddr) -> bool {
    match (net.0, addr) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            (u32::from(a) ^ u32::from(b)).leading_zeros() >= net.1 as u32
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            (u128::from(a) ^ u128::from(b)).leading_zeros() >= net.1 as u32
        }
        _ => false,
    }
}
fn validate(t: &Tunnel, s: &Snapshot, routes: &str) -> Result<()> {
    if !valid_key(&t.private_key)
        || t.inbound && t.listen_port == 0
        || t.mtu.is_some_and(|m| !(1280..=9000).contains(&m))
        || !(1..=8).contains(&t.addresses.len())
        || t.peers.len() > MAX
    {
        return Err(invalid("请检查密钥、监听端口、MTU、隧道地址和对端数量。"));
    }
    let mut ips = HashSet::new();
    let mut prefixes = HashSet::new();
    let mut keys = HashSet::new();
    let mut routed = vec![];
    for a in &t.addresses {
        let (ip, bits) = cidr(a)?;
        if bits == 0
            || ip.is_unspecified()
            || ip.is_loopback()
            || ip.is_multicast()
            || !ips.insert(ip)
        {
            return Err(invalid("本机隧道地址无效或重复。"));
        }
        routed.push((ip, bits));
    }
    for p in &t.peers {
        if !valid_key(&p.peer_key)
            || !keys.insert(&p.peer_key)
            || !p.psk.is_empty() && !valid_key(&p.psk)
            || p.description.len() > 80
            || p.description.chars().any(char::is_control)
            || p.description.trim() != p.description
            || !(1..=32).contains(&p.allowed_ips.len())
        {
            return Err(invalid(
                "请检查对端名称、公钥、预共享密钥和允许的 IP，公钥不能重复。",
            ));
        }
        if p.host.is_empty() != (p.port == 0)
            || !p.host.is_empty()
                && !valid_endpoint_name(&p.host)
                && p.host.parse::<IpAddr>().is_err()
        {
            return Err(invalid("端点地址和端口需同时填写或同时留空。"));
        }
        for a in &p.allowed_ips {
            let (ip, n) = cidr(a)?;
            let canonical = match ip {
                IpAddr::V4(v) => u32::from(v).trailing_zeros() >= 32 - n as u32,
                IpAddr::V6(v) => u128::from(v).trailing_zeros() >= 128 - n as u32,
            };
            if !canonical || !prefixes.insert((ip, n)) {
                return Err(invalid("AllowedIPs 请填写网络地址，不能重复分配同一前缀。"));
            }
            if p.route {
                if n == 0 || ips.iter().any(|i| contains((ip, n), *i)) {
                    return Err(invalid(
                        "自动路由不能接管默认出口或覆盖本机隧道地址，请关闭该对端的自动路由。",
                    ));
                }
                routed.push((ip, n));
            }
        }
    }
    for &(ip, n) in &routed {
        if ip.is_ipv4() {
            let net = Net::parse(&format!("{ip}/{n}")).unwrap();
            check_ranges(s, [net, net], routes)?;
        } else if let IpAddr::V6(v) = ip {
            if n < 3 || v.is_multicast() || v.is_loopback() || v.is_unicast_link_local() {
                return Err(invalid("IPv6 隧道地址或路由范围无效。"));
            }
            for row in s["network"].as_object().ok_or_else(collision)?.values() {
                for field in ["ip6addr", "addresses", "allowed_ips", "target"] {
                    for old in entries(&row[field]) {
                        if let Ok(other) = cidr(old) {
                            if other.1 > 0 && (contains(other, ip) || contains((ip, n), other.0)) {
                                return Err(invalid("IPv6 路由与已有配置冲突。"));
                            }
                        }
                    }
                }
            }
        }
    }
    for p in &t.peers {
        if let Ok(ip) = p.host.parse::<IpAddr>() {
            check_endpoint(ip, &routed)?;
        }
    }
    Ok(())
}
fn check_endpoint(ip: IpAddr, nets: &[(IpAddr, u8)]) -> Result<()> {
    let ip = ip.to_canonical();
    if ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_loopback()
        || nets.iter().any(|n| contains(*n, ip))
    {
        return Err(invalid("对端地址不可用或将被路由回隧道。"));
    }
    Ok(())
}
pub(super) fn plan(
    s: &Snapshot,
    a: &Value,
    routes: &str,
    keygen: impl FnOnce() -> Result<String>,
) -> Result<Plan> {
    let state = inspect(s)?;
    let mut plan = Plan::default();
    let wanted = if a == &json!({"remove":true}) {
        plan.summary
            .push("移除 Sios 隧道、所有对端、密钥和关联的防火墙规则。".into());
        Snapshot::from([
            ("network".into(), json!({})),
            ("firewall".into(), json!({})),
        ])
    } else {
        let mut t: Tunnel = serde_json::from_value(a.clone())
            .map_err(|_| invalid("WireGuard 参数不完整，检查端口、保活间隔和 MTU。"))?;
        let old = load(s);
        if t.private_key.is_empty() {
            t.private_key = if state["configured"] == true {
                old.private_key
            } else {
                keygen()?
            };
        }
        for p in &mut t.peers {
            if p.clear_psk {
                p.psk.clear();
            } else if p.psk.is_empty() {
                if let Some(prev) = old.peers.iter().find(|q| q.peer_key == p.peer_key) {
                    p.psk = prev.psk.clone();
                }
            }
        }
        validate(&t, &stripped(s), routes)?;
        plan.summary.push(format!(
            "WireGuard · {} 个对端 · {} · UDP {}。",
            t.peers.len(),
            if t.automatic {
                "自动启动"
            } else {
                "仅保存，关闭隧道"
            },
            if t.listen_port == 0 {
                "动态端口".into()
            } else {
                t.listen_port.to_string()
            }
        ));
        if t.automatic {
            for (enabled, msg) in [
                (t.inbound, "允许 WAN 访问本机 WireGuard UDP 监听端口。"),
                (t.lan, "允许对端访问局域网。"),
                (t.wan, "允许对端经 WAN 上网。"),
                (t.from_lan, "允许局域网向隧道发起连接。"),
            ] {
                if enabled {
                    plan.summary.push(msg.into());
                }
            }
        }
        rows(&t)
    };
    for (pkg, id) in slots() {
        let old = s[pkg].get(&id);
        if let Some(next) = wanted[pkg].get(&id) {
            if let Some(map) = old.and_then(Value::as_object) {
                for key in map.keys() {
                    if next.get(key).is_none() {
                        plan.delete(pkg, &id, Some(key));
                    }
                }
            }
            put(&mut plan, s, pkg, &id, next.clone());
        } else if old.is_some() {
            plan.delete(pkg, &id, None);
        }
    }
    Ok(plan)
}
pub(super) fn check(s: &Snapshot, routes: &str) -> Result<()> {
    let t = load(s);
    validate(&t, &stripped(s), routes)?;
    if t.automatic && t.inbound {
        let existing = run(WG, &["show", "all", "listen-port"])?;
        let ours = existing.lines().any(|line| {
            let mut cols = line.split_whitespace();
            cols.next() == Some(IFACE)
                && cols.next().and_then(|n| n.parse::<u16>().ok()) == Some(t.listen_port)
        });
        if !ours {
            for family in ["/proc/net/udp", "/proc/net/udp6"] {
                if std::fs::read_to_string(family)
                    .unwrap_or_default()
                    .lines()
                    .filter_map(|l| l.split_whitespace().nth(1)?.rsplit_once(':'))
                    .any(|(_, p)| u16::from_str_radix(p, 16).ok() == Some(t.listen_port))
                {
                    return Err(invalid("该 UDP 监听端口已被占用，请更换端口。"));
                }
            }
        }
    }
    let key = public_key(&t.private_key).ok_or_else(|| invalid("无法计算本机公钥。"))?;
    let mut nets = vec![];
    for a in t.addresses.iter().chain(
        t.peers
            .iter()
            .filter(|p| p.route)
            .flat_map(|p| p.allowed_ips.iter()),
    ) {
        nets.push(cidr(a)?);
    }
    if nets.iter().any(|n| n.0.is_ipv6()) {
        for line in run("ip", &["-6", "route", "show", "table", "all"])?.lines() {
            let cols: Vec<_> = line.split_whitespace().collect();
            if cols.windows(2).any(|w| w == ["dev", IFACE]) {
                continue;
            }
            let Some(dst) = cols.iter().find(|v| v.contains(':')) else {
                continue;
            };
            if cols.first() == Some(&"default") {
                continue;
            }
            let raw = if dst.contains('/') {
                dst.to_string()
            } else {
                format!("{dst}/128")
            };
            if let Ok(net) = cidr(&raw) {
                if net.1 > 0
                    && nets
                        .iter()
                        .any(|&n| contains(n, net.0) || contains(net, n.0))
                {
                    return Err(invalid("隧道与当前 IPv6 路由重叠。"));
                }
            }
        }
    }
    for p in &t.peers {
        if p.peer_key == key {
            return Err(invalid("不能将本机公钥作为对端公钥。"));
        }
        if t.automatic && !p.host.is_empty() {
            let mut answers = (p.host.as_str(), p.port)
                .to_socket_addrs()
                .map_err(|_| pending("端点解析失败。"))?
                .peekable();
            if answers.peek().is_none() {
                return Err(pending("未解析到对端地址。"));
            }
            for a in answers {
                check_endpoint(a.ip(), &nets)?;
            }
        }
    }
    Ok(())
}
pub(super) fn backup(s: &Snapshot) -> Value {
    let mut t = load(s);
    for p in &mut t.peers {
        p.clear_psk = p.psk.is_empty();
    }
    json!(t)
}
pub(super) fn verify_dump(s: &Snapshot, key: &str, dump: &str, addr: &str) -> Result<bool> {
    let t = load(s);
    let err = || pending("WireGuard 本机地址、监听端口或对端配置尚未生效。");
    let mut lines = dump.lines();
    let head: Vec<_> = lines.next().ok_or_else(err)?.split_whitespace().collect();
    if head.get(1) != Some(&key)
        || t.listen_port != 0 && head.get(2).and_then(|v| v.parse().ok()) != Some(t.listen_port)
        || t.addresses
            .iter()
            .any(|a| !addr.split_whitespace().any(|v| v == a))
    {
        return Err(err());
    }
    let peers: Vec<Vec<_>> = lines.map(|l| l.split_whitespace().collect()).collect();
    if peers.len() != t.peers.len() {
        return Err(err());
    }
    for p in &t.peers {
        let row = peers
            .iter()
            .find(|r| r.len() == 8 && r[0] == p.peer_key)
            .ok_or_else(err)?;
        if row[1]
            != if p.psk.is_empty() {
                "(none)"
            } else {
                p.psk.as_str()
            }
            || row[7] != p.keepalive.to_string() && !(p.keepalive == 0 && row[7] == "off")
            || row[3].split(',').collect::<HashSet<_>>()
                != p.allowed_ips.iter().map(String::as_str).collect()
            || !p.host.is_empty() && row[2] == "(none)"
        {
            return Err(err());
        }
    }
    Ok(true)
}
#[cfg(test)]
mod tests {
    use super::*;
    fn key(c: char) -> String {
        format!("{}A=", c.to_string().repeat(42))
    }
    fn base() -> Snapshot {
        serde_json::from_value(json!({"network":{"lan":{".type":"interface","ipaddr":"192.168.17.1","netmask":"255.255.255.0"}},"firewall":{"other":{".type":"zone","name":"wan"}}})).unwrap()
    }
    fn args() -> Value {
        json!({"addresses":["10.7.0.1/24","fd42:7::1/64"],"listen_port":51820,"mtu":1420,"automatic":true,"inbound":true,"lan":true,"from_lan":false,"wan":false,"peers":[
 {"peer_key":key('B'),"description":"手机","allowed_ips":["10.7.0.2/32","fd42:7::2/128"],"route":true,"keepalive":0,"host":"","port":0,"psk":key('Q')},
 {"peer_key":key('C'),"description":"异地","allowed_ips":["10.7.0.3/32","10.8.0.0/24"],"route":true,"keepalive":25,"host":"vpn.example.com","port":51821,"psk":key('R')}]})
    }
    fn apply(s: &Snapshot, a: &Value) -> Result<Snapshot> {
        make_plan(s, a, "default dev wan", || Ok(key('K')))?.expected(s)
    }
    #[test]
    fn server_round_trip() {
        let s = apply(&base(), &args()).unwrap();
        let v = inspect(&s).unwrap();
        assert!(
            v["peers"][0]["has_psk"] == true
                && !v.to_string().contains(&key('K'))
                && !v.to_string().contains(&key('Q'))
        );
        assert!(s["network"][PEER].get("endpoint_host").is_none());
        assert_eq!(s["firewall"][RULE]["dest_port"], "51820");
        assert_eq!(s["firewall"][LAN]["dest"], "lan");
        assert!(s["firewall"].get(WAN).is_none());
        let restored = restore_profile(&base(), project(&s).unwrap(), "")
            .unwrap()
            .expected(&base())
            .unwrap();
        assert_eq!(s, restored);
        let mut a = args();
        a["peers"].as_array_mut().unwrap().remove(0);
        a["peers"][0]["psk"] = json!("");
        a["peers"][0]["host"] = json!("");
        a["peers"][0]["port"] = json!(0);
        a["inbound"] = json!(false);
        a["mtu"] = Value::Null;
        let s = apply(&s, &a).unwrap();
        assert_eq!(s["network"][PEER]["preshared_key"], key('R'));
        assert!(
            s["network"][PEER].get("endpoint_host").is_none() && s["firewall"].get(RULE).is_none()
        );
        assert_eq!(apply(&s, &json!({"remove":true})).unwrap(), base());
    }
    #[test]
    fn listening_without_handshake() {
        let mut a = args();
        a["peers"].as_array_mut().unwrap().pop();
        let s = apply(&base(), &a).unwrap();
        let dump = format!(
            "(hidden) local 51820 off\n{} {} (none) fd42:7::2/128,10.7.0.2/32 0 0 0 0",
            key('B'),
            key('Q')
        );
        let addr = "inet 10.7.0.1/24 inet6 fd42:7::1/64";
        assert!(verify_dump(&s, "local", &dump, addr).unwrap());
        assert!(verify_dump(&s, "local", &dump.replace("51820", "51821"), addr).is_err());
        a["automatic"] = json!(false);
        a["peers"] = json!([]);
        let draft = apply(&s, &a).unwrap();
        assert_eq!(draft["firewall"][RULE]["enabled"], "0");
        assert_eq!(inspect(&draft).unwrap()["peers"], json!([]));
    }
    #[test]
    fn collision_and_route_guards() {
        let mut s = base();
        s.get_mut("firewall").unwrap()[RULE] = json!({".type":"rule"});
        assert!(apply(&s, &args()).is_err());
        for prefix in [
            "10.7.0.2/32",
            "192.168.17.0/24",
            "10.7.0.1/32",
            "0.0.0.0/0",
            "::/0",
            "bad",
        ] {
            let mut a = args();
            a["peers"][1]["allowed_ips"] = json!([prefix]);
            assert!(apply(&base(), &a).is_err(), "{prefix}");
        }
        let mut a = args();
        a["peers"][1]["peer_key"] = json!(key('B'));
        assert!(apply(&base(), &a).is_err());
    }
}
