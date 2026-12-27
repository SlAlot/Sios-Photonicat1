//! A Wi-Fi AP or a bridged fourth port alone does not establish a device mode.
use crate::{
    ap_mode,
    config::{self, Scope},
    platform::{Result, call},
};
use serde_json::{Value, json};
use std::{net::Ipv4Addr, path::Path};

fn service(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|v| matches!(*v, "server" | "relay" | "hybrid" | "disabled"))
}

fn report(
    net: &Value,
    dhcp: &Value,
    live: &Value,
    board_controller: bool,
    mwan_hook: bool,
) -> Value {
    let lan = &net["lan"];
    let mut scopes = dhcp
        .as_object()
        .into_iter()
        .flatten()
        .map(|(_, v)| v)
        .filter(|v| v[".type"] == "dhcp" && v["interface"] == "lan");
    let scope = scopes.next().filter(|_| scopes.next().is_none());
    let v4 = scope.and_then(|r| match r["ignore"].as_str() {
        Some("1" | "true" | "on" | "yes") => Some("disabled"),
        None | Some("0" | "false" | "off" | "no") => service(&r["dhcpv4"]),
        _ => None,
    });
    let ra = scope.and_then(|r| service(&r["ra"]));
    let v6 = scope.and_then(|r| service(&r["dhcpv6"]));
    let router = lan[".type"] == "interface"
        && lan["device"] == "br-lan"
        && lan["proto"] == "static"
        && (v4 == Some("server") || ra == Some("server") || v6 == Some("server"))
        && (net["modem5g"]["proto"] == "ql_datacall" || (net["wan"][".type"] == "interface"
        && matches!(
            net["wan"]["proto"].as_str(),
            Some("dhcp" | "static" | "pppoe")
        )));
    let addresses = live["ipv4-address"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|_| {
            live["up"] == true && live["l3_device"] == lan["device"] && lan["device"].is_string()
        })
        .filter_map(|r| r["address"].as_str()?.parse::<Ipv4Addr>().ok())
        .collect::<Vec<_>>();
    let cellular = net
        .as_object()
        .into_iter()
        .flatten()
        .any(|(_, r)| matches!(r["proto"].as_str(), Some("qmodem_runtime" | "ql_datacall")) || r["modem_config"].is_string());
    json!({"role":if router {"router_config"} else {"unknown"},"addresses":addresses,"dhcp4":v4,"ra":ra,"dhcp6":v6,
        "board_controller":board_controller,"cellular_owner":cellular,"mwan_hook":mwan_hook,"can_switch":false})
}

pub fn read(session: &str) -> Result<Value> {
    let revision = config::revision_for(Scope::AccessPoint)?;
    let profile = config::snapshot_for(Scope::AccessPoint, None)?;
    let live = call("network.interface.lan", "status", json!({})).unwrap_or(Value::Null);
    let mut data = report(
        profile.get("network").unwrap_or(&Value::Null),
        profile.get("dhcp").unwrap_or(&Value::Null),
        &live,
        Path::new("/etc/init.d/swrt-uplink").exists(),
        Path::new("/etc/hotplug.d/iface/14-swrt-qmodem-mwan").exists(),
    );
    let ap = ap_mode::managed(&profile);
    let mac = ap_mode::mac();
    let allowed = ap_mode::authorized(session)?;
    let carrier = ap_mode::carrier("wan");
    let target = if ap { "router" } else { "ap" };
    let candidate = ap_mode::make_plan(&profile, target, mac.as_deref().unwrap_or(""));
    if ap {
        data["role"] = json!("ap_config");
    }
    let return_address = candidate
        .as_ref()
        .ok()
        .and_then(|p| p.management_address.as_ref())
        .and_then(|url| url.strip_prefix("http://")?.strip_suffix("/sios/"))
        .map(str::to_owned);
    let eligible = candidate.is_ok();
    let summary = candidate.as_ref().ok().map(|plan| &plan.summary);
    data["ap"] = json!({"target":target,"port_carrier":carrier,"port_mode":profile.get("swrt_uplink").map(|p|&p["main"]["port_mode"]),
        "bridge_mac":mac,"return_address":return_address,"eligible":eligible,"summary":summary,"reason":candidate.as_ref().err().map(|e|e.message()),"allowed":allowed});
    data["can_switch"] = json!(allowed && eligible && (ap || carrier == Some(true)));
    data["revision"] = json!(revision);
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_config_from_live_and_never_offers_a_switch() {
        let net = json!({"lan":{".type":"interface","proto":"static","device":"br-lan"},"wan":{".type":"interface","proto":"dhcp"},"cell":{"proto":"qmodem_runtime"}});
        let mut dhcp = json!({"lan":{".type":"dhcp","interface":"lan","dhcpv4":"server","ra":"server","dhcpv6":"disabled"}});
        let live = json!({"up":true,"l3_device":"br-lan","ipv4-address":[{"address":"192.0.2.7"},{"address":"invalid"}]});
        let r = report(&net, &dhcp, &live, true, true);
        assert_eq!(r["role"], "router_config");
        assert_eq!(r["addresses"], json!(["192.0.2.7"]));
        assert_eq!(r["cellular_owner"], true);
        assert_eq!(r["can_switch"], false);
        dhcp["other"] = dhcp["lan"].clone();
        let r = report(&net, &dhcp, &Value::Null, false, false);
        assert_eq!(r["role"], "unknown");
        assert!(r["dhcp4"].is_null());
        assert_eq!(r["addresses"], json!([]));
        assert_eq!(r["can_switch"], false);
    }
    #[test]
    fn disabling_ipv4_does_not_disable_ra_or_establish_ap_mode() {
        let d = json!({"scope":{".type":"dhcp","interface":"lan","ignore":"1","ra":"server"}});
        let r = report(&Value::Null, &d, &Value::Null, false, false);
        assert_eq!(r["dhcp4"], "disabled");
        assert_eq!(r["ra"], "server");
        assert!(r["dhcp6"].is_null());
        assert_eq!(r["role"], "unknown");
    }
}
