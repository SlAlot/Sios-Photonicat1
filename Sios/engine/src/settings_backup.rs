//! Versioned Sios user settings. This is not a UCI or filesystem archive.
use crate::{
    config::{self, Plan, Scope, Snapshot},
    platform::{Error, Result},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const FORMAT: &str = "sios-settings";
const VERSION: u16 = 1;
mod upload;
mod weekly;

const INLINE_BYTES: usize = 12 * 1024;
const MAX_BYTES: usize = 112 * 1024;
const SECTIONS: [&str; 29] = [
    "有线 WAN 与网口角色",
    "LAN 与 DHCP",
    "静态地址绑定",
    "主 Wi-Fi",
    "访客网络",
    "上游 DNS",
    "局域网设备名称",
    "IPv6",
    "系统时区",
    "防火墙规则",
    "局域网组播",
    "端口 VLAN",
    "网络备份与聚合",
    "IPTV 专口",
    "设备上网限制",
    "动态 DNS 更新任务",
    "UPnP 自动端口映射",
    "Wi-Fi 中继",
    "手动设备类型标注",
    "动态 DNS 服务总开关",
    "无线信道与带宽",
    "队列管理（SQM）",
    "WireGuard 隧道",
    "USB 共享上网",
    "防火墙服务总开关",
    "面板灯、实体按键、磁盘保活与通知偏好",
    "短信转发设置",
    "Sios-AI 智能助手设置",
    "蜂窝 APN 与 IP 类型",
];

pub(crate) fn info(session: &str) -> Result<Value> {
    let board = board().ok();
    let mut sections = SECTIONS
        .iter()
        .copied()
        .take(if crate::air6::firmware() {
            SECTIONS.len() - 1
        } else {
            SECTIONS.len()
        })
        .collect::<Vec<_>>();
    if weekly::permitted(session)? {
        sections.push(weekly::TITLE);
    }
    let allowed = crate::maintenance::permit(session, "ubus", "sios", "settings_backup_export")?;
    let can_restore =
        crate::maintenance::permit(session, "ubus", "sios", "settings_backup_inspect")?
            && crate::maintenance::permit(session, "ubus", "sios", "config_submit")?;
    let can_upload = can_restore
        && crate::maintenance::permit(session, "ubus", "sios", "settings_backup_upload")?;
    Ok(
        json!({"supported":board.is_some(),"board":board,"allowed":allowed,
        "can_restore":can_restore,"max_bytes":MAX_BYTES,"inline_bytes":INLINE_BYTES,
        "chunk_bytes":if can_upload { upload::CHUNK_BYTES } else { 0 },"sections":sections}),
    )
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    format: String,
    schema: u16,
    board: String,
    settings: Settings,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    wired: Option<Wired>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lan: Option<Lan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bindings: Option<Vec<Binding>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    main_wifi: Option<Vec<Wifi>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    guest: Option<Guest>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dns: Option<Dns>,
    #[serde(skip_serializing_if = "Option::is_none")]
    local_dns: Option<Vec<LocalDns>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ipv6: Option<Ipv6>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timezone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    firewall: Option<Vec<FirewallRule>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    multicast: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    port_vlan: Option<PortVlan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    routing_policy: Option<crate::multiwan::RoutingPolicy>,
    #[serde(skip_serializing_if = "Option::is_none")]
    iptv: Option<Iptv>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_access: Option<Vec<crate::client_access::PausedDevice>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ddns: Option<crate::ddns::Backup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    upnp: Option<crate::upnp::Backup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeater: Option<crate::extra_links::RepeaterBackup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    client_labels: Option<Vec<crate::clients::PlatformLabel>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ddns_power: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wifi_radios: Option<Vec<crate::wifi_radio::RadioSetting>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sqm: Option<crate::sqm::Backup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    wireguard: Option<crate::wireguard::Backup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usb_tether: Option<crate::extra_links::UsbTetherBackup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    firewall_power: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preferences: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sms_forward: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ai_settings: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    modem_profiles: Option<Vec<crate::modem::BackupProfile>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lock_schedule: Option<Value>,
}

impl Settings {
    fn report(&self, permitted: [bool; SECTIONS.len()]) -> Value {
        let included = [
            self.wired.is_some(),
            self.lan.is_some(),
            self.bindings.is_some(),
            self.main_wifi.is_some(),
            self.guest.is_some(),
            self.dns.is_some(),
            self.local_dns.is_some(),
            self.ipv6.is_some(),
            self.timezone.is_some(),
            self.firewall.is_some(),
            self.multicast.is_some(),
            self.port_vlan.is_some(),
            self.routing_policy.is_some(),
            self.iptv.is_some(),
            self.client_access.is_some(),
            self.ddns.is_some(),
            self.upnp.is_some(),
            self.repeater.is_some(),
            self.client_labels.is_some(),
            self.ddns_power.is_some(),
            self.wifi_radios.is_some(),
            self.sqm.is_some(),
            self.wireguard.is_some(),
            self.usb_tether.is_some(),
            self.firewall_power.is_some(),
            self.preferences.is_some(),
            self.sms_forward.is_some(),
            self.ai_settings.is_some(),
            self.modem_profiles.is_some(),
        ];
        let mut sections = Vec::new();
        let mut skipped = Vec::new();
        for ((section, included), allowed) in SECTIONS.into_iter().zip(included).zip(permitted) {
            if included {
                sections.push(section);
            } else {
                let reason = if allowed {
                    "当前配置不可备份"
                } else {
                    "无读取权限"
                };
                skipped.push(json!({"section":section,"reason":reason}));
            }
        }
        if let (Some(profiles), Some(radios)) = (&self.main_wifi, &self.wifi_radios) {
            for profile in profiles {
                if !radios.iter().any(|r| r.band == profile.band) {
                    skipped.push(json!({"section":format!("{} 信道与带宽",profile.band),"reason":"当前频段停用或信道无法验证，已单独保留主网络设置"}));
                }
            }
        }
        if self.main_wifi.as_ref().is_some_and(|profiles| {
            ["2g", "5g"]
                .iter()
                .all(|band| profiles.iter().any(|p| &p.band == band))
        }) {
            skipped.push(json!({"section":"双频合一前的独立配置",
                "reason":"已保存当前两个频段的无线设置，不包含网络面板保留的合一前名称和密码"}));
        }
        if self.lock_schedule.is_some() {
            sections.push(weekly::TITLE);
        }
        json!({"sections":sections,"skipped":skipped})
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PortVlan {
    pub(crate) vids: Vec<u16>,
    pub(crate) native: [Option<u16>; 2],
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Iptv {
    pub(crate) enabled: bool,
    pub(crate) port: Option<String>,
    pub(crate) vid: Option<u16>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Wired {
    pub port_mode: String,
    pub vlan_id: String,
    pub connection: WiredConnection,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "protocol", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum WiredConnection {
    Dhcp,
    Pppoe {
        username: String,
        password: String,
    },
    Static {
        ipaddr: String,
        netmask: String,
        gateway: String,
        dns: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Lan {
    pub ipaddr: String,
    pub netmask: String,
    pub start: String,
    pub limit: String,
    pub leasetime: String,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Binding {
    pub name: String,
    pub mac: String,
    pub ipaddr: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Wifi {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paired: Option<bool>,
    pub band: String,
    pub ssid: String,
    pub security: String,
    pub key: String,
    pub broadcast: bool,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Guest {
    pub gateway: Option<std::net::Ipv4Addr>,
    pub profiles: Vec<GuestProfile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GuestProfile {
    pub band: String,
    pub ssid: String,
    pub key: String,
    pub enabled: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Dns {
    pub mode: String,
    pub servers: Vec<std::net::IpAddr>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LocalDns {
    pub name: String,
    pub ip: std::net::Ipv4Addr,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ipv6 {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wan_request: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lan_mode: Option<String>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum FirewallKind {
    Redirect,
    Rule,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FirewallRule {
    pub kind: FirewallKind,
    pub name: String,
    pub protocol: String,
    pub source: String,
    pub port: String,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub forward: Option<ForwardTarget>,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ForwardTarget {
    pub address: String,
    pub port: String,
}

fn invalid(message: &str) -> Error {
    Error::new("invalid_backup", message)
}

fn board() -> Result<String> {
    let name = std::fs::read_to_string("/tmp/sysinfo/board_name")
        .map_err(|_| Error::unavailable("设备板型"))?;
    let name = name.trim();
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b',' | b'-' | b'_' | b'.'))
    {
        return Err(Error::unavailable("设备板型"));
    }
    Ok(name.into())
}

fn supports_fixed_ports(board: &str) -> bool {
    matches!(board, "nradio,wt9106" | "softbank,air6")
}

fn decode(input: &str, board: &str) -> Result<Archive> {
    if input.len() > MAX_BYTES {
        return Err(invalid("备份文件过大。"));
    }
    let backup: Archive =
        serde_json::from_str(input).map_err(|_| invalid("文件不是受支持的 Sios 设置备份。"))?;
    if backup.format != FORMAT || backup.schema != VERSION {
        return Err(invalid("备份格式版本不受支持。"));
    }
    if backup.board != board {
        return Err(Error::new(
            "board_mismatch",
            "备份板型与当前设备不一致，未更改任何设置。",
        ));
    }
    if !supports_fixed_ports(board)
        && (backup.settings.iptv.is_some()
            || backup.settings.port_vlan.is_some()
            || backup.settings.multicast.is_some())
    {
        return Err(Error::new(
            "unsupported",
            "当前板型没有受支持的 IPTV、端口 VLAN 或组播配置。",
        ));
    }
    if backup.settings.lan.is_none()
        && backup.settings.wired.is_none()
        && backup.settings.bindings.is_none()
        && backup.settings.main_wifi.as_ref().is_none_or(Vec::is_empty)
        && backup.settings.guest.is_none()
        && backup.settings.dns.is_none()
        && backup.settings.local_dns.is_none()
        && backup
            .settings
            .ipv6
            .as_ref()
            .is_none_or(|v| v.wan_request.is_none() && v.lan_mode.is_none())
        && backup.settings.timezone.is_none()
        && backup.settings.firewall.is_none()
        && backup.settings.multicast.is_none()
        && backup.settings.port_vlan.is_none()
        && backup.settings.routing_policy.is_none()
        && backup.settings.iptv.is_none()
        && backup.settings.client_access.is_none()
        && backup.settings.ddns.is_none()
        && backup.settings.upnp.is_none()
        && backup.settings.repeater.is_none()
        && backup.settings.client_labels.is_none()
        && backup.settings.ddns_power.is_none()
        && backup.settings.wifi_radios.is_none()
        && backup.settings.sqm.is_none()
        && backup.settings.wireguard.is_none()
        && backup.settings.usb_tether.is_none()
        && backup.settings.firewall_power.is_none()
        && backup.settings.sms_forward.is_none()
        && backup.settings.ai_settings.is_none()
        && backup.settings.preferences.is_none()
        && backup.settings.modem_profiles.is_none()
        && backup.settings.lock_schedule.is_none()
    {
        return Err(invalid("备份没有可恢复的设置。"));
    }
    Ok(backup)
}

pub(crate) fn export(session: &str, args: &Value) -> Result<Value> {
    let _guard = config::lock()?;
    config::owner(session)?;
    match (
        args["action"].as_str(),
        args["download"].as_str(),
        args["offset"].as_str(),
    ) {
        (Some("read"), Some(token), Some(offset)) => {
            let offset = offset.parse().map_err(|_| invalid("无效的下载位置。"))?;
            let (chunk, received) = upload::read_download(session, token, offset)?;
            return Ok(json!({"chunk":chunk,"received":received}));
        }
        (Some("discard"), Some(token), None) => {
            upload::discard_download(session, token)?;
            return Ok(json!({"discarded":true}));
        }
        (None, None, None) => {}
        _ => return Err(invalid("无效的备份下载操作。")),
    }
    config::idle(Scope::Backup)?;
    let revision = config::revision_for(Scope::Backup)?;
    let s = config::snapshot_for(Scope::Backup, None)?;
    let allow_lan = crate::maintenance::permit(session, "ubus", "sios", "lan")?;
    let allow_wifi = crate::maintenance::permit(session, "ubus", "sios", "wireless")?;
    let allow_radios = crate::maintenance::permit(session, "ubus", "sios", "wifi_radios")?;
    let allow_sqm = crate::maintenance::permit(session, "ubus", "sios", "sqm")?;
    let allow_wireguard = crate::maintenance::permit(session, "ubus", "sios", "wireguard")?;
    let allow_guest = crate::maintenance::permit(session, "ubus", "sios", "guest")?;
    let allow_time = crate::maintenance::permit(session, "uci", "system", "read")?;
    let allow_dns = crate::maintenance::permit(session, "ubus", "sios", "dns")?;
    let allow_ipv6 = crate::maintenance::permit(session, "ubus", "sios", "ipv6")?;
    let allow_wired = crate::maintenance::permit(session, "ubus", "sios", "wired")?;
    let allow_firewall = crate::maintenance::permit(session, "ubus", "sios", "firewall")?;
    let allow_multicast = crate::maintenance::permit(session, "ubus", "sios", "multicast")?;
    let allow_port_vlan = crate::maintenance::permit(session, "ubus", "sios", "lan_vlan")?;
    let allow_policy = crate::maintenance::permit(session, "ubus", "sios", "multiwan")?
        && crate::maintenance::permit(session, "ubus", "sios", "aggregation")?;
    let allow_iptv = crate::maintenance::permit(session, "ubus", "sios", "iptv")?;
    let allow_client_access = crate::maintenance::permit(session, "ubus", "sios", "client_access")?;
    let allow_ddns = crate::maintenance::permit(session, "ubus", "sios", "ddns")?;
    let allow_upnp = crate::maintenance::permit(session, "ubus", "sios", "upnp")?;
    let allow_repeater = crate::maintenance::permit(session, "ubus", "sios", "repeater")?;
    let allow_usb_tether = crate::maintenance::permit(session, "ubus", "sios", "usb_tether")?;
    let allow_labels = crate::maintenance::permit(session, "ubus", "sios", "client_platform_set")?;
    let allow_service_power = crate::maintenance::permit(session, "ubus", "sios", "service_power")?;
    let allow_ddns_power = allow_ddns && allow_service_power;
    let allow_firewall_power = allow_firewall && allow_service_power;
    let sms = crate::air6::firmware()
        && crate::maintenance::permit(session, "ubus", "sios", "sms_forward_configure")?;
    let ai = crate::maintenance::permit(session, "ubus", "sios", "agent_action")?;
    let allow_preferences = crate::air6::firmware()
        && crate::maintenance::permit(session, "ubus", "sios_air6_hardware", "status")?;
    let allow_modem_profiles =
        !crate::air6::firmware() && crate::maintenance::permit(session, "ubus", "sios", "modems")?;
    let mut ap_settings = Plan::default();
    crate::extra_links::unreserve_ap_settings(&mut ap_settings, &s);
    let ap_settings = ap_settings.expected(&s)?;
    let board = board()?;
    let fixed_port_topology = supports_fixed_ports(&board);
    let iptv = (allow_iptv && fixed_port_topology)
        .then(|| crate::iptv::backup(&s))
        .flatten();
    let usb_tether = allow_usb_tether
        .then(|| crate::extra_links::backup_usb_tether(&s, &board))
        .flatten();
    let allow_weekly = weekly::permitted(session)?;
    let archive = Archive {
        format: FORMAT.into(),
        schema: VERSION,
        board,
        settings: Settings {
            wired: allow_wired.then(|| crate::wired::backup(&s)).flatten(),
            lan: allow_lan
                .then(|| crate::routing::backup_lan(&s))
                .transpose()?
                .flatten(),
            bindings: (allow_lan && s.contains_key("dhcp"))
                .then(|| crate::routing::backup_bindings(&s))
                .transpose()?,
            main_wifi: allow_wifi
                .then(|| crate::wireless::backup_profiles(&ap_settings))
                .transpose()?
                .flatten(),
            guest: allow_guest
                .then(|| crate::routing::backup_guest(&ap_settings))
                .flatten(),
            dns: allow_dns.then(|| crate::routing::backup_dns(&s)).flatten(),
            local_dns: allow_dns
                .then(|| crate::routing::backup_local_dns(&s))
                .flatten(),
            ipv6: allow_ipv6.then(|| crate::ipv6::backup(&s)).flatten(),
            timezone: allow_time
                .then(|| crate::system_time::backup_zone(&s))
                .flatten(),
            firewall: allow_firewall
                .then(|| crate::routing::backup_firewall(&s))
                .flatten(),
            multicast: (allow_multicast && fixed_port_topology)
                .then(|| crate::multicast::backup(&s).map(str::to_owned))
                .flatten(),
            port_vlan: (allow_port_vlan && fixed_port_topology)
                .then(|| crate::lan_vlan::backup(&s))
                .flatten(),
            routing_policy: allow_policy.then(|| crate::multiwan::backup(&s)).flatten(),
            iptv,
            client_access: allow_client_access
                .then(|| crate::client_access::backup(&s))
                .flatten(),
            ddns: allow_ddns.then(|| crate::ddns::backup(&s)).flatten(),
            upnp: allow_upnp.then(|| crate::upnp::backup(&s)).flatten(),
            repeater: allow_repeater
                .then(|| crate::extra_links::backup_repeater(&s))
                .flatten(),
            client_labels: allow_labels
                .then(crate::clients::backup_labels)
                .and_then(Result::ok),
            ddns_power: allow_ddns_power
                .then(crate::service_power::ddns_boot_snapshot)
                .flatten(),
            wifi_radios: allow_radios
                .then(|| crate::wifi_radio::backup(&s))
                .flatten(),
            sqm: allow_sqm.then(|| crate::sqm::backup(&s)).flatten(),
            wireguard: allow_wireguard
                .then(|| crate::wireguard::backup(&s))
                .flatten(),
            usb_tether,
            firewall_power: allow_firewall_power
                .then(crate::service_power::firewall_boot_snapshot)
                .flatten(),
            preferences: allow_preferences.then(|| export_preferences(&s)).flatten(),
            sms_forward: sms.then(|| read_private_json(SMS)).flatten(),
            ai_settings: ai.then(|| read_private_json(AI)).flatten(),
            lock_schedule: if allow_weekly {
                Some(weekly::snapshot()?).filter(|v| v.as_object().is_some_and(|m| !m.is_empty()))
            } else {
                None
            },
            modem_profiles: allow_modem_profiles
                .then(|| crate::modem::backup(&s))
                .flatten(),
        },
    };
    let file = serde_json::to_string(&archive).map_err(|_| Error::unavailable("备份编码"))?;
    decode(&file, &archive.board)?;
    if config::revision_for(Scope::Backup)? != revision {
        return Err(Error::new("conflict", "导出期间配置有变化，请重试。"));
    }
    let mut result = archive.settings.report([
        allow_wired,
        allow_lan,
        allow_lan,
        allow_wifi,
        allow_guest,
        allow_dns,
        allow_dns,
        allow_ipv6,
        allow_time,
        allow_firewall,
        allow_multicast,
        allow_port_vlan,
        allow_policy,
        allow_iptv,
        allow_client_access,
        allow_ddns,
        allow_upnp,
        allow_repeater,
        allow_labels,
        allow_ddns_power,
        allow_radios,
        allow_sqm,
        allow_wireguard,
        allow_usb_tether,
        allow_firewall_power,
        allow_preferences,
        sms,
        ai,
        allow_modem_profiles,
    ]);
    if weekly::ready() && archive.settings.lock_schedule.is_none() {
        if let Some(skipped) = result["skipped"].as_array_mut() {
            skipped.push(json!({"section":weekly::TITLE,"reason":if allow_weekly {"暂无定时任务"}else{"无读取权限"}}));
        }
    }
    if file.len() <= INLINE_BYTES {
        result["file"] = json!(file);
    } else {
        result["download"] = json!(upload::begin_download(session, &file)?);
        result["total"] = json!(file.len());
    }
    Ok(result)
}

fn restore_input<'a>(session: &str, args: &'a Value) -> Result<std::borrow::Cow<'a, str>> {
    match (
        args.get("file").and_then(Value::as_str),
        args.get("upload").and_then(Value::as_str),
    ) {
        (Some(file), None) if file.len() <= INLINE_BYTES => Ok(file.into()),
        (Some(_), None) => Err(invalid("大备份需要分段上传，请刷新 Sios 后重新选择。")),
        (None, Some(token)) => Ok(upload::read(session, token)?.into()),
        _ => Err(invalid("请提供一个 Sios 备份文件。")),
    }
}

pub(crate) fn stage(session: &str, args: &Value) -> Result<Value> {
    let _guard = config::lock()?;
    config::owner(session)?;
    crate::platform::access(session, "settings_backup_inspect")?;
    crate::platform::access(session, "config_submit")?;
    let token = args["upload"].as_str();
    if args["action"] == "discard" {
        upload::discard(session, token.ok_or_else(|| invalid("缺少暂存编号。"))?)?;
        return Ok(json!({"discarded":true}));
    }
    if args["action"] != "append" {
        return Err(invalid("无效的备份暂存操作。"));
    }
    let number = |name| -> Result<usize> {
        crate::string(args, name)?
            .parse()
            .map_err(|_| invalid("备份分段长度无效。"))
    };
    let (upload, received) = upload::push(
        session,
        token,
        number("offset")?,
        number("total")?,
        crate::string(args, "chunk")?,
    )?;
    Ok(json!({"upload":upload,"received":received}))
}

pub(crate) fn inspect(session: &str, args: &Value) -> Result<Value> {
    let _guard = config::lock()?;
    config::idle(Scope::Backup)?;
    config::owner(session)?;
    let input = restore_input(session, args)?;
    let archive = decode(&input, &board()?)?;
    let revision = config::revision_for(Scope::Backup)?;
    let s = config::snapshot_for(Scope::Backup, None)?;
    let plan = restore_plan(session, archive, &s)?;
    before_apply(&s, &plan.expected(&s)?, &plan)?;
    if config::revision_for(Scope::Backup)? != revision {
        return Err(Error::new("conflict", "检查期间配置发生变化，请重新检查。"));
    }
    Ok(
        json!({"revision":revision,"summary":plan.summary,"management_address":plan.management_address,
            "lock_schedule":plan.lock_schedule.is_some(),"firewall_off":plan.firewall_power.is_some_and(|power| !power.enabled && power.changed)}),
    )
}

pub(crate) fn plan(session: &str, a: &Value, s: &Snapshot) -> Result<Plan> {
    let input = restore_input(session, a)?;
    let plan = restore_plan(session, decode(&input, &board()?)?, s)?;
    if plan
        .firewall_power
        .is_some_and(|power| !power.enabled && power.changed)
        && a["allow_firewall_off"] != true
    {
        return Err(Error::new(
            "invalid_input",
            "恢复将关闭防火墙保护，请先确认。",
        ));
    }
    Ok(plan)
}

pub(crate) fn discard_submitted_upload(session: &str, args: &Value) {
    if let Some(token) = args["upload"].as_str() {
        let _ = upload::discard(session, token);
    }
}

fn export_preferences(s: &Snapshot) -> Option<Value> {
    let hw = s.get("sios_air6_hardware")?["settings"].as_object()?;
    let mut out = json!({"dark":"0","notify_duration":"3"});
    for category in [
        "enabled", "popup", "wired", "sms", "call", "usb", "network", "quota", "system", "update",
        "button",
    ] {
        out[format!("notify_{category}")] = json!("1");
    }
    for (k, v) in hw {
        if !k.starts_with("disk_") && preference(k, v) {
            out[k] = v.clone();
        }
    }
    if let Some(disk) = s.get("sios_disk_keepalive") {
        for key in ["enabled", "interval", "usb_awake"] {
            let name = format!("disk_{key}");
            if preference(&name, &disk["main"][key]) {
                out[name] = disk["main"][key].clone();
            }
        }
    }
    Some(out)
}

fn read_private_json(path: &str) -> Option<Value> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn preference(key: &str, value: &Value) -> bool {
    let Some(v) = value.as_str() else {
        return false;
    };
    match key {
        "disk_enabled" | "disk_usb_awake" => matches!(v, "0" | "1"),
        "disk_interval" => v
            .parse::<u16>()
            .is_ok_and(|n| (10..=3600).contains(&n) && n.to_string() == v),
        "front" | "wps" => matches!(v, "lights" | "wps" | "disabled"),
        "reset_seconds" => matches!(v, "5" | "6" | "7"),
        "notify_duration" => matches!(v, "0" | "3" | "5" | "8"),
        "dark" | "notify_enabled" | "notify_popup" | "notify_wired" | "notify_sms"
        | "notify_call" | "notify_usb" | "notify_network" | "notify_quota" | "notify_system"
        | "notify_update" | "notify_button" => matches!(v, "0" | "1"),
        _ => false,
    }
}

#[test]
fn preferences_are_strict() {
    assert!(preference("notify_duration", &json!("8")));
    assert!(!preference("notify_duration", &json!("9")));
    assert!(!preference("notify_sms", &json!(true)));
    assert!(!preference("usb_mode", &json!("storage")));
    assert!(!preference(".type", &json!("hardware")));
    assert!(!preference("disk_interval", &json!("1")));
    let mut s = Snapshot::new();
    s.insert(
        "sios_air6_hardware".into(),
        json!({"settings":{"front":"wps","usb_mode":"storage","notify_update":"0"}}),
    );
    s.insert(
        "sios_disk_keepalive".into(),
        json!({"main":{"interval":"60"}}),
    );
    let p = export_preferences(&s).unwrap();
    assert_eq!(p["notify_update"], "0");
    assert_eq!(p["notify_sms"], "1");
    assert_eq!(p["disk_interval"], "60");
    assert!(p["usb_mode"].is_null());
}

const SMS: &str = "/etc/sios/sms-forward.json";
const AI: &str = "/etc/sios-ai/provider.json";
type Files = std::collections::BTreeMap<String, Vec<u8>>;
pub(crate) fn private_snapshot() -> Result<Files> {
    let mut files = Files::new();
    weekly::record(&mut files)?;
    for path in [SMS, AI] {
        match std::fs::read(path) {
            Ok(b) => {
                files.insert(path.into(), b);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err(Error::unavailable("私有配置读取")),
        }
    }
    Ok(files)
}
pub(crate) fn check_weekly(session: &str, plan: &Plan) -> Result<()> {
    if let Some(rules) = &plan.lock_schedule {
        weekly::validate(session, rules)?;
    }
    Ok(())
}
pub(crate) fn private_matches(plan: &Plan) -> bool {
    plan.lock_schedule.as_ref().is_none_or(weekly::matches)
        && plan
            .sms_forward
            .as_ref()
            .is_none_or(|v| read_private_json(SMS).as_ref() == Some(v))
        && plan
            .ai_settings
            .as_ref()
            .is_none_or(|v| read_private_json(AI).as_ref() == Some(v))
}
fn write_config(path: &str, data: &[u8]) -> std::io::Result<()> {
    use std::{
        fs,
        io::Write,
        os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    };
    let target = std::path::Path::new(path);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(target.parent().unwrap())?;
    let tmp = target.with_extension(format!("tmp.{}", std::process::id()));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let r = file
        .write_all(data)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, target));
    if r.is_err() {
        let _ = fs::remove_file(tmp);
    }
    r
}
pub(crate) fn apply_private_settings(plan: &Plan, before: &Files) -> Result<()> {
    apply_auxiliary(plan, before)?;
    if let Some(rules) = &plan.lock_schedule {
        weekly::apply(rules, before)?;
    }
    Ok(())
}
fn apply_auxiliary(plan: &Plan, before: &Files) -> Result<()> {
    if plan.sms_forward.is_none() && plan.ai_settings.is_none() {
        return Ok(());
    }
    let _sms = crate::air6_cellular::lock_path("/var/lock/sios-sms-forward.lock")?;
    let _ai = crate::agent::provider_guard()?;
    let now = private_snapshot()?;
    if [SMS, AI].iter().any(|&p| now.get(p) != before.get(p)) {
        return Err(invalid("配置已变化，请重新检查。"));
    }
    let mut done: Vec<&str> = Vec::new();
    for (path, opt) in [(AI, &plan.ai_settings), (SMS, &plan.sms_forward)] {
        let Some(v) = opt else { continue };
        if read_private_json(path).as_ref() == Some(v) {
            continue;
        }
        let ok = write_config(path, v.to_string().as_bytes()).is_ok();
        if ok {
            done.push(path);
        }
        if !ok || read_private_json(path).as_ref() != Some(v) {
            for p in done.into_iter().rev() {
                match before.get(p) {
                    Some(b) => write_config(p, b),
                    None => std::fs::remove_file(p),
                }
                .map_err(|_| Error::unavailable("私有配置回退"))?;
            }
            return Err(Error::unavailable("私有配置写入"));
        }
    }
    Ok(())
}
fn check_sms(v: &Value) -> Result<()> {
    if !v.as_object().is_some_and(|m| m.len() == 4)
        || !v["enabled"].is_boolean()
        || !v["token"]
            .as_str()
            .is_some_and(|t| crate::sms_forward::valid(t) || t.is_empty() && v["enabled"] == false)
        || !v["pollSeconds"]
            .as_u64()
            .is_some_and(|n| (5..=300).contains(&n))
        || !v["generation"].as_u64().is_some_and(|n| n < u64::MAX)
    {
        return Err(invalid("短信转发配置无效。"));
    }
    Ok(())
}
#[test]
fn private_archive() {
    let sms = json!({"enabled":false,"token":"","generation":0,"pollSeconds":10});
    assert!(check_sms(&sms).is_ok());
    assert!(check_sms(&json!({"enabled":true})).is_err());
    for settings in [json!({"sms_forward":sms}), json!({"ai_settings":{}})] {
        assert!(decode(&json!({"format":FORMAT,"schema":VERSION,"board":"softbank,air6","settings":settings}).to_string(),"softbank,air6").is_ok());
    }
}
fn restore_plan(session: &str, backup: Archive, s: &Snapshot) -> Result<Plan> {
    let mut plan = Plan::default();
    if let Some(rules) = backup.settings.lock_schedule {
        weekly::validate(session, &rules)?;
        let rows = rules
            .as_object()
            .ok_or_else(|| invalid("定时任务格式错误。"))?;
        let tasks: Vec<_> = rows
            .values()
            .filter_map(Value::as_array)
            .flatten()
            .collect();
        let enabled = tasks.iter().filter(|r| r["enabled"] == true).count();
        plan.summary.push(format!(
            "{}（{} 个模组，{} 条任务，启用 {} 条）",
            weekly::TITLE,
            rows.len(),
            tasks.len(),
            enabled
        ));
        plan.lock_schedule = Some(rules);
    }
    if let Some(value) = backup.settings.sms_forward {
        if !crate::air6::firmware()
            || !crate::maintenance::permit(session, "ubus", "sios", "sms_forward_configure")?
        {
            return Err(invalid("无权恢复短信转发。"));
        }
        check_sms(&value)?;
        plan.sms_forward = Some(value);
        plan.summary.push("短信转发设置".into());
    }
    if let Some(value) = backup.settings.ai_settings {
        crate::platform::access(session, "agent_action")?;
        crate::agent::validate_backup(&value)?;
        plan.ai_settings = Some(value);
        plan.summary.push("Sios-AI 智能助手设置".into());
    }
    if let Some(prefs) = backup.settings.preferences {
        if !crate::air6::firmware()
            || !crate::maintenance::permit(session, "ubus", "sios_air6_hardware", "save")?
            || !crate::maintenance::permit(session, "ubus", "sios", "notifications_action")?
            || !s
                .get("sios_air6_hardware")
                .is_some_and(|v| v["settings"][".type"] == "hardware")
            || !prefs
                .as_object()
                .is_some_and(|m| !m.is_empty() && m.iter().all(|(k, v)| preference(k, v)))
        {
            return Err(invalid("按键、灯光或通知设置与设备不兼容。"));
        }
        let mut hardware = json!({});
        let mut disk = json!({});
        for (name, value) in prefs.as_object().unwrap() {
            if let Some(k) = name.strip_prefix("disk_") {
                disk[k] = value.clone();
            } else {
                hardware[name] = value.clone();
            }
        }
        if disk != json!({}) {
            if !s
                .get("sios_disk_keepalive")
                .is_some_and(|v| v["main"][".type"] == "keepalive")
            {
                return Err(invalid("设备不支持磁盘保活。"));
            }
            plan.set("sios_disk_keepalive", "main", disk);
            plan.summary.push("恢复磁盘保活与 USB 唤醒偏好。".into());
        }
        if hardware != json!({}) {
            plan.set("sios_air6_hardware", "settings", hardware);
        }
        plan.summary
            .push("恢复面板灯、实体按键、磁盘保活与通知偏好。".into());
    }
    if let Some(profiles) = backup.settings.modem_profiles {
        if crate::air6::firmware() {
            return Err(Error::new(
                "unsupported",
                "Air 6 的闭源模组配置不属于 Sios 备份范围。",
            ));
        }
        crate::platform::access(session, "modem_profile")?;
        let next = crate::modem::restore_plan(s, &profiles)?;
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
    }
    if let Some(on) = backup.settings.firewall_power {
        crate::ap_mode::ensure_router_only("firewall")?;
        crate::platform::access(session, "firewall")?;
        crate::platform::access(session, "service_power")?;
        plan.firewall_power = Some(crate::service_power::plan_firewall_power(on)?);
        plan.summary.push(
            if on {
                "开启防火墙服务与开机启动"
            } else {
                "关闭防火墙服务与开机启动"
            }
            .into(),
        );
    }
    let mut iptv = backup.settings.iptv;
    if iptv.is_some() {
        if !supports_fixed_ports(&backup.board) {
            return Err(Error::new(
                "unsupported",
                "当前板型没有受支持的 IPTV 专口配置。",
            ));
        }
        crate::ap_mode::ensure_router_only("iptv")?;
        crate::platform::access(session, "iptv")?;
    }
    if iptv.as_ref().is_some_and(|value| !value.enabled) {
        let next = crate::iptv::restore(s, iptv.take().unwrap())?;
        plan.changes.extend(next.changes);
        plan.summary.push("关闭 IPTV 专口".into());
    }
    if backup.settings.lan.is_some() || backup.settings.bindings.is_some() {
        crate::ap_mode::ensure_router_only("lan")?;
        crate::platform::access(session, "lan")?;
        let next = crate::routing::restore_lan(
            &plan.expected(s)?,
            backup.settings.lan,
            backup.settings.bindings,
        )?;
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
        plan.management_address = next.management_address;
    }
    if let Some(wired) = backup.settings.wired {
        crate::ap_mode::ensure_router_only("wan")?;
        crate::platform::access(session, "wired")?;
        let staged = plan.expected(s)?;
        let next = crate::wired::restore(&staged, wired)?;
        plan.changes.extend(next.changes);
        plan.summary.push("有线 WAN 与网口角色".into());
    }
    let restore_wifi = backup.settings.repeater.is_some()
        || backup.settings.guest.is_some()
        || backup
            .settings
            .main_wifi
            .as_ref()
            .is_some_and(|w| !w.is_empty());
    if restore_wifi {
        crate::extra_links::unreserve_ap_settings(&mut plan, s);
    }
    if let Some(wifi) = backup.settings.main_wifi.filter(|w| !w.is_empty()) {
        crate::platform::access(session, "wireless")?;
        plan.changes
            .extend(crate::wireless::restore_profiles(&plan.expected(s)?, &wifi)?.changes);
        plan.summary.push("主 Wi-Fi".into());
    }
    if let Some(guest) = backup.settings.guest {
        crate::ap_mode::ensure_router_only("guest")?;
        crate::platform::access(session, "guest")?;
        if guest.profiles.iter().any(|p| p.enabled) {
            crate::service_power::allow_firewall_edit()?;
        }
        let staged = plan.expected(s)?;
        let next = crate::routing::restore_guest(&staged, guest)?;
        plan.changes.extend(next.changes);
        plan.summary.push("访客网络".into());
    }
    if let Some(dns) = backup.settings.dns {
        crate::platform::access(session, "dns")?;
        let expected = plan.expected(s)?;
        plan.changes
            .extend(crate::routing::plan("dns", &json!(dns), &expected)?.changes);
        plan.summary.push("上游 DNS".into());
    }
    if let Some(records) = backup.settings.local_dns {
        crate::platform::access(session, "dns")?;
        let expected = plan.expected(s)?;
        let restored = crate::routing::restore_local_dns(&expected, &records)?;
        plan.changes.extend(restored.changes);
        plan.summary.push("局域网设备名称".into());
    }
    if let Some(ipv6) = backup.settings.ipv6 {
        crate::platform::access(session, "ipv6")?;
        if let Some(request) = ipv6.wan_request {
            let expected = plan.expected(s)?;
            plan.changes.extend(
                crate::routing::plan("ipv6_wan", &json!({"request":request}), &expected)?.changes,
            );
            plan.summary.push("WAN IPv6 前缀请求".into());
        }
        if let Some(mode) = ipv6.lan_mode {
            let expected = plan.expected(s)?;
            plan.changes.extend(
                crate::routing::plan("ipv6_lan", &json!({"mode":mode}), &expected)?.changes,
            );
            plan.summary.push("LAN IPv6 地址分配".into());
        }
    }
    if let Some(zone) = backup.settings.timezone {
        crate::system_time::authorize(session)?;
        plan.changes
            .extend(crate::system_time::plan(&json!({"zone":zone}), s)?.changes);
        plan.summary.push("系统时区".into());
    }
    if let Some(rules) = backup.settings.firewall {
        crate::ap_mode::ensure_router_only("firewall")?;
        crate::platform::access(session, "firewall")?;
        let next = crate::routing::restore_firewall(s, &plan.expected(s)?, rules)?;
        if !next.changes.is_empty() {
            crate::service_power::allow_firewall_edit()?;
        }
        plan.changes.extend(next.changes);
        plan.summary.push("防火墙规则（端口转发与入站规则）".into());
    }
    if let Some(vlan) = backup.settings.port_vlan {
        crate::ap_mode::ensure_router_only("lan_vlan")?;
        crate::platform::access(session, "lan_vlan")?;
        let next = crate::lan_vlan::restore(&plan.expected(s)?, vlan)?;
        if !next.changes.is_empty() {
            crate::lan_vlan::verify(s)?;
        }
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
        plan.summary.push("端口 VLAN".into());
    }
    if let Some(mode) = backup.settings.multicast {
        crate::ap_mode::ensure_router_only("multicast")?;
        crate::platform::access(session, "multicast")?;
        let next = crate::multicast::restore(&plan.expected(s)?, &mode)?;
        if !next.changes.is_empty() {
            crate::multicast::verify(s)?;
        }
        plan.changes.extend(next.changes);
        plan.summary.push("局域网组播".into());
    }
    if backup.settings.repeater.is_some() {
        crate::ap_mode::ensure_router_only("repeater")?;
        crate::platform::access(session, "repeater")?;
        plan.summary.push("Wi-Fi 中继".into());
    }
    if backup.settings.usb_tether.is_some() {
        crate::ap_mode::ensure_router_only("usb_tether")?;
        crate::platform::access(session, "usb_tether")?;
    }
    if crate::extra_links::repeater_membership_changes(s, backup.settings.repeater.as_ref())
        || backup
            .settings
            .usb_tether
            .as_ref()
            .is_some_and(|usb| crate::extra_links::usb_tether_membership_changes(s, usb))
    {
        crate::service_power::allow_firewall_edit()?;
        let next = crate::multiwan::prepare_link_change(
            &plan.expected(s)?,
            backup.settings.routing_policy.is_some(),
        )?;
        plan.changes.extend(next.changes);
    }
    if restore_wifi {
        let next =
            crate::extra_links::restore_repeater(s, &plan.expected(s)?, backup.settings.repeater)?;
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
    }
    if let Some(usb) = backup.settings.usb_tether {
        let next = crate::extra_links::restore_usb_tether(&plan.expected(s)?, usb)?;
        plan.changes.extend(next.changes);
        plan.summary.push("USB 共享上网".into());
    }
    if let Some(radios) = backup.settings.wifi_radios {
        crate::wifi_radio::authorize(session)?;
        let next = crate::wifi_radio::restore(s, &plan.expected(s)?, &radios)?;
        plan.changes.extend(next.changes);
        plan.backup_radios = next.backup_radios;
        plan.summary.extend(next.summary);
    }
    if let Some(policy) = backup.settings.routing_policy {
        crate::ap_mode::ensure_router_only("aggregation")?;
        crate::platform::access(session, "multiwan")?;
        crate::platform::access(session, "aggregation")?;
        let next = crate::multiwan::restore(&plan.expected(s)?, policy)?;
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
    }
    if let Some(iptv) = iptv {
        let next = crate::iptv::restore(&plan.expected(s)?, iptv)?;
        plan.changes.extend(next.changes);
        plan.summary.push("IPTV 专口".into());
    }
    if let Some(devices) = backup.settings.client_access {
        crate::ap_mode::ensure_router_only("client_access")?;
        crate::platform::access(session, "client_access")?;
        let next = crate::client_access::restore(&plan.expected(s)?, devices)?;
        if !next.changes.is_empty() {
            crate::service_power::allow_firewall_edit()?;
        }
        plan.changes.extend(next.changes);
        plan.summary.push("设备上网限制".into());
    }
    if let Some(ddns) = backup.settings.ddns {
        crate::ap_mode::ensure_router_only("ddns")?;
        crate::platform::access(session, "ddns")?;
        let next = crate::ddns::restore(&plan.expected(s)?, ddns)?;
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
    }
    if let Some(on) = backup.settings.ddns_power {
        crate::ap_mode::ensure_router_only("ddns")?;
        crate::platform::access(session, "ddns")?;
        crate::platform::access(session, "service_power")?;
        let power = crate::service_power::plan_ddns_power(on)?;
        plan.summary.push(
            if on {
                "动态 DNS 总开关：开启服务，已启用的更新任务会启动。"
            } else {
                "动态 DNS 总开关：停止所有更新任务并关闭开机启动，配置将保留。"
            }
            .into(),
        );
        plan.ddns_power = Some(power);
    }
    if let Some(upnp) = backup.settings.upnp {
        crate::ap_mode::ensure_router_only("upnp")?;
        crate::platform::access(session, "upnp")?;
        let next = crate::upnp::restore(s, &plan.expected(s)?, upnp)?;
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
    }
    if let Some(labels) = backup.settings.client_labels {
        crate::platform::access(session, "client_platform_set")?;
        plan.client_labels = crate::clients::restore_labels(labels)?;
        plan.summary.push("手动设备类型标注".into());
    }
    if let Some(sqm) = backup.settings.sqm {
        crate::ap_mode::ensure_router_only("sqm")?;
        crate::platform::access(session, "sqm")?;
        let next = crate::sqm::restore(s, &plan.expected(s)?, sqm)?;
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
    }
    if let Some(wireguard) = backup.settings.wireguard {
        crate::ap_mode::ensure_router_only("wireguard")?;
        crate::platform::access(session, "wireguard")?;
        let next = crate::wireguard::restore(s, &plan.expected(s)?, wireguard)?;
        plan.changes.extend(next.changes);
        plan.summary.extend(next.summary);
    }
    if plan.firewall_power.is_some_and(|power| !power.enabled)
        && plan.changes.iter().any(|c| {
            matches!(
                c.package(),
                "firewall" | "network" | "wireless" | "mwan3" | "upnpd" | "swrt_uplink"
            )
        })
    {
        return Err(Error::new(
            "unsupported",
            "不能在关闭防火墙的同时恢复依赖它的网络设置。保持防火墙开启并恢复网络设置后，再单独调整服务开关。",
        ));
    }
    Ok(plan)
}

pub(crate) fn before_apply(before: &Snapshot, after: &Snapshot, plan: &Plan) -> Result<()> {
    crate::wifi_radio::check_restore(plan, before, after, false)?;
    if crate::wireguard::changed(before, after) {
        crate::wireguard::before_apply(before, after)?;
    }
    if before.get("sqm") != after.get("sqm") {
        crate::sqm::before_apply(before, after)?;
    }
    if crate::extra_links::repeater_changed(before, after) {
        crate::extra_links::before_repeater_restore(before, after)?;
    }
    if crate::extra_links::usb_tether_changed(before, after) {
        crate::extra_links::before_apply("usb_tether", before, after)?;
    }
    if before.get("upnpd") != after.get("upnpd") {
        crate::upnp::before_apply(before, after)?;
    }
    if before.get("ddns") != after.get("ddns") {
        crate::ddns::before_restore(after, plan.ddns_power.is_some())?;
    }
    if let Some(power) = plan.ddns_power {
        power.check_policy()?;
    }
    if let Some(power) = plan.firewall_power {
        power.check_state()?;
    }
    if before.get("mwan3") != after.get("mwan3") {
        crate::multiwan::validate_restore(before)?;
        crate::multiwan::validate_restore(after)?;
    }
    if crate::iptv::changed(before, after) {
        crate::iptv::verify(before)?;
    }
    if crate::lan_vlan::changed(before, after) {
        crate::lan_vlan::verify(before)?;
    }
    if crate::multicast::changed(before, after) {
        crate::multicast::verify(before)?;
    }
    crate::wan_vlan::before_apply(before, after)?;
    if crate::routing::dns_changed(before, after)
        || crate::routing::local_dns_changed(before, after)
    {
        crate::routing::dns_before_apply(before, after)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_reports_the_exclusion_of_provider_split_profiles() {
        let profile = |band: &str| Wifi {
            paired: None,
            band: band.into(),
            ssid: "Home".into(),
            security: "none".into(),
            key: String::new(),
            enabled: true,
            broadcast: true,
        };
        let settings = Settings {
            main_wifi: Some(vec![profile("2g"), profile("5g")]),
            ..Default::default()
        };
        let report = settings.report([true; SECTIONS.len()]);
        assert_eq!(report["sections"], json!(["主 Wi-Fi"]));
        assert!(report["skipped"].as_array().unwrap().iter().any(|entry| {
            entry["section"] == "双频合一前的独立配置" && entry["reason"].is_string()
        }));
        assert_eq!(
            serde_json::to_value(settings)
                .unwrap()
                .as_object()
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn format_is_independent_of_firmware_and_rejects_foreign_data() {
        let valid = r#"{"format":"sios-settings","schema":1,"board":"nradio,wt9106","settings":{"timezone":"Asia/Shanghai"}}"#;
        assert!(decode(valid, "nradio,wt9106").is_ok());
        assert!(decode(valid, "other,model").is_err());
        for file in [
            valid.replace("\"schema\":1", "\"schema\":2"),
            valid.replace("\"settings\":{", "\"settings\":{\"/etc/shadow\":{},"),
            valid.replace("\"schema\":1", "\"schema\":1,\"schema\":1"),
            "openwrt.tar.gz".into(),
            " ".repeat(MAX_BYTES + 1),
        ] {
            assert!(decode(&file, "nradio,wt9106").is_err());
        }
    }

    #[test]
    fn fixed_port_settings_require_the_supported_board_even_when_disabled() {
        for settings in [
            json!({"iptv":{"enabled":false}}),
            json!({"port_vlan":{"vids":[],"native":[null,null]}}),
            json!({"multicast":"off"}),
        ] {
            let archive = |name: &str| {
                json!({"format":FORMAT,"schema":VERSION,"board":name,"settings":settings})
                    .to_string()
            };
            assert!(decode(&archive("nradio,wt9106"), "nradio,wt9106").is_ok());
            assert!(decode(&archive("softbank,air6"), "softbank,air6").is_ok());
            assert!(decode(&archive("other,model"), "other,model").is_err());
        }
    }
}
