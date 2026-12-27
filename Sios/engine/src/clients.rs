use crate::platform::{Error, Result, run};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::net::IpAddr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

mod fingerprints;
mod names;

use fingerprints::Fingerprints;

pub fn observe_dhcp() -> std::io::Result<()> {
    fingerprints::collect_dhcp()
}

type Mac = [u8; 6];
type Address = (IpAddr, Mac);
pub(crate) type Labels = BTreeMap<String, String>;
const LABEL_FILE: &str = "/etc/sios-client-platforms.json";
const LABEL_LIMIT: usize = 256;
const ALIAS_FILE: &str = "/etc/sios-client-names.json";
pub(crate) const LABEL_REVISION_KEY: &str = "sios-client-platforms.json";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlatformLabel {
    mac: String,
    platform: String,
}

fn mac(raw: &str) -> Option<Mac> {
    let mut bytes = [0; 6];
    let mut parts = raw.split(':');
    for byte in &mut bytes {
        let part = parts.next().filter(|part| part.len() == 2)?;
        *byte = u8::from_str_radix(part, 16).ok()?;
    }
    (parts.next().is_none() && bytes[0] & 1 == 0 && bytes != [0; 6]).then_some(bytes)
}

fn address(row: &Value) -> Option<Address> {
    let ip = ["ip", "ipv4", "ipAddress"]
        .iter()
        .find_map(|key| row[*key].as_str().filter(|value| !value.is_empty()))?;
    Some((ip.parse().ok()?, mac(row["mac"].as_str()?)?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Neighbor {
    Failed,
    Idle,
    Reachable,
}

fn neighbors(rows: &Value, leases: &Leases) -> HashMap<Address, Neighbor> {
    let mut result = HashMap::new();
    for row in rows.as_array().into_iter().flatten() {
        let Some(ip) = row["dst"].as_str().and_then(|raw| raw.parse::<IpAddr>().ok()).filter(IpAddr::is_ipv4) else { continue };
        let has = |name: &str| row["state"] == name
            || row["state"].as_array().is_some_and(|states| states.iter().any(|state| state == name));
        let state = if has("REACHABLE") || has("PERMANENT") || has("NOARP") {
            Neighbor::Reachable
        } else if has("STALE") || has("DELAY") || has("PROBE") {
            Neighbor::Idle
        } else if has("FAILED") || has("INCOMPLETE") {
            Neighbor::Failed
        } else { continue };
        let addr = row["lladdr"].as_str().and_then(mac).or_else(|| {
            (state == Neighbor::Failed).then(|| leases.keys().find(|(address, _)| *address == ip).map(|(_, addr)| *addr)).flatten()
        });
        if let Some(addr) = addr {
            result.entry((ip, addr)).and_modify(|old: &mut Neighbor| *old = (*old).max(state)).or_insert(state);
        }
    }
    result
}

fn binding_matches(row: &Value, addr: Mac) -> bool {
    row["mac"].as_str().into_iter().chain(
        row["mac"].as_array().into_iter().flatten().filter_map(Value::as_str),
    ).flat_map(str::split_ascii_whitespace).filter_map(mac).any(|candidate| candidate == addr)
}

fn prefer_addresses(rows: &mut Vec<Value>, neighbors: &HashMap<Address, Neighbor>, leases: &Leases, bindings: &Value) {
    let mut known: HashMap<Mac, usize> = rows.iter().enumerate().filter_map(|(index, row)|
        Some((mac(row["mac"].as_str()?)?, index))).collect();
    for &(ip, addr) in neighbors.keys() {
        let index = *known.entry(addr).or_insert_with(|| {
            let index = rows.len();
            let mac = addr.map(|octet| format!("{octet:02x}")).join(":");
            rows.push(json!({"mac":mac,"source":"lan-arp-cache","ips":[]}));
            index
        });
        let row = &mut rows[index];
        if !row["ips"].is_array() {
            row["ips"] = json!(address(row).map(|(ip, _)| ip).into_iter().collect::<Vec<_>>());
        }
        row["ips"].as_array_mut().unwrap().push(json!(ip));
    }
    for row in rows {
        let Some(addr) = row["mac"].as_str().and_then(mac) else { continue };
        let mut ips = row["ips"].as_array().into_iter().flatten()
            .filter_map(|ip| ip.as_str()?.parse::<IpAddr>().ok())
            .chain(address(row).map(|(ip, _)| ip)).filter(IpAddr::is_ipv4).collect::<Vec<_>>();
        if row["source"] == "hostapd" {
            ips.extend(leases.keys().filter(|(ip, owner)| ip.is_ipv4() && *owner == addr).map(|(ip, _)| *ip));
        }
        ips.sort_unstable();
        ips.dedup();
        let bindings = bindings["values"].as_object().into_iter().flat_map(|rows| rows.values())
            .filter(|row| binding_matches(row, addr)).filter_map(|row| row["ip"].as_str()?.parse::<IpAddr>().ok())
            .collect::<HashSet<_>>();
        ips.sort_by_key(|ip| {
            let has_binding = bindings.contains(ip);
            let has_lease = leases.contains_key(&(*ip, addr));
            (neighbors.get(&(*ip, addr)) == Some(&Neighbor::Failed), std::cmp::Reverse((has_binding, has_lease, neighbors.get(&(*ip, addr)))), *ip)
        });
        if let Some(ip) = ips.first() {
            row["ip"] = json!(ip);
        }
        row["ips"] = json!(ips);
        if row["source"] == "lan-arp-cache" {
            let state = ips.iter().filter_map(|ip| neighbors.get(&(*ip, addr))).copied().max();
            if let Some(state) = state {
                row["online"] = json!(state != Neighbor::Failed);
                row["idle"] = json!(state == Neighbor::Idle);
            }
        }
        if let Some(expiry) = ips.iter().find_map(|ip| leases.get(&(*ip, addr)).map(|lease| lease.expiry)) {
            row["dhcpLeaseExpires"] = json!(expiry);
        }
    }
}

fn learned_ports(bytes: &[u8]) -> HashMap<Mac, Option<u16>> {
    let mut ports = HashMap::new();
    // Linux bridge brforward exports the 16-byte __fdb_entry layout. Skip
    // local entries and discard a MAC when different ports claim it.
    let (records, left) = bytes.as_chunks::<16>();
    if !left.is_empty() {
        return ports;
    }
    for row in records.iter().filter(|row| row[7] == 0) {
        let addr = <Mac>::try_from(&row[..6]).unwrap();
        let port = u16::from_le_bytes([row[6], row[12]]);
        ports
            .entry(addr)
            .and_modify(|previous| {
                if *previous != Some(port) {
                    *previous = None;
                }
            })
            .or_insert(Some(port));
    }
    ports
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UsbPeer {
    protocol: &'static str,
    mac: Mac,
}

fn gadget_host_mac(raw: &str) -> Option<Mac> {
    // The USB Ethernet function's configfs attribute can append a NUL.
    mac(raw.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace()))
}

fn usb_peers(gadget: &Path, controllers: &Path) -> HashMap<String, UsbPeer> {
    let Some(controller) = fs::read_to_string(gadget.join("UDC")).ok() else {
        return HashMap::new();
    };
    let controller = controller.trim();
    if !crate::platform::valid_ifname(controller)
        || !fs::read_to_string(controllers.join(controller).join("state"))
            .is_ok_and(|state| state.trim() == "configured")
    {
        return HashMap::new();
    }
    let mut peers = HashMap::new();
    for config in fs::read_dir(gadget.join("configs")).into_iter().flatten().flatten() {
        for function in fs::read_dir(config.path()).into_iter().flatten().flatten() {
            if !function.file_type().is_ok_and(|kind| kind.is_symlink()) {
                continue;
            }
            let Some(link) = fs::read_link(function.path()).ok() else { continue };
            let protocol = match link.file_name().and_then(|name| name.to_str())
                .and_then(|name| name.split_once('.')).map(|(kind, _)| kind)
            {
                Some("ncm") => "ncm",
                Some("ecm") => "ecm",
                Some("rndis") => "rndis",
                _ => continue,
            };
            let Some(iface) = fs::read_to_string(function.path().join("ifname")).ok() else { continue };
            let iface = iface.trim();
            if crate::platform::valid_ifname(iface)
                && let Ok(host) = fs::read_to_string(function.path().join("host_addr"))
                && let Some(mac) = gadget_host_mac(&host)
            {
                peers.insert(iface.to_owned(), UsbPeer { protocol, mac });
            }
        }
    }
    peers
}

fn port_media(net: &Path, bridge: &Path, usb: &HashMap<String, UsbPeer>)
    -> HashMap<u16, (&'static str, Option<UsbPeer>)> {
    let Ok(entries) = fs::read_dir(bridge.join("brif")) else {
        return HashMap::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let dev = net.join(entry.file_name());
            let number = fs::read_to_string(entry.path().join("port_no")).ok()?;
            let port = u16::from_str_radix(number.trim().strip_prefix("0x")?, 16).ok()?;
            if fs::read_to_string(dev.join("carrier")).ok()?.trim() != "1" {
                return None;
            }
            if dev.join("phy80211").exists() || dev.join("wireless").is_dir() {
                return Some((port, ("wifi", None)));
            }
            if let Some(peer) = entry.file_name().to_str().and_then(|name| usb.get(name)) {
                return Some((port, ("usb", Some(*peer))));
            }
            // Accept physical Ethernet and DSA ports, not tunnels, veth or USB
            // gadget interfaces. Wireless devices have already been excluded.
            (dev.join("device").exists()
                && fs::read_to_string(dev.join("type")).ok()?.trim() == "1")
                .then_some((port, ("wired", None)))
        })
        .collect()
}

fn read_bounded(path: &Path, cap: u64) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(cap + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= cap).then_some(bytes)
}

fn normalized_mac(raw: &str) -> Option<String> {
    mac(raw).map(|_| raw.to_ascii_lowercase())
}

fn label_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(Error::unavailable("设备标注")),
    };
    let mut bytes = Vec::new();
    file.take(64 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::unavailable("设备标注"))?;
    if bytes.len() > 64 * 1024 {
        return Err(Error::unavailable("设备标注"));
    }
    Ok(Some(bytes))
}

