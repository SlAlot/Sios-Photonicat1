//! Separate system service policy from individual UCI rules and DDNS profiles.
use crate::{
    config,
    platform::{Error, Result, call, run},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io::ErrorKind, path::Path, process::Command, thread, time::Duration};

const PENDING: &str = "/tmp/sios-config/firewall-power.pending";
const FW: &str = "/sbin/fw4";
const NFT: &str = "/usr/sbin/nft";
const FW_STATE: &str = "/var/run/fw4.state";
fn bad(msg: &str) -> Error {
    Error::new("service_power", msg)
}
#[derive(PartialEq, Eq, Clone, Copy)]
enum Service {
    Firewall,
    Ddns,
}
impl Service {
    fn parse(name: &str) -> Result<Self> {
        match name {
            "firewall" => Ok(Self::Firewall),
            "ddns" => Ok(Self::Ddns),
            _ => Err(bad("不支持此服务。")),
        }
    }
    fn init(self) -> &'static str {
        match self {
            Self::Firewall => "/etc/init.d/firewall",
            Self::Ddns => "/etc/init.d/ddns",
        }
    }
    fn boot(self) -> Result<bool> {
        match Command::new(self.init())
            .arg("enabled")
            .output()
            .map_err(|_| bad("未找到服务，或无法读取启动策略。"))?
            .status
            .code()
        {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(bad("无法确认启动策略。")),
        }
    }
    fn read(self) -> Result<State> {
        let boot = self.boot()?;
        let (running, workers) = match self {
            Self::Firewall => {
                if !Path::new(FW).is_file() {
                    return Err(bad("未安装 firewall4。"));
                }
                let present = run(NFT, &["list", "tables"])?
                    .lines()
                    .any(|l| l.trim() == "table inet fw4");
                if present
                    != Path::new(FW_STATE)
                        .try_exists()
                        .map_err(|_| bad("无法读取 firewall4 状态。"))?
                {
                    return Err(bad("防火墙规则表与 fw4 状态不一致，请核查后刷新。"));
                }
                (present, 0)
            }
            Self::Ddns => {
                let services = call("service", "list", json!({"name":"ddns"}))?;
                if !services.is_object() {
                    return Err(bad("无法读取动态 DNS 进程。"));
                }
                let tasks = &services["ddns"]["instances"];
                if !tasks.is_null() && !tasks.is_object() {
                    return Err(bad("动态 DNS 实例状态未知。"));
                }
                (
                    services.get("ddns").is_some(),
                    tasks
                        .as_object()
                        .into_iter()
                        .flatten()
                        .filter(|(_, v)| v["running"] == true)
                        .count(),
                )
            }
        };
        Ok(State {
            boot,
            running,
            workers,
        })
    }
    fn policy(self, on: bool) -> Result<()> {
        run(self.init(), &[if on { "enable" } else { "disable" }])?;
        if self.boot()? != on {
            return Err(bad("开机启动策略未生效。"));
        }
        Ok(())
    }
    fn runtime(self, on: bool) -> Result<()> {
        if self.read()?.running == on {
            return Ok(());
        }
        match (self, on) {
            (Self::Firewall, false) => {
                run(FW, &["stop"])?;
            } // init.d stop flushes *all* nftables tables on OpenWrt.
            (Self::Firewall, true) => {
                run(FW, &["check"])?;
                run(self.init(), &["start"])?;
            }
            (Self::Ddns, _) => {
                run(self.init(), &[if on { "start" } else { "stop" }])?;
            }
        }
        for _ in 0..6 {
            if self.read()?.running == on {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(120));
        }
        Err(bad("服务运行状态未达到预期，请刷新核对。"))
    }
}
#[derive(Clone, Copy)]
struct State {
    boot: bool,
    running: bool,
    workers: usize,
}
impl State {
    fn stamp(self) -> String {
        format!("{}:{}", self.boot as u8, self.running as u8)
    }
}
#[derive(Serialize, Deserialize)]
struct Ticket {
    id: String,
    owner: String,
    deadline: u64,
}
fn ticket() -> Result<Option<Ticket>> {
    match fs::read(PENDING) {
        Ok(v) => serde_json::from_slice(&v)
            .map(Some)
            .map_err(|_| bad("无法核对防火墙恢复任务。")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(bad("无法读取恢复任务。")),
    }
}
pub(crate) fn pending() -> Result<bool> {
    Ok(ticket()?.is_some())
}
fn clear() -> Result<()> {
    fs::remove_file(PENDING).map_err(|_| bad("未能清除恢复任务。"))
}
fn restore() -> Result<()> {
    Service::Firewall.policy(true)?;
    Service::Firewall.runtime(true)?;
    clear()
}
pub(crate) fn allow_profile(kind: &str) -> Result<()> {
    if kind == "ddns" && !Service::Ddns.boot()? {
        return Err(bad("请先开启动态 DNS 服务，再修改更新任务。"));
    }
    Ok(())
}

pub(crate) const DDNS_POWER_REVISION_KEY: &str = "ddns-service-policy";
pub(crate) const FIREWALL_POWER_REVISION_KEY: &str = "firewall-service-policy";

pub(crate) fn firewall_boot_snapshot() -> Option<bool> {
    Path::new(FW)
        .is_file()
        .then(|| Service::Firewall.boot().ok())
        .flatten()
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct FirewallPower {
    pub(crate) enabled: bool,
    pub(crate) changed: bool,
    previous_boot: bool,
    previous_running: bool,
}

pub(crate) fn plan_firewall_power(enabled: bool) -> Result<FirewallPower> {
    let old = Service::Firewall.read()?;
    Ok(FirewallPower {
        enabled,
        changed: old.boot != enabled || old.running != enabled,
        previous_boot: old.boot,
        previous_running: old.running,
    })
}

impl FirewallPower {
    pub(crate) fn check_state(self) -> Result<()> {
        let state = Service::Firewall.read()?;
        if state.boot != self.previous_boot || state.running != self.previous_running {
            return Err(Error::new(
                "conflict",
                "防火墙的启动策略或运行状态已变化，请重新检查备份。",
            ));
        }
        Ok(())
    }

    pub(crate) fn apply(self) -> Result<()> {
        if Service::Firewall.boot()? != self.previous_boot {
            return Err(Error::new("conflict", "防火墙启动策略已变化，请重新核对。"));
        }
        if self.previous_boot != self.enabled {
            Service::Firewall.policy(self.enabled)?;
        }
        Service::Firewall.runtime(self.enabled)
    }

    pub(crate) fn policy_matches(self) -> Result<bool> {
        Ok(Service::Firewall.boot()? == self.enabled)
    }

    pub(crate) fn verify(self) -> Result<()> {
        let state = Service::Firewall.read()?;
        if state.boot != self.enabled || state.running != self.enabled {
            return Err(bad("防火墙的开机策略或实际运行状态尚未达到恢复设置。"));
        }
        Ok(())
    }
}

pub(crate) fn ddns_boot_snapshot() -> Option<bool> {
    crate::ddns::installed()
        .then(|| Service::Ddns.boot())
        .and_then(Result::ok)
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct DdnsPower {
    pub(crate) enabled: bool,
    pub(crate) previous_boot: bool,
    pub(crate) changed: bool,
}

pub(crate) fn plan_ddns_power(enabled: bool) -> Result<DdnsPower> {
    if !crate::ddns::installed() {
        return Err(bad("当前固件未安装动态 DNS 服务。"));
    }
    let current = Service::Ddns.read()?;
    Ok(DdnsPower {
        enabled,
        previous_boot: current.boot,
        changed: current.boot != enabled || current.running != enabled,
    })
}

impl DdnsPower {
    pub(crate) fn check_policy(self) -> Result<()> {
        if Service::Ddns.boot()? != self.previous_boot {
            return Err(Error::new(
                "conflict",
                "动态 DNS 启动策略已改变，请重新检查备份。",
            ));
        }
        Ok(())
    }

    pub(crate) fn apply(self) -> Result<()> {
        self.check_policy()?;
        if self.previous_boot != self.enabled {
            Service::Ddns.policy(self.enabled)?;
        }
        Service::Ddns.runtime(self.enabled)
    }

    pub(crate) fn policy_matches(self) -> Result<bool> {
        Ok(Service::Ddns.boot()? == self.enabled)
    }

    pub(crate) fn verify(self) -> Result<()> {
        let state = Service::Ddns.read()?;
        if state.boot != self.enabled || state.running != self.enabled {
            return Err(bad("动态 DNS 运行状态尚未达到恢复设置。"));
        }
        Ok(())
    }
}

pub(crate) fn allow_firewall_edit() -> Result<()> {
    if Path::new(FW).is_file() && !Service::Firewall.boot()? {
        return Err(bad("防火墙服务已关闭，请先开启再应用依赖防火墙的配置。"));
    }
    Ok(())
}
fn status(session: &str, svc: Service) -> Result<Value> {
    let s = svc.read()?;
    let allowed = crate::maintenance::permit(session, "ubus", "sios", "service_power")?;
    let mut result = json!({"boot":s.boot,"running":s.running,"workers":s.workers,"expected":s.stamp(),"allowed":allowed});
    if svc == Service::Firewall
        && let Some(t) = ticket()?
    {
        let mine = allowed && config::owner(session).is_ok_and(|o| o == t.owner);
        result["pending"] = json!({"id":if mine{Some(t.id)}else{None},"remaining":t.deadline.saturating_sub(config::uptime())});
    }
    Ok(result)
}
pub fn describe(session: &str, name: &str) -> Value {
    Service::parse(name)
        .and_then(|s| status(session, s))
        .unwrap_or_else(|e| json!({"allowed":false,"reason":e.message()}))
}
pub fn change(session: &str, a: &Value) -> Result<Value> {
    let name = crate::string(a, "service")?;
    let svc = Service::parse(name)?;
    let action = crate::string(a, "action")?;
    let _guard = config::lock()?;
    if matches!(action, "keep" | "restore") {
        let t = ticket()?.ok_or_else(|| bad("临时关闭已结束，请刷新状态。"))?;
        if svc != Service::Firewall
            || a["ticket"].as_str() != Some(&t.id)
            || config::owner(session)? != t.owner
        {
            return Err(bad("不能操作其他恢复任务。"));
        }
        if action == "restore" || config::uptime() >= t.deadline {
            restore()?;
        } else {
            if svc.read()?.running {
                restore()?;
                return Err(bad("防火墙已被重新载入，未保留关闭。"));
            }
            svc.policy(false)?;
            clear()?;
        }
    } else {
        let on = match action {
            "on" => true,
            "off" => false,
            _ => return Err(bad("未知服务操作。")),
        };
        crate::ap_mode::ensure_router_only(name)?;
        config::idle(if svc == Service::Firewall {
            config::Scope::ClientAccess
        } else {
            config::Scope::Ddns
        })?;
        let old = svc.read()?;
        if crate::string(a, "expected")? != old.stamp() {
            return Err(Error::new("conflict", "服务状态已变化，请刷新后再操作。"));
        }
        if (old.boot != on || old.running != on)
            && let Err(e) = svc.policy(on).and_then(|_| svc.runtime(on))
        {
            svc.policy(old.boot)
                .and_then(|_| svc.runtime(old.running))
                .map_err(|_| bad("服务操作或恢复失败，请核对设备状态。"))?;
            return Err(e);
        }
    }
    status(session, svc)
}
pub fn watch(id: &str) -> Result<()> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(bad("任务编号无效。"));
    }
    loop {
        let Some(t) = ticket()? else { return Ok(()) };
        if t.id != id {
            return Ok(());
        }
        let left = t.deadline.saturating_sub(config::uptime());
        if left > 0 {
            // Exit promptly if the admin already confirmed or restored. No idle daemon.
            thread::sleep(Duration::from_secs(left.min(2)));
            continue;
        }
        if let Ok(_guard) = config::lock() {
            if ticket()?.is_none_or(|task| task.id != id) {
                return Ok(());
            }
            if restore().is_ok() {
                return Ok(());
            }
        }
        thread::sleep(Duration::from_secs(2));
    }
}
