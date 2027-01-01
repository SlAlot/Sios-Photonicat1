// The stock dispatcher authenticates and validates the public method schema.
// The local engine rechecks session rights. No bearer tokens in command arguments.
use crate::platform::{Error, Result, call};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};
mod disk;
mod session_qos;
mod usb;
mod ethernet;
mod mobile;
pub mod ota;
mod power;
mod sms;
const ENGINE: &str = "/usr/libexec/sios-engine";
pub const METHODS: &[&str] = &[
    "notifications_status",
    "notifications_action",
    "setup_status",
    "setup_progress",
    "hardware_status",
    "hardware_save",
    "config_submit",
    "config_status",
    "multiwan",
    "aggregation",
    "lan",
    "dns",
    "ipv6",
    "firewall",
    "client_access",
    "multicast",
    "flow_acceleration",
    "network_mode",
    "iptv",
    "lan_vlan",
    "mobile_network_status",
    "mobile_network_save",
    "modem_at",
    "diagnostics",
    "diagnostic_run",
    "system_log",
    "admin_info",
    "admin_change",
    "client_alias_set",
    "client_platform_set",
    "wifi_power",
    "wifi_radios",
    "wifi_share",
    "repeater",
    "repeater_scan",
    "guest",
    "usb_tether",
    "modems",
    "cellular",
    "cellular_quota_save",
    "modem_action",
    "modem_profile",
    "panel_read",
    "panel_control",
    "sms_list",
    "sms_send",
    "sms_delete",
    "sms_forward_settings",
    "sms_forward_configure",
    "packages_list",
    "packages_action",
    "packages_status",
    "plugins_list",
    "plugin_service",
    "reboot_schedule",
    "reboot_schedule_save",
    "system_reboot",
    "agent_status",
    "agent_action",
    "backup_info",
    "settings_backup_export",
    "settings_backup_inspect",
    "settings_backup_upload",
    "service_power",
    "ddns",
    "upnp",
    "sqm",
    "wireguard",
    "ota_status",
    "ota",
];
pub(crate) const KINDS: &[(&str, &str)] = &[
    ("wifi", "wireless"),
    ("wifi_power", "wifi_power"),
    ("wifi_radio", "wifi_radios"),
    ("guest", "guest"),
    ("repeater", "repeater"),
    ("usb_tether", "usb_tether"),
    ("wan", "wired"),
    ("port", "wired"),
    ("lan", "lan"),
    ("iptv", "iptv"),
    ("lan_vlan", "lan_vlan"),
    ("access_point", "network_mode"),
    ("dhcp_lease", "lan"),
    ("binding", "lan"),
    ("dns", "dns"),
    ("local_dns", "dns"),
    ("ipv6_wan", "ipv6"),
    ("ipv6_lan", "ipv6"),
    ("multiwan", "multiwan"),
    ("aggregation", "aggregation"),
    ("timezone", "system_time"),
    ("modem_profile", "modem_profile"),
    ("firewall", "firewall"),
    ("client_access", "client_access"),
    ("multicast", "multicast"),
    ("flow_acceleration", "flow_acceleration"),
    ("sqm", "sqm"),
    ("wireguard", "wireguard"),
    ("ddns", "ddns"),
    ("upnp", "upnp"),
    ("settings_restore", "settings_backup_inspect"),
];
fn invalid() -> Error {
    Error::new("invalid_input", "参数不完整或超出支持范围。")
}
fn offline() -> Error {
    Error::unavailable("设备服务")
}
fn conflict() -> Error {
    Error::new("conflict", "设备配置已变更，请重新读取。")
}
fn unsupported() -> Error {
    Error::new("unsupported", "当前设备或账号未启用该功能。")
}
fn engine(m: &str, args: &Value, token: &str) -> Result<Value> {
    invoke(ENGINE, m, args, token)
}
fn invoke(binary: &str, m: &str, args: &Value, token: &str) -> Result<Value> {
    let mut data = args.clone();
    data["ubus_rpc_session"] = json!(token);
    let mut child = Command::new(binary)
        .args(["call", m])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| offline())?;
    let sent = child
        .stdin
        .take()
        .ok_or_else(offline)?
        .write_all(data.to_string().as_bytes());
    let out = child.wait_with_output().map_err(|_| offline())?;
    if sent.is_err() || !out.status.success() || out.stdout.len() > 2097152 {
        return Err(offline());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| offline())?;
    if v["ok"] == true && !v["data"].is_null() {
        return Ok(v["data"].clone());
    }
    let err = &v["error"];
    let code = [
        "busy",
        "conflict",
        "unsupported",
        "session",
        "invalid_input",
        "not_found",
        "verification",
        "forbidden",
        "unconfirmed",
        "unavailable",
        "no_changes",
        "incorrect",
    ]
    .into_iter()
    .find(|c| err["code"] == *c)
    .unwrap_or("unconfirmed");
    Err(Error::new(
        code,
        err["message"].as_str().unwrap_or("设备未确认操作。"),
    ))
}
fn schedule_ready() -> bool {
    file("/etc/sios/lock-schedule-v1") && file("/var/run/wlmb-server/lock-schedule.ready")
}
fn schedule_allowed(can: impl Fn(&'static str) -> bool, ready: bool) -> bool {
    ready
        && ["cellular", "panel_read", "panel_control"]
            .into_iter()
            .all(can)
}
#[test]
fn schedule_requires_worker_and_all_grants() {
    assert!(!schedule_allowed(|_| true, false));
    for missing in ["cellular", "panel_read", "panel_control"] {
        assert!(!schedule_allowed(|m| m != missing, true));
    }
    assert!(schedule_allowed(|_| true, true));
}
fn file(path: &str) -> bool {
    Path::new(path).is_file()
}
fn board_power() -> Option<Value> {
    crate::BOARD.power().then(|| power::read().ok()).flatten()
}
fn usb() -> Option<Vec<Value>> {
    if !crate::BOARD.host() { return None; }
    let mut rows = vec![];
    let mut host = false;
    for entry in fs::read_dir("/sys/bus/usb/devices").ok()?.flatten() {
        let path = entry.path();
        if !usb::external(&path) {continue;}
        let get = |field: &str| {
            fs::read_to_string(path.join(field))
                .ok()
                .map(|s| s.trim().chars().take(80).collect::<String>())
        };
        if get("idVendor").is_none() {
            continue;
        }
        let speed = get("speed")
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|s| s.is_finite() && *s > 0.);
        if entry.file_name().to_string_lossy().starts_with("usb") {
            host |= speed >= Some(5000.);
            continue;
        }
        rows.push(
            json!({"name":get("product"),"speed":speed,"path":entry.file_name().to_string_lossy()}),
        );
    }
    host.then_some(rows)
}
// netifd drops disabled APs from interfaces. Keep only LAN profiles on a present PHY.
fn ap_bands(db: &Value, paths: &[std::path::PathBuf]) -> Vec<String> {
    let mut bands = Vec::new();
    for (_, ap) in db.as_object().into_iter().flatten() {
        if ap[".type"] != "wifi-iface" || ap["mode"] != "ap"
            || !(ap["network"] == "lan" || ap["network"] == json!(["lan"])) {
            continue;
        }
        let Some(id) = ap["device"].as_str() else { continue };
        let radio = &db[id];
        let Some(band @ ("2g" | "5g" | "6g")) = radio["band"].as_str() else { continue };
        let Some(path) = radio["path"].as_str().filter(|v| !v.is_empty()) else { continue };
        if radio[".type"] == "wifi-device" && paths.iter().any(|p| p.ends_with(path))
            && !bands.iter().any(|b| b == band) {
            bands.push(band.to_owned());
        }
    }
    bands
}
fn present_bands() -> Vec<String> {
    let paths: Vec<_> = fs::read_dir("/sys/class/ieee80211").into_iter().flatten().flatten()
        .filter_map(|p| fs::canonicalize(p.path().join("device")).ok()).collect();
    let Ok(data) = call("uci", "get", json!({"config":"wireless"})) else {return Vec::new()};
    ap_bands(&data["values"], &paths)
}

