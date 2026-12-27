//! Scheduled checks and event detectors for the Air 6 notification history.
use super::{NotifyItem, load_store_unlocked, mutate_store, now_ms, read_settings};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    ffi::CString,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::Read,
    thread,
    time::{Duration, Instant},
};

const SAMPLE_INTERVAL: Duration = Duration::from_secs(12);
const STORAGE_WARNING_DELAY: Duration = Duration::from_secs(60);
const TEMPERATURE_WARNING_DELAY: Duration = Duration::from_secs(180);
const HEALTH_RECOVERY_DELAY: Duration = Duration::from_secs(60);
const DEVICE_WARNING_TEMP: f64 = 85.0;
const MODEM_WARNING_TEMP: f64 = 80.0;
const TEMPERATURE_RECOVERY_MARGIN: f64 = 5.0;
const MIB: u64 = 1 << 20;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub(super) struct PersistentEvents {
    boot_id: String,
    qos_notice: Option<u64>,
    lock_notice: Option<u64>,
    crash_record: Option<u64>,
    daily_quota: QuotaMark,
    monthly_quota: QuotaMark,
    update_day: u32,
    notified_version: Option<String>,
}

fn item(category: &str, kind: &str, title: &str, body: String, href: &str) -> NotifyItem {
    NotifyItem {
        id: 0,
        category: category.into(),
        kind: kind.into(),
        title: title.into(),
        body,
        code: None,
        phone: None,
        href: Some(href.into()),
        timestamp_ms: now_ms(),
        expires_at_ms: None,
        read: false,
        legacy_preview: false,
    }
}

fn publish(notification: NotifyItem) {
    let _ = mutate_store(false, |store| store.push(notification));
}

pub(super) fn spawn() {
    thread::spawn(|| {
        let mut uplink = UplinkWatch::default();
        check_boot();
        loop {
            let settings = read_settings();
            let (selected, preferred) = active_uplink();
            if preferred.is_some() {
                uplink.preferred = preferred;
            }
            if let Some(notification) = uplink.observe(selected, settings.allows("network")) {
                publish(notification);
            }
            if settings.allows("quota") {
                check_quotas();
            }
            thread::sleep(SAMPLE_INTERVAL);
        }
    });
    thread::spawn(|| {
        let mut storage = StorageWatch::default();
        let mut health = SystemHealthWatch::default();
        loop {
            let settings = read_settings();
            if settings.allows("system") {
                health.scan();
            } else {
                health = SystemHealthWatch::default();
            }
            if settings.allows("usb") {
                storage.scan();
            } else {
                storage = StorageWatch::default();
            }
            thread::sleep(SAMPLE_INTERVAL);
        }
    });
    thread::spawn(|| {
        loop {
            if let Some(clock) = local_clock()
                && clock.hour >= 19
                && read_settings().allows("update")
            {
                check_update(&clock);
            }
            let delay = local_clock().map_or(30, |clock| 60 - (clock.second as u64).min(59));
            thread::sleep(Duration::from_secs(delay));
        }
    });
}

struct LocalClock {
    day: u32,
    hour: i32,
    second: i32,
}

fn local_clock() -> Option<LocalClock> {
    let now = unsafe { libc::time(std::ptr::null_mut()) };
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    if unsafe { libc::localtime_r(&now, local.as_mut_ptr()) }.is_null() {
        return None;
    }
    let local = unsafe { local.assume_init() };
    let year = (local.tm_year + 1900) as u32;
    (2025..2100).contains(&year).then(|| LocalClock {
        day: year * 10000 + (local.tm_mon + 1) as u32 * 100 + local.tm_mday as u32,
        hour: local.tm_hour,
        second: local.tm_sec,
    })
}

fn update_due(clock: &LocalClock, last_day: u32) -> bool {
    clock.hour >= 19 && clock.day > last_day
}

