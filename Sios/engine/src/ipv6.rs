use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, call, run, valid_section},
    string,
};
use serde_json::{Value, json};
use std::{fs, net::Ipv6Addr, path::Path};

fn unsupported(text: &str) -> Error {
    Error::new("unsupported", text)
}
fn simple_prefix(value: &str) -> bool {
    matches!(value, "auto" | "no")
        || value
            .parse::<u8>()
            .is_ok_and(|n| (32..=64).contains(&n) && n.to_string() == value)
}
fn wan(s: &Snapshot, installed: bool) -> Result<&str> {
    let w = &s["network"]["wan6"];
    if !installed
        || w[".type"] != "interface"
        || w["proto"] != "dhcpv6"
        || w["disabled"] == "1"
        || w["delegate"] == "0"
        || w["auto"] == "0"
    {
        return Err(unsupported("未发现可管理的有线 DHCPv6 客户端。"));
    }
    let wired = &s["network"]["wan"];
    let name = w["device"].as_str().unwrap_or("");
    if wired[".type"] != "interface"
        || name.is_empty()
        || !(name == "@wan" || wired["device"].as_str() == Some(name))
    {
        return Err(unsupported("wan6 未明确关联有线 WAN。"));
    }
    let value = w.get("reqprefix").map_or(Some("auto"), Value::as_str);
    value
        .filter(|v| simple_prefix(v))
        .ok_or_else(|| unsupported("有线接口使用自定义前缀请求，保留原配置。"))
}
fn lan(s: &Snapshot, installed: bool) -> Result<(&str, &'static str)> {
    let net = &s["network"]["lan"];
    let (id, d) = crate::routing::lan_dhcp(s)?;
    if !installed
        || !valid_section(id)
        || net["proto"] != "static"
        || net["ip6assign"]
            .as_str()
            .and_then(|v| v.parse::<u8>().ok())
            .is_none_or(|len| !(1..=64).contains(&len))
        || d["ignore"] == "1"
        || d["master"] == "1"
        || d["dhcpv6_na"] == "0"
        || d["dynamicdhcp"] == "0"
        || d.get("ra_management").is_some()
        || !matches!(d["ndp"].as_str(), None | Some("disabled"))
        || !matches!(d["ra_slaac"].as_str(), None | Some("1"))
    {
        return Err(unsupported(
            "主 LAN 使用自定义分配、中继或缺少 IPv6 前缀配置。",
        ));
    }
    let flag_ok =
        |f: &Value| matches!(f.as_str(), Some("none" | "other-config" | "managed-config"));
    if !match &d["ra_flags"] {
        Value::Null => true,
        Value::Array(v) => v.iter().all(flag_ok),
        v => flag_ok(v),
    } {
        return Err(unsupported("主 LAN 使用自定义路由通告标记。"));
    }
    let get = |key: &str| d.get(key).map_or(Some("disabled"), Value::as_str);
    match (get("ra"), get("dhcpv6")) {
        (Some("disabled"), Some("disabled")) => Ok((id, "off")),
        (Some("server"), Some("disabled")) => Ok((id, "slaac")),
        (Some("server"), Some("server"))
            if d["ra_flags"]
                .as_array()
                .is_some_and(|v| v.iter().any(|f| f == "managed-config"))
                || d["ra_flags"] == "managed-config" =>
        {
            Ok((id, "mixed"))
        }
        _ => Err(unsupported(
            "主 LAN 使用其他 DHCPv6 或 RA 策略，保留原配置。",
        )),
    }
}

