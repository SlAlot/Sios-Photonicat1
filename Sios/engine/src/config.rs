//! Sios validates business plans and stages them in a private rpcd session.
//! Direct tasks commit once and reconcile runtime state without a rollback timer.
use crate::platform::{Error, Result, call, run};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};

const ROOT: &str = "/tmp/sios-config";
pub const PACKAGES: &[&str] = &["network", "dhcp", "wireless", "firewall", "swrt_uplink"];
const VERIFY_WINDOW: u64 = 35;
const QUEUE_WINDOW: u64 = 10;
const STAGE_WINDOW: u64 = 150;
pub type Snapshot = BTreeMap<String, Value>;

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub enum Scope {
    #[default]
    Network,
    Multiwan,
    Sqm,
    FlowAcceleration,
    Upnp,
    Ddns,
    Wireguard,
    ClientAccess,
    Multicast,
    Iptv,
    LanVlan,
    Timezone,
    Dns,
    WirelessPower,
    WirelessRadio,
    ModemProfile,
    AccessPoint,
    Repeater,
    UsbTether,
    UsbOutput,
    Backup,
}
impl Scope {
    pub fn for_kind(kind: &str) -> Self {
        match kind {
            "multiwan" | "aggregation" => Self::Multiwan,
            "sqm" => Self::Sqm,
            "flow_acceleration" => Self::FlowAcceleration,
            "upnp" => Self::Upnp,
            "ddns" => Self::Ddns,
            "wireguard" => Self::Wireguard,
            "client_access" => Self::ClientAccess,
            "multicast" => Self::Multicast,
            "iptv" => Self::Iptv,
            "lan_vlan" => Self::LanVlan,
            "timezone" => Self::Timezone,
            "wifi_power" => Self::WirelessPower,
            "wifi_radio" => Self::WirelessRadio,
            "modem_profile" => Self::ModemProfile,
            "access_point" => Self::AccessPoint,
            "repeater" => Self::Repeater,
            "usb_tether" => Self::UsbTether,
            "usb_output" => Self::UsbOutput,
            "settings_restore" => Self::Backup,
            "dns" | "local_dns" => Self::Dns,
            _ => Self::Network,
        }
    }
    fn packages(self) -> &'static [&'static str] {
        match self {
            Self::Network => PACKAGES,
            Self::Repeater => &["network", "wireless", "firewall", "mwan3"],
            Self::UsbTether => &["network", "firewall", "mwan3"],
            Self::UsbOutput => &["network", "dhcp", "firewall"],
            Self::AccessPoint => &[
                "network",
                "dhcp",
                "firewall",
                "wireless",
                "swrt_uplink",
                "mwan3",
            ],
            Self::WirelessPower | Self::WirelessRadio => &["wireless"],
            Self::ModemProfile => &["qmodem"],
            Self::Timezone => &["system"],
            Self::Dns => &["network", "dhcp"],
            Self::Multiwan => &["network", "mwan3"],
            Self::Sqm => &["network", "firewall", "sqm"],
            Self::FlowAcceleration => &["firewall", "sqm"],
            Self::Upnp => &["network", "firewall", "upnpd"],
            Self::Ddns => &["network", "ddns"],
            Self::Wireguard => &["network", "firewall"],
            Self::ClientAccess => &["firewall"],
            Self::Multicast => &["network"],
            Self::Iptv => &["network", "firewall", "swrt_uplink", "wireless", "dhcp"],
            Self::LanVlan => &["network", "firewall", "wireless", "dhcp", "swrt_uplink"],
            Self::Backup => &[
                "network",
                "dhcp",
                "wireless",
                "firewall",
                "system",
                "swrt_uplink",
                "mwan3",
                "ddns",
                "upnpd",
                "sqm",
                "qmodem",
                "sios_air6_hardware",
                "sios_disk_keepalive",
            ],
        }
    }
    fn writable(self, p: &str) -> bool {
        match self {
            Self::Network => PACKAGES.contains(&p),
            Self::Repeater | Self::UsbTether => self.packages().contains(&p),
            Self::UsbOutput => p == "network",
            Self::AccessPoint => {
                matches!(p, "network" | "dhcp" | "swrt_uplink" | "firewall" | "mwan3")
            }
            Self::WirelessPower | Self::WirelessRadio => p == "wireless",
            Self::ModemProfile => p == "qmodem",
            Self::Timezone => p == "system",
            Self::Dns => p == "dhcp",
            Self::Multiwan => p == "mwan3",
            Self::Sqm => p == "sqm",
            Self::Upnp => p == "upnpd",
            Self::Ddns => p == "ddns",
            Self::Wireguard => matches!(p, "network" | "firewall"),
            Self::ClientAccess | Self::FlowAcceleration => p == "firewall",
            Self::Multicast => p == "network",
            Self::LanVlan => p == "network",
            Self::Iptv => matches!(p, "network" | "firewall"),
            Self::Backup => matches!(
                p,
                "network"
                    | "dhcp"
                    | "wireless"
                    | "system"
                    | "swrt_uplink"
                    | "firewall"
                    | "mwan3"
                    | "ddns"
                    | "upnpd"
                    | "sqm"
                    | "qmodem"
                    | "sios_air6_hardware"
                    | "sios_disk_keepalive"
            ),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Change {
    Set {
        package: String,
        section: String,
        values: Value,
    },
    Add {
        package: String,
        section: String,
        kind: String,
        values: Value,
    },
    Delete {
        package: String,
        section: String,
        option: Option<String>,
    },
}
impl Change {
    pub(crate) fn package(&self) -> &str {
        match self {
            Self::Set { package, .. }
            | Self::Add { package, .. }
            | Self::Delete { package, .. } => package,
        }
    }
    fn apply(&self, session: &str) -> Result<()> {
        let (method, mut args) = match self {
            Self::Set {
                package,
                section,
                values,
            } => (
                "set",
                json!({"config":package,"section":section,"values":values}),
            ),
            Self::Add {
                package,
                section,
                kind,
                values,
            } => (
                "add",
                json!({"config":package,"name":section,"type":kind,"values":values}),
            ),
            Self::Delete {
                package,
                section,
                option,
            } => {
                let mut args = json!({"config":package,"section":section});
                if let Some(option) = option {
                    args["option"] = json!(option);
                }
                ("delete", args)
            }
        };
        args["ubus_rpc_session"] = json!(session);
        call("uci", method, args).map(|_| ())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub summary: Vec<String>,
    pub management_address: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns_client: Option<(String, String)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) client_labels: Option<crate::clients::Labels>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ddns_power: Option<crate::service_power::DdnsPower>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) firewall_power: Option<crate::service_power::FirewallPower>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sms_forward: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ai_settings: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) lock_schedule: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) backup_radios: Vec<String>,
}
impl Plan {
    pub fn set(&mut self, package: &str, section: &str, values: Value) {
        self.changes.push(Change::Set {
            package: package.into(),
            section: section.into(),
            values,
        });
    }
    pub fn add(&mut self, package: &str, section: &str, kind: &str, values: Value) {
        self.changes.push(Change::Add {
            package: package.into(),
            section: section.into(),
            kind: kind.into(),
            values,
        });
    }
    pub fn delete(&mut self, package: &str, section: &str, option: Option<&str>) {
        self.changes.push(Change::Delete {
            package: package.into(),
            section: section.into(),
            option: option.map(str::to_owned),
        });
    }
    pub fn expected(&self, before: &Snapshot) -> Result<Snapshot> {
        let mut after = before.clone();
        for action in &self.changes {
            if !before.contains_key(action.package()) {
                return Err(Error::new("invalid_plan", "配置范围不受支持。"));
            }
            match action {
                Change::Set {
                    package,
                    section,
                    values,
                } => {
                    let target = after
                        .get_mut(package)
                        .and_then(|v| v.get_mut(section))
                        .and_then(Value::as_object_mut)
                        .ok_or_else(|| Error::new("conflict", "配置节已不存在。"))?;
                    for (key, value) in values
                        .as_object()
                        .ok_or_else(|| Error::new("invalid_plan", "配置格式错误。"))?
                    {
                        target.insert(key.clone(), value.clone());
                    }
                }
                Change::Add {
                    package,
                    section,
                    kind,
                    values,
                } => {
                    let target = after
                        .get_mut(package)
                        .and_then(Value::as_object_mut)
                        .ok_or_else(|| Error::unavailable(package))?;
                    if target.contains_key(section) {
                        return Err(Error::new("conflict", "配置名称已被其他服务使用。"));
                    }
                    let mut value = values.clone();
                    value[".type"] = json!(kind);
                    target.insert(section.clone(), value);
                }
                Change::Delete {
                    package,
                    section,
                    option,
                } => {
                    if let Some(option) = option {
                        if let Some(v) = after
                            .get_mut(package)
                            .and_then(|v| v.get_mut(section))
                            .and_then(Value::as_object_mut)
                        {
                            v.remove(option);
                        }
                    } else if let Some(v) = after.get_mut(package).and_then(Value::as_object_mut) {
                        v.remove(section);
                    }
                }
            }
        }
        Ok(after)
    }
}