fn check_update(clock: &LocalClock) {
    if !update_due(clock, load_store_unlocked().events.update_day) {
        return;
    }
    let day = clock.day;
    // Record the attempt before making requests, including on offline days.
    let Ok(true) = mutate_store(true, |store| {
        if store.events.update_day >= day {
            return false;
        }
        store.events.update_day = day;
        true
    }) else {
        return;
    };
    let Ok(Some(version)) = crate::air6_update::notification_release() else {
        return;
    };
    if !read_settings().allows("update") {
        return;
    }
    let _ = mutate_store(true, |store| {
        let previous = store
            .events
            .notified_version
            .as_deref()
            .and_then(crate::air6_update::version);
        if crate::air6_update::version(&version) <= previous {
            return;
        }
        store.push(item(
            "update",
            "update_available",
            "发现新的 Sios 系统版本",
            format!("Sios {version} 已发布，适用于当前固件通道。"),
            "#system/update",
        ));
        store.events.notified_version = Some(version);
    });
}

// An absent sample means the route or policy is unknown. Offline is a
// confirmed state from an empty effective policy or default routing table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Uplink {
    Wired,
    Cellular,
    Usb,
    Offline,
}

impl Uplink {
    fn interface(value: &str) -> Option<Self> {
        match value {
            "wan" | "pppoe-wan" => Some(Self::Wired),
            "modem5g" => Some(Self::Cellular),
            "sios_usb" => Some(Self::Usb),
            _ if value.starts_with("ccmni") => Some(Self::Cellular),
            _ => None,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Wired => "有线 WAN",
            Self::Cellular => "蜂窝网络",
            Self::Usb => "USB 上联",
            Self::Offline => "离线",
        }
    }
}

fn active_uplink() -> (Option<Uplink>, Option<Uplink>) {
    if let Ok(live) = crate::multiwan::live_status()
        && let Some(policies) = live["policies"]["ipv4"].as_object()
    {
        let policy = live["policy"]
            .as_str()
            .and_then(|name| policies.get(name))
            .or_else(|| {
                (policies.len() == 1)
                    .then(|| policies.values().next())
                    .flatten()
            });
        if let Some(rows) = policy.and_then(Value::as_array) {
            let selected = match rows.as_slice() {
                [] => Some(Uplink::Offline),
                [row] if row["percent"] == 100 => {
                    row["interface"].as_str().and_then(Uplink::interface)
                }
                _ => None, // Multiple active uplinks may be load balancing.
            };
            let preferred = live["signature"]
                .get(0)
                .and_then(|row| row[0].as_str())
                .and_then(Uplink::interface);
            return (selected, preferred);
        }
    }
    let route = crate::network::routes();
    let Some(dev) = route["ipv4"].as_str() else {
        return (
            (route["status"]["ipv4"] == "absent").then_some(Uplink::Offline),
            None,
        );
    };
    let selected = Uplink::interface(dev).or_else(|| {
        let usb = crate::platform::call("network.interface.sios_usb", "status", json!({})).ok()?;
        (usb["up"] == true && usb["l3_device"] == dev).then_some(Uplink::Usb)
    });
    (selected, None)
}

#[derive(Default)]
struct UplinkWatch {
    pending: Option<Uplink>,
    active: Option<Uplink>,
    preferred: Option<Uplink>,
}