fn make_plan(kind: &str, args: &Value, s: &Snapshot, installed: bool) -> Result<Plan> {
    let mut p = Plan::default();
    match kind {
        "ipv6_wan" => {
            let current = wan(s, installed)?;
            let value = string(args, "request")?;
            if !simple_prefix(value) {
                return Err(Error::new("invalid_input", "请选择有效的 IPv6 前缀请求。"));
            }
            if value != current {
                p.set("network", "wan6", json!({"reqprefix":value}));
            }
            p.summary.push(match value {
                "auto" => "有线 WAN：自动请求运营商委派前缀。".into(),
                "no" => "有线 WAN：不再请求委派前缀，下游可能失去公网 IPv6。".into(),
                len => format!("有线 WAN：请求 /{len} 前缀；实际长度由运营商决定。"),
            });
        }
        "ipv6_lan" => {
            let (id, current) = lan(s, installed)?;
            let mode = string(args, "mode")?;
            let (values, summary) = match mode {
                "off" => (
                    json!({"ra":"disabled","dhcpv6":"disabled"}),
                    "主 LAN 停止发送 IPv6 路由通告及发放 DHCPv6 地址。",
                ),
                "slaac" => (
                    json!({"ra":"server","ra_slaac":"1","dhcpv6":"disabled","ra_flags":["none"]}),
                    "主 LAN 使用 SLAAC 自动分配地址。",
                ),
                "mixed" => (
                    json!({"ra":"server","ra_slaac":"1","dhcpv6":"server","ra_flags":["managed-config","other-config"]}),
                    "主 LAN 同时支持 SLAAC 与 DHCPv6。",
                ),
                _ => {
                    return Err(Error::new(
                        "invalid_input",
                        "请选择受支持的主 LAN 分配方式。",
                    ));
                }
            };
            if mode != current {
                p.set("dhcp", id, values);
            }
            p.summary.push(summary.into());
        }
        _ => return Err(Error::new("invalid_input", "未知 IPv6 设置。")),
    }
    Ok(p)
}
fn client_installed() -> bool {
    Path::new("/lib/netifd/proto/dhcpv6.sh").is_file() && Path::new("/usr/sbin/odhcp6c").is_file()
}
fn server_installed() -> bool {
    Path::new("/etc/init.d/odhcpd").is_file() && Path::new("/usr/sbin/odhcpd").is_file()
}
pub(crate) fn backup(s: &Snapshot) -> Option<crate::settings_backup::Ipv6> {
    s.get("network")?;
    let wan_request = wan(s, client_installed()).ok().map(str::to_owned);
    let lan_mode = s
        .get("dhcp")
        .and_then(|_| lan(s, server_installed()).ok())
        .map(|(_, mode)| mode.into());
    (wan_request.is_some() || lan_mode.is_some()).then_some(crate::settings_backup::Ipv6 {
        wan_request,
        lan_mode,
    })
}
pub fn plan(kind: &str, args: &Value, s: &Snapshot) -> Result<Plan> {
    make_plan(
        kind,
        args,
        s,
        if kind == "ipv6_wan" {
            client_installed()
        } else {
            server_installed()
        },
    )
}

pub(crate) fn lan_changed(before: &Snapshot, after: &Snapshot) -> bool {
    let settings = |s: &Snapshot| {
        crate::routing::lan_dhcp(s)
            .ok()
            .map(|(_, dhcp)| ["ra", "dhcpv6", "ra_flags", "ra_slaac"].map(|key| dhcp[key].clone()))
    };
    settings(before) != settings(after)
}

pub(crate) fn wan_changed(before: &Snapshot, after: &Snapshot) -> bool {
    before["network"]["wan6"]["reqprefix"] != after["network"]["wan6"]["reqprefix"]
}

fn lan_runtime_matches(mode: &str, device: &str, ra: &Value, leases: &Value) -> bool {
    let (Some(advertisements), Some(servers)) =
        (ra["interfaces"].as_object(), leases["device"].as_object())
    else {
        return false;
    };
    let server = servers.get(device).is_some_and(|s| s["leases"].is_array());
    let active_prefix = advertisements
        .get(device)
        .and_then(Value::as_array)
        .is_some_and(|prefixes| {
            prefixes.iter().any(|p| {
                p["length"] == 64
                    && p["stale"] == false
                    && p["lifetime"].as_u64() != Some(0)
                    && p["prefix"]
                        .as_str()
                        .and_then(|s| s.parse::<Ipv6Addr>().ok())
                        .is_some_and(|p| {
                            !(p.is_unspecified() || p.is_unicast_link_local() || p.is_multicast())
                        })
            })
        });
    match mode {
        "off" => !advertisements.contains_key(device) && !servers.contains_key(device),
        "slaac" => active_prefix && !servers.contains_key(device),
        "mixed" => active_prefix && server,
        _ => false,
    }
}

