//! Business-scoped router settings. No browser-supplied UCI names or commands.
use crate::{
    config::{self, Plan, Snapshot},
    platform::{Error, Result, call, valid_section},
    string,
};
use serde_json::{Value, json};
pub(crate) mod dhcp_runtime;
mod firewall_backup;
mod guest_backup;
mod local_dns;
pub(crate) use firewall_backup::{backup_firewall, firewall_rules_changed, restore_firewall};
mod firewall_runtime;
pub(crate) use firewall_runtime::verify_firewall;
pub(crate) use guest_backup::{backup_guest, guest_changed, restore_guest, verify_guest};
pub(crate) use local_dns::{
    backup_local_dns, dns_before_apply, local_dns_changed, restore_local_dns, verify_dns_client,
    verify_local_dns,
};
use std::{
    collections::BTreeSet,
    fs,
    net::{IpAddr, Ipv4Addr},
    path::Path,
};

fn invalid(message: &str) -> Error {
    Error::new("invalid_input", message)
}
fn unsupported(message: &str) -> Error {
    Error::new("unsupported", message)
}
fn option<'a>(row: &'a Value, key: &str) -> &'a str {
    row[key].as_str().unwrap_or("")
}
fn rows<'a>(
    s: &'a Snapshot,
    p: &str,
    kind: &'a str,
) -> impl Iterator<Item = (&'a String, &'a Value)> {
    s.get(p)
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(move |(_, v)| v[".type"] == kind)
}
fn package<'a>(s: &'a Snapshot, p: &str) -> Result<&'a Value> {
    s.get(p)
        .ok_or_else(|| unsupported("缺少必要的系统配置包。"))
}
fn integer(a: &Value, key: &str, min: u32, max: u32) -> Result<u32> {
    a[key]
        .as_str()
        .and_then(|v| v.parse::<u32>().ok())
        .or_else(|| a[key].as_u64().and_then(|v| v.try_into().ok()))
        .filter(|v| (*v >= min) && (*v <= max))
        .ok_or_else(|| invalid(&format!("{key} 须为 {min} 至 {max} 的整数。")))
}
fn ip(value: &str) -> Result<u32> {
    let value = value
        .parse::<Ipv4Addr>()
        .map_err(|_| invalid("请输入有效的 IPv4 地址。"))?;
    if value.is_unspecified()
        || value.is_loopback()
        || value.is_multicast()
        || value.is_broadcast()
        || value.octets()[0] == 0
        || value.octets()[0] >= 224
    {
        return Err(invalid("请输入单播 IPv4 地址。"));
    }
    Ok(value.into())
}
#[derive(Clone, Copy, Debug)]
struct Subnet {
    address: u32,
    mask: u32,
}
impl Subnet {
    fn new(address: &str, mask: &str) -> Result<Self> {
        let address = ip(address)?;
        let mask = mask
            .parse::<Ipv4Addr>()
            .map(u32::from)
            .map_err(|_| invalid("子网掩码无效。"))?;
        if !(1..=30).contains(&mask.leading_ones()) || mask.leading_ones() != mask.count_ones() {
            return Err(invalid("子网掩码须连续，前缀长度为 1 至 30。"));
        }
        let subnet = Self { address, mask };
        subnet.host(address)?;
        Ok(subnet)
    }
    fn host(&self, address: u32) -> Result<()> {
        if address & self.mask != self.address & self.mask
            || address & !self.mask == 0
            || address & !self.mask == !self.mask
        {
            return Err(invalid("地址须在子网内，且不能是网络地址或广播地址。"));
        }
        Ok(())
    }
    fn cidr(&self) -> String {
        format!(
            "{}/{}",
            Ipv4Addr::from(self.address),
            self.mask.leading_ones()
        )
    }
    fn overlaps(&self, other: Self) -> bool {
        self.address & (self.mask & other.mask) == other.address & (self.mask & other.mask)
    }
}
fn addresses(row: &Value) -> Result<Vec<Subnet>> {
    let items = match &row["ipaddr"] {
        Value::String(v) => vec![v.as_str()],
        Value::Array(v) => v.iter().filter_map(Value::as_str).collect(),
        Value::Null => vec![],
        _ => return Err(unsupported("无法解析现有接口地址。")),
    };
    items
        .into_iter()
        .map(|entry| {
            if let Some((a, p)) = entry.split_once('/') {
                let bits = p
                    .parse::<u32>()
                    .ok()
                    .filter(|p| (1..=30).contains(p))
                    .ok_or_else(|| unsupported("现有子网前缀不受支持。"))?;
                Subnet::new(a, &Ipv4Addr::from(u32::MAX << (32 - bits)).to_string())
            } else {
                Subnet::new(entry, option(row, "netmask"))
            }
        })
        .collect()
}
fn overlaps(s: &Snapshot, target: &str, new: Subnet) -> Result<()> {
    crate::wireguard::protect_local_subnet(s, new.address, new.mask)?;
    for (name, row) in rows(s, "network", "interface") {
        if name == target || name == "loopback" {
            continue;
        }
        for old in addresses(row)? {
            if new.overlaps(old) {
                return Err(invalid(&format!("子网与 {name} 接口重叠。")));
            }
        }
    }
    Ok(())
}
fn managed(row: &Value) -> bool {
    row["sios_managed"] == "1"
}
fn lease(value: &str) -> Result<()> {
    if value == "infinite" { return Ok(()); }
    let number = value.trim_end_matches(['m', 'h', 'd']);
    let unit = &value[number.len()..];
    if !matches!(unit, "m" | "h" | "d")
        || number
            .parse::<u32>()
            .ok()
            .filter(|v| *v > 0 && *v <= 10080)
            .is_none()
    {
        return Err(invalid("租期请填写正整数和 m、h 或 d，例如 12h。"));
    }
    Ok(())
}
fn label(value: &str) -> Result<()> {
    if value.is_empty() || value.len() > 64 || value.chars().any(char::is_control) {
        return Err(invalid("名称须为 1 至 64 字节，不能包含控制字符。"));
    }
    Ok(())
}
fn lan_subnet(s: &Snapshot) -> Result<Subnet> {
    let row = &package(s, "network")?["lan"];
    if row["proto"] != "static" || row["device"] != "br-lan" {
        return Err(unsupported("目前仅支持标准 br-lan 静态地址配置。"));
    }
    let addresses = addresses(row)?;
    if addresses.len() != 1 {
        return Err(unsupported(
            "LAN 有多个地址或地址未知，请先在 LuCI 中核对。",
        ));
    }
    Ok(addresses[0])
}
pub(crate) fn main_lan_cidr(s: &Snapshot) -> Result<String> {
    let lan = lan_subnet(s)?;
    Ok(format!(
        "{}/{}",
        Ipv4Addr::from(lan.address & lan.mask),
        lan.mask.count_ones()
    ))
}
pub(crate) fn main_lan_matches(s: &Snapshot, entry: &Value) -> bool {
    lan_subnet(s).is_ok_and(|lan| {
        entry["address"] == Ipv4Addr::from(lan.address).to_string()
            && entry["mask"].as_u64() == Some(u64::from(lan.mask.count_ones()))
    })
}
pub(crate) fn main_lan_client(s: &Snapshot, address: Ipv4Addr) -> Result<()> {
    let lan = lan_subnet(s)?;
    let ip = u32::from(address);
    lan.host(ip)?;
    if ip == lan.address {
        return Err(invalid("映射目的地不能为网关地址。"));
    }
    Ok(())
}
pub(crate) fn lan_dhcp(s: &Snapshot) -> Result<(&str, &Value)> {
    let mut found = rows(s, "dhcp", "dhcp").filter(|(_, v)| v["interface"] == "lan");
    let (id, row) = found
        .next()
        .ok_or_else(|| unsupported("没有找到 LAN DHCP 配置。"))?;
    if found.next().is_some() {
        return Err(unsupported("存在多个 LAN DHCP 配置，请先在 LuCI 中整理。"));
    }
    Ok((id, row))
}
fn lan_plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    lan_subnet(s)?;
    let (dhcp, _) = lan_dhcp(s)?;
    let subnet = Subnet::new(string(a, "ipaddr")?, string(a, "netmask")?)?;
    overlaps(s, "lan", subnet)?;
    let start = integer(a, "start", 1, u32::MAX)?;
    let limit = integer(a, "limit", 1, 65535)?;
    let end = start
        .checked_add(limit - 1)
        .ok_or_else(|| invalid("地址池超出子网。"))?;
    if end >= !subnet.mask
        || subnet.address & !subnet.mask >= start && subnet.address & !subnet.mask <= end
    {
        return Err(invalid("地址池不能包含网关、网络地址或广播地址。"));
    }
    lease(string(a, "leasetime")?)?;
    let mut seen = BTreeSet::new();
    for (_, host) in rows(s, "dhcp", "host") {
        if let Some(addr) = host["ip"].as_str().filter(|v| *v != "ignore") {
            let addr = ip(addr)?;
            subnet.host(addr)?;
            if addr == subnet.address || !seen.insert(addr) {
                return Err(invalid(
                    "已有静态绑定包含网关、重复地址或不在新子网内，请先调整绑定。",
                ));
            }
        }
    }
    let mut p = Plan::default();
    p.set("network", "lan", json!({"ipaddr":[subnet.cidr()]}));
    if s["network"]["lan"].get("netmask").is_some() {
        p.delete("network", "lan", Some("netmask"));
    }
    p.set("dhcp",dhcp,json!({"start":start.to_string(),"limit":limit.to_string(),"leasetime":string(a,"leasetime")?,"ignore":if a["enabled"]==false{"1"}else{"0"}}));
    p.management_address = Some(format!("http://{}/sios/", Ipv4Addr::from(subnet.address)));
    p.summary = vec![
        format!("LAN 地址：{}", subnet.cidr()),
        format!(
            "DHCP：起始偏移 {start}，{limit} 个地址，租期 {}",
            string(a, "leasetime")?
        ),
        "保留现有 IPv6 配置。地址改变后请重新连接到新的管理地址。".into(),
    ];
    Ok(p)
}
pub(crate) fn backup_lan(s: &Snapshot) -> Result<Option<crate::settings_backup::Lan>> {
    package(s, "network")?;
    if s["network"]["lan"]["proto"] != "static" {
        return Ok(None);
    }
    let subnet = lan_subnet(s)?;
    let (_, dhcp) = lan_dhcp(s)?;
    Ok(Some(crate::settings_backup::Lan {
        ipaddr: Ipv4Addr::from(subnet.address).to_string(),
        netmask: Ipv4Addr::from(subnet.mask).to_string(),
        start: string(dhcp, "start")?.into(),
        limit: string(dhcp, "limit")?.into(),
        leasetime: string(dhcp, "leasetime")?.into(),
        enabled: dhcp["ignore"] != "1",
    }))
}