pub fn snapshot() -> Result<Snapshot> {
    snapshot_for(Scope::Network, None)
}
pub fn snapshot_for(scope: Scope, session: Option<&str>) -> Result<Snapshot> {
    let mut out = Snapshot::new();
    for package in scope.packages() {
        if !Path::new(&format!("/etc/config/{package}")).exists() {
            continue;
        }
        let mut args = json!({"config":package});
        if let Some(session) = session {
            args["ubus_rpc_session"] = json!(session);
        }
        let data = call("uci", "get", args)?;
        if !data["values"].is_object() {
            return Err(Error::unavailable("配置读取"));
        }
        out.insert((*package).into(), canonical(&data["values"]));
    }
    Ok(out)
}
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(k, _)| !k.starts_with('.') || k.as_str() == ".type")
                .map(|(k, v)| (k.clone(), canonical(v)))
                .collect(),
        ),
        Value::Array(rows) => Value::Array(rows.iter().map(canonical).collect()),
        _ => value.clone(),
    }
}
// Revisions use metadata, not public hashes of low-entropy Wi-Fi passwords.
pub fn revision() -> Result<String> {
    revision_for(Scope::Network)
}
pub fn revision_for(scope: Scope) -> Result<String> {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    for package in scope.packages() {
        package.hash(&mut hash);
        if let Ok(m) = fs::metadata(format!("/etc/config/{package}")) {
            m.len().hash(&mut hash);
            m.modified().ok().hash(&mut hash);
        }
    }
    if matches!(scope, Scope::Backup) {
        crate::settings_backup::private_snapshot()?.hash(&mut hash);
        crate::clients::label_snapshot()?.hash(&mut hash);
        crate::service_power::ddns_boot_snapshot().hash(&mut hash);
        crate::service_power::firewall_boot_snapshot().hash(&mut hash);
    }
    Ok(format!("{:016x}", hash.finish()))
}
fn originals(scope: Scope) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = scope
        .packages()
        .iter()
        .filter(|p| Path::new(&format!("/etc/config/{p}")).exists())
        .map(|p| {
            let bytes =
                fs::read(format!("/etc/config/{p}")).map_err(|_| Error::unavailable("配置快照"))?;
            if bytes.len() > 256 * 1024 {
                return Err(Error::new(
                    "unsupported",
                    "配置文件过大，请在 LuCI 中管理。",
                ));
            }
            Ok(((*p).into(), bytes))
        })
        .collect::<Result<BTreeMap<_, _>>>()?;
    if matches!(scope, Scope::Backup) {
        files.extend(crate::settings_backup::private_snapshot()?);
        if let Some(labels) = crate::clients::label_snapshot()? {
            files.insert(crate::clients::LABEL_REVISION_KEY.into(), labels);
        }
        if let Some(boot) = crate::service_power::ddns_boot_snapshot() {
            files.insert(
                crate::service_power::DDNS_POWER_REVISION_KEY.into(),
                vec![u8::from(boot)],
            );
        }
        if let Some(boot) = crate::service_power::firewall_boot_snapshot() {
            files.insert(
                crate::service_power::FIREWALL_POWER_REVISION_KEY.into(),
                vec![u8::from(boot)],
            );
        }
    }
    Ok(files)
}
pub(crate) fn uptime() -> u64 {
    fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|v| v.split('.').next()?.parse().ok())
        .unwrap_or(0)
}
pub(crate) fn owner(session: &str) -> Result<String> {
    let data = call(
        "session",
        "get",
        json!({"ubus_rpc_session":session,"keys":["username"]}),
    )?;
    data["values"]["username"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .ok_or_else(Error::session)
}
fn valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
}
pub(crate) fn lock() -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/lock/sios-config.lock")
        .map_err(|_| Error::unavailable("配置锁"))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(Error::new("busy", "配置请求正在处理，请稍后查询任务状态。"));
        }
    }
    fs::create_dir_all(ROOT).map_err(|_| Error::unavailable("任务目录"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(ROOT, fs::Permissions::from_mode(0o700))
            .map_err(|_| Error::unavailable("任务权限"))?;
    }
    Ok(file)
}
#[derive(Serialize, Deserialize)]
struct Task {
    #[serde(default)]
    direct: bool,
    #[serde(default)]
    scope: Scope,
    #[serde(default)]
    kind: String,
    id: String,
    owner: String,
    state: String,
    created: u64,
    deadline: u64,
    session: Option<String>,
    plan: Plan,
    before: Snapshot,
    after: Snapshot,
    files: BTreeMap<String, Vec<u8>>,
    message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ap_recovery: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    repeater: Option<crate::extra_links::RepeaterStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_ddns_worker: Option<u64>,
    #[serde(default)]
    previous_dnsmasq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous_pppoe: Option<crate::wired::PreviousPppoe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    modem_attempt: Option<crate::modem::ProfileAttempt>,
}

// A missing native window is never treated as successful confirmation unless
// this task was actually confirming and the observed configuration matches.
fn reconciled_state(
    state: &str,
    native_pending: bool,
    expired: bool,
    original_matches: bool,
    expected_matches: bool,
) -> &str {
    if !native_pending {
        if original_matches {
            "rolled_back"
        } else if state == "confirming" && expected_matches {
            "confirmed"
        } else {
            "unknown"
        }
    } else if expired {
        "rollback_failed"
    } else if matches!(state, "applying" | "pending") {
        if expected_matches {
            "pending"
        } else {
            "applying"
        }
    } else {
        state
    }
}