impl UplinkWatch {
    fn observe(&mut self, next: Option<Uplink>, enabled: bool) -> Option<NotifyItem> {
        if next.is_none() {
            self.pending = None;
            return None;
        }
        // Two consecutive reads avoid transient route churn.
        if next != std::mem::replace(&mut self.pending, next) || next == self.active {
            return None;
        }
        let next = next.unwrap();
        let previous = self.active.replace(next);
        if self.preferred.is_none() && next != Uplink::Offline && previous.is_none() {
            self.preferred = Some(next);
        }
        if previous.is_none() || !enabled {
            return None;
        }
        let previous = previous.unwrap();
        let (kind, title, body) = if next == Uplink::Offline {
            (
                "uplink_offline",
                "主上联已断开",
                format!("{} 已失去连接。", previous.label()),
            )
        } else if self.preferred == Some(next)
            || previous == Uplink::Offline && self.preferred.is_none()
        {
            (
                "uplink_restored",
                "主上联已恢复",
                format!("当前使用{}。", next.label()),
            )
        } else {
            (
                "uplink_switched",
                "主上联已切换",
                format!("当前使用{}，上一次使用{}。", next.label(), previous.label()),
            )
        };
        if self.preferred.is_none() && next != Uplink::Offline {
            self.preferred = Some(next);
        }
        Some(item("network", kind, title, body, "#internet/multiwan"))
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct QuotaMark {
    period: String,
    level: u8,
}

impl QuotaMark {
    fn needs(&self, period: &str, level: u8) -> bool {
        level > 0 && (self.period != period || self.level < level)
    }
}

fn quota_level(used: u64, limit: u64) -> u8 {
    if limit == 0 {
        0
    } else if used >= limit {
        100
    } else if u128::from(used) * 5 >= u128::from(limit) * 4 {
        80
    } else {
        0
    }
}

fn check_quotas() {
    let quota = crate::air6_quota::status();
    let usage = &quota["usage"];
    if usage["stale"] != false {
        return;
    }
    let daily = local_clock().map(|clock| clock.day.to_string());
    let samples = [
        (true, daily.as_deref(), "todayBytes", "daily_bytes", "日"),
        (
            false,
            usage["nextMonthlyReset"].as_str(),
            "monthBytes",
            "monthly_bytes",
            "月",
        ),
    ];
    let previous = load_store_unlocked().events;
    for (is_day, period, used, limit, label) in samples {
        let (Some(period), Some(used), Some(limit)) = (
            period,
            usage[used].as_u64(),
            quota["limits"][limit].as_u64(),
        ) else {
            continue;
        };
        let level = quota_level(used, limit);
        let previous = if is_day {
            &previous.daily_quota
        } else {
            &previous.monthly_quota
        };
        if !previous.needs(period, level) {
            continue;
        }
        let _ = mutate_store(true, |store| {
            let mark = if is_day {
                &mut store.events.daily_quota
            } else {
                &mut store.events.monthly_quota
            };
            if !mark.needs(period, level) {
                return;
            }
            *mark = QuotaMark {
                period: period.into(),
                level,
            };
            let title = if level == 100 {
                format!("蜂窝流量已达{label}限额")
            } else {
                format!("蜂窝流量已用到{label}限额的 80%")
            };
            store.push(item(
                "quota",
                "quota_threshold",
                &title,
                format!(
                    "已用 {:.2} GB，{label}限额 {:.2} GB。",
                    used as f64 / (1 << 30) as f64,
                    limit as f64 / (1 << 30) as f64
                ),
                "#internet/cellular/quota",
            ));
        });
    }
}

fn crash_record() -> Option<u64> {
    let mut records = fs::read_dir("/sys/fs/pstore")
        .ok()?
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("dmesg-ramoops-")
        })
        .collect::<Vec<_>>();
    records.sort_by_key(|entry| entry.file_name());
    let mut digest = DefaultHasher::new();
    let mut found = false;
    for entry in records {
        use std::fs::File;
        let mut bytes = Vec::new();
        if File::open(entry.path())
            .and_then(|file| file.take(131_072).read_to_end(&mut bytes))
            .is_err()
        {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        if text.starts_with("Panic#")
            || text.contains("Kernel panic - not syncing")
            || text.contains("watchdog: BUG: soft lockup")
            || text.contains("Watchdog detected hard LOCKUP")
        {
            bytes.hash(&mut digest);
            found = true;
        }
    }
    found.then(|| digest.finish())
}

fn fallback_slot(raw: &str, cmdline: &str) -> Option<(char, char)> {
    let booted = cmdline.split_whitespace().find_map(|word| match word {
        "bootslot=a" => Some(('A', 0)),
        "bootslot=b" => Some(('B', 10)),
        _ => None,
    })?;
    let other = if booted.1 == 0 { ('B', 10) } else { ('A', 0) };
    let raw = raw
        .lines()
        .find_map(|line| line.strip_prefix("current_record="))?;
    (raw.len() == 20).then_some(())?;
    let byte = |offset| u8::from_str_radix(raw.get(offset..offset + 2)?, 16).ok();
    // The BCAB record stores accumulated tries, not tries remaining.
    // Require a higher-priority slot that exhausted retries and a usable fallback.
    (byte(other.1)? > byte(booted.1)? && byte(other.1 + 2)? >= 3 && byte(booted.1 + 2)? <= 3)
        .then_some((other.0, booted.0))
}

fn boot_policy(q: &Value) -> Option<NotifyItem> {
    if q["available"] != true {
        return None;
    }
    let label = match q["profile"].as_str() {
        Some("0") => "智能均衡",
        Some("1") => "高速率",
        Some("2") => "直播",
        Some("3") => "低延迟",
        _ => "基础调度",
    };
    let body = if q["enabled"] != true {
        "智能网络中心已关闭。点按查看调度设置。".into()
    } else if q["active"] == true {
        format!("当前模式为{label}。点按切换调度模式。")
    } else {
        format!("已选择{label}，等待硬件流卸载就绪。点按查看设置。")
    };
    Some(item("network", "qos_boot", "智能网络中心", body, "#internet/acceleration/qos"))
}

pub(crate) fn suggest_backup() {
    if read_settings().allows("network") {
        publish(item("network", "qos_live_backup", "直播模式已开启",
            "建议设置网络备份。主线路中断时，可自动切换到备用线路。".into(),
            "#internet/multiwan"));
    }
}

impl PersistentEvents {
    pub(super) fn boot_notices(&self, boot: &str) -> (Option<u64>, Option<u64>) {
        if !boot.is_empty() && self.boot_id == boot {
            (self.qos_notice, self.lock_notice)
        } else {
            (None, None)
        }
    }
}

#[test]
fn boot_policy_reports_the_actual_state() {
    assert!(boot_policy(&json!({"available":false})).is_none());
    for (id, label) in ["智能均衡","高速率","直播","低延迟"].iter().enumerate() {
        let mut q=json!({"available":true,"active":true,"enabled":true,"profile":id.to_string()});
        let note=boot_policy(&q).unwrap();
        assert!(note.body.contains(*label));
        assert_eq!(note.href.as_deref(),Some("#internet/acceleration/qos"));
        q["active"]=json!(false);
        assert!(boot_policy(&q).unwrap().body.contains("等待"));
        q["enabled"]=json!(false);
        assert!(boot_policy(&q).unwrap().body.contains("已关闭"));
    }
}

fn lock_warning() -> NotifyItem {
    item(
        "network", "lock_boot", "重启后保持锁定",
        "检测到已启用重启后保持锁频或锁小区，如无网络请及时关闭锁频、锁小区功能！".into(),
        "#internet/cellular/locks",
    )
}

#[test]
fn lock_history_survives_but_popup_only_applies_to_current_boot() {
    let mut store = super::Store::default();
    store.events.boot_id = "a".into();
    store.events.lock_notice = Some(store.push(lock_warning()));
    let restored: super::Store = serde_json::from_value(json!(store)).unwrap();
    assert_eq!(restored.events.boot_notices("a"), (None, Some(1)));
    assert_eq!(restored.events.boot_notices("b"), (None, None));
    assert_eq!(restored.items[0].kind, "lock_boot");
    assert!(!restored.items[0].read);
}

fn check_boot() {
    let Ok(boot) = fs::read_to_string("/proc/sys/kernel/random/boot_id") else {
        return;
    };
    let boot = boot.trim();
    let previous = load_store_unlocked().events;
    if previous.boot_id == boot {
        return;
    }
    let policy = if read_settings().allows("network") {
        crate::hnat_qos::request(None).ok().and_then(|q| boot_policy(&q))
    } else {
        None
    };
    let retained = crate::air6_lock::has_boot_target();
    let crash = crash_record();
    let watchdog = fs::read_to_string("/sys/class/watchdog/watchdog0/bootstatus")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .is_some_and(|value| value & 0x20 != 0);
    let rollback = crate::platform::run("/usr/libexec/air6-luci-slotctl", &["show"])
        .ok()
        .zip(fs::read_to_string("/proc/cmdline").ok())
        .and_then(|(record, cmdline)| fallback_slot(&record, &cmdline));
    let _ = mutate_store(true, |store| {
        if store.events.boot_id == boot {
            return;
        }
        let new_crash = crash.is_some()
            && crash != store.events.crash_record
            && !store.events.boot_id.is_empty();
        store.events.boot_id = boot.into();
        store.events.qos_notice = policy.map(|notice| store.push(notice));
        store.events.lock_notice = retained.then(|| store.push(lock_warning()));
        store.events.crash_record = crash;
        if !read_settings().allows("system") {
            return;
        }
        if watchdog || new_crash {
            let body = if watchdog {
                "硬件看门狗记录显示，此次启动前发生了看门狗复位。"
            } else {
                "系统保留了上一次启动期间的内核崩溃记录。"
            };
            store.push(item(
                "system",
                "unexpected_restart",
                "检测到异常重启",
                body.into(),
                "#system/logs",
            ));
        }
        if let Some((preferred, active)) = rollback {
            store.push(item(
                "system",
                "slot_fallback",
                "系统已切换到备用槽",
                format!("{preferred} 槽启动重试已耗尽，当前从 {active} 槽运行。"),
                "#system/update",
            ));
        }
    });
}

#[derive(Default)]
struct HealthWatch {
    active: bool,
    since: Option<Instant>,
}

impl HealthWatch {
    // A missing reading or a value between the two thresholds breaks the dwell
    // timer without clearing an alert that is already active.
    fn observe(&mut self, reading: Option<bool>, now: Instant, warning_delay: Duration) -> bool {
        let Some(next) = reading.filter(|&next| next != self.active) else {
            self.since = None;
            return false;
        };
        let delay = if next {
            warning_delay
        } else {
            HEALTH_RECOVERY_DELAY
        };
        if now.duration_since(*self.since.get_or_insert(now)) < delay {
            return false;
        }
        self.active = next;
        self.since = None;
        next
    }
}

fn storage_pressure(free: u64, size: u64) -> Option<bool> {
    let warning = (size / 10).clamp(32 * MIB, 128 * MIB);
    let recovery = (size / 20 * 3).clamp(48 * MIB, 192 * MIB);
    if free <= warning {
        Some(true)
    } else if free >= recovery {
        Some(false)
    } else {
        None
    }
}

fn temperature_pressure(temperature: f64, warning: f64) -> Option<bool> {
    if temperature >= warning {
        Some(true)
    } else if temperature <= warning - TEMPERATURE_RECOVERY_MARGIN {
        Some(false)
    } else {
        None
    }
}

#[derive(Default)]
struct SystemHealthWatch {
    storage: HealthWatch,
    device: HealthWatch,
    modem: HealthWatch,
}

impl SystemHealthWatch {
    fn scan(&mut self) {
        let now = Instant::now();
        // On OpenWrt, the root filesystem reports the writable overlay capacity.
        let disk = capacity("/");
        let storage = disk.and_then(|(free, size)| storage_pressure(free, size));
        if self.storage.observe(storage, now, STORAGE_WARNING_DELAY)
            && let Some((free, _)) = disk
        {
            publish(item(
                "system",
                "system_storage_low",
                "系统存储空间不足",
                format!("可写系统分区剩余 {} MB。请检查已安装的软件包。", free / MIB),
                "#system/software",
            ));
        }

        for (watch, temperature, threshold, kind, title) in [
            (
                &mut self.device,
                crate::air6::device_temperature(),
                DEVICE_WARNING_TEMP,
                "device_temperature_high",
                "设备持续高温",
            ),
            (
                &mut self.modem,
                crate::air6::modem_temperature(),
                MODEM_WARNING_TEMP,
                "modem_temperature_high",
                "模组持续高温",
            ),
        ] {
            let reading = temperature.and_then(|value| temperature_pressure(value, threshold));
            if watch.observe(reading, now, TEMPERATURE_WARNING_DELAY)
                && let Some(value) = temperature
            {
                publish(item(
                    "system",
                    kind,
                    title,
                    format!("当前 {value:.1} °C，已连续至少 3 分钟达到 {threshold:.0} °C。"),
                    "#overview/network",
                ));
            }
        }
    }
}

#[derive(Default)]
struct StorageWatch {
    disks: std::collections::BTreeMap<String, DiskWatch>,
}
struct DiskWatch {
    first_seen: Instant,
    mounted: bool,
    writable: bool,
    failed_mount: bool,
    read_only: bool,
    low_space: bool,
}
impl Default for DiskWatch {
    fn default() -> Self {
        Self {
            first_seen: Instant::now(),
            mounted: false,
            writable: false,
            failed_mount: false,
            read_only: false,
            low_space: false,
        }
    }
}

fn usb_block_devices() -> Option<Vec<(String, String)>> {
    let rows = fs::read_dir("/sys/class/block").ok()?;
    Some(
        rows.flatten()
            .filter_map(|entry| {
                let path = fs::canonicalize(entry.path()).ok()?;
                if !path.components().any(|part| {
                    let name = part.as_os_str().to_string_lossy();
                    name.strip_prefix("usb")
                        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                }) {
                    return None;
                }
                let device = fs::read_to_string(path.join("dev")).ok()?;
                Some((entry.file_name().into_string().ok()?, device.trim().into()))
            })
            .collect(),
    )
}

fn mountpoint(value: &str) -> Option<CString> {
    let mut decoded = Vec::with_capacity(value.len());
    let mut bytes = value.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'\\' {
            decoded.push(byte);
        } else {
            let escaped = [bytes.next()?, bytes.next()?, bytes.next()?];
            let octal = std::str::from_utf8(&escaped).ok()?;
            decoded.push(u8::from_str_radix(octal, 8).ok()?);
        }
    }
    CString::new(decoded).ok()
}

