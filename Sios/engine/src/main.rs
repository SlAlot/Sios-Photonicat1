mod admin;
#[cfg(unix)]
mod agent;
mod air6;
mod radio_feed;
#[cfg(unix)]
mod air6_lock;
#[cfg(unix)]
mod air6_lights;
#[cfg(unix)]
mod air6_notify;
#[cfg(unix)]
mod reboot_schedule;
#[cfg(unix)]
mod sms_forward;
#[cfg(unix)]
mod air6_traffic;
#[cfg(unix)]
mod air6_quota;
#[cfg(unix)]
mod air6_update;
#[cfg(unix)]
mod air6_modem_flash;
#[cfg(unix)]
mod air6_packages;
#[cfg(unix)]
mod air6_plugin_menus;
#[cfg(unix)]
mod air6_mobile;
mod air6_cellular;
#[cfg(unix)]
mod air6_identity;
mod ap_bridge;
mod ap_mode;
mod client_access;
mod clients;
mod config;
mod ddns;
mod extra_links;
mod firmware;
mod iptv;
mod ipv6;
mod lan_vlan;
mod maintenance;
mod modem;
mod multicast;
mod multiwan;
mod network;
mod network_mode;
mod panel;
mod platform;
mod repeater_scan;
mod routing;
mod service_power;
mod settings_backup;
mod setup;
#[cfg(unix)]
mod hnat_qos;
mod flow_acceleration;
mod sqm;
mod system_log;
mod system_time;
mod upnp;
#[cfg(any(feature = "usb-tether", feature = "usb-output"))]
mod usb_ports;
mod wan_vlan;
mod wifi_radio;
mod wifi_share;
mod wired;
mod wireguard;
mod wireless;

