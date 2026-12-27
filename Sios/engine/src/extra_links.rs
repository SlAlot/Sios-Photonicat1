//! Routed Wi-Fi STA and phone tethering; optional USB LAN gadget output.
mod radio;
mod repeater;
mod repeater_backup;
mod usb_backup;
pub(crate) use radio::{PAUSED_AP, band_label, reserved_radio};
pub(crate) use repeater::{RepeaterStatus, repeater_overview, repeater_status};
pub(crate) use repeater_backup::{
    RepeaterBackup, backup_repeater, before_repeater_restore, repeater_changed,
    repeater_membership_changes, restore_repeater, unreserve_ap_settings, verify_repeater_restore,
};
pub(crate) use usb_backup::{
    UsbTetherBackup, backup_usb_tether, restore_usb_tether, usb_tether_changed,
    usb_tether_membership_changes, verify_usb_tether_restore,
};

use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, call, run, valid_ifname, valid_section},
    string,
};
use serde_json::{Value, json};
use std::{fs, path::Path};
const WIFI: &str = "sios_sta";
const USB: &str = "sios_usb";
const OUTPUT: &str = "sios_usb_lan";
const POLICY: &str = "swrt_failover";
fn err(s: &str) -> Error {
    Error::new("unsupported", s)
}
fn invalid(s: &str) -> Error {
    Error::new("invalid_input", s)
}
fn net(k: &str) -> &'static str {
    match k {
        "repeater" => WIFI,
        "usb_tether" => USB,
        _ => OUTPUT,
    }
}
fn table<'a>(s: &'a Snapshot, p: &str) -> Result<&'a serde_json::Map<String, Value>> {
    s.get(p)
        .and_then(Value::as_object)
        .ok_or_else(|| err("设备缺少必要的网络配置。"))
}
fn list(v: &Value) -> Result<Vec<String>> {
    if let Some(s) = v.as_str() {
        return Ok(vec![s.to_owned()]);
    }
    v.as_array()
        .and_then(|a| a.iter().map(|v| v.as_str().map(str::to_owned)).collect())
        .ok_or_else(|| err("配置列表格式不受支持。"))
}
pub(crate) fn usb_enabled(kind: &str, board: &str) -> bool {
    let target = match kind {
        "usb_tether" => option_env!("SIOS_USB_HOST_BOARD"),
        "usb_output" => option_env!("SIOS_USB_DEVICE_BOARD"),
        _ => None,
    };
    !board.is_empty()
        && board != "nradio,wt9106"
        && target == Some(board)
        && matches!(
            (
                kind,
                cfg!(feature = "usb-tether"),
                cfg!(feature = "usb-output")
            ),
            ("usb_tether", true, _) | ("usb_output", _, true)
        )
}
#[cfg(feature = "usb-output")]
pub(crate) fn usb_output_profile(board: &str) -> Option<(String, String, String)> {
    let exact = option_env!("SIOS_USB_DEVICE_BOARD")?;
    let udc = option_env!("SIOS_USB_DEVICE_UDC")?;
    let vid = option_env!("SIOS_USB_DEVICE_VID")?;
    let pid = option_env!("SIOS_USB_DEVICE_PID")?;
    let valid = |v: &str| {
        !v.is_empty()
            && v.len() <= 64
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    };
    let hex = |v: &str| {
        let h = v
            .strip_prefix("0x")
            .or_else(|| v.strip_prefix("0X"))
            .unwrap_or(v);
        (1..=4).contains(&h.len())
            && h.bytes().all(|b| b.is_ascii_hexdigit())
            && u16::from_str_radix(h, 16).is_ok_and(|x| x != 0)
    };
    if exact != board || !usb_enabled("usb_output", board) || !valid(udc) || !hex(vid) || !hex(pid)
    {
        return None;
    }
    Some((
        udc.into(),
        vid.to_ascii_lowercase(),
        pid.to_ascii_lowercase(),
    ))
}
pub fn features(board: &str) -> Value {
    json!({"repeater":Path::new("/usr/sbin/wpa_supplicant").exists()&&Path::new("/usr/sbin/iw").exists(),"usb_tether":usb_enabled("usb_tether",board),"usb_output":usb_enabled("usb_output",board)})
}
fn gate(kind: &str) -> Result<()> {
    let b = fs::read_to_string("/tmp/sysinfo/board_name").unwrap_or_default();
    let b = b.trim();
    let supported = if kind == "repeater" {
        Path::new("/usr/sbin/wpa_supplicant").exists() && Path::new("/usr/sbin/iw").exists()
    } else {
        usb_enabled(kind, b)
    };
    if !supported {
        return Err(err("本机型、固件或外接 USB 模式不满足此功能。"));
    }
    Ok(())
}
fn usb_devices(kind: &str) -> Vec<String> {
    #[cfg(any(feature = "usb-tether", feature = "usb-output"))]
    {
        crate::usb_ports::candidates(kind)
    }
    #[cfg(not(any(feature = "usb-tether", feature = "usb-output")))]
    {
        let _ = kind;
        vec![]
    }
}
fn owned(v: &Value, t: &str) -> bool {
    v[".type"] == t && v["sios_managed"] == "1"
}
fn member(id: &str) -> String {
    format!("swrt_{id}_m")
}
pub fn owned_member(s: &Snapshot, v: &Value) -> bool {
    [WIFI, USB].iter().any(|id| {
        v == member(id).as_str()
            && owned(&s["mwan3"][member(id)], "member")
            && s["mwan3"][member(id)]["interface"] == *id
            && owned(&s["network"][*id], "interface")
    })
}
fn write(
    p: &mut Plan,
    s: &Snapshot,
    pkg: &str,
    id: &str,
    typ: &str,
    mut value: Value,
    on: bool,
) -> Result<()> {
    let rows = table(s, pkg)?;
    value["sios_managed"] = json!("1");
    if let Some(row) = rows.get(id) {
        if !owned(row, typ) {
            return Err(err("配置名称已由其他服务占用。"));
        }
        if on {
            p.set(pkg, id, value)
        } else {
            p.delete(pkg, id, None)
        }
    } else if on {
        p.add(pkg, id, typ, value)
    }
    Ok(())
}
fn list_edit(
    p: &mut Plan,
    pkg: &str,
    section: &str,
    row: &Value,
    key: &str,
    id: &str,
    state: (bool, bool),
) -> Result<()> {
    let (on, was) = state;
    let mut values = list(&row[key])?;
    if values.iter().filter(|x| *x == id).count() != usize::from(was) {
        return Err(err("线路归属已变化，请先核对现有配置。"));
    }
    if on != was {
        values.retain(|x| x != id);
        if on {
            values.push(id.into());
        }
        p.set(pkg, section, json!({(key):values}));
    }
    Ok(())
}
fn firewall(p: &mut Plan, s: &Snapshot, id: &str, on: bool, was: bool) -> Result<()> {
    let f = table(s, "firewall")?;
    let mut zones = f
        .iter()
        .filter(|(_, v)| v[".type"] == "zone" && v["name"] == "wan");
    let (zone, row) = zones.next().ok_or_else(|| err("未找到 WAN 防火墙区域。"))?;
    if zones.next().is_some()
        || !valid_section(zone)
        || row["masq"] != "1"
        || !matches!(row["input"].as_str(), Some("DROP" | "REJECT"))
        || !matches!(row["forward"].as_str(), Some("DROP" | "REJECT"))
        || !f.values().any(|v| {
            v[".type"] == "forwarding"
                && v["src"] == "lan"
                && v["dest"] == "wan"
                && v["enabled"] != "0"
        })
        || f.iter().any(|(n, v)| {
            n != zone
                && v[".type"] == "zone"
                && list(&v["network"])
                    .unwrap_or_default()
                    .iter()
                    .any(|x| x == id)
        })
    {
        return Err(err("需要 WAN 区域启用 NAT、拒绝外部入站并允许 LAN 转发。"));
    }
    list_edit(p, "firewall", zone, row, "network", id, (on, was))
}
fn repeater_preferred(s: &Snapshot) -> bool {
    crate::multiwan::primary(s).ok() == Some("repeater")
}
fn policy(
    p: &mut Plan,
    s: &Snapshot,
    id: &str,
    on: bool,
    was: bool,
    preferred: bool,
) -> Result<()> {
    let Some(m) = s.get("mwan3") else {
        return Ok(());
    };
    if m[POLICY][".type"] != "policy"
        || m["default_v4"]["use_policy"] != POLICY
        || m["default_v4"]["dest_ip"] != "0.0.0.0/0"
        || m["default_v4"]["family"] != "ipv4"
        || table(s, "mwan3")?
            .values()
            .filter(|v| v[".type"] == "rule")
            .count()
            != 1
    {
        return Err(err("已有自定义多 WAN 策略；此上联不会擅自加入。"));
    }
    let name = member(id);
    let members = list(&m[POLICY]["use_member"])?;
    if !members.iter().any(|v| v == "wired")
        || table(s, "mwan3")?.iter().any(|(n, v)| {
            n != POLICY
                && v[".type"] == "policy"
                && list(&v["use_member"]).unwrap_or_default().contains(&name)
        })
    {
        return Err(err("多 WAN 优先级或成员归属不兼容。"));
    }
    if m.get(id).is_some() != was || m.get(&name).is_some() != was {
        return Err(err("多 WAN 线路归属不一致。"));
    }
    let probes = list(&m["wan"]["track_ip"])?;
    if probes.is_empty()
        || probes
            .iter()
            .any(|x| x.parse::<std::net::Ipv4Addr>().is_err())
    {
        return Err(err("缺少可以沿用的 IPv4 健康检查地址。"));
    }
    let metric = if on {
        crate::multiwan::link_metric(
            p,
            s,
            if id == WIFI { "repeater" } else { "usb_tether" },
            (id == WIFI).then_some(preferred),
        )?
    } else {
        5
    };
    let mut tracking = json!({"enabled":"1","family":"ipv4","track_method":"ping","track_ip":probes,"reliability":"1","count":"1","timeout":"2","interval":"5","down":"3","up":"2"});
    if id == WIFI {
        tracking["initial_state"] = json!("offline");
    }
    write(p, s, "mwan3", id, "interface", tracking, on)?;
    write(
        p,
        s,
        "mwan3",
        &name,
        "member",
        json!({"interface":id,"weight":"1","metric":metric.to_string()}),
        on,
    )?;
    list_edit(
        p,
        "mwan3",
        POLICY,
        &m[POLICY],
        "use_member",
        &name,
        (on, was),
    )
}
fn supports_station(text: &str) -> bool {
    text.split_once("Supported interface modes:")
        .is_some_and(|(_, modes)| {
            modes
                .lines()
                .skip(1)
                .map(str::trim)
                .take_while(|line| line.starts_with('*'))
                .any(|line| line == "* managed")
        })
}
fn scan_interface<'a>(status: &'a Value, station: &Value) -> Option<&'a str> {
    status["interfaces"]
        .as_array()?
        .iter()
        .filter(|iface| {
            iface["config"]["mode"] == "ap"
                || iface["section"] == WIFI && owned(station, "wifi-iface")
        })
        .filter_map(|iface| iface["ifname"].as_str())
        .find(|name| valid_ifname(name))
}