fn capacity(target: &str) -> Option<(u64, u64)> {
    let target = mountpoint(target)?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    if unsafe { libc::statvfs(target.as_ptr(), stats.as_mut_ptr()) } != 0 {
        return None;
    }
    let stats = unsafe { stats.assume_init() };
    let size = stats.f_blocks.saturating_mul(stats.f_frsize);
    (size > 0).then_some((stats.f_bavail.saturating_mul(stats.f_frsize), size))
}

fn block_field<'a>(info: &'a str, field: &str) -> Option<&'a str> {
    info.split_once(&format!(" {field}=\""))?
        .1
        .split_once('"')
        .map(|(value, _)| value)
}

fn expects_mount(fstab: &Value, device: &str, info: &str) -> bool {
    let Some(entries) = fstab["values"].as_object() else {
        return false;
    };
    let global = entries.values().find(|entry| entry[".type"] == "global");
    if global.is_some_and(|row| row["auto_mount"] == "0") {
        return false;
    }
    let matching = entries
        .values()
        .filter(|entry| {
            entry[".type"] == "mount"
                && (entry["device"] == device
                    || block_field(info, "UUID").is_some_and(|uuid| entry["uuid"] == uuid)
                    || block_field(info, "LABEL").is_some_and(|label| entry["label"] == label))
        })
        .collect::<Vec<_>>();
    if !matching.is_empty() {
        return matching.iter().any(|entry| entry["enabled"] != "0");
    }
    global.is_some_and(|entry| entry["anon_mount"] == "1")
}