use platform::{Error, Result, access, call};
use serde_json::{Value, json};
use std::io::{self, Read};
use std::thread;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const METHODS: &[(&str, &[(&str, &str)])] = &[
    ("capabilities", &[]),
    ("lan", &[("device_names", "")]),
    ("dns", &[]),
    ("ipv6", &[]),
    ("multiwan", &[]),
    ("aggregation", &[]),
    ("repeater", &[]),
    ("repeater_scan", &[("radio", "")]),
    #[cfg(feature = "usb-tether")]
    ("usb_tether", &[]),
    #[cfg(feature = "usb-output")]
    ("usb_output", &[]),
    ("multicast", &[]),
    ("iptv", &[]),
    ("lan_vlan", &[]),
    ("network_mode", &[]),
    ("hnat_qos", &[]),
    ("flow_acceleration", &[]),
    (
        "hnat_qos_save",
        &[("mode", ""), ("expected", ""), ("profile", ""), ("expected_profile", ""), ("peer", ""), ("expected_peer", "")],
    ),
    ("sqm", &[]),
    ("upnp", &[]),
    ("ddns", &[]),
    ("wireguard", &[]),
    ("diagnostics", &[]),
    ("diagnostic_run", &[("id", "")]),
    ("backup_info", &[]),
    (
        "settings_backup_export",
        &[("action", ""), ("download", ""), ("offset", "")],
    ),
    ("settings_backup_inspect", &[("file", ""), ("upload", "")]),
    (
        "settings_backup_upload",
        &[
            ("action", ""),
            ("upload", ""),
            ("offset", ""),
            ("total", ""),
            ("chunk", ""),
        ],
    ),
    #[cfg(unix)]
    ("agent_status", &[]),
    #[cfg(unix)]
    (
        "agent_action",
        &[
            ("action", ""),
            ("vendor", ""),
            ("format", ""),
            ("url", ""),
            ("key", ""),
            ("model", ""),
            ("thinking", ""),
            ("pin", ""),
            ("prompt", ""),
            ("id", ""),
            ("category", ""),
            ("content", ""),
            ("payload", ""),
            ("enabled", ""),
        ],
    ),
    ("system_log", &[]),
    ("system_time", &[]),
    #[cfg(unix)]
    ("device_identity", &[]),
    ("guest", &[]),
    ("firewall", &[]),
    (
        "service_power",
        &[
            ("service", ""),
            ("action", ""),
            ("expected", ""),
            ("ticket", ""),
        ],
    ),
    ("client_access", &[]),
    ("client_platform_set", &[("mac", ""), ("platform", "")]),
    ("client_alias_set", &[("mac", ""), ("alias", "")]),
    (
        "config_submit",
        &[("id", ""), ("kind", ""), ("payload", ""), ("revision", "")],
    ),
    ("config_status", &[("id", "")]),
    ("overview", &[("wifi_observed", ""), ("clients_only", "")]),
    ("logout", &[]),
    ("admin_info", &[]),
    ("setup_status", &[]),
    (
        "setup_progress",
        &[("expected", ""), ("step", ""), ("password_mode", ""), ("skip", "")],
    ),
    (
        "admin_change",
        &[("action", ""), ("current", ""), ("value", "")],
    ),
    ("wireless", &[]),
    ("wifi_power", &[]),
    ("wifi_radios", &[("inspect", "")]),
    ("wifi_share", &[("section", ""), ("revision", "")]),
    ("wired", &[]),
    (
        "wan_save",
        &[
            ("protocol", ""),
            ("username", ""),
            ("password", ""),
            ("ipaddr", ""),
            ("netmask", ""),
            ("gateway", ""),
            ("dns", ""),
            ("revision", ""),
        ],
    ),
    (
        "wifi_save",
        &[
            ("section", ""),
            ("ssid", ""),
            ("security", ""),
            ("key", ""),
            ("revision", ""),
            ("peer_revision", ""),
        ],
    ),
    ("port_set", &[("mode", "")]),
    ("modems", &[]),
    ("cellular_quota_save", &[("daily_bytes", ""), ("monthly_bytes", ""), ("daily_unit", ""), ("monthly_unit", ""), ("daily_mb", ""), ("monthly_mb", ""), ("reset_day", ""), ("reset_minute", "")]),
    ("cellular", &[("modem", "")]),
    (
        "panel_read",
        &[
            ("method", ""),
            ("modem", ""),
            ("force", "bool"),
            ("job", ""),
        ],
    ),
    ("panel_control", &[("method", ""), ("payload", "")]),
    ("modem_action", &[("section", ""), ("action", "")]),
    ("modem_at", &[("section", ""), ("command", "")]),
    ("sms_list", &[("section", ""), ("refresh", "bool")]),
    (
        "sms_send",
        &[("section", ""), ("recipient", ""), ("content", "")],
    ),
    ("sms_delete", &[("section", ""), ("ids", "")]),
    ("ota_status", &[]),
    #[cfg(unix)]
    ("packages_list", &[("tab", ""), ("query", ""), ("page", "")]),
    #[cfg(unix)]
    ("packages_action", &[("action", ""), ("package", "")]),
    #[cfg(unix)]
    ("packages_status", &[]),
    #[cfg(unix)]
    ("plugins_list", &[("menus", "")]),
    #[cfg(unix)]
    ("plugin_service", &[("package", ""), ("service", ""), ("action", "")]),
    #[cfg(unix)]
    ("system_reboot", &[]),
    ("sms_forward_settings", &[]),
    ("sms_forward_configure", &[("enabled","bool"),("token",""),("clearToken","bool"),("interval","")]),
    ("reboot_schedule", &[]),
    ("reboot_schedule_save", &[("enabled","bool"),("time",""),("days","")]),
    ("notifications_status", &[("latest_id", ""), ("revision", "")]),
    ("notifications_action", &[("action", ""), ("id", ""), ("payload", "")]),
    ("modem_flash_status", &[]),
    ("mobile_network_status", &[]),
    ("mobile_network_save", &[("action", ""), ("rat", ""), ("apn", ""), ("automatic", "bool"), ("iptype", ""), ("flight", "bool")]),
    (
        "modem_flash_action",
        &[("action", ""), ("slots", ""), ("stage", "")],
    ),
    (
        "ota",
        &[
            ("action", ""),
            ("source", ""),
            ("sha256", ""),
            ("keep", "bool"),
        ],
    ),
];