#[test]
fn disabled_lan_ap_is_still_manageable() {
    let db = json!({
        "radio":{".type":"wifi-device","path":"bus/slot","band":"5g"},
        "ap":{".type":"wifi-iface","mode":"ap","network":["lan"],"device":"radio","disabled":"1"}
    });
    assert_eq!(ap_bands(&db, &["/sys/devices/platform/bus/slot".into()]), ["5g"]);
    assert!(ap_bands(&db, &[]).is_empty());
    for (field,value) in [("mode","sta"), ("network","guest"),("device","missing")] {
        let mut other=db.clone();
        other["ap"][field]=json!(value);
        assert!(ap_bands(&other, &["/sys/devices/platform/bus/slot".into()]).is_empty());
    }
}

fn equipment(m: &str) -> bool {
    match m {
        "hardware_status" => usb().is_some() || board_power().is_some(),
        "hardware_save" => board_power().is_some(),
        "ota_status" | "ota" => file("/usr/libexec/swrt-upgrade"),
        "overview" | "device_identity" | "system_time" | "logout" | "capabilities" => true,
        _ if !file(ENGINE) => false,
        "agent_status" | "agent_action" => file("/etc/init.d/sios-agent"),
        "cellular_quota_save" => file("/var/run/sios-swrt-traffic.json") && equipment("cellular"),
        "multiwan" | "aggregation" => {
            file("/etc/init.d/sios-multiwan") && !file("/etc/init.d/mwan3") && file("/usr/bin/ping") && file("/usr/sbin/nft") && file("/etc/hotplug.d/iface/95-swrt-qmodem-mwan")
        }
        "modems"
        | "cellular"
        | "modem_at"
        | "modem_action"
        | "modem_profile"
        | "panel_read"
        | "panel_control"
        | "sms_list"
        | "sms_send"
        | "sms_delete"
        | "sms_forward_settings"
        | "sms_forward_configure" => {
            file("/usr/sbin/wlmb-server")
                && file("/etc/init.d/qmodem_network")
                && call(
                    "uci",
                    "get",
                    json!({"config":"qmodem","type":"modem-device"}),
                )
                .ok()
                .is_some_and(|raw| {
                    raw["values"].as_object().is_some_and(|rows| {
                        rows.values().any(|v| {
                            v["state"] == "enabled"
                                && v["name"].as_str().is_some_and(|s| !s.is_empty())
                        })
                    })
                })
        }
        "wifi_power" | "wifi_radios" | "wifi_share" | "guest" | "wireless" | "repeater"
        | "repeater_scan" => {
            (!present_bands().is_empty() || crate::device::handle("wireless", &json!({}), |_| false)
                .ok()
                .is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty()))
            ) && (!m.starts_with("repeater") || file("/usr/sbin/wpa_supplicant"))
        }
        "usb_tether" => usb().is_some() && file("/etc/hotplug.d/net/10-sios-usb"),
        "packages_list" | "packages_status" | "packages_action" | "plugins_list"
        | "plugin_service" => file("/usr/bin/apk"),
        "mobile_network_status" | "mobile_network_save" => {
            file("/etc/init.d/qmodem_network") && mobile::available()
        }
        "iptv" => file("/proc/net/vlan/config") && file("/etc/config/swrt_uplink"),
        "lan_vlan" => {
            file("/usr/lib/ucode/rtnl.so") && file("/sys/class/net/br-lan/bridge/vlan_filtering")
        }
        "wireguard" => {
            file("/usr/bin/wg")
                && file("/lib/netifd/proto/wireguard.sh")
                && Path::new("/sys/module/wireguard").is_dir()
        }
        "upnp" => file("/etc/init.d/miniupnpd"),
        "sqm" => {
            file("/etc/init.d/sqm")
                && file("/sbin/tc")
                && Path::new("/sys/module/ifb").is_dir()
                && Path::new("/sys/module/sch_cake").is_dir()
        }
        "ddns" => file("/etc/init.d/ddns"),
        "flow_acceleration" => file("/usr/sbin/nft") || file("/sbin/nft"),
        "reboot_schedule" | "reboot_schedule_save" => {
            file("/etc/cron.d/sios") || file("/etc/init.d/sios-ports")
        }
        _ => true,
    }
}
pub fn discover(profile: &mut Value, allowed: &[&str]) {
    let power = allowed.contains(&"hardware_status") && board_power().is_some();
    let host = allowed.contains(&"hardware_status") && usb().is_some();
    let disk = host && file("/usr/libexec/swrt-disk-keepalive") && disk::read().is_ok();
    if allowed.contains(&"wireless") && file(ENGINE) {
        let bands=present_bands();
        if !bands.is_empty() { profile["bands"]=json!(bands); }
    }
    let wifi = file(ENGINE)
        && profile["bands"]
            .as_array()
            .is_some_and(|bands| !bands.is_empty());
    let cellular = std::cell::OnceCell::new();
    let mut methods: Vec<&str> = allowed
        .iter()
        .copied()
        .filter(|m| match *m {
            "hardware_status" => power || host,
            "hardware_save" => (power && crate::BOARD.power_write()) || disk,
            "modem_at" => {
                allowed.contains(&"cellular")
                    && allowed.contains(&"panel_control")
                    && *cellular.get_or_init(|| equipment("cellular"))
            }
            "mobile_network_status" | "mobile_network_save" => {
                allowed.contains(&"cellular")
                    && allowed.contains(&"mobile_network_status")
                    && (*m == "mobile_network_status" || allowed.contains(&"modem_action"))
                    && equipment(m)
            }
            "setup_status" | "setup_progress" => {
                file(ENGINE)
                    && allowed.contains(&"admin_change")
                    && allowed.contains(&"setup_progress")
                    && allowed.contains(&"wireless")
                    && wifi
            }
            "wifi_power" | "wifi_radios" | "wifi_share" | "guest" | "wireless" => wifi,
            "repeater" | "repeater_scan" => wifi && file("/usr/sbin/wpa_supplicant"),
            "cellular" | "modems" | "modem_action" | "modem_profile" | "panel_read"
            | "panel_control" => *cellular.get_or_init(|| equipment("cellular")),
            "cellular_quota_save" => {
                allowed.contains(&"cellular")
                    && file("/var/run/sios-swrt-traffic.json")
                    && *cellular.get_or_init(|| equipment("cellular"))
            }
            m if m.starts_with("sms_") => {
                allowed.contains(&"cellular")
                    && allowed.contains(&"panel_read")
                    && *cellular.get_or_init(|| equipment("cellular"))
            }
            "wired" => file(ENGINE) && file("/etc/config/swrt_uplink"),
            _ => equipment(m),
        })
        .collect();
    if !methods.contains(&"config_status") {
        methods.retain(|m| *m != "config_submit")
    }
    let mut features = vec!["swrt"];
    if schedule_allowed(|m| methods.contains(&m), schedule_ready()) {
        features.push("lock_schedule");
    }
    if methods.contains(&"ota")
        && methods.contains(&"ota_status")
        && file("/www-sios/cgi-bin/sios-firmware-upload")
    {
        features.push("firmware_upload")
    }
    if methods.contains(&"plugins_list")
        && file("/www-sios/cgi-bin/sios-plugin-view")
        && file("/www/cgi-bin/luci")
    {
        features.push("plugin_view")
    }
    if methods.contains(&"packages_action") && file("/www-sios/cgi-bin/sios-package-upload") {
        features.push("package_upload")
    }
    if methods.contains(&"wired")
        && methods.contains(&"client_access")
        && ethernet::ports(&Value::Null).is_some()
    {
        features.push("ports")
    }
    if power {
        features.extend(["photonicat","battery"]);
        if methods.contains(&"hardware_save") { features.push("battery_policy"); }
    }
    if host {
        features.push("usb")
    }
    if methods.contains(&"client_access") {
        features.extend(["clients", "topology", "traffic"])
    }
    let kinds: Vec<_> = KINDS
        .iter()
        .filter(|(_, m)| methods.contains(m) && methods.contains(&"config_submit"))
        .map(|(k, _)| *k)
        .collect();
    profile["features"] = json!(features);
    profile["methods"] = json!(methods);
    profile["kinds"] = json!(kinds);
}
// The WAN dashboard has the same grant as the traffic feature. Cellular
// limits belong to the separate quota reader, never to the aggregate ledger.
fn filter_traffic(v: &mut Value, allowed: bool) {
    let Some(system) = v["system"].as_object_mut() else { return };
    if !allowed {
        system.remove("traffic");
        system.remove("rates");
    } else if let Some(traffic) = system.get_mut("traffic").and_then(Value::as_object_mut) {
        traffic.remove("quota");
    }
}