fn read_labels(path: &Path) -> Result<Labels> {
    label_bytes(path)?.map_or_else(
        || Ok(Labels::new()),
        |bytes| serde_json::from_slice(&bytes).map_err(|_| Error::unavailable("设备标注")),
    )
}

pub(crate) fn label_snapshot() -> Result<Option<Vec<u8>>> {
    label_bytes(Path::new(LABEL_FILE))
}

fn valid_platform(platform: &str) -> bool {
    matches!(
        platform,
        "windows" | "android" | "ios" | "ipados" | "macos" | "other"
    )
}

fn normalize_labels(entries: Vec<PlatformLabel>) -> Result<Labels> {
    let invalid = || {
        Error::new(
            "invalid_backup",
            "设备类型标注包含重复或无效的 MAC 地址、设备类型，或超过数量上限。",
        )
    };
    if entries.len() > LABEL_LIMIT {
        return Err(invalid());
    }
    let mut result = Labels::new();
    for entry in entries {
        let key = normalized_mac(&entry.mac).ok_or_else(invalid)?;
        if !valid_platform(&entry.platform) || result.insert(key, entry.platform).is_some() {
            return Err(invalid());
        }
    }
    Ok(result)
}

pub(crate) fn backup_labels() -> Result<Vec<PlatformLabel>> {
    let entries = read_labels(Path::new(LABEL_FILE))?
        .into_iter()
        .map(|(mac, platform)| PlatformLabel { mac, platform })
        .collect();
    Ok(normalize_labels(entries)?
        .into_iter()
        .map(|(mac, platform)| PlatformLabel { mac, platform })
        .collect())
}