fn overview(session: &str, wifi_observed: bool) -> Value {
    if air6::active() {
        return air6::overview();
    }
    let (panel, uplink, routes, wan) = thread::scope(|scope| {
        let panel = scope.spawn(|| {
            call(
                "network-panel",
                "status",
                json!({"ubus_rpc_session":session}),
            )
        });
        let uplink = scope.spawn(|| call("luci.swrt_advanced", "uplink", json!({})));
        let wan = scope.spawn(network::wan_status);
        let routes = network::routes();
        (
            panel.join().unwrap_or(Err(Error::unavailable("状态采集"))),
            uplink.join().unwrap_or(Err(Error::unavailable("上联"))),
            routes,
            wan.join().unwrap_or(Value::Null),
        )
    });
    let sample = panel.ok().filter(|v| v["ok"] == true);
    let data = sample.as_ref().map(|v| &v["data"]).unwrap_or(&Value::Null);
    let radio = &data["radio"];
    let system = &data["system"];
    let lan = &system["lan"];
    let wireless = network::wireless_overview(&lan["wireless"]);
    let lan_bridge = wan["connections"]
        .as_array()
        .and_then(|links| {
            links
                .iter()
                .find(|link| link["id"] == "lan" && link["up"] == true)
        })
        .and_then(|link| link["device"].as_str());
    let board_name = std::fs::read_to_string("/tmp/sysinfo/board_name").unwrap_or_default();
    let mut uplink = uplink.unwrap_or(Value::Null);
    if uplink.is_object() && board_name.trim() == "nradio,wt9106" {
        uplink["port_label"] = json!("WAN / LAN");
    }
    let mut result = json!({
        "version": VERSION, "config_revision":config::revision().ok(),
        "setup_step":setup::current_step().ok(),
        "wlmb_available": sample.is_some(),
        "board": system["board"],
        "system": {
            "uptime": system["uptimeSeconds"], "cpu": system["cpuUsage"],
            "memory": system["memory"], "temperature": system["temperature"]["celsius"],
            "temperature_stale": system["temperature"]["stale"],
            "traffic": system["traffic"], "rates": system["network"]["rates"],
            "observedAtMs": system["observedAtMs"],
            "stale": system["stale"]
        },
        "radio": {
            "operator": radio["operator"], "pending": radio["pending"], "stale": radio["stale"],
            "age": radio["ageMs"], "serving": radio["serving"], "carriers": radio["carriers"],
            "neighbors": radio["neighbors"], "model": radio["modem"]["model"],
            "neighborState": radio["neighborState"], "modemId": data["selectedModem"],
            "neighborsSupported": data["capabilities"]["neighbors"], "lockCell": data["capabilities"]["lockCell"],
            "temperature": radio["temperature"]["celsius"],
            "temperature_stale": radio["temperature"]["stale"],
        },
        "lan": {
            "devices": clients::observed(lan, lan_bridge), "ports": network::physical_ports(board_name.trim(), &lan["ports"]),
            "stale": lan["stale"], "wireless": wireless
        },
        "wifi_bands": {
            "supported": lan["controls"]["bandUnifySupported"],
            "known": lan["controls"]["bandUnifyStateKnown"],
            "enabled": lan["controls"]["bandUnifyEnabled"]
        },
        "link_features":extra_links::features(board_name.trim()),
        "uplink": uplink, "routes": routes, "wan": wan
    });
    if wifi_observed && lan["stale"] == false && system["stale"] == false {
        result["lan"]["observed_radios"] = network::observed_radios(&lan["wireless"]);
    }
    result
}

fn string<'a>(args: &'a Value, field: &str) -> Result<&'a str> {
    args[field]
        .as_str()
        .ok_or_else(|| Error::new("invalid_input", "请求参数不完整。"))
}