#[test]
fn dashboard_meter_respects_capabilities() {
    let mut v = json!({"system":{"uptime":5,"traffic":{"quota":{},"todayBytes":12},"rates":{}}});
    filter_traffic(&mut v, true);
    assert_eq!(v["system"]["traffic"], json!({"todayBytes":12}));
    filter_traffic(&mut v, false);
    assert_eq!(v["system"], json!({"uptime":5}));
}

pub fn handle(m: &str, args: &Value, token: &str, can: impl Fn(&str) -> bool) -> Result<Value> {
    match m {
        "overview" => {
            let mut v = if args["clients_only"]=="1" {
                if !can("client_access"){return Ok(json!({"devices":[]}));}
                engine(m,args,token)?
            } else {engine(m, args, token).or_else(|_| crate::device::handle(m, args, &can))?};
            v["version"]=json!(env!("CARGO_PKG_VERSION"));
            v["firmware_version"]=json!(concat!("Sios-",env!("CARGO_PKG_VERSION")));
            filter_traffic(&mut v, can("client_access"));
            if !can("wired") {
                v["wan"] = Value::Null;
                v["uplink"] = Value::Null
            }
            if !can("cellular") {
                v["radio"] = json!({"stale":true,"serving":[]})
            }
            if !can("wireless") {
                v["lan"]["wireless"] = json!([]);
                v["wifi_bands"] = Value::Null
            }
            if !can("client_access") {
                v["lan"]["devices"] = json!([])
            }
            if v["lan"].is_object() {
                v["lan"]["ports"] = if can("wired") && can("client_access") {
                    json!(ethernet::ports(&v["uplink"]))
                } else {
                    Value::Null
                };
            }
            if args["clients_only"] == "1" {
                return Ok(v["lan"].clone());
            }
            if can("hardware_status") {
                v["power"] = json!(board_power())
            }
            if v["board"]["model"].is_null() {
                v["board"] = crate::device::handle("device_identity", &json!({}), |_| false)?
            }
            return Ok(v);
        }
        "multiwan" | "aggregation" => {
            return engine(m, args, token);
        }
        "hardware_status" => {
            let power = board_power();
            let devices = usb();
            if power.is_none() && devices.is_none() {
                return Err(offline());
            }
            return Ok(
                json!({"ok":true,"power":power,"devices":devices,"usb":devices.as_ref().and_then(|_|usb::status().ok()),"disk":devices.as_ref().and_then(|_|disk::read().ok())}),
            );
        }
        "hardware_save" => {
            if !can("hardware_status") {
                return Err(unsupported());
            }
            if args["section"]=="usb" {return Err(unsupported());}
            if args["section"] == "disk" && usb().is_some() {
                return disk::save(args);
            }
            return power::save(args);
        }
        "config_submit" => {
            let (_, source) = KINDS
                .iter()
                .find(|(k, _)| args["kind"] == *k)
                .ok_or_else(unsupported)?;
            if !can("config_status")
                || !can(source)
                || !equipment(source)
                || args["revision"].as_str().is_none_or(str::is_empty)
            {
                return Err(unsupported());
            }
            let body: Value = serde_json::from_str(args["payload"].as_str().ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            if args["kind"] == "aggregation" && body.get("order").is_some()
                && (!can("multiwan") || !equipment("multiwan"))
            {
                return Err(unsupported());
            }
            if !body.is_object() {
                return Err(invalid());
            }
        }
        "config_status"
            if args.get("id").is_some()
                && args["id"]
                    .as_str()
                    .is_none_or(|s| s.len() != 32 || !s.bytes().all(|b| b.is_ascii_hexdigit())) =>
        {
            return Err(invalid());
        }
        "setup_progress" | "setup_status"
            if !can("admin_change")
                || !can("setup_progress")
                || !can("wireless")
                || !equipment("wireless") =>
        {
            return Err(unsupported());
        }
        "modem_at" if !can("cellular") || !can("panel_control") => return Err(unsupported()),
        "mobile_network_status" | "mobile_network_save" => {
            if !can("cellular")
                || !can("mobile_network_status")
                || m == "mobile_network_save" && !can("modem_action")
                || !equipment(m)
            {
                return Err(unsupported());
            }
            return mobile::request(m, args, token);
        }
        "cellular_quota_save" if !can("cellular") => return Err(unsupported()),
        "modem_profile" => return Err(Error::new("unsupported", "请通过配置任务更新拨号参数。")),
        "panel_control" if args["method"] == "configure" => return Err(unsupported()),
        "panel_control" if args["method"] == "lock_schedule_save" => {
            if !equipment(m) || !schedule_allowed(&can, schedule_ready()) {
                return Err(unsupported());
            }
            let payload = args["payload"]
                .as_str()
                .and_then(|s| serde_json::from_str(s).ok())
                .filter(crate::lock_schedule::valid_request)
                .ok_or_else(|| Error::new("invalid_input", "定时锁定参数无效或时段冲突。"))?;
            return engine(
                m,
                &json!({"method":"lock_schedule_save","payload":payload.to_string()}),
                token,
            );
        }
        _ => {}
    }
    if !equipment(m) {
        return Err(unsupported());
    }
    if m.starts_with("sms_") {
        return sms::handle(m, args, token, can);
    }
    if matches!(m, "ota_status" | "ota") {
        if m == "ota" && !can("ota_status") {
            return Err(unsupported());
        }
        let mut v = ota::request(m, args)?;
        if m == "ota_status" && can("ota") && file("/www-sios/cgi-bin/sios-firmware-upload") {
            v["localUpload"] = json!(true);
            v["allowed"] = json!(v["eligible"] == true && matches!(v["filesystem"].as_str(),Some("ext4" | "squashfs")));
            v["online"] = json!(v["eligible"] == true);
            v["max_bytes"] = json!(402653184);
        }
        if m == "ota_status" {
            v["bootId"] = json!(
                fs::read_to_string("/proc/sys/kernel/random/boot_id")
                    .ok()
                    .map(|s| s.trim().to_string())
            );
        }
        return Ok(v);
    }
    let mut v = engine(m, args, token)?;
    if m == "cellular" {
        let _ = session_qos::supplement(&mut v);
        let quota = can("cellular_quota_save")
            && v["quota"]["usage"]["stale"] == false
            && v["quota"]["usage"]["observed"] == true;
        let caps = &mut v["capabilities"];
        if caps.is_object() {
            caps["quota"] = json!(quota);
            caps["configure"] = json!(false);
            caps["smsForward"] = json!(
                caps["smsForward"] == true
                    && can("sms_forward_settings")
                    && can("sms_forward_configure")
            );
            caps["sms"] = json!(caps["sms"] == true && can("sms_list") && can("panel_read"));
            caps["smsSend"] = json!(caps["smsSend"] == true && can("sms_send"));
            caps["smsDelete"] = json!(caps["smsDelete"] == true && can("sms_delete"));
        }
    }
    Ok(v)
}