pub(crate) fn verify_lan(s: &Snapshot) -> Result<()> {
    let (_, mode) = lan(s, server_installed())?;
    let pending = || {
        Error::new(
            "service_pending",
            "尚未在 odhcpd 核实主 LAN 的路由通告、可用 /64 前缀及 DHCPv6 状态。",
        )
    };
    let interface = call("network.interface.lan", "status", json!({}))?;
    let device = interface["l3_device"]
        .as_str()
        .filter(|_| interface["up"] == true)
        .ok_or_else(pending)?;
    let ra = call("dhcp", "ipv6ra", json!({})).map_err(|_| pending())?;
    let leases = call("dhcp", "ipv6leases", json!({})).map_err(|_| pending())?;
    if !lan_runtime_matches(mode, device, &ra, &leases) {
        return Err(pending());
    }
    Ok(())
}

fn prefix_option_matches(args: &[&[u8]], request: &str) -> bool {
    let mut prefixes = args.iter().enumerate().filter_map(|(i, arg)| {
        let value = arg.strip_prefix(b"-P")?;
        if value.is_empty() {
            Some(args.get(i + 1).copied().unwrap_or_default())
        } else {
            Some(value)
        }
    });
    if request == "no" {
        return prefixes.next().is_none();
    }
    let hint = if request == "auto" {
        b"0".as_slice()
    } else {
        request.as_bytes()
    };
    prefixes
        .next()
        .is_some_and(|value| value.split(|c| *c == b':').next() == Some(hint))
        && prefixes.next().is_none()
}

pub(crate) fn verify_wan(s: &Snapshot) -> Result<()> {
    let request = wan(s, client_installed())?;
    let pending = || {
        Error::new(
            "service_pending",
            "尚未核实有线 DHCPv6 客户端已载入新的前缀请求；请检查 WAN 链路。",
        )
    };
    let interface = call("network.interface.wan6", "status", json!({}))?;
    let device = interface["device"]
        .as_str()
        .or(interface["l3_device"].as_str())
        .filter(|_| interface["proto"] == "dhcpv6")
        .ok_or_else(pending)?;
    let processes = run("pidof", &["odhcp6c"]).map_err(|_| pending())?;
    for pid in processes
        .split_whitespace()
        .filter_map(|v| v.parse::<u32>().ok())
    {
        let Ok(command) = fs::read(format!("/proc/{pid}/cmdline")) else {
            continue;
        };
        let args: Vec<_> = command
            .split(|b| *b == 0)
            .filter(|v| !v.is_empty())
            .collect();
        if !matches!(
            args.first().copied(),
            Some(b"odhcp6c" | b"/usr/sbin/odhcp6c")
        ) || args.last().copied() != Some(device.as_bytes())
            || !prefix_option_matches(&args, request)
        {
            continue;
        }
        let Ok(env) = fs::read(format!("/proc/{pid}/environ")) else {
            continue;
        };
        if env.split(|b| *b == 0).any(|v| v == b"INTERFACE=wan6")
            && fs::read(format!("/proc/{pid}/cmdline")).ok().as_ref() == Some(&command)
        {
            return Ok(());
        }
    }
    Err(pending())
}