fn dispatch(method: &str, args: Value) -> Result<Value> {
    if !METHODS.iter().any(|(name, _)| *name == method) {
        return Err(Error::new("unknown_method", "此功能不可用。"));
    }
    let session = string(&args, "ubus_rpc_session").map_err(|_| Error::session())?;
    access(session, method)?;
    // Keep the guide, its Wi-Fi task and the login/session helpers reachable.
    if air6::firmware() && !matches!(method, "overview"|"setup_status"|"setup_progress"|"logout"|
        "admin_info"|"admin_change"|"wireless"|"lan"|"cellular"|"diagnostic_run"|"config_status")
        && !(method == "config_submit" && args["kind"]=="wifi")
        && setup::current_step()? != 0 {
        return Err(Error::new("setup_required","请先完成首次设置。"));
    }
    #[cfg(unix)]
    match method {
        "hnat_qos" => return hnat_qos::request(None),
        "hnat_qos_save" => return hnat_qos::request(Some(&args)),
        "mobile_network_status" => return air6_mobile::status(),
        "mobile_network_save" => return air6_mobile::save(&args),
        "modem_flash_status" => return air6_modem_flash::status(session),
        "modem_flash_action" => return air6_modem_flash::action(session, &args),
        "packages_list" if air6::firmware() => return air6_packages::list(&args),
        "packages_action" if air6::firmware() => return air6_packages::action(&args),
        "packages_status" if air6::firmware() => return Ok(air6_packages::status()),
        "plugins_list" if air6::firmware() => {
            return air6_packages::plugins(session, args["menus"] != "0");
        }
        "plugin_service" if air6::firmware() => return air6_packages::control(&args),
        "sms_forward_settings" if air6::firmware() => return sms_forward::status(),
        "sms_forward_configure" if air6::firmware() => return sms_forward::configure(&args),
        "reboot_schedule" if air6::firmware() => return reboot_schedule::status(),
        "reboot_schedule_save" if air6::firmware() => {
            access(session, "system_reboot")?;
            return reboot_schedule::save(&args);
        }
        "system_reboot" if air6::firmware() => return air6_packages::reboot(),
        "agent_status" => {
            access(session, "agent_action")?;
            return agent::action("status", &args);
        }
        "agent_action" => {
            let action = string(&args, "action")?;
            return agent::action(action, &args);
        }
        "notifications_status" => return air6_notify::status(&args),
        "notifications_action" => return air6_notify::action(&args),
        _ => {}
    }
    if air6::active() {
        match method {
            "cellular" => return air6::cellular(&args),
            #[cfg(unix)]
            "cellular_quota_save" if air6::firmware() => return air6_quota::configure(&args),
            "modems" => return Ok(air6::modems()),
            "modem_at" if air6::firmware() => return air6_cellular::at(&args),
            "sms_list" if air6::firmware() => return air6_cellular::inbox(&args, "section"),
            "sms_send" if air6::firmware() => return air6_cellular::send(&args),
            "sms_delete" if air6::firmware() => return air6_cellular::delete(&args),
            #[cfg(unix)]
            "panel_read" if air6::firmware()
                && matches!(args["method"].as_str(), Some("lock_status" | "control_result")) =>
            {
                return air6_lock::read(session, &args);
            }
            #[cfg(unix)]
            "panel_control" if air6::firmware()
                && matches!(args["method"].as_str(), Some("lock_prepare" | "lock_execute" | "lock_retention")) =>
            {
                return air6_lock::control(session, &args);
            }
            "panel_read" if air6::firmware() && args["method"] == "settings" => {
                return air6_cellular::at_settings(session);
            }
            "panel_control" if air6::firmware()
                && matches!(args["method"].as_str(), Some("configure" | "at_prepare" | "at_execute")) =>
            {
                return air6_cellular::at_control(session, &args);
            }
            "panel_read" if air6::firmware() && args["method"] == "sms_list" => {
                access(session, "sms_list")?;
                return air6_cellular::inbox(&args, "modem");
            }
            "panel_control" if air6::firmware() && args["method"] == "sms_refresh" => {
                access(session, "sms_list")?;
                return air6_cellular::refresh(&args);
            }
            "repeater_scan" if !air6::firmware() => return Err(air6::unsupported()),
            "wireless" if !air6::firmware() => return Ok(air6::wireless()),
            "config_submit" if !air6::firmware() || !matches!(string(&args, "kind")?, "wifi" | "wifi_power" | "wifi_radio" | "guest" | "repeater" | "multiwan" | "aggregation"
                | "wan" | "port" | "lan" | "dhcp_lease" | "binding" | "dns" | "local_dns" | "ipv6_wan" | "ipv6_lan"
                | "timezone" | "settings_restore" | "access_point" | "iptv" | "lan_vlan" | "firewall" | "client_access" | "multicast" | "upnp" | "ddns" | "wireguard" | "sqm" | "flow_acceleration") => {
                return Err(air6::unsupported());
            }
            "wifi_share" | "wifi_power" | "wifi_radios" if !air6::firmware() => return Err(air6::unsupported()),
            "settings_backup_upload" | "service_power" | "setup_progress" if !air6::firmware() => return Err(air6::unsupported()),
            #[cfg(unix)]
            "ota" if air6::firmware() => return air6_update::action(session, &args),
            #[cfg(unix)]
            "ota_status" if air6::firmware() => return air6_update::status(session),
            "modem_action"
            | "modem_at"
            | "sms_list"
            | "sms_send"
            | "sms_delete"
            | "panel_control"
            | "panel_read"
            | "ota"
            | "ota_status" => return Err(air6::unsupported()),
            _ => {}
        }
    }
    match method {
        "service_power" => service_power::change(session, &args),
        "capabilities" => Ok(routing::capabilities()),
        "repeater_scan" => repeater_scan::scan(string(&args, "radio")?),
        "network_mode" => network_mode::read(session),
        "diagnostics" => maintenance::diagnostics_info(session),
        "diagnostic_run" => maintenance::diagnostic_run(string(&args, "id")?),
        "backup_info" => settings_backup::info(session),
        "settings_backup_export" => settings_backup::export(session, &args),
        "settings_backup_inspect" => settings_backup::inspect(session, &args),
        "settings_backup_upload" => settings_backup::stage(session, &args),
        "system_log" => system_log::read(session),
        "system_time" => system_time::read(session),
        #[cfg(unix)]
        "device_identity" if air6::firmware() => Ok(air6_identity::read()),
        "client_alias_set" if air6::firmware() => {
            clients::set_alias(string(&args, "mac")?, string(&args, "alias")?)
        }
        "client_platform_set" => {
            clients::set_platform(string(&args, "mac")?, string(&args, "platform")?)
        }
        "repeater" | "usb_tether" | "usb_output" | "lan" | "guest" | "firewall" | "dns"
        | "ipv6" | "multiwan" | "aggregation" | "sqm" | "ddns" | "wireguard" | "upnp" | "flow_acceleration"
        | "client_access" | "multicast" | "iptv" | "lan_vlan" => {
            let include_names = method == "lan"
                && args["device_names"] == "1"
                && maintenance::permit(session, "ubus", "sios", "dns")?;
            let mut data = routing::read(method, include_names)?;
            if matches!(method, "firewall" | "ddns") {
                data["service"] = service_power::describe(session, method);
            }
            if matches!(method, "flow_acceleration" | "sqm")
                && maintenance::permit(session, "ubus", "sios", "hnat_qos")?
            {
                match hnat_qos::request(None) {
                    Ok(qos) => data["hnat_qos"] = qos,
                    Err(error) => data["hnat_qos_error"] = json!(error.message()),
                }
            }
            Ok(data)
        }
        "config_submit" => {
            let payload: Value = serde_json::from_str(string(&args, "payload")?)
                .map_err(|_| Error::new("invalid_input", "配置参数格式无效。"))?;
            config::submit(
                session,
                string(&args, "id")?,
                string(&args, "kind")?,
                &payload,
                string(&args, "revision")?,
            )
        }
        "config_status" => config::status(session, args["id"].as_str()),
        "overview" if args["clients_only"] == "1" && air6::firmware() => air6::lan_clients(),
        "overview" => Ok(overview(session, args["wifi_observed"] == "1")),
        "logout" => call("session", "destroy", json!({"ubus_rpc_session": session})),
        "admin_info" => admin::info(session),
        "setup_status" => setup::status(),
        "setup_progress" => setup::progress(session, &args),
        "admin_change" => admin::change(session, &args),
        "wireless" => wireless::read(),
        "wifi_power" => wireless::power_read(session),
        "wifi_radios" if args.get("inspect").is_some() => wifi_radio::inspect_six(string(&args, "inspect")?),
        "wifi_radios" => wifi_radio::read(session),
        "wifi_share" => wifi_share::read(
            session,
            string(&args, "section")?,
            string(&args, "revision")?,
        ),
        "wired" => wired::status(),
        "wan_save" | "wifi_save" | "port_set" => Err(Error::new(
            "upgrade_required",
            "请刷新 Sios，使用新版的应用按钮。",
        )),
        "modems" => modem::list(),
        "cellular_quota_save" => Err(air6::unsupported()),
        "cellular" => panel::cellular(session, &args),
        "panel_read" => panel::read(session, &args),
        "panel_control" => panel::control(session, &args),
        "modem_action" => modem::action(&args),
        "modem_at" => modem::at(&args),
        "sms_list" => modem::sms_list(&args),
        "sms_send" => modem::sms_send(&args),
        "ota_status" => platform::checked(call("luci.swrt_advanced", "status", json!({}))?),
        "ota" => {
            let (method, payload) = match string(&args, "action")? {
                "check" => ("check", json!({})),
                "download" => ("download", json!({})),
                "source" => {
                    let source = string(&args, "source")?;
                    if !matches!(source, "github" | "proxy") {
                        return Err(Error::new("invalid_input", "无效的更新源。"));
                    }
                    ("set_source", json!({"source":source}))
                }
                "install" => ("install", firmware::install_payload(&args)?),
                _ => return Err(Error::new("invalid_input", "无效的更新操作。")),
            };
            platform::checked(call("luci.swrt_advanced", method, payload)?)
        }
        _ => unreachable!(),
    }
}