fn managed_binding(row: &Value) -> bool {
    managed(row)
        && row.as_object().is_some_and(|v| {
            v.keys()
                .all(|k| matches!(k.as_str(), ".type" | "name" | "mac" | "ip" | "sios_managed"))
        })
}

pub(crate) fn backup_bindings(s: &Snapshot) -> Result<Vec<crate::settings_backup::Binding>> {
    let list: Vec<_> = rows(s, "dhcp", "host")
        .filter(|(_, row)| managed_binding(row))
        .collect();
    if list.len() > 64 {
        return Err(unsupported("Sios 静态地址绑定超过备份上限（64 项）。"));
    }
    list.into_iter()
        .map(|(_, row)| {
            let mac = binding_mac_tokens(&row["mac"]).join(" ");
            parse_binding_macs(&mac)?;
            Ok(crate::settings_backup::Binding {
                name: option(row, "name").into(),
                mac,
                ipaddr: string(row, "ip")?.into(),
            })
        })
        .collect()
}

pub(crate) fn restore_lan(
    s: &Snapshot,
    lan: Option<crate::settings_backup::Lan>,
    bindings: Option<Vec<crate::settings_backup::Binding>>,
) -> Result<Plan> {
    let mut plan = Plan::default();
    package(s, "network")?;
    package(s, "dhcp")?;
    if let Some(entries) = &bindings {
        if entries.len() > 64 {
            return Err(invalid("备份的静态地址绑定超过 64 项。"));
        }
        for (id, row) in rows(s, "dhcp", "host") {
            if valid_section(id) && managed_binding(row) {
                plan.delete("dhcp", id, None);
            }
        }
    }
    if let Some(lan) = lan {
        let target_address = lan.ipaddr.parse::<Ipv4Addr>().ok().map(u32::from);
        let current_address = lan_subnet(s)?.address;
        let next = lan_plan(&json!(lan), &plan.expected(s)?)?;
        if target_address != Some(current_address) {
            plan.management_address = next.management_address;
        }
        plan.changes.extend(next.changes);
        plan.summary.push("LAN 与 DHCP".into());
    }
    if let Some(entries) = bindings {
        plan.summary
            .push(format!("Sios 静态地址绑定：替换为 {} 项", entries.len()));
        let mut expected = plan.expected(s)?;
        for entry in entries {
            let next = binding_plan(
                &json!({"id":"","name":entry.name,"mac":entry.mac,"ipaddr":entry.ipaddr}),
                &expected,
            )?;
            expected = next.expected(&expected)?;
            plan.changes.extend(next.changes);
        }
    }
    Ok(plan)
}