fn runtime(dump: &Value) -> Value {
    let Some(interfaces) = dump["interface"].as_array() else {
        return Value::Null;
    };
    let mut routes = Vec::new();
    let mut prefixes = Vec::new();
    let mut wired_up = None;
    for row in interfaces {
        let Some(name) = row["interface"].as_str() else {
            continue;
        };
        if name == "wan6" {
            wired_up = row["up"].as_bool();
        }
        if row["up"] != true {
            continue;
        }
        if row["route"].as_array().is_some_and(|r| {
            r.iter()
                .any(|r| r["target"] == "::" && r["mask"] == 0 && r["valid"].as_i64() != Some(0))
        }) {
            routes.push(name);
        }
        for p in row["ipv6-prefix"].as_array().into_iter().flatten() {
            if p["valid"].as_i64() == Some(0) {
                continue;
            }
            if let (Some(addr), Some(len)) = (
                p["address"]
                    .as_str()
                    .and_then(|s| s.parse::<Ipv6Addr>().ok()),
                p["mask"].as_u64().filter(|n| (1..=128).contains(n)),
            ) {
                prefixes.push(json!({"interface":name,"prefix":format!("{addr}/{len}")}));
            }
        }
    }
    json!({"routes":routes,"prefixes":prefixes,"wired_up":wired_up})
}
pub fn read(s: &Snapshot) -> Value {
    let wan = match wan(s, client_installed()) {
        Ok(v) => json!({"request":v}),
        Err(e) => json!({"reason":e.message()}),
    };
    let lan = match lan(s, server_installed()) {
        Ok((_, v)) => json!({"mode":v}),
        Err(e) => json!({"reason":e.message()}),
    };
    let live = call("network.interface", "dump", json!({}))
        .ok()
        .as_ref()
        .map(runtime);
    json!({"wan":wan,"lan":lan,"live":live})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn base() -> Snapshot {
        serde_json::from_value(json!({"network":{"wan":{".type":"interface","device":"wan"},"wan6":{".type":"interface","device":"wan","proto":"dhcpv6","metric":"30"},"cell":{"proto":"dhcpv6","reqprefix":"56"},"lan":{"proto":"static","ip6assign":"60"}},"dhcp":{"local":{".type":"dhcp","interface":"lan","ra":"server","dhcpv6":"disabled","start":"100"},"guest":{"ra":"disabled","dhcpv6":"disabled"}}})).unwrap()
    }
    #[test]
    fn edits_are_scoped_and_no_op_preserves_defaults() {
        let s = base();
        for (kind, a) in [
            ("ipv6_wan", json!({"request":"auto"})),
            ("ipv6_lan", json!({"mode":"slaac"})),
        ] {
            assert!(make_plan(kind, &a, &s, true).unwrap().changes.is_empty());
        }
        let mut expected = s.clone();
        expected.get_mut("network").unwrap()["wan6"]["reqprefix"] = json!("56");
        assert_eq!(
            make_plan("ipv6_wan", &json!({"request":"56"}), &s, true)
                .unwrap()
                .expected(&s)
                .unwrap(),
            expected
        );
        let mixed = make_plan("ipv6_lan", &json!({"mode":"mixed"}), &s, true)
            .unwrap()
            .expected(&s)
            .unwrap();
        assert_eq!(lan(&mixed, true).unwrap().1, "mixed");
        assert_eq!(
            mixed["dhcp"]["local"]["ra_flags"],
            json!(["managed-config", "other-config"])
        );
        assert_eq!(mixed["network"], s["network"]);
        assert_eq!(mixed["dhcp"]["guest"], s["dhcp"]["guest"]);
        assert_eq!(mixed["dhcp"]["local"]["start"], "100");
        for mode in ["off", "slaac"] {
            let after = make_plan("ipv6_lan", &json!({"mode":mode}), &mixed, true)
                .unwrap()
                .expected(&mixed)
                .unwrap();
            assert_eq!(lan(&after, true).unwrap().1, mode);
        }
    }
    #[test]
    fn unsupported_remains_unmodified_and_independent() {
        let s = base();
        assert!(wan(&s, false).is_err());
        assert!(lan(&s, false).is_err());
        for bad in ["31", "65", "056", "56:1234", "relay", ""] {
            assert!(make_plan("ipv6_wan", &json!({"request":bad}), &s, true).is_err());
        }
        for (field, value) in [
            ("ndp", "relay"),
            ("ra", "hybrid"),
            ("dhcpv6", "relay"),
            ("master", "1"),
            ("ra_management", "1"),
            ("ra_flags", "home-agent"),
        ] {
            let mut t = s.clone();
            t.get_mut("dhcp").unwrap()["local"][field] = json!(value);
            assert!(lan(&t, true).is_err());
            assert!(wan(&t, true).is_ok());
        }
        for (field, value) in [
            ("device", "cell"),
            ("proto", "static"),
            ("reqprefix", "56:1234"),
            ("delegate", "0"),
        ] {
            let mut t = s.clone();
            t.get_mut("network").unwrap()["wan6"][field] = json!(value);
            assert!(wan(&t, true).is_err());
            assert!(lan(&t, true).is_ok());
        }
    }
    #[test]
    fn status_separates_default_routes_prefixes_and_wired_link() {
        assert!(runtime(&json!({})).is_null());
        let live = runtime(
            &json!({"interface":[{"interface":"wan6","up":false,"route":[{"target":"::","mask":0}]},{"interface":"cell6","up":true,"route":[{"target":"::","mask":0}],"ipv6-prefix":[{"address":"2001:db8:1::","mask":56},{"address":"2001:db8:2::","mask":56,"valid":0}]},{"interface":"expired","up":true,"route":[{"target":"::","mask":0,"valid":0}]}]}),
        );
        assert_eq!(live["wired_up"], false);
        assert_eq!(live["routes"], json!(["cell6"]));
        assert_eq!(
            live["prefixes"],
            json!([{"interface":"cell6","prefix":"2001:db8:1::/56"}])
        );
    }
}