pub(crate) fn restore_labels(entries: Vec<PlatformLabel>) -> Result<Option<Labels>> {
    let desired = normalize_labels(entries)?;
    Ok((read_labels(Path::new(LABEL_FILE))? != desired).then_some(desired))
}

pub(crate) fn labels_match(labels: &Labels) -> Result<bool> {
    Ok(&read_labels(Path::new(LABEL_FILE))? == labels)
}

fn update_label(labels: &mut Labels, raw: &str, platform: &str) -> Result<bool> {
    let key =
        normalized_mac(raw).ok_or_else(|| Error::new("invalid_input", "设备 MAC 地址无效。"))?;
    if platform == "auto" {
        return Ok(labels.remove(&key).is_some());
    }
    if !valid_platform(platform) {
        return Err(Error::new("invalid_input", "设备系统选项无效。"));
    }
    if labels.get(&key).is_some_and(|value| value == platform) {
        return Ok(false);
    }
    if labels.len() >= LABEL_LIMIT && !labels.contains_key(&key) {
        return Err(Error::new(
            "limit",
            "设备标注已达上限，请先移除一条旧标注。",
        ));
    }
    labels.insert(key, platform.to_owned());
    Ok(true)
}

fn label_lock() -> Result<File> {
    let unavailable = || Error::unavailable("设备标注");
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/lock/sios-client-platforms.lock")
        .map_err(|_| unavailable())?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(Error::new("busy", "设备标注正在保存，请稍后重试。"));
        }
    }
    Ok(lock)
}

fn write_labels(path: &Path, labels: &Labels) -> Result<()> {
    let unavailable = || Error::unavailable("设备标注");
    let mut output = serde_json::to_vec(labels).map_err(|_| unavailable())?;
    output.push(b'\n');
    let temporary = path.with_extension("json.tmp");
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&temporary).map_err(|_| unavailable())?;
    file.write_all(&output).map_err(|_| unavailable())?;
    file.sync_all().map_err(|_| unavailable())?;
    fs::rename(temporary, path).map_err(|_| unavailable())
}