fn binding_mac_tokens(value: &Value) -> Vec<&str> {
    match value {
        Value::String(words) => words.split_whitespace().collect(),
        Value::Array(values) => values
            .iter()
            .filter_map(Value::as_str)
            .flat_map(str::split_whitespace)
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_binding_macs(text: &str) -> Result<Vec<String>> {
    let mut macs = Vec::new();
    for token in text.split_ascii_whitespace() {
        let mac = token.to_ascii_lowercase();
        let octets: Vec<_> = mac.split(':').collect();
        if macs.len() == 8
            || octets.len() != 6
            || octets.iter().any(|o| o.len() != 2 || u8::from_str_radix(o, 16).is_err())
            || u8::from_str_radix(octets[0], 16).unwrap_or(1) & 1 != 0
            || mac == "00:00:00:00:00:00"
            || macs.contains(&mac)
        {
            return Err(invalid("请输入 1 到 8 个不同的单播 MAC 地址，用空格隔开。"));
        }
        macs.push(mac);
    }
    if macs.is_empty() {
        return Err(invalid("请输入设备的 MAC 地址。"));
    }
    Ok(macs)
}

fn binding_plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    let subnet = lan_subnet(s)?;
    let id = string(a, "id")?;
    if !id.is_empty() && (!valid_section(id) || s["dhcp"][id][".type"] != "host") {
        return Err(invalid("静态绑定不存在，请刷新。"));
    }
    let mut p = Plan::default();
    if !id.is_empty() {
        let row = &s["dhcp"][id];
        let simple = row.as_object().is_some_and(|fields| fields.keys().all(|key| {
            matches!(key.as_str(), ".type" | "name" | "mac" | "ip" | "sios_managed")
        }));
        if !simple {
            return Err(unsupported("此静态绑定含有额外的 DHCP 选项，已保留原配置。"));
        }
    }
    if a["remove"] == true {
        if id.is_empty() {
            return Err(invalid("请选择要删除的绑定。"));
        }
        p.delete("dhcp", id, None);
        p.summary.push(format!("删除静态地址绑定：{id}"));
        return Ok(p);
    }
    let name = string(a, "name")?;
    if !name.is_empty()
        && (name.len() > 63
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            || name.starts_with('-')
            || name.ends_with('-'))
    {
        return Err(invalid(
            "主机名只允许字母、数字和中间的连字符，最多 63 字节。",
        ));
    }
    let addr = ip(string(a, "ipaddr")?)?;
    subnet.host(addr)?;
    if addr == subnet.address {
        return Err(invalid("静态绑定不能占用网关地址。"));
    }
    let macs = parse_binding_macs(string(a, "mac")?)?;
    for (other, row) in rows(s, "dhcp", "host") {
        if other == id {
            continue;
        }
        if binding_mac_tokens(&row["mac"])
            .iter()
            .any(|other_mac| macs.iter().any(|mac| other_mac.eq_ignore_ascii_case(mac)))
            || row["ip"] == string(a, "ipaddr")?
        {
            return Err(invalid("MAC 或 IP 已有静态绑定。"));
        }
    }
    let mut values = json!({"mac":macs,"ip":string(a,"ipaddr")?,"sios_managed":"1"});
    if !name.is_empty() {
        values["name"] = json!(name);
    }
    if id.is_empty() {
        p.add(
            "dhcp",
            &format!("sios_host_{}", macs[0].replace(':', "")),
            "host",
            values,
        );
    } else {
        if name.is_empty() && s["dhcp"][id].get("name").is_some() {
            p.delete("dhcp", id, Some("name"));
        }
        p.set("dhcp", id, values);
    }
    p.summary = vec![format!("静态绑定：{} → {}", macs.join(" "), string(a, "ipaddr")?)];
    Ok(p)
}
fn upsert(
    p: &mut Plan,
    s: &Snapshot,
    package: &str,
    id: &str,
    kind: &str,
    values: Value,
) -> Result<()> {
    if s.get(package).and_then(|v| v.get(id)).is_some() {
        if !managed(&s[package][id]) || s[package][id][".type"] != kind {
            return Err(unsupported("所需配置名称已被其他服务占用。"));
        }
        p.set(package, id, values);
    } else {
        p.add(package, id, kind, values);
    }
    Ok(())
}
fn guest_supported() -> bool {
    Path::new("/sbin/fw4").exists()
        && fs::read_to_string("/lib/netifd/netifd-wireless.sh")
            .is_ok_and(|v| v.contains("bridge_isolate"))
}
pub(crate) fn guest_saved_password(row: &Value) -> Option<&str> {
    let key = option(row, "key");
    (managed(row)
        && row[".type"] == "wifi-iface"
        && row["network"] == "sios_guest"
        && row["mode"] == "ap"
        && row["encryption"] == "psk2"
        && (8..=63).contains(&key.len())
        && !key.chars().any(char::is_control))
    .then_some(key)
}
fn guest_plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    lan_subnet(s)?;
    let mut p = Plan::default();
    if a["enabled"] == false {
        for (id, row) in rows(s, "wireless", "wifi-iface")
            .filter(|(_, r)| managed(r) && r["network"] == "sios_guest")
        {
            p.set("wireless", id, json!({"disabled":"1"}));
            if row.get(crate::extra_links::PAUSED_AP).is_some() {
                p.delete("wireless", id, Some(crate::extra_links::PAUSED_AP));
            }
        }
        if managed(&s["network"]["sios_guest"]) {
            p.set("network", "sios_guest", json!({"disabled":"1"}));
        }
        p.summary.push("关闭 Sios 访客网络，保留隔离规则。".into());
        return Ok(p);
    }
    let ssid = string(a, "ssid")?;
    let key = string(a, "key")?;
    if ssid.is_empty() || ssid.len() > 32 || ssid.chars().any(char::is_control) {
        return Err(invalid("SSID 须为 1 至 32 字节。"));
    }
    let retain = key.is_empty();
    if !retain && (!(8..=63).contains(&key.len()) || key.chars().any(char::is_control)) {
        return Err(invalid("访客密码须为 8 至 63 字节。"));
    }
    let bands = a["bands"]
        .as_array()
        .ok_or_else(|| invalid("请选择访客频段。"))?;
    if bands.is_empty() || bands.len() > 2 {
        return Err(invalid("请选择 1 至 2 个可用频段。"));
    }
    let subnet = Subnet::new(string(a, "ipaddr")?, "255.255.255.0")?;
    overlaps(s, "sios_guest", subnet)?;
    if subnet.address & 255 != 1 {
        return Err(invalid("访客网关请使用独立 /24 子网的 .1 地址。"));
    }
    let uplinks: Vec<_> = rows(s, "firewall", "zone")
        .filter(|(_, r)| r["name"] == "wan")
        .collect();
    if uplinks.len() != 1 {
        return Err(unsupported(
            "未找到唯一的 wan 防火墙区域，请先在 LuCI 中核对。",
        ));
    }
    for (id, row) in rows(s, "firewall", "zone") {
        if row["name"] == "sios_guest" && id != "sios_guest_zone" {
            return Err(unsupported("访客区域名称已被其他配置使用。"));
        }
    }
    for (package, id, kind, values) in guest_backup::infrastructure(subnet, true) {
        upsert(&mut p, s, package, id, kind, values)?;
    }
    let mut selected = BTreeSet::new();
    for band in bands {
        let band = band
            .as_str()
            .filter(|b| matches!(*b, "2g" | "5g"))
            .ok_or_else(|| invalid("首批访客网络支持 2.4 GHz 和 5 GHz；6 GHz 加密尚未适配。"))?;
        if !selected.insert(band) {
            return Err(invalid("访客频段重复。"));
        }
        let radios: Vec<_> = rows(s, "wireless", "wifi-device")
            .filter(|(_, r)| r["band"] == band && r["disabled"] != "1")
            .collect();
        if radios.len() != 1 {
            return Err(unsupported("该频段没有唯一且已启用的无线设备。"));
        }
        let radio = radios[0].0;
        if crate::extra_links::reserved_radio(&s["wireless"], radio) {
            return Err(unsupported(
                "该频段正用于 Wi-Fi 中继。请选择其他访客频段，或先断开中继。",
            ));
        }
        let id = format!("sios_guest_{band}");
        let password = if retain {
            guest_saved_password(&s["wireless"][&id])
                .ok_or_else(|| invalid("首次开启所选频段时请输入访客密码。"))?
        } else {
            key
        };
        upsert(
            &mut p,
            s,
            "wireless",
            &id,
            "wifi-iface",
            json!({"device":radio,"mode":"ap","network":"sios_guest","ssid":ssid,"encryption":"psk2","key":password,"isolate":"1","bridge_isolate":"1","disabled":"0","sios_managed":"1"}),
        )?;
    }
    for band in ["2g", "5g", "6g"] {
        let id = format!("sios_guest_{band}");
        if !selected.contains(band)
            && managed(&s["wireless"][&id])
            && s["wireless"][&id][crate::extra_links::PAUSED_AP].is_null()
        {
            p.set("wireless", &id, json!({"disabled":"1"}));
        }
    }
    p.summary = vec![
        format!(
            "访客网络：{ssid}，{}",
            selected.into_iter().collect::<Vec<_>>().join(" / ")
        ),
        format!("独立子网：{}；DHCP 100–199，租期 4h", subnet.cidr()),
        "仅允许 IPv4 上网、DNS 和 DHCP；隔离主网、管理界面及访客客户端。".into(),
    ];
    Ok(p)
}
fn ports(value: &str) -> Result<(u16, u16)> {
    let (a, b) = value.split_once('-').unwrap_or((value, value));
    let a = a
        .parse::<u16>()
        .ok()
        .filter(|v| *v > 0)
        .ok_or_else(|| invalid("端口须为 1 至 65535。"))?;
    let b = b
        .parse::<u16>()
        .ok()
        .filter(|v| *v >= a)
        .ok_or_else(|| invalid("端口范围无效。"))?;
    Ok((a, b))
}
fn source(value: &str) -> Result<()> {
    let (addr, prefix) = value.split_once('/').unwrap_or((value, "32"));
    ip(addr)?;
    if prefix
        .parse::<u32>()
        .ok()
        .filter(|v| (1..=32).contains(v))
        .is_none()
    {
        return Err(invalid("来源须为明确的 IPv4 地址或 /1 至 /32 网段。"));
    }
    Ok(())
}
fn editable_rule(id: &str, row: &Value) -> bool {
    managed(row) && !id.starts_with("sios_guest_") && !crate::client_access::reserved(id, row)
}
fn firewall_plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    let id = string(a, "id")?;
    let kind = string(a, "kind")?;
    if !matches!(kind, "redirect" | "rule") {
        return Err(invalid("规则类型不受支持。"));
    }
    if !id.is_empty()
        && (!valid_section(id)
            || s["firewall"][id][".type"] != kind
            || !editable_rule(id, &s["firewall"][id]))
    {
        return Err(unsupported("此规则由其他服务管理，请在原页面编辑。"));
    }
    let mut p = Plan::default();
    if a["remove"] == true {
        if id.is_empty() {
            return Err(invalid("请选择规则。"));
        }
        p.delete("firewall", id, None);
        p.summary.push(format!("删除规则 {id}"));
        return Ok(p);
    }
    let name = string(a, "name")?;
    label(name)?;
    let proto = string(a, "proto")?;
    if !matches!(proto, "tcp" | "udp" | "tcp udp") {
        return Err(invalid("请选择 TCP 或 UDP。"));
    }
    let public = ports(string(a, "port")?)?;
    let src = string(a, "source")?;
    if kind == "rule" || !src.is_empty() {
        source(src)?;
    }
    if rows(s, "firewall", "zone")
        .filter(|(_, r)| r["name"] == "wan")
        .count()
        != 1
    {
        return Err(unsupported("需要唯一的 wan 防火墙区域。"));
    }
    let enabled = a["enabled"] != false;
    if enabled {
        for (other, row) in s["firewall"].as_object().into_iter().flatten() {
            if other == id
                || row["enabled"] == "0"
                || row["src"] != "wan"
                || !matches!(option(row, ".type"), "rule" | "redirect")
            {
                continue;
            }
            let existing = option(
                row,
                if row[".type"] == "redirect" {
                    "src_dport"
                } else {
                    "dest_port"
                },
            );
            let protocol = if let Some(list) = row["proto"].as_array() {
                list.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" ")
            } else {
                option(row, "proto").into()
            };
            if !protocol.is_empty()
                && protocol != "all"
                && !proto
                    .split_whitespace()
                    .any(|v| protocol.split_whitespace().any(|p| p == v))
            {
                continue;
            }
            if existing.is_empty()
                || existing
                    .split_whitespace()
                    .any(|v| ports(v).map_or(true, |(a, b)| a <= public.1 && b >= public.0))
            {
                return Err(invalid(&format!(
                    "端口与规则 {} 冲突，请先核对现有规则。",
                    option(row, "name")
                )));
            }
        }
    }
    let mut values = json!({"name":name,"src":"wan","proto":proto.split_whitespace().collect::<Vec<_>>(),"family":"ipv4","enabled":if enabled{"1"}else{"0"},"sios_managed":"1"});
    if kind == "redirect" {
        let target = ip(string(a, "ipaddr")?)?;
        let subnet = lan_subnet(s)?;
        subnet.host(target)?;
        if target == subnet.address {
            return Err(invalid("端口转发目标不能是路由器本身。"));
        }
        let internal = ports(string(a, "target_port")?)?;
        if public.1 - public.0 != internal.1 - internal.0 {
            return Err(invalid("内外端口范围长度须一致。"));
        }
        values["src_dport"] = json!(string(a, "port")?);
        values["dest"] = json!("lan");
        values["dest_ip"] = json!(string(a, "ipaddr")?);
        values["dest_port"] = json!(string(a, "target_port")?);
        values["target"] = json!("DNAT");
        values["reflection"] = json!("0");
    } else {
        values["dest_port"] = json!(string(a, "port")?);
        values["target"] = json!("ACCEPT");
    }
    if !src.is_empty() {
        values["src_ip"] = json!(src);
    }
    if id.is_empty() {
        let base = format!("sios_{}_{}", kind, public.0);
        let mut new_id = base.clone();
        for i in 1..=128 {
            if s["firewall"].get(&new_id).is_none() {
                break;
            }
            new_id = format!("{base}_{i}");
        }
        p.add("firewall", &new_id, kind, values);
    } else {
        if src.is_empty() && s["firewall"][id].get("src_ip").is_some() {
            p.delete("firewall", id, Some("src_ip"));
        }
        p.set("firewall", id, values);
    }
    p.summary = vec![
        format!(
            "{}：{name}，{proto} {}",
            if kind == "redirect" {
                "IPv4 端口转发"
            } else {
                "IPv4 入站规则"
            },
            string(a, "port")?
        ),
        format!(
            "来源：{}；{}",
            if src.is_empty() { "任意 IPv4" } else { src },
            if enabled { "启用" } else { "停用" }
        ),
    ];
    Ok(p)
}
fn dns_address(value: &str) -> Result<IpAddr> {
    match value.trim().parse::<IpAddr>() {
        Ok(IpAddr::V4(v)) if !v.is_link_local() => ip(&v.to_string()).map(|_| IpAddr::V4(v)),
        Ok(IpAddr::V6(v))
            if !v.is_unspecified()
                && !v.is_loopback()
                && !v.is_multicast()
                && !v.is_unicast_link_local()
                && v.to_ipv4_mapped().is_none() =>
        {
            Ok(IpAddr::V6(v))
        }
        _ => Err(invalid("请填写可直接访问的单播 IPv4 或 IPv6 DNS 地址。")),
    }
}