impl Task {
    fn public(&self) -> Value {
        let repeater = matches!(
            self.state.as_str(),
            "pending" | "rolled_back" | "applying" | "unverified"
        )
        .then(|| self.repeater.as_ref().map(|status| status.public()))
        .flatten();
        let ap_recovery = (self.state != "failed").then_some(&self.ap_recovery);
        let state = if self.state == "queued" {
            "applying"
        } else {
            &self.state
        };
        json!({"id":self.id,"direct":self.direct,"system_time":matches!(self.scope,Scope::Timezone),"state":state,"summary":self.plan.summary,"ap_recovery":ap_recovery,"management_address":self.plan.management_address,"repeater":repeater,
        "message":self.message,"revision":revision_for(self.scope).ok(),
        "remaining_seconds":self.active().then(|| self.deadline.saturating_sub(uptime()))})
    }
    fn save(&self) -> Result<()> {
        let path = format!("{ROOT}/{}.json", self.id);
        let temp = format!("{path}.new");
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp)
            .map_err(|_| Error::unavailable("任务保存"))?;
        file.write_all(&serde_json::to_vec(self).map_err(|_| Error::unavailable("任务编码"))?)
            .and_then(|_| file.sync_all())
            .map_err(|_| Error::unavailable("任务保存"))?;
        fs::rename(temp, path).map_err(|_| Error::unavailable("任务保存"))
    }
    fn load(id: &str) -> Result<Self> {
        if !valid_id(id) {
            return Err(Error::new("invalid_input", "任务编号无效。"));
        }
        fs::read(format!("{ROOT}/{id}.json"))
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .ok_or_else(|| Error::new("not_found", "任务不存在或设备已重新启动，请读取当前配置。"))
    }
    fn active(&self) -> bool {
        matches!(
            self.state.as_str(),
            "queued"
                | "applying"
                | "pending"
                | "confirming"
                | "rolling_back"
                | "unknown"
                | "rollback_failed"
        )
    }
    fn release(&mut self) {
        if let Some(sid) = self.session.take() {
            let _ = call("session", "destroy", json!({"ubus_rpc_session":sid}));
        }
        // Terminal records retain only the public summary, not credentials.
        self.files.clear();
        self.before.clear();
        self.after.clear();
        self.plan.changes.clear();
        self.plan.client_labels = None;
        self.plan.sms_forward = None;
        self.plan.ai_settings = None;
        self.plan.lock_schedule = None;
        self.plan.ddns_power = None;
        self.plan.firewall_power = None;
        self.modem_attempt = None;
    }
    fn reconcile(&mut self) -> Result<()> {
        if !self.active() {
            return Ok(());
        }
        if self.state == "queued" {
            if uptime() >= self.deadline {
                self.state = "failed".into();
                self.message = "设置任务未启动，未写入配置。".into();
                self.release();
                self.save()?;
            }
            return Ok(());
        }
        if self.direct {
            return self.reconcile_direct();
        }
        let original_matches = originals(self.scope)? == self.files;
        let expired = uptime() > self.deadline + 3;
        let native_pending = rpc_pending();
        let needs_expected =
            native_pending && !expired && matches!(self.state.as_str(), "applying" | "pending")
                || !native_pending && !original_matches && self.state == "confirming";
        let expected_matches = needs_expected && snapshot_for(self.scope, None)? == self.after;
        self.state = reconciled_state(
            &self.state,
            native_pending,
            expired,
            original_matches,
            expected_matches,
        )
        .into();
        if self.state == "pending"
            && matches!(self.scope, Scope::Repeater)
            && self.after["network"].get("sios_sta").is_some()
        {
            self.repeater = Some(crate::extra_links::repeater_status(&self.after));
        }
        let service_restoring = self.state == "rolled_back"
            && match self.scope {
                Scope::Sqm => crate::sqm::confirm(&self.after, &self.before).is_err(),
                Scope::Upnp => crate::upnp::verify(&self.before).is_err(),
                Scope::Multiwan if self.kind == "aggregation" => {
                    crate::multiwan::verify_restored(&self.before).is_err()
                }
                Scope::Multicast => crate::multicast::verify(&self.before).is_err(),
                Scope::Iptv => crate::iptv::verify(&self.before).is_err(),
                Scope::LanVlan => crate::lan_vlan::verify(&self.before).is_err(),
                Scope::AccessPoint => crate::ap_mode::verify(&self.before).is_err(),
                Scope::Timezone => crate::system_time::verify(&self.before).is_err(),
                Scope::ClientAccess => {
                    crate::client_access::verify(&self.after, &self.before).is_err()
                }
                Scope::Network if crate::wan_vlan::changed(&self.before, &self.after) => {
                    crate::wan_vlan::confirm(&self.before, true).is_err()
                }
                _ => false,
            };
        if service_restoring {
            self.state = "rollback_failed".into();
        }
        self.message = match self.state.as_str() {
            "rolled_back" => "配置已恢复；原任务不会再次提交。",
            "rollback_failed" if service_restoring && matches!(self.scope, Scope::Timezone) => {
                "原配置已恢复，系统载入的时区仍待核对。"
            }
            "pending" if matches!(self.scope, Scope::Timezone) => {
                "请核对新时区，倒计时结束前可确认保留。"
            }
            "rollback_failed" if service_restoring && matches!(self.scope, Scope::Multicast) => {
                "原配置已恢复，主网桥的组播运行状态仍待核对。"
            }
            "confirmed" => "配置已保留。",
            "rollback_failed" if service_restoring && matches!(self.scope, Scope::Iptv) => {
                "原配置已恢复，电视专口的实际归属仍待核对。"
            }
            "rollback_failed" if service_restoring && matches!(self.scope, Scope::LanVlan) => {
                "原配置已恢复，内核端口和 VLAN 表尚未核实。"
            }
            "rollback_failed" if service_restoring && matches!(self.scope, Scope::AccessPoint) => {
                "配置已恢复，原管理地址、策略路由或网口角色仍待核实。"
            }
            "unknown" => "配置与任务记录不一致，请核对设备；不会自动重试应用。",
            "rollback_failed" if service_restoring && matches!(self.scope, Scope::Upnp) => {
                "配置文件已恢复，自动端口映射服务的运行状态尚未核实。"
            }
            "rollback_failed" if service_restoring && matches!(self.scope, Scope::Network) => {
                "配置文件已恢复，原有 WAN VLAN 状态尚未核实。"
            }
            "rollback_failed" if service_restoring && matches!(self.scope, Scope::ClientAccess) => {
                "配置文件已恢复，设备限制的运行状态仍待核实。"
            }
            "rollback_failed" if service_restoring => {
                "配置文件已恢复，原队列的运行状态尚未核实。请核对上联或稍后查询。"
            }
            "rollback_failed" => "超时后回滚尚未确认，请尝试恢复原配置或使用备用管理链路。",
            "pending" => "临时配置已应用，请核对连接并在倒计时内确认保留。",
            "applying" => "配置应用结果尚未确认，正在等待设备；到期将请求原生回滚。",
            _ => &self.message,
        }
        .into();
        if matches!(self.state.as_str(), "rolled_back" | "confirmed") {
            self.release();
        }
        self.save()
    }

    // DHCP lease MTU and modem state can change while APs restart. Keep
    // the full conflict guard before commit, but verify only owned sections
    // afterwards. Guest network, firewall and DHCP edits still count.
    fn direct_config_matches(&self, actual: &Snapshot) -> bool {
        if !matches!(
            self.kind.as_str(),
            "wifi" | "wifi_power" | "wifi_radio" | "guest"
        ) || self.plan.changes.is_empty()
        {
            return actual == &self.after;
        }
        self.plan.changes.iter().all(|change| {
            let section = match change {
                Change::Set { section, .. }
                | Change::Add { section, .. }
                | Change::Delete { section, .. } => section,
            };
            let package = change.package();
            match (actual.get(package), self.after.get(package)) {
                (Some(got), Some(want)) if got.is_object() && want.is_object() => {
                    got.get(section) == want.get(section)
                }
                _ => false,
            }
        })
    }

    fn reconcile_direct(&mut self) -> Result<()> {
        let labels_match = match &self.plan.client_labels {
            Some(label_plan) => crate::clients::labels_match(label_plan).unwrap_or(false),
            None => true,
        };
        let ddns_policy_matches = self
            .plan
            .ddns_power
            .is_none_or(|power| power.policy_matches().unwrap_or(false));
        let firewall_policy_matches = self
            .plan
            .firewall_power
            .is_none_or(|power| power.policy_matches().unwrap_or(false));
        if !self.direct_config_matches(&snapshot_for(self.scope, None)?)
            || !labels_match
            || !crate::settings_backup::private_matches(&self.plan)
            || !ddns_policy_matches
            || !firewall_policy_matches
        {
            if originals(self.scope)? == self.files {
                self.state = "failed".into();
                self.message = "未写入配置，请重新读取后再操作。".into();
            } else {
                self.state = "partial".into();
                self.message =
                    "只有部分配置已写入，或配置被其他管理端修改。请核对实际设置，不会自动重试。"
                        .into();
            }
        } else {
            if self.kind == "repeater" && self.after["network"].get("sios_sta").is_some() {
                self.repeater = Some(crate::extra_links::repeater_status(&self.after));
            }
            match self.verify_runtime() {
                Ok(true) => {
                    self.state = "applied".into();
                    self.message = if self.kind == "ddns" {
                        "配置已应用，设备端更新进程已核验；未验证外部 DNS 记录。"
                    } else {
                        "配置已应用，设备运行状态已核验。"
                    }
                    .into();
                }
                Ok(false) => {
                    self.state = "saved".into();
                    self.message = if self.kind == "modem_profile" {
                        "拨号配置已写入并读回，现有蜂窝连接未核实使用新设置。"
                    } else if matches!(self.scope, Scope::Backup)
                        && self.before.get("qmodem") != self.after.get("qmodem")
                    {
                        "设置已写入；蜂窝 APN 与 IP 类型需在拨号后核验，未主动重拨。"
                    } else {
                        "已核对配置写入；运行读数不足以确认此项完全生效。"
                    }
                    .into();
                }
                Err(error)
                    if uptime() < self.deadline
                        && !self.repeater.as_ref().is_some_and(|v| v.subnet_conflict()) =>
                {
                    self.message = error.message().into();
                    return self.save();
                }
                Err(error) => {
                    self.state = "unverified".into();
                    self.message = format!("配置已写入，运行状态未确认：{}", error.message());
                }
            }
        }
        self.release();
        self.save()
    }

    fn verify_runtime(&self) -> Result<bool> {
        let expected = &self.after;
        let dhcp_changed = self.dhcp_runtime_changed();
        let changed_firewall = self.plan.changes.iter().any(|c| c.package() == "firewall");
        if changed_firewall {
            run("fw4", &["check"])?;
        }
        match self.scope {
            Scope::Backup => {
                let changed = |p: &str| self.before.get(p) != expected.get(p);
                crate::wifi_radio::check_restore(&self.plan, &self.before, expected, true)?;
                let wireguard_verified = !crate::wireguard::changed(&self.before, expected)
                    || crate::wireguard::verify(expected)?;
                if self.plan.changes.iter().any(|c| c.package() == "sqm") {
                    crate::sqm::confirm(&self.before, expected)?;
                }
                let repeater_verified =
                    !crate::extra_links::repeater_changed(&self.before, expected)
                        || crate::extra_links::verify_repeater_restore(expected)?;
                if crate::extra_links::usb_tether_changed(&self.before, expected) {
                    crate::extra_links::verify_usb_tether_restore(expected)?;
                }
                if changed("system") {
                    crate::system_time::verify(expected)?;
                }
                if changed("mwan3") {
                    crate::multiwan::verify_policy(expected)?;
                }
                if let Some(power) = self.plan.ddns_power {
                    power.verify()?;
                }
                if let Some(power) = self.plan.firewall_power {
                    power.verify()?;
                }
                if (changed("ddns") || self.plan.ddns_power.is_some_and(|p| p.enabled && p.changed))
                    && self.plan.ddns_power.is_none_or(|p| p.enabled)
                    && expected.contains_key("ddns")
                {
                    crate::ddns::verify(expected, self.previous_ddns_worker)?;
                }
                if changed("upnpd") {
                    crate::upnp::verify(expected)?;
                }
                if crate::multicast::changed(&self.before, expected) {
                    crate::multicast::verify(expected)?;
                }
                if crate::lan_vlan::changed(&self.before, expected) {
                    crate::lan_vlan::verify(expected)?;
                }
                if crate::iptv::changed(&self.before, expected) {
                    crate::iptv::verify(expected)?;
                }
                if crate::client_access::changed(&self.before, expected) {
                    crate::client_access::verify(&self.before, expected)?;
                }
                let network_changed = |section: &str| {
                    self.before.get("network").and_then(|v| v.get(section))
                        != expected.get("network").and_then(|v| v.get(section))
                };
                if network_changed("lan") {
                    crate::wired::verify_lan(expected)?;
                }
                if changed("swrt_uplink")
                    || network_changed("wan")
                    || network_changed("sios_air6_port")
                {
                    crate::wired::verify_port(expected)?;
                    if expected["swrt_uplink"]["main"]["port_mode"] == "wan" {
                        if crate::wan_vlan::changed(&self.before, expected) {
                            crate::wan_vlan::confirm(expected, false)?;
                        }
                        crate::wired::verify_config(expected, self.previous_pppoe)?;
                    }
                }
                if changed("wireless") {
                    crate::wireless::verify_config(expected, &self.plan)?;
                }
                if crate::routing::local_dns_changed(&self.before, expected) {
                    crate::routing::verify_local_dns(&self.before, expected)?;
                }
                if crate::routing::firewall_rules_changed(&self.before, expected) {
                    crate::routing::verify_firewall(&self.before, expected)?;
                }
                let guest_verified = !crate::routing::guest_changed(&self.before, expected)
                    || crate::routing::verify_guest(expected)?;
                let other_dhcp = |s: &Snapshot| {
                    s["dhcp"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter(|(_, section)| {
                            section[".type"] != "domain"
                                && !(section[".type"] == "host"
                                    || section[".type"] == "dhcp" && section["interface"] == "lan")
                        })
                        .map(|(key, section)| (key.clone(), section.clone()))
                        .collect::<serde_json::Map<String, Value>>()
                };
                let dhcp_verified = !dhcp_changed
                    || crate::routing::dhcp_runtime::verify(
                        &self.before,
                        expected,
                        self.previous_dnsmasq,
                    )?;
                if crate::ipv6::lan_changed(&self.before, expected) {
                    crate::ipv6::verify_lan(expected)?;
                }
                let wan_requested = crate::ipv6::wan_changed(&self.before, expected);
                if wan_requested {
                    crate::ipv6::verify_wan(expected)?;
                }
                return Ok(dhcp_verified
                    && guest_verified
                    && repeater_verified
                    && wireguard_verified
                    && !changed("qmodem")
                    && other_dhcp(&self.before) == other_dhcp(expected)
                    && (!network_changed("wan6") || wan_requested));
            }
            Scope::Repeater if self.repeater.is_some() => {
                let status = self.repeater.as_ref().unwrap();
                if !status.verified_online() {
                    return Err(Error::new("repeater_not_ready", status.message()));
                }
            }
            Scope::Repeater | Scope::UsbTether | Scope::UsbOutput => {
                crate::extra_links::verify(&self.kind, expected)?
            }
            Scope::AccessPoint => crate::ap_mode::verify(expected)?,
            Scope::WirelessRadio => crate::wifi_radio::recheck(&self.plan, expected, true)?,
            Scope::Timezone => crate::system_time::verify(expected)?,
            Scope::Dns if self.kind == "local_dns" => {
                crate::routing::verify_local_dns(&self.before, expected)?;
            }
            Scope::Sqm => crate::sqm::confirm(&self.before, expected)?,
            Scope::FlowAcceleration => crate::flow_acceleration::verify(expected)?,
            Scope::Wireguard => return crate::wireguard::verify(expected),
            Scope::Multicast => crate::multicast::verify(expected)?,
            Scope::Iptv => crate::iptv::confirm(expected)?,
            Scope::LanVlan => crate::lan_vlan::verify(expected)?,
            Scope::Upnp => crate::upnp::verify(expected)?,
            Scope::Ddns => crate::ddns::verify(expected, self.previous_ddns_worker)?,
            Scope::Multiwan => crate::multiwan::verify_policy(expected)?,
            Scope::ClientAccess => crate::client_access::verify(&self.before, expected)?,
            Scope::Network if self.kind == "wan" => {
                if crate::wan_vlan::changed(&self.before, expected) {
                    crate::wan_vlan::confirm(expected, false)?;
                }
                crate::wired::verify_config(expected, self.previous_pppoe)?;
            }
            Scope::Network if self.kind == "lan" => {
                crate::wired::verify_lan(expected)?;
                if dhcp_changed {
                    return crate::routing::dhcp_runtime::verify(
                        &self.before,
                        expected,
                        self.previous_dnsmasq,
                    );
                }
            }
            Scope::Network if self.kind == "binding" => {
                return crate::routing::dhcp_runtime::verify(
                    &self.before,
                    expected,
                    self.previous_dnsmasq,
                );
            }
            Scope::Network if self.kind == "ipv6_wan" => crate::ipv6::verify_wan(expected)?,
            Scope::Network if self.kind == "ipv6_lan" => crate::ipv6::verify_lan(expected)?,
            Scope::Network if self.kind == "guest" => {
                return crate::routing::verify_guest(expected);
            }
            Scope::Network if self.kind == "firewall" => {
                if !crate::routing::firewall_rules_changed(&self.before, expected) {
                    return Ok(false);
                }
                crate::routing::verify_firewall(&self.before, expected)?;
            }
            Scope::Network if self.kind == "port" => crate::wired::verify_port(expected)?,
            Scope::Network if self.kind == "wifi" => {
                crate::wireless::verify_config(expected, &self.plan)?
            }
            Scope::WirelessPower => crate::wireless::verify_config(expected, &self.plan)?,
            Scope::ModemProfile => {
                let Some(attempt) = &self.modem_attempt else {
                    return Ok(false);
                };
                attempt.verify(expected)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn dhcp_runtime_changed(&self) -> bool {
        (matches!(self.scope, Scope::Backup) || matches!(self.kind.as_str(), "lan" | "binding"))
            && crate::routing::dhcp_runtime::changed(&self.before, &self.after)
    }
}

fn ap_recovery(scope: Scope, after: &Snapshot) -> Option<String> {
    if !matches!(scope, Scope::AccessPoint) {
        return None;
    }
    let mac = after.get("network")?.get("sios_ap_restore")?["bridge_mac"].as_str()?;
    Some(format!(
        "在上游 DHCP 租约中找到 {mac}，在其新地址打开 /sios/ 并重新登录。"
    ))
}

fn rpc_pending() -> bool {
    fs::read_dir("/var/run/rpcd/snapshot-files").is_ok_and(|mut entries| {
        entries.any(|e| e.is_ok_and(|v| v.file_type().is_ok_and(|f| f.is_file())))
    })
}
fn tasks() -> Vec<Task> {
    fs::read_dir(ROOT)
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let e = e.ok()?;
            let name = e.file_name();
            let id = name.to_str()?.strip_suffix(".json")?;
            Task::load(id).ok()
        })
        .collect()
}
pub(crate) fn idle(scope: Scope) -> Result<()> {
    idle_except(scope, None)
}

fn idle_except(scope: Scope, current: Option<&str>) -> Result<()> {
    if crate::service_power::pending()? {
        return Err(Error::new(
            "busy",
            "防火墙临时关闭尚未确认，请先保留或恢复。",
        ));
    }
    for mut task in tasks() {
        if current == Some(task.id.as_str()) {
            continue;
        }
        task.reconcile()?;
        if task.active() {
            return Err(Error::new(
                "busy",
                "已有待确认或结果未明的配置任务，请先处理该任务。",
            ));
        }
    }
    if rpc_pending() {
        return Err(Error::new(
            "busy",
            "其他管理页面有待确认的配置，请先完成或回滚。",
        ));
    }
    for p in scope.packages() {
        if Path::new(&format!("/etc/config/{p}")).exists()
            && !run("uci", &["-q", "changes", p])?.trim().is_empty()
        {
            return Err(Error::new(
                "conflict",
                "系统有未提交配置，请先在原管理页面处理。",
            ));
        }
    }
    Ok(())
}

fn require_revision(current: &str, expected: &str) -> Result<()> {
    if current == expected {
        Ok(())
    } else {
        Err(Error::new(
            "conflict",
            "配置已被修改，请重新读取并核对草稿。",
        ))
    }
}
fn build_task(
    session: &str,
    kind: &str,
    args: &Value,
    expected_revision: &str,
    id: &str,
) -> Result<Task> {
    let scope = Scope::for_kind(kind);
    crate::ap_mode::ensure_router_only(kind)?;
    if matches!(scope, Scope::AccessPoint) {
        crate::ap_mode::authorize(session)?;
    }
    if matches!(scope, Scope::WirelessRadio)
        || kind == "wifi" && (args.get("air6_radio").is_some() || args.get("radios").is_some())
    {
        crate::wifi_radio::authorize(session)?;
    }
    if matches!(scope, Scope::Timezone) {
        crate::system_time::authorize(session)?;
    }
    if matches!(scope, Scope::ModemProfile) {
        crate::platform::access(session, "modem_profile")?;
    }
    idle(scope)?;
    let account = owner(session)?;
    crate::service_power::allow_profile(kind)?;
    require_revision(&revision_for(scope)?, expected_revision)?;
    let files = originals(scope)?;
    let before = snapshot_for(scope, None)?;
    let plan = if matches!(scope, Scope::Backup) {
        crate::platform::access(session, "settings_backup_inspect")?;
        crate::settings_backup::plan(session, args, &before)?
    } else {
        crate::routing::plan(kind, args, &before)?
    };
    if plan.changes.iter().any(|c| c.package() == "firewall") || kind == "upnp" {
        crate::service_power::allow_firewall_edit()?;
    }
    crate::routing::verify_dns_client(session, &plan)?;
    if plan.changes.iter().any(|c| !scope.writable(c.package())) {
        return Err(Error::new("invalid_plan", "配置范围不受支持。"));
    }
    let after = plan.expected(&before)?;
    if originals(scope)? != files || revision_for(scope)? != expected_revision {
        return Err(Error::new("conflict", "读取期间配置发生变化，请重新读取。"));
    }
    if before == after
        && plan.client_labels.is_none()
        && plan.sms_forward.is_none()
        && plan.ai_settings.is_none()
        && plan.lock_schedule.is_none()
        && !plan.ddns_power.is_some_and(|p| p.changed)
        && !plan.firewall_power.is_some_and(|p| p.changed)
    {
        return Err(Error::new("no_changes", "配置没有变化。"));
    }
    // Keep recent results for reconnects without touching active work.
    let now = uptime();
    let mut account_count = 0;
    let mut total_count = 0;
    for task in tasks() {
        if !task.active()
            && (task.created + 600 < now || task.owner == account && task.state == "preview")
        {
            let _ = fs::remove_file(format!("{ROOT}/{}.json", task.id));
        } else {
            total_count += 1;
            if task.owner == account {
                account_count += 1;
            }
        }
    }
    // Terminal entries are scrubbed and retained so reconnects and duplicate IDs
    // remain observable while a user edits a sequence of settings.
    if account_count >= 64 || total_count >= 128 {
        return Err(Error::new("busy", "短时间内操作过多，请稍后重试。"));
    }
    Ok(Task {
        direct: true,
        scope,
        kind: kind.to_owned(),
        id: id.into(),
        owner: account,
        state: "staging".into(),
        created: now,
        deadline: now + 300,
        session: None,
        plan,
        before,
        ap_recovery: ap_recovery(scope, &after),
        after,
        files,
        message: "正在应用设置。".into(),
        repeater: None,
        previous_ddns_worker: None,
        previous_dnsmasq: None,
        previous_pppoe: None,
        modem_attempt: None,
    })
}

pub fn submit(session: &str, id: &str, kind: &str, args: &Value, revision: &str) -> Result<Value> {
    let _guard = lock()?;
    if !valid_id(id) {
        return Err(Error::new("invalid_input", "任务编号无效。"));
    }
    if Path::new(&format!("{ROOT}/{id}.json"))
        .try_exists()
        .map_err(|_| Error::unavailable("任务记录"))?
    {
        let mut task = Task::load(id)?;
        if task.owner != owner(session)? || !task.direct {
            return Err(Error::session());
        }
        task.reconcile()?;
        return Ok(task.public());
    }
    let task = build_task(session, kind, args, revision, id)?;
    if matches!(task.scope, Scope::ModemProfile)
        || task.dhcp_runtime_changed()
        || matches!(task.scope, Scope::Backup) && task.plan.changes.len() >= 32
    {
        return queue_restore(session, task, args);
    }
    apply_locked(session, task, args)
}

fn queue_restore(session: &str, mut task: Task, args: &Value) -> Result<Value> {
    task.state = "queued".into();
    task.deadline = uptime() + QUEUE_WINDOW;
    task.message = "正在准备应用 Sios 设置。".into();
    task.save()?;
    let started = (|| -> std::io::Result<()> {
        let mut worker = Command::new(std::env::current_exe()?)
            .args(["run-settings-restore", &task.id])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        worker
            .stdin
            .take()
            .expect("piped stdin")
            .write_all(session.as_bytes())
    })();
    if started.is_err() {
        task.state = "failed".into();
        task.message = "无法启动设置任务，未写入配置。".into();
        task.release();
        task.save()?;
    } else if matches!(task.scope, Scope::Backup) {
        crate::settings_backup::discard_submitted_upload(session, args);
    }
    Ok(task.public())
}

pub(crate) fn run_queued_restore(session: &str, id: &str) -> Result<()> {
    let lock_until = std::time::Instant::now() + Duration::from_secs(5);
    let _guard = loop {
        match lock() {
            Ok(guard) => break guard,
            Err(_) if std::time::Instant::now() < lock_until => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    };
    let mut task = Task::load(id)?;
    if !task.direct
        || !(matches!(task.scope, Scope::Backup | Scope::ModemProfile)
            || task.dhcp_runtime_changed())
        || task.state != "queued"
    {
        return Err(Error::new("not_found", "没有待启动的设置任务。"));
    }
    task.reconcile()?;
    if task.state != "queued" {
        return Ok(());
    }
    let result = (|| {
        crate::platform::access(session, "config_submit")?;
        if matches!(task.scope, Scope::Backup) {
            crate::platform::access(session, "settings_backup_inspect")?;
        }
        apply_locked(session, task, &Value::Null).map(|_| ())
    })();
    if let Err(error) = result {
        let mut task = Task::load(id)?;
        if task.state == "queued" {
            task.state = "failed".into();
            task.message = error.message().into();
            task.release();
            task.save()?;
        }
    }
    Ok(())
}

pub fn status(session: &str, id: Option<&str>) -> Result<Value> {
    let guard = lock();
    let account = owner(session)?;
    let mut task = if let Some(id) = id.filter(|s| !s.is_empty()) {
        Task::load(id)?
    } else {
        match tasks()
            .into_iter()
            .filter(|t| {
                t.owner == account && (t.active() || t.direct && t.created + 180 >= uptime())
            })
            .max_by_key(|t| (t.active(), t.created))
        {
            Some(t) => t,
            None => return Ok(json!({"state":"idle"})),
        }
    };
    if task.owner != account {
        return Err(Error::session());
    }
    // The settings worker holds the write lock while it stages the private UCI
    // session. A status read only needs the last atomically saved task record.
    if guard.is_err()
        && task.direct
        && (matches!(task.scope, Scope::Backup | Scope::ModemProfile)
            || task.dhcp_runtime_changed())
        && task.active()
    {
        return Ok(task.public());
    }
    let _guard = guard?;
    task.reconcile()?;
    Ok(task.public())
}
fn apply_locked(session: &str, mut task: Task, args: &Value) -> Result<Value> {
    if task.owner != owner(session)? {
        return Err(Error::session());
    }
    let scope = task.scope;
    crate::ap_mode::ensure_router_only(&task.kind)?;
    if matches!(scope, Scope::AccessPoint) {
        crate::ap_mode::authorize(session)?;
    }
    if matches!(scope, Scope::WirelessRadio)
        || !task.plan.backup_radios.is_empty()
        || task.kind == "wifi" && (args.get("air6_radio").is_some() || args.get("radios").is_some())
    {
        crate::wifi_radio::authorize(session)?;
    }
    if matches!(scope, Scope::Timezone) {
        crate::system_time::authorize(session)?;
    }
    if matches!(scope, Scope::ModemProfile) || task.before.get("qmodem") != task.after.get("qmodem")
    {
        crate::platform::access(session, "modem_profile")?;
    }
    crate::settings_backup::check_weekly(session, &task.plan)?;
    let _vendor_lock = match scope {
        Scope::Multiwan | Scope::AccessPoint => Some(crate::multiwan::vendor_guard()?),
        Scope::Backup if task.before.get("mwan3") != task.after.get("mwan3") => {
            Some(crate::multiwan::vendor_guard()?)
        }
        Scope::Repeater | Scope::UsbTether if task.before.contains_key("mwan3") => {
            Some(crate::multiwan::vendor_guard()?)
        }
        _ => None,
    };
    // A queued restore has already reserved the slot. Check other tasks and
    // native rpcd state again, excluding only this reservation.
    idle_except(scope, Some(&task.id))?;
    crate::service_power::allow_profile(&task.kind)?;
    if task.plan.changes.iter().any(|c| c.package() == "firewall") || task.kind == "upnp" {
        crate::service_power::allow_firewall_edit()?;
    }
    if originals(scope)? != task.files {
        return Err(Error::new("conflict", "校验后配置发生变化，请重新读取。"));
    }
    crate::routing::verify_dns_client(session, &task.plan)?;
    match scope {
        Scope::Repeater | Scope::UsbTether | Scope::UsbOutput => {
            crate::extra_links::before_apply(&task.kind, &task.before, &task.after)?
        }
        Scope::Multiwan => crate::multiwan::before_apply(&task.kind, &task.before)?,
        Scope::AccessPoint => crate::ap_mode::before_apply(&task.before, &task.after)?,
        Scope::Sqm => crate::sqm::before_apply(&task.before, &task.after)?,
        Scope::Upnp => crate::upnp::before_apply(&task.before, &task.after)?,
        Scope::Ddns => crate::ddns::ready()?,
        Scope::Wireguard => crate::wireguard::before_apply(&task.before, &task.after)?,
        Scope::ClientAccess
        | Scope::WirelessPower
        | Scope::ModemProfile
        | Scope::FlowAcceleration => (),
        Scope::WirelessRadio => crate::wifi_radio::recheck(&task.plan, &task.before, false)?,
        Scope::Timezone => crate::system_time::verify(&task.before)?,
        Scope::Dns => crate::routing::dns_before_apply(&task.before, &task.after)?,
        Scope::Multicast => crate::multicast::verify(&task.before)?,
        Scope::Iptv => crate::iptv::verify(&task.before)?,
        Scope::LanVlan => crate::lan_vlan::verify(&task.before)?,
        Scope::Network => crate::wan_vlan::before_apply(&task.before, &task.after)?,
        Scope::Backup => {
            crate::settings_backup::before_apply(&task.before, &task.after, &task.plan)?
        }
    }
    if matches!(scope, Scope::Ddns | Scope::Backup)
        && task.before.get("ddns") != task.after.get("ddns")
        && task
            .plan
            .ddns_power
            .is_none_or(|p| p.enabled && p.previous_boot)
    {
        task.previous_ddns_worker = crate::ddns::previous_worker(&task.before, &task.after)?;
    }
    if task.dhcp_runtime_changed() {
        task.previous_dnsmasq = crate::routing::dhcp_runtime::previous_instance(&task.after);
    }
    let data = call("session", "create", json!({"timeout":600}))?;
    let sid = data["ubus_rpc_session"]
        .as_str()
        .filter(|s| valid_id(s))
        .ok_or_else(|| Error::unavailable("事务会话"))?
        .to_owned();
    task.session = Some(sid.clone());
    task.state = "applying".into();
    task.deadline = uptime() + STAGE_WINDOW;
    task.message = "正在暂存配置，尚未写入。".into();
    task.save()?;
    if matches!(scope, Scope::Backup) {
        crate::settings_backup::discard_submitted_upload(session, args);
    }
    let stage = (|| -> Result<()> {
        let objects: Vec<_> = scope
            .packages()
            .iter()
            .filter(|p| scope.writable(p))
            .map(|p| json!([p, "write"]))
            .chain(scope.packages().iter().map(|p| json!([p, "read"])))
            .collect();
        call(
            "session",
            "grant",
            json!({"ubus_rpc_session":sid,"scope":"uci","objects":objects}),
        )?;
        for change in &task.plan.changes {
            if uptime() >= task.deadline {
                return Err(Error::new("stage_failed", "暂存超时，未写入配置。"));
            }
            change.apply(&sid)?;
        }
        if snapshot_for(scope, Some(&sid))? != task.after {
            return Err(Error::new(
                "stage_failed",
                "设备暂存结果与预期不一致，未应用任何配置。",
            ));
        }
        if originals(scope)? != task.files {
            return Err(Error::new("conflict", "暂存期间配置发生变化，未应用。"));
        }
        if !scope.packages().contains(&"network") {
            crate::ap_mode::ensure_router_only(&task.kind)?;
        }
        Ok(())
    })();
    if let Err(error) = stage {
        task.state = "failed".into();
        task.message = "配置未应用，请重新读取配置。".into();
        task.release();
        task.save()?;
        return Err(error);
    }
    // The private session's commit operation notifies procd for each package.
    // Unlike apply(rollback=false), it does not touch other clients' snapshots.
    let packages: std::collections::BTreeSet<_> =
        task.plan.changes.iter().map(Change::package).collect();
    if !crate::air6::firmware()
        && packages.contains("network")
        && (task.kind == "wan" || matches!(scope, Scope::Backup))
    {
        task.previous_pppoe = crate::wired::previous_pppoe(&task.before, &task.after);
    }
    if matches!(scope, Scope::ModemProfile) {
        task.modem_attempt = crate::modem::ProfileAttempt::prepare(&task.before, &task.after);
    }
    let mut verify_window = VERIFY_WINDOW;
    if crate::air6::firmware() && packages.contains("wireless") {
        let radios = task.after["wireless"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, radio)| radio[".type"] == "wifi-device" && radio["disabled"] != "1");
        // Reloads of an AP or MLO profile can restart the same radio and its CAC.
        let (dfs, automatic) = radios.fold((false, false), |(dfs, automatic), (_, radio)| {
            (
                dfs || crate::wifi_radio::may_need_dfs(radio),
                automatic || matches!(radio["channel"].as_str(), Some("auto" | "0")),
            )
        });
        if dfs {
            verify_window = if crate::air6::uses_mac80211() {
                680
            } else {
                125
            };
        } else if automatic && crate::air6::uses_mac80211() {
            verify_window = 125;
        }
    }
    task.deadline = uptime() + verify_window;
    task.message = "正在写入配置。".into();
    task.save()?;
    for p in packages {
        if call("uci", "commit", json!({"ubus_rpc_session":sid,"config":p})).is_err() {
            break;
        }
    }
    let upnp_changed = matches!(scope, Scope::Upnp | Scope::Backup)
        && task.before.get("upnpd") != task.after.get("upnpd");
    let sqm_changed = matches!(scope, Scope::Sqm | Scope::Backup)
        && task.before.get("sqm") != task.after.get("sqm");
    let local_dns_changed = crate::air6::firmware()
        && (task.kind == "local_dns" || matches!(scope, Scope::Backup))
        && crate::routing::local_dns_changed(&task.before, &task.after);
    if (task.previous_ddns_worker.is_some()
        || local_dns_changed
        || task.dhcp_runtime_changed()
        || upnp_changed
        || sqm_changed
        || task.modem_attempt.is_some()
        || task.plan.client_labels.is_some()
        || task.plan.sms_forward.is_some()
        || task.plan.ai_settings.is_some()
        || task.plan.lock_schedule.is_some()
        || task.plan.ddns_power.is_some()
        || task.plan.firewall_power.is_some())
        && snapshot_for(scope, None).is_ok_and(|actual| actual == task.after)
    {
        if local_dns_changed {
            // AIR6's jailed dnsmasq can keep an old local record after a reload.
            // Reopen the generated hosts data while retaining DHCP leases.
            let _ = crate::routing::dhcp_runtime::reload(&task.after, None);
        } else if task.dhcp_runtime_changed() {
            let _ = crate::routing::dhcp_runtime::reload(&task.after, task.previous_dnsmasq);
        }
        if let Some(labels) = &task.plan.client_labels {
            let _ = crate::clients::apply_labels(
                labels,
                task.files
                    .get(crate::clients::LABEL_REVISION_KEY)
                    .map(Vec::as_slice),
            );
        }
        if let Some(power) = task.plan.ddns_power {
            let _ = power.apply();
        }
        if let Some(pid) = task.previous_ddns_worker {
            let _ = crate::ddns::reload_worker(pid);
        }
        if sqm_changed && crate::air6::firmware() {
            let _ = crate::sqm::reload();
        }
        if upnp_changed {
            let _ = crate::upnp::stop_after_commit(&task.before, &task.after);
        }
        if let Some(power) = task.plan.firewall_power {
            let _ = power.apply();
        }
        if let Some(attempt) = &task.modem_attempt {
            attempt.start();
        }
        if matches!(scope, Scope::Backup)
            && let Err(e) = crate::settings_backup::apply_private_settings(&task.plan, &task.files)
        {
            task.state = if task.plan.lock_schedule.is_some() {
                "unverified"
            } else if task.plan.changes.is_empty() {
                "failed"
            } else {
                "partial"
            }
            .into();
            task.message = if task.plan.lock_schedule.is_some() {
                "恢复结果未确认，请核对定时锁定和其他已选设置，不要重复提交。"
            } else {
                "短信转发或智能助手设置写入失败，请检查配置。"
            }
            .into();
            task.release();
            task.save()?;
            return Err(e);
        }
    }
    task.message = "正在核对设备运行状态。".into();
    task.reconcile()?;
    Ok(task.public())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wireless_readback_ignores_modem_churn_but_checks_every_edited_section() {
        let mut task: Task = serde_json::from_value(json!({
            "id":"a".repeat(32),"owner":"root","state":"applying","created":1,"deadline":30,
            "session":null,"plan":Plan::default(),"before":{},"after":{
                "wireless":{"ap2":{"ssid":"Dual"},"ap5":{"ssid":"Dual"}},
                "dhcp":{"lan":{"dhcp_option":["26,1400"]},"guest":{"limit":"16"}}
            },"files":{},"message":"test","kind":"wifi"
        }))
        .unwrap();
        for ap in ["ap2", "ap5"] {
            task.plan.set("wireless", ap, json!({"ssid":"Dual"}));
        }
        let mut actual = task.after.clone();
        actual.get_mut("dhcp").unwrap()["lan"] = json!({});
        assert!(task.direct_config_matches(&actual));
        actual.get_mut("wireless").unwrap()["ap5"]["ssid"] = json!("Old");
        assert!(!task.direct_config_matches(&actual));
        task.kind = "guest".into();
        task.plan.set("dhcp", "guest", json!({"limit":"16"}));
        actual.insert("wireless".into(), task.after["wireless"].clone());
        assert!(task.direct_config_matches(&actual));
        actual.get_mut("dhcp").unwrap()["guest"] = json!({});
        assert!(!task.direct_config_matches(&actual));
        task.kind = "lan".into();
        assert!(!task.direct_config_matches(&actual));
    }

    #[test]
    fn ap_recovery_survives_snapshot_scrubbing() {
        let mut task: Task = serde_json::from_value(json!({
            "id":"a".repeat(32),"owner":"root","state":"applied","created":1,"deadline":30,
            "session":null,"plan":Plan::default(),"before":{},"after":{"network":{"sios_ap_restore":{"bridge_mac":"02:00:00:00:00:01"}}},
            "files":{},"message":"verified"
        })).unwrap();
        task.ap_recovery = ap_recovery(Scope::AccessPoint, &task.after);
        assert!(ap_recovery(Scope::Network, &task.after).is_none());
        task.release();
        let result = serde_json::to_value(task).unwrap();
        assert_eq!(result["after"], json!({}));
        assert!(
            result["ap_recovery"]
                .as_str()
                .unwrap()
                .contains("02:00:00:00:00:01")
        );
    }
    #[test]
    fn main_wifi_power_only_snapshots_and_writes_wireless() {
        let scope = Scope::for_kind("wifi_power");
        assert_eq!(scope.packages(), &["wireless"]);
        assert!(scope.writable("wireless"));
        for package in ["network", "dhcp", "firewall", "swrt_uplink", "system"] {
            assert!(!scope.writable(package));
        }
    }
    #[test]
    fn optional_services_are_scoped_to_their_own_tasks() {
        let normal = Scope::for_kind("wifi");
        for kind in ["dns", "local_dns"] {
            let scope = Scope::for_kind(kind);
            assert_eq!(scope.packages(), &["network", "dhcp"]);
            assert!(scope.writable("dhcp"));
            assert!(!scope.writable("network") && !scope.writable("wireless"));
        }
        let sqm = Scope::for_kind("sqm");
        assert!(!normal.packages().contains(&"sqm"));
        assert_eq!(sqm.packages(), &["network", "firewall", "sqm"]);
        assert!(sqm.writable("sqm") && !sqm.writable("network") && !sqm.writable("firewall"));
        let upnp = Scope::for_kind("upnp");
        assert!(!normal.packages().contains(&"upnpd"));
        assert_eq!(upnp.packages(), &["network", "firewall", "upnpd"]);
        assert!(upnp.writable("upnpd") && !upnp.writable("network") && !upnp.writable("firewall"));
        assert!(!normal.packages().contains(&"ddns") && !normal.packages().contains(&"mwan3"));
        for (kind, package) in [("multiwan", "mwan3"), ("ddns", "ddns")] {
            let scope = Scope::for_kind(kind);
            assert_eq!(scope.packages(), &["network", package]);
            assert!(!scope.writable("network") && scope.writable(package));
        }
    }
    #[test]
    fn wireguard_preview_refuses_stale_revision_and_limits_writes() {
        let scope = Scope::for_kind("wireguard");
        assert_eq!(scope.packages(), &["network", "firewall"]);
        assert!(!scope.writable("wireless") && !scope.writable("ddns"));
        assert!(require_revision("current", "previous").is_err());
        assert!(require_revision("current", "current").is_ok());
    }
    #[test]
    fn lost_replies_never_invent_confirmation_or_repeat_application() {
        assert_eq!(
            reconciled_state("applying", true, false, false, true),
            "pending"
        );
        assert_eq!(
            reconciled_state("pending", true, false, false, false),
            "applying"
        );
        assert_eq!(
            reconciled_state("applying", false, false, true, false),
            "rolled_back"
        );
        assert_eq!(
            reconciled_state("pending", false, false, false, true),
            "unknown"
        );
        assert_eq!(
            reconciled_state("confirming", false, false, false, true),
            "confirmed"
        );
        assert_eq!(
            reconciled_state("confirming", false, true, true, false),
            "rolled_back"
        );
        assert_eq!(
            reconciled_state("pending", true, true, false, true),
            "rollback_failed"
        );
        assert_eq!(
            reconciled_state("rolling_back", false, true, false, false),
            "unknown"
        );
    }
    #[test]
    fn plan_preserves_other_services_and_ipv6() {
        let before = BTreeMap::from([(
            "network".into(),
            json!({"lan":{".type":"interface","ipaddr":["192.168.17.1/24"],"ip6assign":"60"},"vpn":{".type":"interface","proto":"wireguard"}}),
        )]);
        let mut plan = Plan::default();
        plan.set("network", "lan", json!({"ipaddr":["192.168.18.1/24"]}));
        let after = plan.expected(&before).unwrap();
        assert_eq!(after["network"]["lan"]["ip6assign"], "60");
        assert_eq!(after["network"]["vpn"], before["network"]["vpn"]);
    }
    #[test]
    fn additions_do_not_overwrite_foreign_sections() {
        let before = BTreeMap::from([(
            "firewall".into(),
            json!({"sios_guest":{".type":"zone","name":"foreign"}}),
        )]);
        let mut plan = Plan::default();
        plan.add("firewall", "sios_guest", "zone", json!({"name":"guest"}));
        assert!(plan.expected(&before).is_err());
    }
    #[test]
    fn canonical_ignores_uci_metadata_only() {
        assert_eq!(
            canonical(&json!({"x":{".type":"host",".index":1,".name":"x","mac":["aa"]}})),
            json!({"x":{".type":"host","mac":["aa"]}})
        );
    }
    #[test]
    fn ids_cannot_escape_private_directory() {
        for id in ["../task", "", "a/../../"] {
            assert!(!valid_id(id));
        }
        assert!(valid_id(&"a".repeat(32)));
    }
}