pub(crate) fn apply_labels(labels: &Labels, expected: Option<&[u8]>) -> Result<()> {
    let _lock = label_lock()?;
    if label_snapshot()?.as_deref() != expected {
        return Err(Error::new(
            "conflict",
            "设备类型标注已变化，请重新检查备份。",
        ));
    }
    write_labels(Path::new(LABEL_FILE), labels)
}

pub fn set_platform(raw: &str, platform: &str) -> Result<Value> {
    let _guard = crate::config::lock()?;
    let _lock = label_lock()?;
    let path = Path::new(LABEL_FILE);
    let mut labels = read_labels(path)?;
    if update_label(&mut labels, raw, platform)? {
        write_labels(path, &labels)?;
    }
    Ok(json!({"platform":platform}))
}

pub fn set_alias(raw: &str, value: &str) -> Result<Value> {
    let addr = normalized_mac(raw).ok_or_else(|| Error::new("invalid_input", "设备 MAC 地址无效。"))?;
    let alias = names::panel_alias(value)?;
    let _guard = crate::config::lock()?;
    let _lock = label_lock()?;
    let path = Path::new(ALIAS_FILE);
    let mut aliases = read_labels(path)?;
    if alias.is_some() && aliases.len() >= LABEL_LIMIT && !aliases.contains_key(&addr) {
        return Err(Error::new("limit", "设备显示名称已达上限。"));
    }
    if aliases.get(&addr).map(String::as_str) != alias {
        if let Some(alias) = alias {
            aliases.insert(addr, alias.to_owned());
        } else {
            aliases.remove(&addr);
        }
        write_labels(path, &aliases)?;
    }
    Ok(json!({"alias":alias}))
}

type Leases = HashMap<Address, Lease>;
#[derive(Debug, PartialEq, Eq)]
struct Lease { expiry: u64, name: Option<String> }

fn client_name(raw: &str) -> Option<&str> {
    let name = raw.trim();
    (!name.is_empty()
        && name != "*"
        && name.len() <= 253
        && !name.chars().any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')))
    .then_some(name)
}

fn active_leases(text: &str, now: u64) -> Leases {
    let mut result = Leases::new();
    let mut owners = HashMap::new();
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some((expiry, addr, ip)) = (|| {
            Some((
                fields.next()?.parse::<u64>().ok()?,
                mac(fields.next()?)?,
                fields.next()?.parse::<IpAddr>().ok()?,
            ))
        })() else {
            continue;
        };
        if expiry != 0 && (now == 0 || expiry <= now) {
            continue;
        }
        let name = fields.next().and_then(client_name).map(str::to_owned);
        result.entry((ip, addr)).and_modify(|old| {
            if old.name != name { old.name = None; }
            old.expiry = if old.expiry == 0 || expiry == 0 { 0 } else { old.expiry.max(expiry) };
        }).or_insert(Lease { expiry, name });
        owners.entry(ip).and_modify(|old| {
            if *old != Some(addr) {
                *old = None;
            }
        }).or_insert(Some(addr));
    }
    result.retain(|(ip, addr), _| owners.get(ip) == Some(&Some(*addr)));
    result
}

fn static_name(bindings: &Value, mac: Mac, ip: Option<IpAddr>) -> Option<&str> {
    let mut names = bindings["values"].as_object()?.values().filter_map(|row| {
        if let Some(addr) = row["ip"].as_str().and_then(|raw| raw.parse::<IpAddr>().ok())
            && ip.is_some_and(|current| current != addr)
        {
            return None;
        }
        let bound = row["mac"].as_str().into_iter().chain(
            row["mac"].as_array().into_iter().flatten().filter_map(Value::as_str),
        ).flat_map(str::split_ascii_whitespace);
        let mut addresses = bound.filter_map(self::mac);
        if !addresses.any(|candidate| candidate == mac) {
            return None;
        }
        client_name(row["name"].as_str()?)
    });
    let name = names.next()?;
    names.all(|other| other == name).then_some(name)
}