fn same_dns_address(value: &Value, address: IpAddr) -> bool {
    value
        .as_str()
        .and_then(|v| v.split('/').next())
        .and_then(|v| v.parse::<IpAddr>().ok())
        == Some(address)
}

fn local_dns_address(s: &Snapshot, running: &[Value], address: IpAddr) -> bool {
    rows(s, "network", "interface").any(|(_, row)| {
        ["ipaddr", "ip6addr"].iter().any(|field| {
            let value = &row[field];
            same_dns_address(value, address)
                || value
                    .as_array()
                    .is_some_and(|list| list.iter().any(|value| same_dns_address(value, address)))
        })
    }) || running.iter().any(|row| {
        ["ipv4-address", "ipv6-address", "ipv6-prefix-assignment"]
            .iter()
            .flat_map(|field| row[field].as_array().into_iter().flatten())
            .any(|value| {
                same_dns_address(&value["address"], address)
                    || same_dns_address(&value["local-address"]["address"], address)
            })
    })
}

fn dns_settings(s: &Snapshot) -> Result<(&str, bool, Vec<IpAddr>)> {
    let mut instances = rows(s, "dhcp", "dnsmasq");
    let (id, row) = instances
        .next()
        .ok_or_else(|| unsupported("未找到 dnsmasq 解析服务。"))?;
    if instances.next().is_some()
        || !valid_section(id)
        || [
            ("port", &["53"][..]),
            ("resolvfile", &["/tmp/resolv.conf.d/resolv.conf.auto"]),
            ("noresolv", &["0", "1"]),
        ]
        .iter()
        .any(|(name, allowed)| {
            row.get(name)
                .is_some_and(|v| !v.as_str().is_some_and(|v| allowed.contains(&v)))
        })
        || row["localuse"] == "0"
        || row["disabled"] == "1"
        || [
            "confdir",
            "serversfile",
            "conf-file",
            "resolv_files",
            "interface",
            "notinterface",
            "listen_address",
            "rev_server",
        ]
        .iter()
        .any(|name| row.get(name).is_some_and(|v| v != "0" && v != ""))
        || row.get("extraconftext").is_some_and(|v| {
            v != "0" && v != "" && !(crate::air6::firmware() && v == "script-on-renewal")
        })
    {
        return Err(unsupported(CUSTOM));
    }
    let manual = row["noresolv"] == "1";
    let servers: Vec<&str> = match &row["server"] {
        Value::Null => vec![],
        Value::String(v) => vec![v],
        Value::Array(v) => v
            .iter()
            .map(Value::as_str)
            .collect::<Option<_>>()
            .ok_or_else(|| unsupported(CUSTOM))?,
        _ => return Err(unsupported(CUSTOM)),
    };
    if manual && !(1..=3).contains(&servers.len()) || !manual && !servers.is_empty() {
        return Err(unsupported(CUSTOM));
    }
    let servers = servers
        .into_iter()
        .map(dns_address)
        .collect::<Result<Vec<_>>>()
        .map_err(|_| unsupported(CUSTOM))?;
    if servers
        .iter()
        .any(|&address| local_dns_address(s, &[], address))
        || servers.iter().collect::<BTreeSet<_>>().len() != servers.len()
    {
        return Err(unsupported(CUSTOM));
    }
    Ok((id, manual, servers))
}

const CUSTOM: &str = "当前 DNS 由自定义或第三方配置管理，Sios 不覆盖。";

pub(crate) fn backup_dns(s: &Snapshot) -> Option<crate::settings_backup::Dns> {
    let (id, manual, servers) = dns_settings(s).ok()?;
    dns_external_config(id).ok()?;
    Some(crate::settings_backup::Dns {
        mode: if manual { "manual" } else { "automatic" }.into(),
        servers,
    })
}