pub(crate) struct RadioTarget {
    pub id: String,
    pub interface: String,
    pub band: String,
    pub phy: String,
}

pub(crate) fn radio_targets(s: &Snapshot) -> Vec<RadioTarget> {
    let Some(w) = s.get("wireless").and_then(Value::as_object) else {
        return vec![];
    };
    let status = call("network.wireless", "status", json!({})).unwrap_or_default();
    w.iter()
        .filter_map(|(id, r)| {
            let band = r["band"].as_str()?;
            if !valid_section(id)
                || r[".type"] != "wifi-device"
                || r["type"] != "mac80211"
                || !matches!(band, "2g" | "5g")
                || status[id]["up"] != true
            {
                return None;
            }
            if !radio::can_reserve(&s["wireless"], id) {
                return None;
            }
            let dev = scan_interface(&status[id], &s["wireless"][WIFI])?;
            let phy = fs::read_to_string(format!("/sys/class/net/{dev}/phy80211/name")).ok()?;
            let phy = phy.trim();
            if !phy
                .strip_prefix("phy")
                .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            {
                return None;
            }
            supports_station(&run("iw", &["phy", phy, "info"]).ok()?).then(|| RadioTarget {
                id: id.clone(),
                interface: dev.to_owned(),
                band: band.to_owned(),
                phy: phy.to_owned(),
            })
        })
        .collect()
}
fn radios(s: &Snapshot) -> Vec<String> {
    radio_targets(s).into_iter().map(|target| target.id).collect()
}