fn enrich(
    rows: &mut [Value],
    ports: &HashMap<Mac, Option<u16>>,
    media: &HashMap<u16, (&'static str, Option<UsbPeer>)>,
    reachable: &HashSet<Address>,
    leases: &Leases,
    bindings: &Value,
    labels: &Labels,
    fingerprints: &Fingerprints,
) {
    for row in rows
        .iter_mut()
        .filter(|r| r.is_object() && r["stale"] != true)
    {
        let arp = row["source"] == "lan-arp-cache";
        let key = address(row);
        if arp {
            // ARP observes a peer IP/MAC, not its connection medium.
            let path = key
                .and_then(|(_, addr)| ports.get(&addr))
                .copied()
                .flatten()
                .and_then(|port| media.get(&port));
            row["connectionKind"] = json!(path.map_or("unknown", |(kind, _)| *kind));
            let usb = path.and_then(|(_, peer)| *peer);
            if let Some(peer) = usb {
                row["usbProtocol"] = json!(peer.protocol);
            }
            let upstream_state = ["online", "active", "connected"]
                .iter()
                .any(|key| !row[*key].is_null());
            if path.is_some() && !upstream_state && key.is_some_and(|key| {
                reachable.contains(&key) || usb.is_some_and(|peer| peer.mac == key.1)
            }) {
                row["online"] = json!(true);
            }
        }
        let name = row["name"].as_str().and_then(client_name).map(|name| (name, "reported"))
            .or_else(|| row["mac"].as_str().and_then(mac)
                .and_then(|mac| static_name(bindings, mac, key.map(|(ip, _)| ip))).map(|name| (name, "binding")))
            .or_else(|| row["hostname"].as_str().and_then(client_name).map(|name| (name, "reported")))
            .or_else(|| leases.get(&key?).and_then(|lease| lease.name.as_deref()).map(|name| (name, "dhcpv4")));
        if let Some((name, source)) = name {
            row["name"] = json!(name);
            row["nameSource"] = json!(source);
        } else {
            row.as_object_mut().unwrap().remove("name");
            row.as_object_mut().unwrap().remove("hostname");
        }
        if row["source"] == "hostapd"
            && let Some(model) = row["mac"].as_str().and_then(normalized_mac)
                .and_then(|mac| fingerprints.models.get(&mac))
        {
            row["deviceModel"] = json!(model);
        }
        let raw = row["mac"].as_str();
        let label = raw
            .and_then(normalized_mac)
            .and_then(|mac| labels.get(&mac));
        let lease = key.and_then(|key| leases.get(&key).map(|lease| (key, lease.name.as_deref())));
        if let Some(platform) = label {
            row["devicePlatform"] = json!(platform);
            row["devicePlatformSource"] = json!("manual");
        } else if let Some((platform, source)) = fingerprints.identify(raw, lease, row["online"] == true) {
            row["devicePlatform"] = json!(platform);
            row["devicePlatformSource"] = json!(source);
        }
    }
}

fn connected(row: &Value) -> bool {
    row["online"] == true && row["stale"] != true && matches!(
        (row["source"].as_str(), row["connectionKind"].as_str()),
        (Some("hostapd"), Some("wifi")) | (Some("lan-arp-cache"), Some("wired" | "usb"))
    )
}

#[test]
fn live_clients_need_a_current_link() {
    let mut r = json!({"online":true,"idle":true,"source":"lan-arp-cache","connectionKind":"unknown"});
    assert!(!connected(&r));
    r["connectionKind"] = json!("wifi");
    assert!(!connected(&r));
    r["source"] = json!("hostapd");
    assert!(connected(&r));
    r["source"] = json!("lan-arp-cache");
    for kind in ["wired", "usb"] {
        r["connectionKind"] = json!(kind);
        assert!(connected(&r));
    }
    r["online"] = json!(false);
    assert!(!connected(&r));
}

pub fn observed(lan: &Value, bridge: Option<&str>) -> Value {
    let mut devices = lan["devices"].clone();
    let Some(rows) = devices
        .as_array_mut()
        .filter(|rows| (crate::air6::firmware() || !rows.is_empty()) && lan["stale"] != true)
    else {
        return devices;
    };
    let mut ports = HashMap::new();
    let mut media = HashMap::new();
    let mut neighbour_rows = Value::Null;
    if (crate::air6::firmware() || rows.iter().any(|row| row["source"] == "lan-arp-cache"))
        && let Some(name) = bridge.filter(|n| {
            n.len() <= 15
                && n.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
                && n.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    {
        let net = Path::new("/sys/class/net");
        let device = net.join(name);
        if let Some(table) =
            read_bounded(&device.join("brforward"), 128 * 1024).filter(|table| !table.is_empty())
        {
            ports = learned_ports(&table);
            let usb = if crate::air6::firmware() {
                usb_peers(Path::new("/sys/kernel/config/usb_gadget/sios"), Path::new("/sys/class/udc"))
            } else {
                HashMap::new()
            };
            media = port_media(net, &device, &usb);
        }
        if let Ok(raw) = run("ip", &["-4", "-j", "neigh", "show", "dev", name]) {
            neighbour_rows = serde_json::from_str(&raw).unwrap_or(Value::Null);
        }
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let leases = read_bounded(Path::new("/tmp/dhcp.leases"), 128 * 1024)
        .and_then(|raw| String::from_utf8(raw).ok())
        .map(|text| active_leases(&text, now))
        .unwrap_or_default();
    let labels = read_labels(Path::new(LABEL_FILE)).unwrap_or_default();
    let fingerprints = Fingerprints::read(now);
    let bindings = if crate::air6::firmware() {
        crate::platform::call("uci", "get", json!({"config":"dhcp","type":"host"}))
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let neighbors = neighbors(&neighbour_rows, &leases);
    if crate::air6::firmware() && bridge == Some("br-lan") {
        prefer_addresses(rows, &neighbors, &leases, &bindings);
    }
    let neighbours = neighbors.iter().filter(|(_, state)| **state == Neighbor::Reachable)
        .map(|(key, _)| *key).collect();
    enrich(
        rows,
        &ports,
        &media,
        &neighbours,
        &leases,
        &bindings,
        &labels,
        &fingerprints,
    );
    if crate::air6::firmware() {
        rows.retain(connected);
    }
    if crate::air6::firmware() && bridge == Some("br-lan") {
        let aliases = read_labels(Path::new(ALIAS_FILE)).unwrap_or_default();
        let needs_name = |row: &Value| row.is_object() && row["stale"] != true
            && row["name"].is_null() && row["mac"].is_string();
        let ipv6 = rows.iter().any(needs_name).then(|| names::dhcpv6_names("br-lan", now)).unwrap_or_default();
        let mut local_hosts = None;
        for row in rows.iter_mut().filter(|row| row.is_object()) {
            let Some(addr) = row["mac"].as_str().and_then(normalized_mac) else { continue };
            if let Some(alias) = aliases.get(&addr).and_then(|name| names::panel_alias(name).ok().flatten()) {
                row["name"] = json!(alias);
                row["nameSource"] = json!("alias");
            } else if needs_name(row)
                && let Some(name) = mac(&addr).and_then(|mac| ipv6.get(&mac))
            {
                row["name"] = json!(name);
                row["nameSource"] = json!("dhcpv6");
            } else if needs_name(row) && row["online"] == true
                && let Some(key @ (IpAddr::V4(ip), _)) = address(row)
                && matches!(neighbors.get(&key), Some(Neighbor::Reachable | Neighbor::Idle))
                && let Some((owner, name)) = local_hosts.get_or_insert_with(|| names::mdns_names(now, &neighbors)).get(&ip)
                && *owner == key.1
            {
                row["name"] = json!(name);
                row["nameSource"] = json!("mdns");
            }
        }
    }
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aggregates_wired_neighbors_and_keeps_idle_online_with_the_correct_address() {
        let mac = "02:00:00:00:00:01";
        let leases = active_leases("500 02:00:00:00:00:01 192.0.2.10 test *\n500 02:00:00:00:00:02 192.0.2.20 test2 *", 200);
        let raw = json!([
            {"dst":"192.0.2.10","lladdr":mac,"state":["STALE"]},
            {"dst":"192.0.2.11","lladdr":mac,"state":"PROBE"},
            {"dst":"192.0.2.12","lladdr":mac,"state":["DELAY"]},
            {"dst":"192.0.2.20","state":["FAILED"]},
        ]);
        let mut rows = vec![json!({"source":"lan-arp-cache","mac":mac,"ip":"192.0.2.11"})];
        let neighbors = neighbors(&raw, &leases);
        prefer_addresses(&mut rows, &neighbors, &leases, &Value::Null);
        assert_eq!(rows[0]["ip"], "192.0.2.10");
        assert_eq!(rows[0]["ips"], json!(["192.0.2.10", "192.0.2.11", "192.0.2.12"]));
        assert_eq!(rows[0]["online"], true);
        assert_eq!(rows[0]["idle"], true);
        assert_eq!(rows[0]["dhcpLeaseExpires"], 500);
        assert_eq!(rows[1]["online"], false);
        let binding = json!({"values":{"host":{"mac":[mac],"ip":"192.0.2.12"}}});
        prefer_addresses(&mut rows, &neighbors, &leases, &binding);
        assert_eq!(rows[0]["ip"], "192.0.2.12");
        assert_eq!(rows[0]["dhcpLeaseExpires"], 500);
    }

    #[test]
    fn wifi_uses_the_current_lease_even_with_an_old_arp_address() {
        let leases = active_leases(concat!(
            "500 02:00:00:00:00:01 192.0.2.155 * *\n",
            "100 02:00:00:00:00:01 192.0.2.112 * *\n",
            "500 02:00:00:00:00:02 192.0.2.12 * *\n",
            "500 02:00:00:00:00:02 192.0.2.13 * *\n",
            "500 02:00:00:00:00:03 192.0.2.50 * *\n",
            "500 02:00:00:00:00:04 192.0.2.60 * *\n",
        ), 200);
        let mut rows = vec![
            json!({"mac":"02:00:00:00:00:01","ip":"192.0.2.112","source":"hostapd","online":true}),
            json!({"mac":"02:00:00:00:00:02","ip":"192.0.2.11","source":"hostapd","online":true}),
            json!({"mac":"02:00:00:00:00:03","source":"hostapd","online":true}),
            json!({"mac":"02:00:00:00:00:04","ip":"192.0.2.61","source":"lan-arp-cache"}),
        ];
        prefer_addresses(&mut rows, &HashMap::new(), &leases, &Value::Null);
        assert_eq!(rows[0]["ip"], "192.0.2.155");
        assert_eq!(rows[1]["ip"], "192.0.2.12");
        assert_eq!(rows[2]["ip"], "192.0.2.50");
        assert_eq!(rows[3]["ip"], "192.0.2.61");
    }

    #[test]
    fn usb_online_requires_the_current_gadget_peer_or_reachability() {
        let host = gadget_host_mac("02:00:00:00:00:01\0\n").unwrap();
        let other = mac("02:00:00:00:00:02").unwrap();
        let ports = HashMap::from([(host, Some(6)), (other, Some(6))]);
        let media = HashMap::from([(6, ("usb", Some(UsbPeer {protocol:"ncm", mac:host})))]);
        let mut rows = [
            json!({"mac":"02:00:00:00:00:01","ip":"192.0.2.10","source":"lan-arp-cache"}),
            json!({"mac":"02:00:00:00:00:02","ip":"192.0.2.20","source":"lan-arp-cache"}),
        ];
        enrich(
            &mut rows, &ports, &media, &HashSet::new(), &Leases::new(),
            &Value::Null, &Labels::new(), &Fingerprints::default(),
        );
        assert_eq!(rows[0]["connectionKind"], "usb");
        assert_eq!(rows[0]["usbProtocol"], "ncm");
        assert_eq!(rows[0]["online"], true);
        assert!(rows[1]["online"].is_null());
    }

    #[test]
    fn bridge_reachability_is_exact_and_does_not_promote_old_arp() {
        let addr = mac("00:11:22:33:44:55").unwrap();
        let mut entry = [0; 16];
        entry[..6].copy_from_slice(&addr);
        entry[6] = 1;
        entry[12] = 1;
        let ports = learned_ports(&entry);
        assert_eq!(ports[&addr], Some(257));
        let mut local = entry;
        local[7] = 1;
        assert!(learned_ports(&local).is_empty());
        let mut other = entry;
        other[6] = 2;
        assert_eq!(learned_ports(&[entry, other].concat())[&addr], None);
        let media = HashMap::from([(257, ("wired", None))]);
        let neighbours = neighbors(&json!([
            {"dst":"192.0.2.2","lladdr":"00:11:22:33:44:55","state":["REACHABLE"]},
            {"dst":"192.0.2.3","lladdr":"00:11:22:33:44:55","state":["STALE"]},
            {"dst":"192.0.2.5","lladdr":"00:11:22:33:44:56","state":["REACHABLE"]}
        ]), &Leases::new()).into_iter().filter_map(|(key, state)| (state == Neighbor::Reachable).then_some(key)).collect();
        let row =
            |ip| json!({"source":"lan-arp-cache","type":"有线","mac":"00:11:22:33:44:55","ip":ip});
        let mut offline = row("192.0.2.2");
        offline["online"] = json!(false);
        let mut rows = [
            row("192.0.2.2"),
            row("192.0.2.3"),
            row("192.0.2.5"),
            offline,
            json!({"source":"iwinfo-assoclist","stale":true}),
        ];
        enrich(
            &mut rows,
            &ports,
            &media,
            &neighbours,
            &Leases::new(),
            &Value::Null,
            &Labels::new(),
            &Fingerprints::default(),
        );
        assert_eq!(rows[0]["connectionKind"], "wired");
        assert_eq!(rows[0]["online"], true);
        assert!(rows[1]["online"].is_null() && rows[2]["online"].is_null());
        assert_eq!(rows[3]["online"], false);
        assert!(rows[4]["connectionKind"].is_null());
        enrich(
            &mut rows[1..2],
            &ports,
            &HashMap::new(),
            &neighbours,
            &Leases::new(),
            &Value::Null,
            &Labels::new(),
            &Fingerprints::default(),
        );
        assert_eq!(rows[1]["connectionKind"], "unknown");
    }

    #[test]
    fn leases_use_active_ip_mac_pairs_and_discard_conflicting_names() {
        let source = "120 00:11:22:33:44:55 192.0.2.2 iPhone *\n99 00:11:22:33:44:55 192.0.2.3 Android *\n120 00:11:22:33:44:55 192.0.2.4 iPad *\n120 00:11:22:33:44:55 192.0.2.4 Mac-mini *\n";
        let leases = active_leases(source, 100);
        let key = |ip: &str| (ip.parse().unwrap(), mac("00:11:22:33:44:55").unwrap());
        assert_eq!(leases, Leases::from([
            (key("192.0.2.2"), Lease { expiry:120, name:Some("iPhone".into()) }), (key("192.0.2.4"), Lease { expiry:120, name:None }),
        ]));
        let raw = format!("{source}120 00:11:22:33:44:56 192.0.2.2 replacement *\n");
        assert!(!active_leases(&raw, 100).contains_key(&key("192.0.2.2")));
    }

    #[test]
    fn configured_client_names_take_priority_over_a_matching_lease() {
        let address = "192.0.2.2";
        let mac = "02:00:00:aa:00:01";
        let mut rows = [
            json!({"ip":address,"mac":mac}),
            json!({"ip":address,"mac":mac,"name":"Manual"}),
            json!({"ip":"192.0.2.3","mac":mac}),
            json!({"ip":address,"mac":"02:00:00:aa:00:02","hostname":"*"}),
        ];
        let leases = active_leases("120 02:00:00:aa:00:01 192.0.2.2 DHCP *", 100);
        let bindings = json!({"values":{"cfg1":{"ip":address,"mac":[mac],"name":"Configured"}}});
        enrich(&mut rows, &HashMap::new(), &HashMap::new(), &HashSet::new(), &leases,
            &bindings, &Labels::new(), &Fingerprints::default());
        assert_eq!(rows[0]["name"], "Configured");
        assert_eq!(rows[1]["name"], "Manual");
        assert!(rows[2]["name"].is_null() && rows[3]["name"].is_null());
    }

    #[test]
    fn backup_labels_are_normalized_and_reject_invalid_input() {
        let entry = |mac: &str, platform: &str| PlatformLabel {
            mac: mac.into(),
            platform: platform.into(),
        };
        let upper = "02:00:00:AA:00:01";
        let lower = "02:00:00:aa:00:01";
        assert_eq!(
            normalize_labels(vec![entry(upper, "android")]).unwrap(),
            Labels::from([(lower.into(), "android".into())])
        );
        assert!(normalize_labels(Vec::new()).unwrap().is_empty());
        assert!(normalize_labels(vec![entry(upper, "android"), entry(lower, "ios")]).is_err());
        assert!(normalize_labels(vec![entry("01:00:00:aa:00:01", "macos")]).is_err());
        assert!(normalize_labels(vec![entry(lower, "auto")]).is_err());
        assert!(normalize_labels(vec![entry(lower, "router")]).is_err());
        let many = (0..=LABEL_LIMIT)
            .map(|i| {
                entry(
                    &format!("02:00:00:aa:{:02x}:{:02x}", i >> 8, i & 255),
                    "ios",
                )
            })
            .collect();
        assert!(normalize_labels(many).is_err());
    }

    #[test]
    fn manual_label_tracks_mac_and_overrides_automatic_results() {
        let mut labels = Labels::new();
        assert!(update_label(&mut labels, "02:00:00:AA:00:01", "android").unwrap());
        assert!(!update_label(&mut labels, "02:00:00:aa:00:01", "android").unwrap());
        assert!(update_label(&mut labels, "01:00:00:aa:00:01", "android").is_err());
        assert!(update_label(&mut labels, "02:00:00:aa:00:01", "router").is_err());
        let client = json!({"mac":"02:00:00:aa:00:01","ip":"192.0.2.4","hostname":"iPhone"});
        let mut rows = [client.clone()];
        let leases = active_leases("120 02:00:00:aa:00:01 192.0.2.4 iPhone *", 100);
        let empty = HashMap::new();
        let media = HashMap::new();
        let neighbours = HashSet::new();
        enrich(
            &mut rows,
            &empty,
            &media,
            &neighbours,
            &leases,
            &Value::Null,            &labels,
            &Fingerprints::default(),
        );
        assert_eq!(rows[0]["devicePlatform"], "android");
        assert_eq!(rows[0]["devicePlatformSource"], "manual");
        assert!(update_label(&mut labels, "02:00:00:AA:00:01", "auto").unwrap());
        rows = [client];
        enrich(
            &mut rows,
            &empty,
            &media,
            &neighbours,
            &leases,
            &Value::Null,            &labels,
            &Fingerprints::default(),
        );
        assert_eq!(rows[0]["hostname"], "iPhone");
        assert!(rows[0]["devicePlatform"].is_null());
        assert!(rows[0]["devicePlatformSource"].is_null());
    }
}