pub(crate) fn dns_changed(before: &Snapshot, after: &Snapshot) -> bool {
    rows(after, "dhcp", "dnsmasq").any(|(id, row)| {
        ["noresolv", "server"].iter().any(|key| {
            before
                .get("dhcp")
                .and_then(|v| v.get(id))
                .and_then(|v| v.get(*key))
                != row.get(*key)
        })
    })
}

fn safe_dns_config(text: &str) -> bool {
    text.lines().all(|raw| {
        let line = raw.trim();
        line.is_empty() || line.starts_with('#') || line.starts_with("log-facility=")
    })
}

fn dns_external_config(id: &str) -> Result<()> {
    use std::io::ErrorKind::NotFound;

    let instance = format!("/etc/dnsmasq.{id}.conf");
    let read = |path: &str| match fs::metadata(path) {
        Ok(meta) if meta.is_file() && meta.len() <= 64 * 1024 => fs::read_to_string(path)
            .map(Some)
            .map_err(|_| unsupported(CUSTOM)),
        Err(err) if err.kind() == NotFound => Ok(None),
        _ => Err(unsupported(CUSTOM)),
    };
    let text = match read(&instance)? {
        Some(text) => Some(text),
        None => read("/etc/dnsmasq.conf")?,
    };
    if text.is_some_and(|text| !safe_dns_config(&text)) {
        return Err(unsupported(CUSTOM));
    }
    // OpenWrt reads this drop-in directory in addition to the UCI-generated config.
    match fs::read_dir(format!("/tmp/dnsmasq.{id}.d")) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|_| unsupported(CUSTOM))?;
                if !crate::air6::firmware()
                    || entry.file_name() != "extraconfig.conf"
                    || !entry.file_type().is_ok_and(|kind| kind.is_file())
                    || read(entry.path().to_str().ok_or_else(|| unsupported(CUSTOM))?)?
                        .as_deref()
                        .map(str::trim_end)
                        != Some("script-on-renewal")
                {
                    return Err(unsupported(CUSTOM));
                }
            }
            Ok(())
        }
        Err(err) if err.kind() == NotFound => Ok(()),
        _ => Err(unsupported(CUSTOM)),
    }
}

fn dns_plan(a: &Value, s: &Snapshot, running: &[Value]) -> Result<Plan> {
    let (id, _, _) = dns_settings(s)?;
    let manual = match string(a, "mode")? {
        "automatic" => false,
        "manual" => true,
        _ => return Err(invalid("请选择自动或手动 DNS。")),
    };
    let mut p = Plan::default();
    if manual {
        let mut servers = Vec::new();
        for value in a["servers"]
            .as_array()
            .filter(|v| (1..=3).contains(&v.len()))
            .ok_or_else(|| invalid("手动模式需要 1 至 3 个 DNS 地址。"))?
        {
            let address = dns_address(value.as_str().unwrap_or(""))?;
            if local_dns_address(s, running, address) || servers.contains(&address) {
                return Err(invalid("DNS 地址不能重复，也不能指向本机接口。"));
            }
            servers.push(address);
        }
        p.set("dhcp", id, json!({"noresolv":"1","server":servers}));
        p.summary.push(format!(
            "手动 DNS：{}",
            servers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("、")
        ));
    } else {
        if s["dhcp"][id].get("noresolv").is_some() {
            p.delete("dhcp", id, Some("noresolv"));
        }
        if s["dhcp"][id].get("server").is_some() {
            p.delete("dhcp", id, Some("server"));
        }
        p.summary.push("自动使用系统提供的上游 DNS。".into());
    }
    p.summary
        .push("影响使用路由器解析域名的客户端；不会强制拦截客户端自选 DNS。".into());
    Ok(p)
}

pub fn plan(kind: &str, args: &Value, s: &Snapshot) -> Result<Plan> {
    let required: &[&str] = match kind {
        "port" if crate::air6::firmware() => &["network", "firewall"],
        "port" => &["network", "swrt_uplink"],
        "lan" | "binding" | "dns" | "local_dns" | "ipv6_wan" | "ipv6_lan" => &["network", "dhcp"],
        "guest" => &["network", "dhcp", "wireless", "firewall"],
        "firewall" => &["network", "firewall"],
        "client_access" => &["firewall"],
        _ => &[],
    };
    for p in required {
        package(s, p)?;
    }
    match kind {
        "lan" => lan_plan(args, s),
        "dhcp_lease" => {
            lan_subnet(s)?;
            let (id, dhcp) = lan_dhcp(s)?;
            if dhcp["ignore"] == "1" {
                return Err(unsupported("主 LAN 的 DHCP 服务已关闭。"));
            }
            let duration = string(args, "leasetime")?;
            lease(duration)?;
            let mut plan = Plan::default();
            plan.set("dhcp", id, json!({"leasetime":duration}));
            Ok(plan)
        }
        "modem_profile" => crate::modem::profile_plan(args, s),
        "repeater" | "usb_tether" | "usb_output" => crate::extra_links::plan(kind, args, s),
        "access_point" => crate::ap_mode::make_plan(
            s,
            string(args, "target")?,
            &crate::ap_mode::mac().unwrap_or_default(),
        ),
        "timezone" => crate::system_time::plan(args, s),
        "binding" => binding_plan(args, s),
        "multicast" => crate::multicast::plan(args, s),
        "iptv" => crate::iptv::plan(args, s),
        "lan_vlan" => crate::lan_vlan::plan(args, s),
        "client_access" if crate::client_access::installed() => crate::client_access::plan(args, s),
        "client_access" => Err(unsupported("需要 firewall4 与 nftables。")),
        "ipv6_wan" | "ipv6_lan" => crate::ipv6::plan(kind, args, s),
        "multiwan" => crate::multiwan::plan(args, s),
        "aggregation" => crate::multiwan::aggregate_plan(args, s),
        "sqm" => crate::sqm::plan(args, s),
        "flow_acceleration" => crate::flow_acceleration::plan(args, s),
        "upnp" => crate::upnp::plan(args, s),
        "ddns" => crate::ddns::plan(args, s),
        "wireguard" => crate::wireguard::plan(args, s),
        "local_dns" => local_dns::prepare(args, s),
        "dns" => {
            let (id, _, _) = dns_settings(s)?;
            dns_external_config(id)?;
            let running = if args["mode"] == "manual" {
                call("network.interface", "dump", json!({}))?
            } else {
                Value::Null
            };
            let interfaces = if args["mode"] == "manual" {
                running["interface"]
                    .as_array()
                    .ok_or_else(|| Error::unavailable("本机接口地址"))?
                    .as_slice()
            } else {
                &[]
            };
            dns_plan(args, s, interfaces)
        }
        "guest" => {
            if !guest_supported() {
                return Err(unsupported(
                    "设备缺少 firewall4 或无线桥端口隔离支持，不能安全创建访客网络。",
                ));
            }
            guest_plan(args, s)
        }
        "firewall" => {
            if !Path::new("/sbin/fw4").exists() {
                return Err(unsupported("需要 firewall4。"));
            }
            firewall_plan(args, s)
        }
        "wan" => {
            if args["protocol"] == "static" {
                let subnet = Subnet::new(string(args, "ipaddr")?, string(args, "netmask")?)?;
                overlaps(s, "wan", subnet)?;
            }
            crate::wired::plan(args, s)
        }
        "wifi" => crate::wireless::plan(args, package(s, "wireless")?),
        "wifi_power" => crate::wireless::power_plan(args, package(s, "wireless")?),
        "wifi_radio" => crate::wifi_radio::plan(args, package(s, "wireless")?),
        "port" if crate::air6::firmware() => crate::wired::air6_port_plan(args, s),
        "port" => {
            let mode = string(args, "mode")?;
            if mode != "wan" && s.get("network").is_some_and(crate::wan_vlan::uses_tag) {
                return Err(unsupported(
                    "WAN 正在使用 VLAN 或自定义设备，恢复未标记的物理 WAN 后才能切换网口角色。",
                ));
            }
            if !matches!(mode, "wan" | "lan" | "auto")
                || s.get("swrt_uplink").and_then(|v| v.get("main")).is_none()
            {
                return Err(unsupported("当前设备不支持该网口模式。"));
            }
            let mut p = Plan::default();
            p.set("swrt_uplink", "main", json!({"port_mode":mode}));
            p.summary.push(format!("WAN/LAN 网口工作方式：{mode}"));
            Ok(p)
        }
        _ => Err(invalid("未知配置业务。")),
    }
}