fn storage_notice(kind: &str, title: &str, body: String) {
    publish(item("usb", kind, title, body, "#system/usb"));
}

impl StorageWatch {
    fn scan(&mut self) {
        let (Some(devices), Ok(mounts)) = (
            usb_block_devices(),
            fs::read_to_string("/proc/self/mountinfo"),
        ) else {
            return;
        };
        self.disks
            .retain(|name, _| devices.iter().any(|(id, _)| id == name));
        let mut filesystem_config = None;
        let mut filesystem_info = None;
        for (name, id) in devices {
            let state = self.disks.entry(name.clone()).or_default();
            let mount = mounts.lines().find_map(|line| {
                let fields = line.split_whitespace().take(6).collect::<Vec<_>>();
                (fields.len() == 6 && fields[2] == id).then(|| (fields[4], fields[5]))
            });
            if let Some((target, options)) = mount {
                state.mounted = true;
                state.failed_mount = false;
                let read_only = options.split(',').any(|flag| flag == "ro");
                if read_only && state.writable && !state.read_only {
                    storage_notice(
                        "storage_read_only",
                        "USB 文件系统已变为只读",
                        format!("/dev/{name} 当前无法写入。"),
                    );
                }
                state.writable |= !read_only;
                state.read_only = read_only;
                if let Some((free, size)) = capacity(target) {
                    let bound = if state.low_space {
                        (size / 8).min(1200 << 20)
                    } else {
                        (size / 10).min(1024 << 20)
                    };
                    if free <= bound && !state.low_space {
                        storage_notice(
                            "storage_low_space",
                            "USB 存储空间不足",
                            format!("/dev/{name} 剩余 {} MB。", free >> 20),
                        );
                    }
                    state.low_space = free <= bound;
                }
            } else if !state.mounted
                && !state.failed_mount
                && state.first_seen.elapsed() >= Duration::from_secs(36)
            {
                let info = filesystem_info.get_or_insert_with(|| {
                    crate::platform::run("/usr/bin/timeout", &["4", "/sbin/block", "info"])
                        .unwrap_or_default()
                });
                let device = format!("/dev/{name}");
                if let Some((_, data)) =
                    info.lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(path, data)| {
                            *path == device
                                && block_field(data, "TYPE").is_some_and(|ty| ty != "swap")
                        })
                {
                    let fstab = filesystem_config.get_or_insert_with(|| {
                        crate::platform::call("uci", "get", json!({"config":"fstab"}))
                            .unwrap_or_default()
                    });
                    if expects_mount(fstab, &device, data) {
                        storage_notice(
                            "storage_mount_failed",
                            "USB 存储未能挂载",
                            format!("{device} 已识别，但未完成配置的自动挂载。"),
                        );
                        state.failed_mount = true;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_warning_requires_continuous_readings_and_rearms_after_recovery() {
        let start = Instant::now();
        let mut watch = HealthWatch::default();
        let high = temperature_pressure(85.0, DEVICE_WARNING_TEMP);
        let normal = temperature_pressure(79.0, DEVICE_WARNING_TEMP);
        let mut sample = |reading, second| {
            watch.observe(
                reading,
                start + Duration::from_secs(second),
                TEMPERATURE_WARNING_DELAY,
            )
        };
        assert!(!sample(high, 0));
        assert!(!sample(high, 168));
        assert!(!sample(None, 180));
        assert!(!sample(high, 192));
        assert!(sample(high, 372));
        assert!(!sample(high, 384));
        assert!(!sample(normal, 396));
        assert!(!sample(
            temperature_pressure(83.0, DEVICE_WARNING_TEMP),
            444
        ));
        assert!(!sample(normal, 456));
        assert!(!sample(normal, 516));
        assert!(!sample(high, 528));
        assert!(sample(high, 708));
    }

    #[test]
    fn health_thresholds_use_available_space_and_independent_temperature_limits() {
        let size = 480 * MIB;
        assert_eq!(storage_pressure(48 * MIB, size), Some(true));
        assert_eq!(storage_pressure(55 * MIB, size), None);
        assert_eq!(storage_pressure(72 * MIB, size), Some(false));
        assert_eq!(storage_pressure(300 * MIB, 16_384 * MIB), Some(false));
        assert_eq!(temperature_pressure(81.0, DEVICE_WARNING_TEMP), None);
        assert_eq!(temperature_pressure(81.0, MODEM_WARNING_TEMP), Some(true));
        assert_eq!(temperature_pressure(75.0, MODEM_WARNING_TEMP), Some(false));
    }

    #[test]
    fn scheduled_updates_are_due_at_19_local_time_once_each_day() {
        let mut clock = LocalClock {
            day: 20261203,
            hour: 18,
            second: 59,
        };
        assert!(!update_due(&clock, 20261202));
        clock.hour = 19;
        assert!(update_due(&clock, 20261202));
        assert!(!update_due(&clock, 20261203));
        assert!(!update_due(&clock, 20261204));
    }

    #[test]
    fn uplink_debounces_switch_and_failback() {
        let mut watch = UplinkWatch::default();
        assert!(watch.observe(Some(Uplink::Wired), true).is_none());
        assert!(watch.observe(Some(Uplink::Wired), true).is_none());
        assert!(watch.observe(Some(Uplink::Usb), true).is_none());
        assert!(watch.observe(None, true).is_none());
        assert!(watch.observe(Some(Uplink::Usb), true).is_none());
        assert_eq!(
            watch.observe(Some(Uplink::Usb), true).unwrap().kind,
            "uplink_switched"
        );
        assert!(watch.observe(Some(Uplink::Wired), true).is_none());
        assert_eq!(
            watch.observe(Some(Uplink::Wired), true).unwrap().kind,
            "uplink_restored"
        );
    }

    #[test]
    fn quota_thresholds_repeat_only_in_a_new_period() {
        assert_eq!(quota_level(79, 100), 0);
        assert_eq!(quota_level(80, 100), 80);
        assert_eq!(quota_level(100, 100), 100);
        assert_eq!(quota_level(100, 0), 0);
        let mark = QuotaMark {
            period: "20261203".into(),
            level: 80,
        };
        assert!(!mark.needs("20261203", 80));
        assert!(mark.needs("20261203", 100));
        assert!(mark.needs("20261204", 80));
    }

    #[test]
    fn slot_notification_needs_bcab_priority_and_retry_evidence() {
        assert_eq!(
            fallback_slot("current_record=0f030000000e01010000", "bootslot=b"),
            Some(('A', 'B'))
        );
        assert_eq!(
            fallback_slot("current_record=0f010100000e00010000", "bootslot=a"),
            None
        );
        assert_eq!(
            fallback_slot("current_record=0f000100000e01010000", "bootslot=b"),
            None
        );
        assert_eq!(
            fallback_slot("current_record=0f030000000e04010000", "bootslot=b"),
            None
        );
    }

    #[test]
    fn mount_failure_requires_an_applicable_automount_rule() {
        let info = r#" UUID="1234" LABEL="USB drive" TYPE="ext4""#;
        assert_eq!(block_field(info, "LABEL"), Some("USB drive"));
        assert_eq!(
            mountpoint(r"/mnt/USB\040drive").unwrap().to_str().unwrap(),
            "/mnt/USB drive"
        );
        let mut fstab =
            json!({"values":{"global":{".type":"global","auto_mount":"1","anon_mount":"0"}}});
        assert!(!expects_mount(&fstab, "/dev/sda1", info));
        fstab["values"]["disk"] = json!({".type":"mount","uuid":"1234","enabled":"1"});
        assert!(expects_mount(&fstab, "/dev/sda1", info));
        fstab["values"]["disk"]["enabled"] = json!("0");
        assert!(!expects_mount(&fstab, "/dev/sda1", info));
    }
}