pub(crate) fn local_ap_name(s: &Snapshot, ssid: &str) -> bool {
    s.get("wireless")
        .and_then(Value::as_object)
        .is_some_and(|wireless| {
            wireless
                .values()
                .any(|v| v["mode"] == "ap" && v["ssid"] == ssid)
        })
}

fn repeater_channel(args: &Value, band: &str) -> Result<Option<u16>> {
    let Some(value) = args.get("channel") else {
        return Ok(None);
    };
    let channel = value
        .as_u64()
        .or_else(|| value.as_str().and_then(|v| v.parse::<u64>().ok()))
        .filter(|channel| *channel > 0 && *channel <= 233)
        .ok_or_else(|| invalid("上游 Wi-Fi 信道无效，请重新扫描后选择。"))?;
    let valid = match band {
        "2g" => (1..=14).contains(&channel),
        "5g" => (30..=233).contains(&channel),
        _ => false,
    };
    valid
        .then_some(channel as u16)
        .ok_or_else(|| invalid("上游 Wi-Fi 信道与所选无线电不匹配，请重新扫描后选择。"))
        .map(Some)
}

fn bridge(s: &Snapshot) -> Result<(&str, &Value)> {
    let n = table(s, "network")?;
    let lan = &s["network"]["lan"];
    let name = lan["device"]
        .as_str()
        .filter(|v| valid_dev(v))
        .ok_or_else(|| err("未找到主 LAN 网桥。"))?;
    let mut rows = n
        .iter()
        .filter(|(_, v)| v[".type"] == "device" && v["type"] == "bridge" && v["name"] == name);
    let (section, row) = rows
        .next()
        .ok_or_else(|| err("需要设备段形式的主 LAN 网桥。"))?;
    if rows.next().is_some()
        || !valid_section(section)
        || lan["proto"] != "static"
        || row["vlan_filtering"] == "1"
        || n.values()
            .any(|v| v[".type"] == "bridge-vlan" && v["device"] == name)
        || !table(s, "dhcp")?
            .values()
            .any(|v| v[".type"] == "dhcp" && v["interface"] == "lan" && v["ignore"] != "1")
    {
        return Err(err("需要启用 DHCP 的非 VLAN 主 LAN 网桥。"));
    }
    Ok((section, row))
}
fn valid_dev(v: &str) -> bool {
    (1..16).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
fn unused(s: &Snapshot, dev: &str, except: &str) -> Result<()> {
    if table(s, "network")?.iter().any(|(n, v)| {
        n != except
            && (["device", "ifname", "name"].iter().any(|k| v[*k] == dev)
                || list(&v["ports"])
                    .unwrap_or_default()
                    .iter()
                    .any(|x| x == dev))
    }) {
        return Err(err("该设备已经属于其他网络或网桥。"));
    }
    Ok(())
}
fn build(kind: &str, a: &Value, s: &Snapshot, devices: &[String]) -> Result<Plan> {
    build_link(kind, a, s, devices, false)
}

fn build_link(
    kind: &str,
    a: &Value,
    s: &Snapshot,
    devices: &[String],
    restore_station: bool,
) -> Result<Plan> {
    let on = a["enabled"]
        .as_bool()
        .ok_or_else(|| invalid("请选择启用或关闭。"))?;
    let id = net(kind);
    let network = table(s, "network")?;
    let was = network.contains_key(id);
    let mut p = Plan::default();
    if kind == "usb_output" {
        if on {
            return Err(err(
                "USB 对外供网尚未完成与主 LAN 隔离的地址、DHCP 和防火墙配置；当前版本禁止启用。",
            ));
        }
        let (section, row) = bridge(s)?;
        let device = "siosg0";
        if on && !devices.iter().any(|v| v == device) {
            return Err(err("未检测到此机型声明的 USB 设备模式端口。"));
        }
        if on {
            unused(s, device, section)?;
        }
        list_edit(&mut p, "network", section, row, "ports", device, (on, was))?;
        write(
            &mut p,
            s,
            "network",
            id,
            "device",
            json!({"name":device}),
            on,
        )?;
        p.summary.push(
            if on {
                "将 USB 网卡加入主 LAN，使用现有 DHCP 和防火墙策略；对端可以访问管理页面。"
            } else {
                "移除 USB 网卡与主 LAN 的连接。"
            }
            .into(),
        );
        return Ok(p);
    }
    let preferred = if kind == "repeater" && on {
        match a.get("preferred") {
            Some(value) => value
                .as_bool()
                .ok_or_else(|| invalid("请选择中继线路的用途。"))?,
            None => false,
        }
    } else {
        false
    };
    let has_mwan = s.contains_key("mwan3");
    if preferred && !has_mwan {
        return Err(err("设备未启用多 WAN，无法设置中继优先级。"));
    }
    // MWAN3 selects the active route. Keep the main-table STA default behind
    // the normal defaults while the new uplink is being checked.
    let metric = match (id, has_mwan) {
        (WIFI, true) => "240",
        (WIFI, false) => "4",
        _ => "5",
    };
    let mut iface = json!({"proto":"dhcp","delegate":"0","metric":metric});
    if on
        && network
            .iter()
            .any(|(n, v)| n != id && v[".type"] == "interface" && v["metric"] == iface["metric"])
    {
        return Err(err("备用线路的路由优先级已占用。"));
    }
    if kind == "repeater" {
        if s["wireless"].get(id).is_some() != was {
            return Err(err("无线配置与网络归属不一致。"));
        }
        let mut sta = json!({});
        if on {
            let radio = string(a, "radio")?;
            let band = s["wireless"][&radio]["band"]
                .as_str()
                .ok_or_else(|| invalid("请选择有效的无线电。"))?;
            let channel = repeater_channel(a, band)?;
            let ssid = string(a, "ssid")?;
            let security = string(a, "security")?;
            let key = a["key"].as_str().unwrap_or("");
            if !devices.iter().any(|v| v == radio)
                || ssid.is_empty()
                || ssid.len() > 32
                || ssid.chars().any(char::is_control)
                || !matches!(security, "none" | "psk2" | "sae" | "sae-mixed")
            {
                return Err(invalid("请核对中继频段、Wi-Fi 名称和加密方式。"));
            }
            if local_ap_name(s, ssid) {
                return Err(invalid("上游名称与本机广播名称相同，请重新核对。"));
            }
            sta =
                json!({"device":radio,"network":id,"mode":"sta","ssid":ssid,"encryption":security});
            radio::reserve(&mut p, &s["wireless"], radio, channel, &mut sta)?;
            if security != "none" {
                let previous = &s["wireless"][id];
                let key = if key.is_empty()
                    && owned(previous, "wifi-iface")
                    && previous["ssid"] == ssid
                    && previous["encryption"] == security
                {
                    previous["key"].as_str().unwrap_or("")
                } else {
                    key
                };
                if !(8..=63).contains(&key.len()) || key.chars().any(char::is_control) {
                    return Err(invalid("上游密码应为 8 至 63 字节。"));
                }
                sta["key"] = json!(key);
            } else if s["wireless"][id].get("key").is_some() {
                p.delete("wireless", id, Some("key"));
            }
            p.summary.push(format!(
                "{} 将用于中继，本机该频段的 Wi-Fi 会暂停。请先改用其他频段或网线连接本机。",
                band_label(band)
            ));
        } else if radio::release(&mut p, &s["wireless"], None) {
            p.summary
                .push("断开中继并恢复该频段原有的 Wi-Fi 设置。".into());
        }
        write(&mut p, s, "wireless", id, "wifi-iface", sta, on)?;
        if restore_station && was && on {
            // An existing uplink keeps its firewall membership and MWAN policy.
            return Ok(p);
        }
    } else if on {
        let device = string(a, "device")?;
        if !devices.iter().any(|v| v == device) {
            return Err(err("请在手机上开启 USB 网络共享，然后刷新设备列表。"));
        }
        unused(s, device, id)?;
        iface["device"] = json!(device);
    }
    firewall(&mut p, s, id, on, was)?;
    policy(&mut p, s, id, on, was, preferred)?;
    write(&mut p, s, "network", id, "interface", iface, on)?;
    p.summary.push(
        if on && kind == "repeater" {
            if preferred {
                "连接上游 Wi-Fi。该线路通过检测后优先用于 IPv4 上网。"
            } else if has_mwan {
                "连接上游 Wi-Fi。该线路作为 IPv4 备用出口。"
            } else {
                "连接上游 Wi-Fi。请用客户端核对上网。"
            }
        } else if on {
            "增加 IPv4 备用上联并允许主 LAN 转发。请检查 USB 上游与客户端上网。"
        } else {
            "移除此备用上联及 Sios 管理的防火墙、多 WAN 配置。"
        }
        .into(),
    );
    Ok(p)
}
fn choices(k: &str, s: &Snapshot) -> Vec<String> {
    if k == "repeater" {
        radios(s)
    } else {
        usb_devices(k)
    }
}
pub fn plan(k: &str, args: &Value, s: &Snapshot) -> Result<Plan> {
    gate(k)?;
    let p = build(k, args, s, &choices(k, s))?;
    before_apply(k, s, &p.expected(s)?)?;
    Ok(p)
}
pub fn before_apply(k: &str, b: &Snapshot, a: &Snapshot) -> Result<()> {
    gate(k)?;
    let id = net(k);
    if a["network"].get(id).is_none() {
        return Ok(());
    }
    if k != "usb_output" && (b.contains_key("mwan3") || crate::multiwan::installed()) {
        crate::multiwan::ready(b)?;
    }
    if k == "usb_output" {
        let port = a["network"][id]["name"].as_str().unwrap_or("");
        if !usb_devices(k).iter().any(|v| v == port) {
            return Err(err("USB 设备模式口已变化，请重新核对。"));
        }
    } else {
        let target = if k == "repeater" {
            &a["wireless"][id]["device"]
        } else {
            &a["network"][id]["device"]
        };
        if !choices(k, b).iter().any(|v| target == v.as_str()) {
            return Err(err("上游设备状态已变化，请重新读取。"));
        }
    }
    Ok(())
}
pub fn verify(k: &str, s: &Snapshot) -> Result<()> {
    gate(k)?;
    let id = net(k);
    let Some(row) = s["network"].get(id) else {
        return Ok(());
    };
    if k == "repeater" {
        let status = repeater_status(s);
        return if status.can_confirm() {
            Ok(())
        } else {
            Err(Error::new("repeater_not_ready", status.message()))
        };
    }
    if k == "usb_output" {
        let port = row["name"].as_str().unwrap_or("");
        if usb_devices(k).iter().any(|v| v == port)
            && Path::new(&format!("/sys/class/net/{port}/master"))
                .canonicalize()
                .ok()
                .as_deref()
                == s["network"]["lan"]["device"].as_str().map(Path::new)
            && fs::read_to_string(format!("/sys/class/net/{port}/carrier"))
                .is_ok_and(|v| v.trim() == "1")
        {
            return Ok(());
        }
        return Err(err("等待 USB 对端建立链路并加入主 LAN。"));
    }
    let live = call(&format!("network.interface.{id}"), "status", json!({}))?;
    if live["up"] != true
        || !live["route"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x["target"] == "0.0.0.0" && x["mask"] == 0))
        || !live["ipv4-address"]
            .as_array()
            .is_some_and(|v| !v.is_empty())
    {
        return Err(err("等待上游分配 IPv4 地址和默认路由。"));
    }
    if k == "usb_tether"
        && !usb_devices(k)
            .iter()
            .any(|v| live["l3_device"] == v.as_str() && row["device"] == v.as_str())
    {
        return Err(err("USB 网卡已变化。"));
    }
    if s.contains_key("mwan3")
        && call("mwan3", "status", json!({}))?["interfaces"][id]["status"] != "online"
    {
        return Err(err("等待多 WAN 健康检查通过。"));
    }
    Ok(())
}
pub fn read(k: &str, s: &Snapshot) -> Result<Value> {
    gate(k)?;
    let board = fs::read_to_string("/tmp/sysinfo/board_name").unwrap_or_default();
    let board = board.trim();
    let id = net(k);
    let choices = choices(k, s);
    let network = table(s, "network")?;
    let configured = network.contains_key(id);
    let none = Value::Null;
    let sta = s.get("wireless").and_then(|x| x.get(id)).unwrap_or(&none);
    let row = network.get(id).unwrap_or(&none);
    let live = if configured && k == "usb_tether" {
        call(&format!("network.interface.{id}"), "status", json!({})).unwrap_or_default()
    } else {
        Value::Null
    };
    let devices: Vec<_> = choices
        .iter()
        .map(|id| {
            if k == "repeater" {
                let band = s["wireless"][id]["band"].as_str().unwrap_or("");
                json!({"id":id,"band":band,"label":band_label(band)})
            } else {
                json!({"id":id,"label":id})
            }
        })
        .collect();
    let device = if k == "repeater" {
        sta["device"].clone()
    } else if k == "usb_output" {
        row["name"].clone()
    } else {
        row["device"].clone()
    };
    let link = if k == "usb_output" && configured {
        fs::read_to_string("/sys/class/net/siosg0/carrier")
            .ok()
            .map(|v| v.trim() == "1")
    } else {
        live["up"].as_bool()
    };
    let mut result = json!({"configured":configured,"compiled":features(board)[k]==true,"available":!choices.is_empty(),"activation_ready":k!="usb_output","devices":devices,"device":device,"ssid":sta["ssid"],"security":sta["encryption"],"link":link});
    if k == "repeater" {
        if let Some(radio) = sta["device"].as_str() {
            result["band"] = s["wireless"][radio]["band"].clone();
            result["band_reserved"] = json!(reserved_radio(&s["wireless"], radio));
            if let Some(channel) = s["wireless"][radio]["channel"].as_str()
                && let Ok(channel) = channel.parse::<u16>()
            {
                result["channel"] = json!(channel);
            }
        }
        result["preference_available"] = json!(crate::multiwan::primary(s).is_ok());
        result["preferred"] = json!(repeater_preferred(s));
        if configured && owned(row, "interface") {
            let status = repeater_status(s);
            result["link"] = json!(status.has_lease());
            result["connection"] = status.public();
        }
    }
    Ok(result)
}
#[cfg(all(unix, feature = "usb-output"))]
fn attr(path: &Path, value: &str) -> Result<()> {
    fs::write(path, value).map_err(|_| Error::unavailable("USB 设备模式"))
}
#[cfg(all(unix, feature = "usb-output"))]
fn gadget(action: &str) -> Result<Value> {
    let board = fs::read_to_string("/tmp/sysinfo/board_name").unwrap_or_default();
    let (udc, vid, pid) = usb_output_profile(board.trim())
        .ok_or_else(|| err("此固件未包含经核对的 USB 设备模式控制器。"))?;
    let root = Path::new("/sys/kernel/config/usb_gadget/sios");
    let controller = Path::new("/sys/class/udc").join(&udc);
    if action == "sync"
        && crate::platform::uci("network", OUTPUT, Some("sios_managed")).as_deref() == Some("1")
    {
        if !controller.join("device").exists() || !Path::new("/sys/kernel/config").exists() {
            return Err(Error::unavailable("USB 设备控制器"));
        }
        if !Path::new("/sys/kernel/config/usb_gadget").exists() {
            run("mount", &["-t", "configfs", "none", "/sys/kernel/config"])
                .map_err(|_| Error::unavailable("USB 配置文件系统"))?;
        }
        run("modprobe", &["libcomposite"]).map_err(|_| Error::unavailable("USB 网络模块"))?;
        if !root.exists() {
            fs::create_dir(root).map_err(|_| Error::unavailable("USB gadget"))?;
            attr(&root.join("idVendor"), &format!("0x{vid}"))?;
            attr(&root.join("idProduct"), &format!("0x{pid}"))?;
            attr(&root.join("bcdUSB"), "0x0200")?;
            attr(&root.join("bcdDevice"), "0x0100")?;
            fs::create_dir_all(root.join("strings/0x409"))
                .map_err(|_| Error::unavailable("USB gadget"))?;
            attr(&root.join("strings/0x409/serialnumber"), "sios-router")?;
            attr(&root.join("strings/0x409/manufacturer"), "Sios")?;
            attr(&root.join("strings/0x409/product"), "Network access")?;
            fs::create_dir_all(root.join("configs/c.1/strings/0x409"))
                .map_err(|_| Error::unavailable("USB gadget"))?;
            attr(&root.join("configs/c.1/MaxPower"), "100")?;
            attr(&root.join("configs/c.1/bmAttributes"), "0x80")?;
            attr(
                &root.join("configs/c.1/strings/0x409/configuration"),
                "Network access",
            )?;
            fs::create_dir(root.join("functions/rndis.siosg0"))
                .map_err(|_| Error::unavailable("USB RNDIS"))?;
            attr(&root.join("functions/rndis.siosg0/ifname"), "siosg0")?;
            attr(
                &root.join("functions/rndis.siosg0/dev_addr"),
                "02:53:69:6f:73:01",
            )?;
            attr(
                &root.join("functions/rndis.siosg0/host_addr"),
                "02:53:69:6f:73:02",
            )?;
            attr(
                &root.join("functions/rndis.siosg0/os_desc/interface.rndis/compatible_id"),
                "RNDIS",
            )?;
            attr(
                &root.join("functions/rndis.siosg0/os_desc/interface.rndis/sub_compatible_id"),
                "5162001",
            )?;
            attr(&root.join("os_desc/qw_sign"), "MSFT100")?;
            attr(&root.join("os_desc/b_vendor_code"), "0xcd")?;
            attr(&root.join("os_desc/use"), "1")?;
            use std::os::unix::fs::symlink;
            symlink(
                "../../functions/rndis.siosg0",
                root.join("configs/c.1/rndis.siosg0"),
            )
            .map_err(|_| Error::unavailable("USB RNDIS"))?;
            symlink("../configs/c.1", root.join("os_desc/rndis.siosg0"))
                .map_err(|_| Error::unavailable("USB RNDIS"))?;
        }
        let active = fs::read_to_string(root.join("UDC")).unwrap_or_default();
        let live = fs::read_to_string(controller.join("function")).unwrap_or_default();
        if live.trim().contains("g_ether") || live.trim().contains("sios") {
            return Ok(json!({"ready":true}));
        }
        if !live.trim().is_empty() || !active.trim().is_empty() {
            return Err(err("USB 设备控制器正被其他服务使用，已保留。"));
        }
        attr(&root.join("UDC"), &udc)?;
        return Ok(json!({"ready":true}));
    }
    if action != "stop" && action != "sync" {
        return Err(invalid("USB 设备模式操作无效。"));
    }
    if root.exists() {
        let own = fs::read_to_string(root.join("idVendor"))
            .is_ok_and(|v| v.trim().eq_ignore_ascii_case(&vid))
            && fs::read_to_string(root.join("idProduct"))
                .is_ok_and(|v| v.trim().eq_ignore_ascii_case(&pid));
        if !own {
            return Err(err("现有 USB gadget 不归 Sios 管理，已保留。"));
        }
        let active = fs::read_to_string(root.join("UDC")).unwrap_or_default();
        if active.trim() == udc {
            attr(&root.join("UDC"), "")?;
        } else if !active.trim().is_empty() {
            return Err(err("USB 控制器正在被其他 USB 功能使用，已保留。"));
        }
    }
    Ok(json!({"ready":false}))
}
#[cfg(all(not(unix), feature = "usb-output"))]
fn gadget(_action: &str) -> Result<Value> {
    Err(Error::unavailable("USB 设备模式"))
}
#[cfg(feature = "usb-output")]
pub fn gadget_action(action: &str) -> Result<Value> {
    gadget(action)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wt9106_usb_is_never_selected_by_compile_flags() {
        assert!(!usb_enabled("usb_tether", "nradio,wt9106"));
        assert!(!usb_enabled("usb_output", "nradio,wt9106"));
    }
    #[test]
    fn usb_output_is_not_executable_before_lan_isolation_exists() {
        let result = build(
            "usb_output",
            &json!({"enabled":true}),
            &Snapshot::new(),
            &[],
        );
        assert!(result.is_err());
    }
    #[test]
    fn repeater_finds_mac80211_radio_link_interfaces() {
        let ap = json!({"interfaces":[
            {"ifname":"../escape","config":{"mode":"ap"}},
            {"ifname":"phy18.1-ap0","config":{"mode":"ap"}}
        ]});
        assert_eq!(scan_interface(&ap, &Value::Null), Some("phy18.1-ap0"));

        let sta = json!({"interfaces":[
            {"section":WIFI,"ifname":"phy18.1-sta0","config":{"mode":"sta"}}
        ]});
        let owned_sta = json!({".type":"wifi-iface","sios_managed":"1"});
        assert_eq!(scan_interface(&sta, &owned_sta), Some("phy18.1-sta0"));
        assert_eq!(scan_interface(&sta, &Value::Null), None);
    }

    #[test]
    fn repeater_requires_station_mode_without_requiring_ap_concurrency() {
        assert!(supports_station(
            "\tSupported interface modes:\n\t\t * managed\n\t\t * AP\n\tBand 1:"
        ));
        assert!(!supports_station(
            "Supported interface modes:\n * AP\nvalid interface combinations:\n * #{ managed } <= 1"
        ));
    }
    #[test]
    fn owned_multiwan_entries_require_matching_interface_sections() {
        let mut s = Snapshot::new();
        s.insert(
            "mwan3".into(),
            json!({"swrt_sios_sta_m":{".type":"member","sios_managed":"1","interface":WIFI}}),
        );
        s.insert(
            "network".into(),
            json!({"sios_sta":{".type":"interface","sios_managed":"1"}}),
        );
        assert!(owned_member(&s, &json!("swrt_sios_sta_m")));
        s.get_mut("network").unwrap().get_mut(WIFI).unwrap()["sios_managed"] = json!("0");
        assert!(!owned_member(&s, &json!("swrt_sios_sta_m")));
    }

    #[test]
    fn unknown_topology_does_not_claim_repeater_first() {
        assert!(!repeater_preferred(&Snapshot::new()));
    }
}