// Only the standard dnsmasq IPv4 lease source is supported. A missing/custom
// file or an unrecognized record must not turn into a verified empty list.
fn lease_records(text: Option<&str>, now: u64) -> (Vec<Value>, bool) {
    let mut result = Vec::new();
    let mut complete = text.is_some() && now != 0;
    for line in text
        .unwrap_or_default()
        .lines()
        .filter(|s| !s.trim().is_empty())
    {
        let mut fields = line.split_whitespace();
        if line.starts_with("duid ") {
            continue;
        }
        let (Some(expiry), Some(mac), Some(ipaddr), Some(name)) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            complete = false;
            continue;
        };
        let (Ok(end), Ok(ip)) = (expiry.parse::<u64>(), ipaddr.parse::<IpAddr>()) else {
            complete = false;
            continue;
        };
        if ip.is_ipv6() {
            continue;
        }
        if mac.len() != 17
            || !mac
                .split(':')
                .all(|v| v.len() == 2 && u8::from_str_radix(v, 16).is_ok())
        {
            complete = false;
            continue;
        }
        if now != 0 && (end == 0 || end > now) {
            result.push(json!({"expires":expiry,"mac":mac,"ipaddr":ipaddr,"name":name}));
        }
    }
    (result, complete)
}

fn default_lease_source(s: &Snapshot) -> bool {
    let mut instances = rows(s, "dhcp", "dnsmasq");
    instances
        .next()
        .is_some_and(|(_, v)| matches!(option(v, "leasefile"), "" | "/tmp/dhcp.leases"))
        && instances.next().is_none()
}

