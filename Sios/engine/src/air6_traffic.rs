//! Sample independent L3 outlets. Only cellular bytes count toward the data plan.
#[path = "../../companion/backend/src/wan_meter.rs"]
mod wan_meter;
use wan_meter::{Sample, Counters};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const LIVE: &str = "/run/sios-air6-traffic.json";
const SAVED: &str = "/etc/sios-air6-traffic.json";
const SAMPLE: Duration = Duration::from_secs(3);
const CHECKPOINT: Duration = Duration::from_secs(300);
static STOP: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct Totals {
    pub(super) date: u32,
    pub(super) started: u32,
    pub(super) today: u64,
    pub(super) month: u64,
    #[serde(default)]
    today_rx: u64,
    #[serde(default)]
    today_tx: u64,
    #[serde(default)]
    month_rx: u64,
    #[serde(default)]
    month_tx: u64,
    #[serde(default)]
    monthly_window: Option<MonthlyWindow>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct MonthlyReset {
    pub(super) day: u8,
    pub(super) minute: u16,
}

impl Default for MonthlyReset {
    fn default() -> Self {
        Self { day: 1, minute: 1 }
    }
}

impl MonthlyReset {
    pub(super) fn valid(self) -> bool {
        (1..=31).contains(&self.day) && self.minute < 24 * 60
    }

    fn boundary(self, month: u32) -> ChinaMinute {
        let year = month / 100;
        let last_day = match month % 100 {
            2 if year % 400 == 0 || (year % 4 == 0 && year % 100 != 0) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        };
        ChinaMinute {
            date: month * 100 + u32::from(self.day.min(last_day)),
            minute: self.minute,
        }
    }

    fn next_after(self, now: ChinaMinute) -> ChinaMinute {
        let month = now.date / 100;
        let boundary = self.boundary(month);
        if boundary > now {
            boundary
        } else {
            self.boundary(next_month(month))
        }
    }
}

fn next_month(month: u32) -> u32 {
    if month % 100 == 12 {
        month + 89
    } else {
        month + 1
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub(super) struct ChinaMinute {
    pub(super) date: u32,
    pub(super) minute: u16,
}

impl ChinaMinute {
    fn at(now: libc::time_t) -> Option<Self> {
        // Mainland China uses UTC+08:00 throughout the supported clock range.
        let shifted = now.checked_add(8 * 60 * 60)?;
        let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
        if unsafe { libc::gmtime_r(&shifted, &mut tm) }.is_null()
            || !(120..=199).contains(&tm.tm_year)
        {
            return None;
        }
        Some(Self {
            date: calendar_date(&tm),
            minute: (tm.tm_hour * 60 + tm.tm_min) as u16,
        })
    }

    fn label(self) -> String {
        format!(
            "{} {:02}:{:02}",
            date_label(self.date),
            self.minute / 60,
            self.minute % 60
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
struct MonthlyWindow {
    schedule: MonthlyReset,
    next: ChinaMinute,
}

// Retain the flat legacy cellular fields for upgrades and rollback.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
struct Ledgers {
    #[serde(flatten)]
    cell: Totals,
    #[serde(default)]
    all: Option<Totals>,
}

impl Ledgers {
    fn from_legacy(mut self) -> Self {
        if self.all.is_none() {
            self.all = Some(self.cell.clone());
        }
        self
    }
}

impl Totals {
    #[cfg(test)]
    pub(super) fn record(&mut self, date: u32, china: ChinaMinute, schedule: MonthlyReset,
        observed: bool, delta: Option<u64>) -> bool {
        self.record_split(date, china, schedule, observed, delta.map(|v| (v, 0)))
    }

    fn record_split(
        &mut self,
        local_date: u32,
        china: ChinaMinute,
        schedule: MonthlyReset,
        observed: bool,
        delta: Option<(u64, u64)>,
    ) -> bool {
        if local_date < self.date || (self.date == 0 && !observed) {
            return false;
        }
        if self.started == 0 {
            self.started = local_date;
        }
        let (rx, tx) = delta.unwrap_or_default();
        let bytes = rx.saturating_add(tx);
        if local_date == self.date {
            self.today = self.today.saturating_add(bytes);
            self.today_tx = self.today_tx.saturating_add(tx);
            self.today_rx = self.today_rx.saturating_add(rx);
        } else {
            self.today = 0;
            self.today_tx = 0;
            self.today_rx = 0;
        }
        // Legacy totals have already counted their recorded calendar month.
        let mut window = self.monthly_window.unwrap_or_else(|| {
            let prior = MonthlyReset::default();
            if self.date == 0 {
                MonthlyWindow {
                    schedule,
                    next: schedule.next_after(china),
                }
            } else {
                MonthlyWindow {
                    schedule: prior,
                    next: prior.boundary(next_month(self.date / 100)),
                }
            }
        });
        if china >= window.next {
            self.month = 0;
            self.month_tx = 0;
            self.month_rx = 0;
            window.next = window.schedule.next_after(china);
        } else {
            self.month = self.month.saturating_add(bytes);
            self.month_tx = self.month_tx.saturating_add(tx);
            self.month_rx = self.month_rx.saturating_add(rx);
        }
        if window.schedule != schedule {
            // Editing the schedule preserves consumption and takes effect at its next occurrence.
            window = MonthlyWindow {
                schedule,
                next: schedule.next_after(china),
            };
        }
        self.monthly_window = Some(window);
        self.date = local_date;
        true
    }
}

#[derive(Deserialize, Serialize)]
struct Reading {
    #[serde(default)]
    quota: crate::air6_quota::Enforcement,
    uptime: f64,
    totals: Ledgers,
    #[serde(default)]
    all_observed: bool,
    #[serde(default)]
    all_valid: bool,
    #[serde(default)]
    partial: bool,
    #[serde(default)]
    rates: Option<Value>,
    observed: bool,
    clock_valid: bool,
    persistence_ok: bool,
}

fn calendar_date(tm: &libc::tm) -> u32 {
    ((tm.tm_year + 1900) * 10000 + (tm.tm_mon + 1) * 100 + tm.tm_mday) as u32
}

fn local_date(now: libc::time_t) -> Option<u32> {
    // The daily window rolls over at 00:01 Beijing time (UTC+8, no DST), the same
    // clock and minute used by the monthly reset, independent of the router TZ.
    let shifted = now.checked_add(8 * 60 * 60 - 60)?;
    let mut tm = unsafe { std::mem::zeroed::<libc::tm>() };
    if unsafe { libc::gmtime_r(&shifted, &mut tm) }.is_null() || !(120..=199).contains(&tm.tm_year) {
        return None;
    }
    Some(calendar_date(&tm))
}

pub(super) fn uptime() -> Option<f64> {
    fs::read_to_string("/proc/uptime")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn counters() -> (Sample,bool,bool) {
    let mut sample = Sample::default();
    let routes = crate::network::routes();
    let cell = routes["ipv4"].as_str().or(routes["ipv6"].as_str()).and_then(device_counters);
    let observed = cell.is_some();
    if let Some(c) = cell { sample.insert(c,true); }
    (sample,observed,false)
}

pub(super) fn device_counters(dev: &str) -> Option<Counters> {
    let path = crate::air6::interface_path(dev)?;
    let read = |field| {
        fs::read_to_string(path.join(field))
            .ok()?
            .trim()
            .parse::<u64>()
            .ok()
    };
    let ifindex = read("ifindex")?;
    let rx = read("statistics/rx_bytes")?;
    let tx = read("statistics/tx_bytes")?;
    (ifindex != 0 && read("ifindex")? == ifindex).then(|| Counters {
        device: dev.into(),
        ifindex,
        rx,
        tx,
    })
}

pub(super) fn load<T: serde::de::DeserializeOwned>(path: &str) -> Option<T> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

pub(super) fn save(path: &str, value: &impl Serialize, durable: bool) -> io::Result<()> {
    let tmp = format!("{path}.{}.new", std::process::id());
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    serde_json::to_writer(&mut file, value)?;
    file.flush()?;
    if durable {
        file.sync_all()?;
    }
    fs::rename(tmp, path)?;
    if durable {
        fs::File::open("/etc")?.sync_all()?;
    }
    Ok(())
}

pub fn status() -> Value {
    load::<Reading>(LIVE).map_or(Value::Null, |r| report(&r, false))
}

pub fn overview() -> (Value, Value) {
    let Some(r) = load::<Reading>(LIVE) else { return (Value::Null, Value::Null) };
    let all = report(&r, true);
    let rates = if all["stale"] == false && r.all_observed && !r.partial {
        r.rates.unwrap_or_default()
    } else { Value::Null };
    (all, rates)
}

fn report(reading: &Reading, all: bool) -> Value {
    let current = uptime().is_some_and(|now| (0.0..=15.0).contains(&(now - reading.uptime)));
    let (totals, clock, observed) = if all {
        let Some(t) = reading.totals.all.as_ref() else { return Value::Null; };
        (t, reading.all_valid, reading.all_observed)
    } else { (&reading.totals.cell, reading.clock_valid, reading.observed) };
    let valid = clock
        && totals.date != 0
        && local_date(unsafe { libc::time(std::ptr::null_mut()) }) == Some(totals.date);
    json!({"todayBytes":valid.then_some(totals.today),"monthBytes":valid.then_some(totals.month),
        "monthDownBytes":valid.then_some(totals.month_rx),
        "monthUpBytes":valid.then_some(totals.month_tx),
        "monthPartial":totals.month != totals.month_rx.saturating_add(totals.month_tx),
        "todayDownBytes":valid.then_some(totals.today_rx),
        "todayUpBytes":valid.then_some(totals.today_tx),
        "todayPartial":totals.today != totals.today_rx.saturating_add(totals.today_tx),
        "nextMonthlyReset":totals.monthly_window.map(|window| window.next.label()),
        "startedDate":(totals.started != 0).then(|| date_label(totals.started)),
        "quota":reading.quota, "observed":observed, "partialSample":all && reading.partial, "stale":!current || !valid,"persistenceOk":reading.persistence_ok})
}

fn date_label(date: u32) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date / 10000,
        date / 100 % 100,
        date % 100
    )
}

extern "C" fn stop(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

pub fn run() -> io::Result<()> {
    if !crate::air6::firmware() {
        return Err(io::Error::other("AIR6 firmware only"));
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open("/run/sios-air6-traffic.lock")?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
    }
    let mut saved = load::<Ledgers>(SAVED).unwrap_or_default().from_legacy();
    let mut reading = Reading {
        quota: Default::default(),
        uptime: 0.0,
        totals: load::<Reading>(LIVE)
            .map(|reading| reading.totals.from_legacy())
            .unwrap_or_else(|| saved.clone()),
        rates: None, partial: true, all_valid: false, all_observed: false,
        observed: false,
        clock_valid: false,
        persistence_ok: true,
    };
    let mut previous = Sample::default();
    let mut last = Instant::now();
    let mut incomplete = true;
    let mut checkpoint = Instant::now();
    while !STOP.load(Ordering::Relaxed) {
        let now = unsafe { libc::time(std::ptr::null_mut()) };
        let (current, cell_seen, missing) = counters();
        let taken = Instant::now();
        let limits = crate::air6_quota::limits().ok();
        let schedule = limits
            .as_ref()
            .map(|limits| limits.monthly_reset)
            .or_else(|| reading.totals.cell.monthly_window.map(|window| window.schedule))
            .unwrap_or_default();
        // At each reset the counter delta straddling that boundary is discarded only
        // for the period being reset. Missing samples and counter resets have no delta.
        let mut delta = current.delta(&previous);
        delta.partial |= missing || incomplete;
        reading.rates = delta.rates(taken.duration_since(last));
        reading.partial = delta.partial;
        last = taken;
        incomplete = missing;
        reading.uptime = uptime().unwrap_or(0.0);
        reading.observed = cell_seen;
        reading.all_observed = current.len() > 0;
        let time = local_date(now).zip(ChinaMinute::at(now));
        reading.clock_valid = time.is_some_and(|(date, china)| reading.totals.cell
            .record_split(date, china, schedule, cell_seen, delta.cellular));
        reading.all_valid = time.is_some_and(|(date, china)| reading.totals.all
            .get_or_insert_with(Totals::default)
            .record_split(date, china, schedule, reading.all_observed, delta.all));
        let quota =
            crate::air6_quota::enforce(limits.as_ref(), &reading.totals.cell, reading.clock_valid);
        let threshold_changed = quota.reason != reading.quota.reason;
        reading.quota = quota;
        previous = if reading.all_valid { current } else { Sample::default() };
        if threshold_changed
            || checkpoint.elapsed() >= CHECKPOINT
            || ((saved.cell.date != reading.totals.cell.date
                || saved.all.as_ref().map(|t| (t.date,t.monthly_window)) != reading.totals.all.as_ref().map(|t| (t.date,t.monthly_window))
                || saved.cell.monthly_window != reading.totals.cell.monthly_window)
                && reading.persistence_ok)
        {
            if reading.totals != saved {
                reading.persistence_ok = save(SAVED, &reading.totals, true).is_ok();
                if reading.persistence_ok {
                    saved = reading.totals.clone();
                }
            }
            checkpoint = Instant::now();
        }
        if let Err(error) = save(LIVE, &reading, false) {
            eprintln!("cannot publish AIR6 traffic: {error}");
        }
        std::thread::sleep(SAMPLE);
    }
    if reading.totals != saved {
        save(SAVED, &reading.totals, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_roll_over_and_resume_without_recounting_existing_bytes() {
        let mut totals: Totals =
            serde_json::from_str(r#"{"date":20261130,"started":20261126,"today":100,"month":600}"#)
                .unwrap();
        let reset = MonthlyReset::default();
        assert!(!totals.record(20261129, china(20261129, 5), reset, true, Some(800)));
        assert!(totals.record(20261201, china(20261201, 0), reset, true, Some(50)));
        assert_eq!((totals.today, totals.month), (0, 650));
        assert!(totals.record(20261201, china(20261201, 1), reset, false, None));
        assert_eq!((totals.today, totals.month), (0, 0));
        let saved = serde_json::to_vec(&totals).unwrap();
        let mut totals: Totals = serde_json::from_slice(&saved).unwrap();
        assert!(totals.record(20261201, china(20261201, 0), reset, true, Some(20)));
        assert!(totals.record(20261201, china(20261201, 1), reset, true, Some(30)));
        assert_eq!(
            (totals.started, totals.today, totals.month),
            (20261126, 50, 50)
        );
    }

    #[test]
    fn directions_survive_upgrade_and_reset_independently() {
        let mut t: Totals = serde_json::from_str(r#"{"date":20261230,"started":20261201,"today":7,"month":12}"#).unwrap();
        let reset = MonthlyReset::default();
        t.record_split(20261230, china(20261230, 60), reset, true, Some((30, 4)));
        assert_eq!((t.today, t.today_rx, t.today_tx, t.month), (41, 30, 4, 46));
        let mut t: Totals = serde_json::from_slice(&serde_json::to_vec(&t).unwrap()).unwrap();
        t.record_split(20261231, china(20261231, 60), reset, true, Some((2, 1)));
        assert_eq!((t.today_rx, t.today_tx, t.month_rx, t.month_tx), (0, 0, 32, 5));
        t.record_split(20270101, china(20270101, 60), reset, true, Some((2, 1)));
        assert_eq!((t.month, t.month_rx, t.month_tx), (0, 0, 0));
    }

    fn china(date: u32, minute: u16) -> ChinaMinute {
        ChinaMinute { date, minute }
    }

    #[test]
    fn china_calendar_clamps_to_month_end_and_uses_a_fixed_utc_offset() {
        let end_of_month = MonthlyReset {
            day: 31,
            minute: 6 * 60,
        };
        assert_eq!(end_of_month.boundary(202602), china(20260228, 360));
        assert_eq!(end_of_month.boundary(202802), china(20280229, 360));
        assert_eq!(end_of_month.boundary(202604), china(20260430, 360));
        assert_eq!(
            end_of_month.next_after(china(20261231, 360)),
            china(20270131, 360)
        );
        assert_eq!(ChinaMinute::at(1_764_518_400), Some(china(20251201, 0)));
    }

    #[test]
    fn schedule_edits_preserve_totals_and_monthly_reset_does_not_touch_today() {
        let mut totals = Totals::default();
        let reset = MonthlyReset {
            day: 5,
            minute: 600,
        };
        let time = china(20261210, 600);
        totals.record(20261210, time, MonthlyReset::default(), true, None);
        totals.record(20261210, time, reset, true, Some(90));
        assert_eq!(totals.monthly_window.unwrap().next, china(20270105, 600));
        assert_eq!((totals.today, totals.month), (90, 90));
        totals.record(20270105, china(20270105, 599), reset, true, None);
        totals.record(20270105, china(20270105, 600), reset, true, Some(9));
        assert_eq!((totals.today, totals.month), (9, 0));
        totals.record(20270407, china(20270407, 601), reset, false, None);
        assert_eq!(totals.monthly_window.unwrap().next, china(20270505, 600));
    }

    #[test]
    fn daily_window_rolls_over_at_0001_beijing_time_regardless_of_router_timezone() {
        // 1_764_518_400 is 2025-12-01 00:00:00 in Beijing (UTC+8).
        assert_eq!(local_date(1_764_518_400), Some(20251130));
        assert_eq!(local_date(1_764_518_459), Some(20251130));
        assert_eq!(local_date(1_764_518_460), Some(20251201));
        assert_eq!(local_date(1_764_518_460 + 86_399), Some(20251201));
        assert_eq!(local_date(1_764_518_460 + 86_400), Some(20251202));
    }

    #[test]
    fn only_matching_interfaces_and_monotonic_counters_are_added() {
        let sample = |device: &str, ifindex, rx, tx| Counters {
            device: device.into(),
            ifindex,
            rx,
            tx,
        };
        let baseline = sample("ccmni2", 4, 800, 50);
        assert_eq!(sample("ccmni2", 4, 900, 60).split_delta(&baseline), Some((100, 10)));
        assert_eq!(sample("ccmni2", 9, 900, 60).split_delta(&baseline), None);
        assert_eq!(sample("wan", 4, 900, 60).split_delta(&baseline), None);
        assert_eq!(sample("ccmni2", 4, 30, 60).split_delta(&baseline), None);
    }
}