fn describe() -> Value {
    let mut list = serde_json::Map::new();
    for (method, fields) in METHODS {
        let mut schema = serde_json::Map::new();
        schema.insert("ubus_rpc_session".into(), json!(""));
        for (key, kind) in *fields {
            schema.insert(
                (*key).into(),
                if *kind == "bool" {
                    json!(false)
                } else {
                    json!("")
                },
            );
        }
        list.insert((*method).into(), Value::Object(schema));
    }
    Value::Object(list)
}

fn run() -> Result<Value> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        #[cfg(unix)]
        Some("air6-modem-flash-worker") => {
            let action = args.next().unwrap_or_default();
            let fd = args.next().and_then(|arg| arg.parse().ok()).unwrap_or(-1);
            let firmware_fd = args.next().and_then(|arg| arg.parse().ok()).unwrap_or(-1);
            air6_modem_flash::worker(&action, fd, firmware_fd).map(|_| Value::Null)
        }
        #[cfg(unix)]
        Some("install-air6-firmware") => air6_update::install().map(|_| Value::Null),
        #[cfg(unix)]
        Some("air6-system-update-worker") => {
            let fd = args.next().and_then(|arg| arg.parse().ok()).unwrap_or(-1);
            air6_update::online_worker(fd).map(|_| Value::Null)
        }
        #[cfg(unix)]
        Some("air6-lock-boot") => {
            if air6_lock::boot().is_err() {
                std::process::exit(1);
            }
            Ok(Value::Null)
        }
        #[cfg(unix)]
        Some("air6-lock-worker") => {
            air6_lock::worker(&args.next().unwrap_or_default()).map(|_| Value::Null)
        }
        Some("run-settings-restore") => {
            let mut session = String::new();
            io::stdin()
                .take(33)
                .read_to_string(&mut session)
                .map_err(|_| Error::session())?;
            config::run_queued_restore(&session, &args.next().unwrap_or_default())?;
            Ok(Value::Null)
        }
        Some("firewall-restore") => {
            service_power::watch(&args.next().unwrap_or_default()).map(|_| Value::Null)
        }
        Some("observe-dhcp-client") => clients::observe_dhcp()
            .map(|()| Value::Null)
            .map_err(|_| Error::unavailable("DHCP 指纹缓存")),
        #[cfg(any(feature = "usb-tether", feature = "usb-output"))]
        Some("usb-identify") => usb_ports::identify(args.next().as_deref().unwrap_or("")),
        #[cfg(feature = "usb-output")]
        Some("usb-gadget") => extra_links::gadget_action(args.next().as_deref().unwrap_or("")),
        Some("air6-multiwan") => multiwan::air6_nft::service(),
        Some("air6-multiwan-stop") => multiwan::air6_nft::stop(),
        #[cfg(unix)]
        Some("package-worker") => {
            let id = args.next().unwrap_or_default();
            let action = args.next().unwrap_or_default();
            let package = args.next().unwrap_or_default();
            let unsigned = args.next().as_deref() == Some("1");
            air6_packages::worker(&id, &action, &package, unsigned)
        }
        Some("list") => Ok(describe()),
        Some("call") => {
            let method = args
                .next()
                .ok_or_else(|| Error::new("invalid_input", "缺少请求名称。"))?;
            // The backup file is escaped in the rpcd JSON envelope and, on
            // restore, also in the config payload. Keep ordinary RPCs bounded.
            let max = if matches!(
                method.as_str(),
                "settings_backup_inspect" | "settings_backup_upload" | "config_submit"
            ) {
                64 * 1024
            } else {
                16 * 1024
            };
            let mut input = Vec::new();
            io::stdin()
                .take(max as u64 + 1)
                .read_to_end(&mut input)
                .map_err(|_| Error::new("invalid_input", "无法读取请求。"))?;
            if input.len() > max {
                return Err(Error::new("invalid_input", "请求过长。"));
            }
            let params = serde_json::from_slice(&input)
                .map_err(|_| Error::new("invalid_input", "请求格式无效。"))?;
            dispatch(&method, params).map(|data| json!({"ok":true,"data":data}))
        }
        _ => Err(Error::new("invalid_input", "请使用 OpenWrt RPC 调用。")),
    }
}