pub fn read(kind: &str, include_names: bool) -> Result<Value> {
    let scope = config::Scope::for_kind(kind);
    let initial_revision = config::revision_for(scope)?;
    let s = config::snapshot_for(scope, None)?;
    for p in match kind {
        "lan" | "dns" | "ipv6" => vec!["network", "dhcp"],
        "guest" => vec!["network", "wireless"],
        "firewall" | "client_access" => vec!["firewall"],
        _ => vec![],
    } {
        package(&s, p)?;
    }
    let revision = config::revision_for(scope)?;
    if initial_revision != revision {
        return Err(Error::new("conflict", "读取期间配置发生变化，请重新读取。"));
    }
    let mut data = match kind {
        "repeater" | "usb_tether" | "usb_output" => crate::extra_links::read(kind, &s)?,
        "client_access" => crate::client_access::read(&s)?,
        "multicast" => crate::multicast::read(&s),
        "iptv" => crate::iptv::read(&s),
        "lan_vlan" => crate::lan_vlan::read(&s),
        "ipv6" => crate::ipv6::read(&s),
        "multiwan" => crate::multiwan::read(&s),
        "aggregation" => crate::multiwan::aggregate_read(&s),
        "sqm" => crate::sqm::read(&s),
        "flow_acceleration" => crate::flow_acceleration::read(&s)?,
        "upnp" => crate::upnp::read(&s),
        "ddns" => crate::ddns::read(&s),
        "wireguard" => crate::wireguard::read(&s),
        "dns" => match dns_settings(&s).and_then(|(id, manual, servers)| {
            dns_external_config(id)?;
            Ok((id, manual, servers))
        }) {
            Ok((id, manual, servers)) => {
                json!({"supported":true,"mode":if manual{"manual"}else{"automatic"},"servers":servers,"local":local_dns::read(&s,id)})
            }
            Err(error) => json!({"supported":false,"reason":error.message()}),
        },
        "lan" => {
            let subnet = lan_subnet(&s)?;
            let (_, dhcp) = lan_dhcp(&s)?;
            let bindings: Vec<_> = rows(&s, "dhcp", "host")
                .map(|(id, v)| json!({"id":id,"name":v["name"],"mac":v["mac"],"ipaddr":v["ip"]}))
                .collect();
            let text = default_lease_source(&s)
                .then(|| fs::read_to_string("/tmp/dhcp.leases").ok())
                .flatten();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let (leases, leases_available) = lease_records(text.as_deref(), now);
            let mut data = json!({"ipaddr":Ipv4Addr::from(subnet.address).to_string(),"netmask":Ipv4Addr::from(subnet.mask).to_string(),"start":dhcp["start"],"limit":dhcp["limit"],"leasetime":dhcp["leasetime"],"enabled":dhcp["ignore"]!="1","bindings":bindings,"leases":leases,"leases_available":leases_available});
            if include_names {
                data["local_dns"] = match dns_settings(&s).and_then(|(id, _, _)| {
                    dns_external_config(id)?;
                    Ok(local_dns::read(&s, id))
                }) {
                    Ok(local) => local,
                    Err(error) => json!({"supported":false,"reason":error.message()}),
                };
            }
            data
        }
        "guest" => {
            let enabled_radios: Vec<_> = rows(&s, "wireless", "wifi-device")
                .filter(|(_, r)| r["disabled"] != "1" && matches!(option(r, "band"), "2g" | "5g"))
                .map(|(id, r)| {
                    (
                        r["band"].clone(),
                        crate::extra_links::reserved_radio(&s["wireless"], id),
                    )
                })
                .collect();
            let radios: Vec<_> = ["2g", "5g"]
                .into_iter()
                .filter(|band| {
                    enabled_radios.iter().filter(|(b, _)| b == band).count() == 1
                        && enabled_radios
                            .iter()
                            .any(|(b, reserved)| b == band && !reserved)
                })
                .collect();
            let reserved_bands: Vec<_> = enabled_radios
                .iter()
                .filter(|(_, reserved)| *reserved)
                .map(|(band, _)| band)
                .collect();
            let saved_bands: Vec<_> = ["2g", "5g"]
                .into_iter()
                .filter(|band| {
                    guest_saved_password(&s["wireless"][format!("sios_guest_{band}")]).is_some()
                })
                .collect();
            let aps: Vec<_> = rows(&s, "wireless", "wifi-iface")
                .filter(|(_, r)| managed(r) && r["network"] == "sios_guest")
                .collect();
            let selected: Vec<_> = aps
                .iter()
                .filter(|(_, r)| r["disabled"] != "1")
                .map(|(_, r)| s["wireless"][option(r, "device")]["band"].clone())
                .collect();
            let ssid = aps
                .first()
                .map(|(_, r)| r["ssid"].clone())
                .unwrap_or(json!("Sios Guest"));
            let ipaddr = addresses(&s["network"]["sios_guest"])?
                .first()
                .map(|s| Ipv4Addr::from(s.address).to_string())
                .unwrap_or("192.168.50.1".into());
            json!({"supported":guest_supported(),"reason":"需要 firewall4、mac80211 bridge_isolate 及独立 wan 区域。","available_bands":radios,"reserved_bands":reserved_bands,"password_bands":saved_bands,"bands":selected,"enabled":!selected.is_empty() || aps.iter().any(|(_, r)|r[crate::extra_links::PAUSED_AP].is_string()),"ssid":ssid,"ipaddr":ipaddr,"has_password":aps.iter().all(|(_,r)|guest_saved_password(r).is_some())&&!aps.is_empty()})
        }
        "firewall" => {
            let rules:Vec<_>=s["firewall"].as_object().into_iter().flatten().filter(|(_,r)|matches!(option(r,".type"),"rule"|"redirect")).map(|(id,r)|json!({"id":id,"kind":r[".type"],"name":r["name"],"managed":editable_rule(id,r),"proto":r["proto"],"source":r["src_ip"],"port":if r[".type"]=="redirect"{&r["src_dport"]}else{&r["dest_port"]},"ipaddr":r["dest_ip"],"target_port":r["dest_port"],"enabled":r["enabled"]!="0"})).collect();
            json!({"supported":Path::new("/sbin/fw4").exists(),"rules":rules})
        }
        _ => return Err(invalid("未知路由设置。")),
    };
    data["revision"] = json!(revision);
    Ok(data)
}
pub fn capabilities() -> Value {
    let rpc = call("uci", "configs", json!({})).is_ok();
    let lan = config::snapshot().and_then(|s| {
        lan_subnet(&s)?;
        lan_dhcp(&s)?;
        Ok(())
    });
    json!({"configuration":{"supported":rpc},"lan":lan.is_ok(),"lan_reason":lan.err(),"guest":guest_supported(),"firewall":Path::new("/sbin/fw4").exists(),"sqm_installed":crate::sqm::installed(),"upnp_installed":crate::upnp::installed(),"mwan3_installed":crate::multiwan::installed(),"ddns_installed":crate::ddns::installed(),"revision":config::revision().ok()})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Snapshot {
        serde_json::from_value(json!({"network":{"lan":{".type":"interface","proto":"static","device":"br-lan","ipaddr":["192.168.17.1/24"],"ip6assign":"60"},"wan":{".type":"interface","proto":"static","ipaddr":"10.0.0.2","netmask":"255.255.255.0"}},"dhcp":{"lan":{".type":"dhcp","interface":"lan","start":"100","limit":"100","leasetime":"12h"}}})).unwrap()
    }
    #[test]
    fn backup_rebuilds_bindings_without_overwriting_foreign_sections() {
        let mut source = fixture();
        source.get_mut("dhcp").unwrap()["cfgOldFirmware"] = json!({
            ".type":"host", "sios_managed":"1", "name":"printer",
            "mac":"02:00:00:00:00:01", "ip":"192.168.17.50"
        });
        let mut destination = fixture();
        let target = destination
            .get_mut("dhcp")
            .unwrap()
            .as_object_mut()
            .unwrap();
        let dhcp = target.remove("lan").unwrap();
        target.insert("different_dhcp_section".into(), dhcp);
        let foreign = json!({".type":"host","name":"third-party","mac":"02:00:00:00:00:02","ip":"192.168.17.51"});
        target.insert("foreign".into(), foreign.clone());
        let backup = backup_bindings(&source).unwrap();
        assert_eq!(backup.len(), 1);
        let applied = restore_lan(&destination, backup_lan(&source).unwrap(), Some(backup))
            .unwrap()
            .expected(&destination)
            .unwrap();
        assert_eq!(applied["dhcp"]["foreign"], foreign);
        assert_eq!(
            applied["dhcp"]["sios_host_020000000001"]["ip"],
            "192.168.17.50"
        );
        assert!(applied["dhcp"].get("cfgOldFirmware").is_none());
        assert_eq!(
            applied["dhcp"]["different_dhcp_section"]["leasetime"],
            "12h"
        );
        destination.get_mut("dhcp").unwrap()["foreign"]["ip"] = json!("192.168.17.50");
        assert!(restore_lan(&destination, None, Some(backup_bindings(&source).unwrap())).is_err());
    }
    pub(super) fn dns_fixture() -> Snapshot {
        let mut s = fixture();
        s.get_mut("dhcp").unwrap()["cfg123"] = json!({
            ".type":"dnsmasq","resolvfile":"/tmp/resolv.conf.d/resolv.conf.auto",
            "local":"/lan/","domain":"lan","rebind_protection":"1","nonwildcard":"1"
        });
        s
    }
    #[test]
    fn dns_manual_and_auto_preserve_other_configuration() {
        let s = dns_fixture();
        assert!(!dns_settings(&s).unwrap().1);
        let manual = dns_plan(
            &json!({"mode":"manual","servers":["192.0.2.53","2001:db8:0::53"]}),
            &s,
            &[],
        )
        .unwrap()
        .expected(&s)
        .unwrap();
        assert_eq!(
            manual["dhcp"]["cfg123"]["server"],
            json!(["192.0.2.53", "2001:db8::53"])
        );
        assert_eq!(manual["dhcp"]["cfg123"]["noresolv"], "1");
        assert!(dns_settings(&manual).unwrap().1);
        let automatic = dns_plan(&json!({"mode":"automatic"}), &manual, &[])
            .unwrap()
            .expected(&manual)
            .unwrap();
        assert_eq!(automatic, s);
    }
    #[test]
    fn dns_rejects_duplicate_local_and_nonliteral_addresses() {
        let s = dns_fixture();
        let runtime = [
            json!({"ipv4-address":[{"address":"192.0.2.100"}],"ipv6-prefix-assignment":[{"local-address":{"address":"2001:db8::1"}}]}),
        ];
        for servers in [
            json!([]),
            json!(["192.168.17.1"]),
            json!(["192.0.2.100"]),
            json!(["2001:db8::1"]),
            json!(["2001:db8::2", "2001:db8:0::2"]),
            json!(["::ffff:192.0.2.10"]),
            json!(["fe80::1"]),
            json!(["169.254.0.1"]),
            json!(["::1"]),
            json!(["127.0.0.1"]),
            json!(["dns.example"]),
            json!(["192.0.2.53#5353"]),
        ] {
            assert!(
                dns_plan(&json!({"mode":"manual","servers":servers}), &s, &runtime).is_err(),
                "{servers}"
            );
        }
    }
    #[test]
    fn dns_leaves_third_party_and_nonstandard_configuration_read_only() {
        for (key, value) in [
            ("server", json!(["/example.org/192.0.2.53"])),
            ("port", json!("5353")),
            ("resolvfile", json!("/tmp/vendor-resolvers")),
            ("confdir", json!("/etc/custom-dns")),
            ("noresolv", json!("1")),
            ("interface", json!(["lan"])),
        ] {
            let mut s = dns_fixture();
            s.get_mut("dhcp").unwrap()["cfg123"][key] = value;
            assert!(dns_settings(&s).is_err(), "{key}");
            assert!(dns_plan(&json!({"mode":"automatic"}), &s, &[]).is_err());
        }
        let mut s = dns_fixture();
        s.get_mut("dhcp").unwrap()["cfg456"] = json!({".type":"dnsmasq"});
        assert!(dns_settings(&s).is_err());
        assert!(safe_dns_config(
            "\n# OpenWrt\nlog-facility=/tmp/dnsmasq.log\n"
        ));
        for directive in [
            "server=192.0.2.53",
            "resolv-file=/tmp/other",
            "conf-dir=/etc/vendor",
        ] {
            assert!(!safe_dns_config(directive));
        }
    }
    #[test]
    fn lan_rejects_overlaps_gateway_pool_and_reserved_hosts() {
        let s = fixture();
        let mut a = json!({"ipaddr":"192.168.17.1","netmask":"255.255.255.0","start":"100","limit":"100","leasetime":"12h","enabled":true});
        assert!(lan_plan(&a, &s).is_ok());
        for (key, value) in [
            ("ipaddr", "10.0.0.1"),
            ("ipaddr", "192.168.17.100"),
            ("limit", "200"),
            ("netmask", "255.0.255.0"),
            ("leasetime", "0h"),
        ] {
            let old = a[key].clone();
            a[key] = json!(value);
            assert!(lan_plan(&a, &s).is_err(), "{key}");
            a[key] = old;
        }
    }
    #[test]
    fn lease_duration_plan_changes_only_the_lan_dhcp_duration() {
        let original = fixture();
        let plan = plan("dhcp_lease", &json!({"leasetime":"24h"}), &original).unwrap();
        let mut expected = original.clone();
        expected.get_mut("dhcp").unwrap()["lan"]["leasetime"] = json!("24h");
        assert_eq!(plan.expected(&original).unwrap(), expected);
        assert!(super::plan("dhcp_lease", &json!({"leasetime":"0h"}), &original).is_err());
    }

    #[test]
    fn lease_evidence_distinguishes_empty_missing_expired_and_partial() {
        assert_eq!(lease_records(None, 100), (vec![], false));
        assert_eq!(lease_records(Some(""), 100), (vec![], true));
        let text = "0 02:aa:bb:cc:dd:ee 192.0.2.3 one *\n100 02:aa:bb:cc:dd:ef 192.0.2.4 old *\n101 02:aa:bb:cc:dd:f0 192.0.2.5 two *";
        let (kept, complete) = lease_records(Some(text), 100);
        assert!(complete);
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[1]["name"], "two");
        let mixed = format!("{text}\nduid 00:01:02\n1000 42 2001:db8::1 v6 00:01:02");
        assert_eq!(lease_records(Some(&mixed), 100), (kept.clone(), true));
        for broken in [
            "truncated",
            "never 02:aa:bb:cc:dd:ee 192.0.2.3 a *",
            "1000 aa:bb x a *",
        ] {
            assert_eq!(
                lease_records(Some(&format!("{text}\n{broken}")), 100),
                (kept.clone(), false)
            );
        }
    }
    #[test]
    fn nonstandard_lease_sources_and_custom_hosts_are_not_assumed_editable() {
        let mut s = fixture();
        assert!(!default_lease_source(&s));
        s.get_mut("dhcp").unwrap()["dns"] =
            json!({".type":"dnsmasq","leasefile":"/tmp/dhcp.leases"});
        assert!(default_lease_source(&s));
        s.get_mut("dhcp").unwrap()["dns"]["leasefile"] = json!("/custom");
        assert!(!default_lease_source(&s));
        s.get_mut("dhcp").unwrap()["shared"] =
            json!({".type":"host","mac":["02:aa:bb:cc:dd:ee","02:aa:bb:cc:dd:ef"],"tag":"keep"});
        assert!(binding_plan(&json!({"id":"shared","remove":true}), &s).is_err());
        assert!(binding_plan(&json!({"id":"shared","ipaddr":"192.168.17.25","name":"ok","mac":"02:aa:bb:cc:dd:ee"}),&s).is_err());
    }
    #[test]
    fn shared_bindings_keep_all_macs_in_backups() {
        let s = fixture();
        let input = json!({"id":"","ipaddr":"192.168.17.25","name":"","mac":"02:aa:bb:cc:dd:ee 02:aa:bb:cc:dd:ef"});
        let expected = binding_plan(&input, &s).unwrap().expected(&s).unwrap();
        let backup = backup_bindings(&expected).unwrap();
        assert_eq!(backup.len(), 1);
        assert_eq!(backup[0].mac, input["mac"]);
        let restored = restore_lan(&s, None, Some(backup)).unwrap().expected(&s).unwrap();
        assert_eq!(expected, restored);
        let mut duplicate = input;
        duplicate["mac"] = json!("02:aa:bb:cc:dd:ef 02:aa:bb:cc:dd:ef");
        assert!(binding_plan(&duplicate, &s).is_err());
    }
    #[test]
    fn bindings_validate_mac_and_duplicate_addresses() {
        let mut s = fixture();
        let mut a =
            json!({"id":"","mac":"02:11:22:33:44:55","ipaddr":"192.168.17.20","name":"phone"});
        assert!(binding_plan(&a, &s).is_ok());
        a["mac"] = json!("01:11:22:33:44:55");
        assert!(binding_plan(&a, &s).is_err());
        a["mac"] = json!("02:11:22:33:44:55");
        s.get_mut("dhcp").unwrap()["other"] =
            json!({".type":"host","ip":"192.168.17.20","mac":"02:aa:bb:cc:dd:ee"});
        assert!(binding_plan(&a, &s).is_err());
    }
    #[test]
    fn explicit_source_and_port_ranges() {
        assert!(source("0.0.0.0/0").is_err());
        assert!(source("198.51.100.0/24").is_ok());
        assert!(source("::/0").is_err());
        assert_eq!(ports("80-90").unwrap(), (80, 90));
        for v in ["0", "65536", "90-80", "80;reboot"] {
            assert!(ports(v).is_err());
        }
    }
    pub(super) fn full_fixture() -> Snapshot {
        let mut s = fixture();
        s.insert("wireless".into(),json!({"radio0":{".type":"wifi-device","band":"2g"},"radio1":{".type":"wifi-device","band":"5g"},"main":{".type":"wifi-iface","network":"lan","ssid":"Keep me","key":"private"}}));
        s.insert("firewall".into(),json!({"wan":{".type":"zone","name":"wan","network":["wan","wwan"],"masq":"1"},"openclash":{".type":"include","path":"/var/etc/openclash.include"}}));
        s
    }
    #[test]
    fn guest_reuses_only_credentials_saved_for_each_chosen_band() {
        let s = full_fixture();
        let args = json!({"enabled":true,"bands":["2g"],"ssid":"Guest","key":"fixture-pass","ipaddr":"192.168.55.1"});
        let after = guest_plan(&args, &s).unwrap().expected(&s).unwrap();
        let mut keep = args;
        keep["key"] = json!("");
        assert!(guest_plan(&keep, &after).is_ok());
        keep["bands"] = json!(["2g", "5g"]);
        assert!(guest_plan(&keep, &after).is_err());
        let mut row = after["wireless"]["sios_guest_2g"].clone();
        row["encryption"] = json!("none");
        assert!(guest_saved_password(&row).is_none());
        row["encryption"] = json!("psk2");
        row["sios_managed"] = json!("0");
        assert!(guest_saved_password(&row).is_none());
    }
    #[test]
    fn guest_isolates_both_bands_and_preserves_foreign_configuration() {
        let s = full_fixture();
        let args = json!({"enabled":true,"ssid":"Guest","key":"test-password","bands":["2g","5g"],"ipaddr":"192.168.50.1"});
        let plan = guest_plan(&args, &s).unwrap();
        let after = plan.expected(&s).unwrap();
        for band in ["2g", "5g"] {
            let row = &after["wireless"][format!("sios_guest_{band}")];
            assert_eq!(row["isolate"], "1");
            assert_eq!(row["bridge_isolate"], "1");
            assert_eq!(row["network"], "sios_guest");
        }
        assert_eq!(after["firewall"]["sios_guest_zone"]["input"], "REJECT");
        assert_eq!(after["firewall"]["sios_guest_zone"]["forward"], "REJECT");
        assert_eq!(after["firewall"]["sios_guest_internet"]["family"], "ipv4");
        assert_eq!(after["firewall"]["sios_guest_internet"]["dest"], "wan");
        assert_eq!(after["network"]["sios_guest_bridge"]["ipv6"], "0");
        assert_eq!(after["dhcp"]["sios_guest"]["ra"], "disabled");
        assert_eq!(after["dhcp"]["sios_guest"]["dhcpv6"], "disabled");
        assert_eq!(after["firewall"]["openclash"], s["firewall"]["openclash"]);
        assert_eq!(after["wireless"]["main"], s["wireless"]["main"]);
        let mut overlap = args.clone();
        overlap["ipaddr"] = json!("192.168.17.1");
        assert!(guest_plan(&overlap, &s).is_err());
        let mut missing = args.clone();
        missing["bands"] = json!(["6g"]);
        assert!(guest_plan(&missing, &s).is_err());
    }
    #[test]
    fn guest_cannot_overwrite_existing_service_sections() {
        let mut s = full_fixture();
        s.get_mut("network").unwrap()["sios_guest"] = json!({".type":"interface","proto":"static","ipaddr":"192.168.50.1","netmask":"255.255.255.0"});
        assert!(guest_plan(&json!({"enabled":true,"ssid":"Guest","key":"test-password","bands":["2g"],"ipaddr":"192.168.50.1"}),&s).is_err());
    }
    #[test]
    fn firewall_requires_limited_source_and_detects_cross_rule_conflicts() {
        let mut s = full_fixture();
        let mut a = json!({"id":"","kind":"rule","name":"admin","proto":"tcp","port":"8443","source":"198.51.100.1/32","enabled":true});
        assert!(firewall_plan(&a, &s).is_ok());
        a["source"] = json!("");
        assert!(firewall_plan(&a, &s).is_err());
        a["source"] = json!("198.51.100.1/32");
        s.get_mut("firewall").unwrap()["foreign"] = json!({".type":"redirect","src":"wan","src_dport":"8400-8500","proto":"tcp","name":"existing"});
        assert!(firewall_plan(&a, &s).is_err());
        a["proto"] = json!("udp");
        assert!(firewall_plan(&a, &s).is_ok());
        a["id"] = json!("foreign");
        a["kind"] = json!("redirect");
        a["remove"] = json!(true);
        assert!(firewall_plan(&a, &s).is_err());
    }
    #[test]
    fn dedicated_firewall_policies_cannot_be_edited_by_id() {
        let mut s = full_fixture();
        for (id, owner) in [
            ("sios_client_020000000001", ""),
            ("renamed", "client_access"),
            ("sios_guest_internet", ""),
        ] {
            let row = json!({".type":"rule","sios_managed":"1","sios_owner":owner});
            s.get_mut("firewall").unwrap()[id] = row.clone();
            assert!(!editable_rule(id, &row));
            assert!(firewall_plan(&json!({"id":id,"kind":"rule","remove":true}), &s).is_err());
        }
    }
}