fn main() {
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("run-air6-agent-chat") {
        if air6::firmware() && air6::active() {
            agent::run_chat_job();
        }
        return;
    }
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("drive-air6-agent") {
        if air6::firmware() && air6::active() {
            if let Err(error) = agent::run() {
                eprintln!("Sios-AI: {}", error.message());
                std::process::exit(1);
            }
        }
        return;
    }
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("drive-air6-lights") {
        if air6::firmware() && air6::active() {
            if let Err(error) = air6_lights::run() {
                eprintln!("AIR6 light service: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("drive-air6-notifications") {
        if air6::firmware() && air6::active() {
            if let Err(error) = air6_notify::run() {
                eprintln!("AIR6 notification service: {error}");
                std::process::exit(1);
            }
        }
        return;
    }
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("air6-notify-event") {
        let _ = air6_notify::wake(&std::env::args().nth(2).unwrap_or_else(|| "wake".into()));
        return;
    }
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("air6-light-event") {
        if let Err(error) = air6_lights::notify(&std::env::args().nth(2).unwrap_or_default()) {
            eprintln!("AIR6 button notification: {error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("sample-air6-traffic") {
        if let Err(error) = air6_traffic::run() {
            eprintln!("AIR6 traffic service: {error}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(unix)]
    if std::env::args().nth(1).as_deref() == Some("air6-plugin-view") {
        air6_packages::plugin_bridge(std::env::args().nth(2).as_deref() == Some("legacy"));
        return;
    }
    #[cfg(unix)]
    if let Some(result) = match std::env::args().nth(1).as_deref() {
        Some("upload-air6-firmware") => Some(air6_update::upload()),
        Some("upload-air6-modem") => Some(air6_modem_flash::upload()),
        Some("upload-air6-package") => Some(air6_packages::upload()),
        _ => None,
    } {
        let reply = match result {
            Ok(data) => json!({"ok":true,"data":data}),
            Err(err) => json!({"ok":false,"error":err}),
        };
        print!("Content-Type: application/json\r\nCache-Control: no-store\r\n\r\n{reply}");
        return;
    }
    match run() {
        Ok(data) => println!("{data}"),
        Err(err) => println!("{}", json!({"ok":false,"error":err})),
    }
}
