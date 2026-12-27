use super::*;

pub const SCHEDULE_PATH: &str = "/etc/sios-ai/schedules.json";
const MAX_SCHEDULES: usize = 48;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleKind {
    Once,
    Daily,
    Interval,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleMode {
    Notify,
    AgentTask,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct ScheduleItem {
    pub id: String,
    pub title: String,
    pub kind: ScheduleKind,
    pub mode: ScheduleMode,
    /// Message text (for `notify`) or full-permission agent task prompt (for `agent_task`).
    pub content: String,
    #[serde(default)]
    pub time_hhmm: Option<String>,
    /// Optional 1..=7 (Mon=1 .. Sun=7) filter for `daily` schedules; empty = every day.
    #[serde(default)]
    pub weekdays: Vec<u8>,
    #[serde(default)]
    pub interval_seconds: Option<u64>,
    pub enabled: bool,
    pub next_run_at: u64,
    #[serde(default)]
    pub last_run_at: Option<u64>,
    #[serde(default)]
    pub last_result: Option<String>,
    pub created_at: u64,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct ScheduleStore {
    next_seq: u64,
    items: Vec<ScheduleItem>,
}

#[derive(Clone, Copy, Debug)]
pub struct LocalClock {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub weekday_iso: u8, // 1 = Mon .. 7 = Sun
    pub utc_offset_sec: i64,
}

fn openwrt_utc_offset_sec() -> Option<i64> {
    let raw = std::env::var("TZ")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| fs::read_to_string("/etc/TZ").ok())?;
    let s = raw.trim();
    // Match POSIX TZ like "<+08>-8", "CST-8", "UTC0", "<+09>-9"
    let tail = if let Some(idx) = s.rfind('>') {
        &s[idx + 1..]
    } else {
        s.trim_start_matches(|c: char| c.is_ascii_alphabetic())
    };
    let num_part: String = tail
        .chars()
        .take_while(|c| matches!(c, '+' | '-' | '0'..='9' | ':'))
        .collect();
    if num_part.is_empty() {
        return None;
    }
    let mut parts = num_part.split(':');
    let hours: i64 = parts.next()?.parse().ok()?;
    let mins: i64 = parts.next().and_then(|m| m.parse().ok()).unwrap_or(0);
    // In POSIX TZ, negative west-of-UTC means east of UTC (e.g. -8 => UTC+08:00)
    let sign = if hours < 0 || num_part.starts_with('-') { 1 } else { -1 };
    Some(sign * (hours.abs() * 3600 + mins.abs() * 60))
}

pub fn local_clock(epoch: u64) -> LocalClock {
    if let Some(offset) = openwrt_utc_offset_sec() {
        let shifted = (epoch as i64 + offset) as libc::time_t;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if !unsafe { libc::gmtime_r(&shifted, &mut tm) }.is_null() && tm.tm_year >= 120 {
            let wday = if tm.tm_wday == 0 { 7 } else { tm.tm_wday as u8 };
            return LocalClock {
                year: tm.tm_year + 1900,
                month: (tm.tm_mon + 1) as u32,
                day: tm.tm_mday as u32,
                hour: tm.tm_hour as u32,
                minute: tm.tm_min as u32,
                second: tm.tm_sec as u32,
                weekday_iso: wday,
                utc_offset_sec: offset,
            };
        }
    }
    unsafe extern "C" {
        fn tzset();
    }
    unsafe {
        tzset();
    }
    let ts = epoch as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ptr = unsafe { libc::localtime_r(&ts, &mut tm) };
    if ptr.is_null() || tm.tm_year < 120 {
        // Fallback to UTC+08:00 if localtime is unavailable
        let shifted = (epoch + 8 * 3600) as libc::time_t;
        let _ = unsafe { libc::gmtime_r(&shifted, &mut tm) };
        let wday = if tm.tm_wday == 0 { 7 } else { tm.tm_wday as u8 };
        return LocalClock {
            year: tm.tm_year + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
            weekday_iso: wday,
            utc_offset_sec: 8 * 3600,
        };
    }
    let wday = if tm.tm_wday == 0 { 7 } else { tm.tm_wday as u8 };
    LocalClock {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
        weekday_iso: wday,
        utc_offset_sec: tm.tm_gmtoff as i64,
    }
}

pub fn format_local_time(epoch: u64) -> String {
    if epoch == 0 {
        return "未定".into();
    }
    let c = local_clock(epoch);
    let sign = if c.utc_offset_sec >= 0 { '+' } else { '-' };
    let off = c.utc_offset_sec.unsigned_abs();
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC{}{:02}:{:02}",
        c.year,
        c.month,
        c.day,
        c.hour,
        c.minute,
        c.second,
        sign,
        off / 3600,
        (off % 3600) / 60
    )
}

pub fn weekday_name(iso: u8) -> &'static str {
    match iso {
        1 => "周一",
        2 => "周二",
        3 => "周三",
        4 => "周四",
        5 => "周五",
        6 => "周六",
        7 => "周日",
        _ => "",
    }
}

fn parse_hhmm(raw: &str) -> Option<(u32, u32)> {
    let (h, m) = raw.trim().split_once(':')?;
    let hour: u32 = h.trim().parse().ok()?;
    let minute: u32 = m.trim().split(':').next()?.parse().ok()?;
    (hour < 24 && minute < 60).then_some((hour, minute))
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = i64::from(m) + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Parse `"YYYY-MM-DD HH:MM"` or `"YYYY-MM-DD HH:MM:SS"` in router local timezone.
pub fn parse_local_datetime(raw: &str, ref_epoch: u64) -> Option<u64> {
    let normalized = raw.trim().replace('T', " ");
    let (date_part, time_part) = normalized.split_once(' ')?;
    let mut d_it = date_part.split('-');
    let year: i32 = d_it.next()?.parse().ok()?;
    let month: u32 = d_it.next()?.parse().ok()?;
    let day: u32 = d_it.next()?.parse().ok()?;
    if !(2024..=2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let mut t_it = time_part.split(':');
    let hour: u32 = t_it.next()?.parse().ok()?;
    let minute: u32 = t_it.next()?.parse().ok()?;
    let second: u32 = t_it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    if hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    let offset = local_clock(ref_epoch).utc_offset_sec;
    let days = days_from_civil(year, month, day);
    let local_secs = days * 86400 + i64::from(hour) * 3600 + i64::from(minute) * 60 + i64::from(second);
    let utc_secs = local_secs - offset;
    (utc_secs > 0).then_some(utc_secs as u64)
}

pub fn next_daily_after(after_epoch: u64, hhmm: &str, weekdays: &[u8]) -> Option<u64> {
    let (target_h, target_m) = parse_hhmm(hhmm)?;
    let base = local_clock(after_epoch);
    let today_start_local = days_from_civil(base.year, base.month, base.day) * 86400;
    for day_offset in 0..8i64 {
        let candidate_local =
            today_start_local + day_offset * 86400 + i64::from(target_h) * 3600 + i64::from(target_m) * 60;
        let candidate_utc = candidate_local - base.utc_offset_sec;
        if candidate_utc <= after_epoch as i64 {
            continue;
        }
        let cand_epoch = candidate_utc as u64;
        if !weekdays.is_empty() {
            let wday = local_clock(cand_epoch).weekday_iso;
            if !weekdays.contains(&wday) {
                continue;
            }
        }
        return Some(cand_epoch);
    }
    None
}

fn load_store() -> Result<ScheduleStore> {
    Ok(read::<ScheduleStore>(SCHEDULE_PATH)?.unwrap_or_default())
}

fn save_store(store: &ScheduleStore) -> Result<()> {
    write(SCHEDULE_PATH, store)
}

pub fn list() -> Result<Vec<ScheduleItem>> {
    let mut items = load_store()?.items;
    items.sort_by_key(|item| (!item.enabled, item.next_run_at));
    Ok(items)
}

pub fn create(args: &Value) -> Result<ScheduleItem> {
    let current = now();
    let title_raw = text(args, "title");
    let content_raw = {
        let c = text(args, "content");
        if c.is_empty() {
            let p = text(args, "prompt");
            if p.is_empty() { text(args, "message") } else { p }
        } else {
            c
        }
    };
    if content_raw.is_empty() {
        return Err(invalid("请填写定时提醒内容或要执行的智能体任务指令。"));
    }
    let content = truncate(&content_raw, 1600);
    let title = if title_raw.is_empty() {
        truncate(&content, 48)
    } else {
        truncate(&title_raw, 80)
    };

    let mode = match text(args, "mode").as_str() {
        "agent_task" | "task" | "agent" | "action" => ScheduleMode::AgentTask,
        _ => ScheduleMode::Notify,
    };

    let kind_str = text(args, "kind");
    let kind = match kind_str.as_str() {
        "daily" => ScheduleKind::Daily,
        "interval" => ScheduleKind::Interval,
        "once" | "" => {
            if !text(args, "time_hhmm").is_empty() && args["delay_seconds"].is_null() && text(args, "datetime").is_empty() {
                ScheduleKind::Daily
            } else if args["interval_seconds"].as_u64().is_some() {
                ScheduleKind::Interval
            } else {
                ScheduleKind::Once
            }
        }
        _ => return Err(invalid("kind 请选择 once（单次）、daily（每日）或 interval（周期）。")),
    };

    let mut time_hhmm = None;
    let mut weekdays = Vec::new();
    let mut interval_seconds = None;

    let next_run_at = match kind {
        ScheduleKind::Once => {
            if let Some(delay) = args["delay_seconds"]
                .as_u64()
                .or_else(|| args["delay_seconds"].as_str().and_then(|s| s.parse().ok()))
            {
                if delay < 3 || delay > 366 * 86400 {
                    return Err(invalid("单次延时秒数需在 3 秒到 1 年之间。"));
                }
                current + delay
            } else if !text(args, "datetime").is_empty() {
                let ts = parse_local_datetime(&text(args, "datetime"), current)
                    .ok_or_else(|| invalid("时间格式请使用 YYYY-MM-DD HH:MM，例如 2026-12-10 22:30。"))?;
                if ts <= current {
                    return Err(invalid("单次定时时间必须晚于当前路由器时间。"));
                }
                ts
            } else if let Some(unix_ts) = args["run_at"]
                .as_u64()
                .or_else(|| args["run_at"].as_str().and_then(|s| s.parse().ok()))
            {
                if unix_ts <= current {
                    return Err(invalid("单次定时时间戳必须晚于当前时间。"));
                }
                unix_ts
            } else {
                return Err(invalid("单次定时请提供 delay_seconds（延时秒数）或 datetime（YYYY-MM-DD HH:MM）。"));
            }
        }
        ScheduleKind::Daily => {
            let hhmm = text(args, "time_hhmm");
            let (h, m) = parse_hhmm(&hhmm)
                .ok_or_else(|| invalid("每日定时请提供有效的 time_hhmm（例如 08:00 或 23:00）。"))?;
            let normalized_hhmm = format!("{h:02}:{m:02}");
            if let Some(arr) = args["weekdays"].as_array() {
                for v in arr {
                    if let Some(d) = v.as_u64().filter(|&d| (1..=7).contains(&d)) {
                        let d8 = d as u8;
                        if !weekdays.contains(&d8) {
                            weekdays.push(d8);
                        }
                    }
                }
                weekdays.sort_unstable();
            }
            let next = next_daily_after(current, &normalized_hhmm, &weekdays)
                .ok_or_else(|| invalid("无法计算下一次每日执行时间。"))?;
            time_hhmm = Some(normalized_hhmm);
            next
        }
        ScheduleKind::Interval => {
            let secs = args["interval_seconds"]
                .as_u64()
                .or_else(|| args["interval_seconds"].as_str().and_then(|s| s.parse().ok()))
                .ok_or_else(|| invalid("周期任务请提供 interval_seconds（至少 60 秒）。"))?;
            if !(60..=30 * 86400).contains(&secs) {
                return Err(invalid("周期任务的间隔需在 60 秒至 30 天之间。"));
            }
            interval_seconds = Some(secs);
            current + secs
        }
    };

    let mut store = load_store()?;
    if store.items.len() >= MAX_SCHEDULES {
        return Err(invalid("定时任务数量已达上限（48 项），请先清理旧任务。"));
    }
    store.next_seq = store.next_seq.max(store.items.len() as u64) + 1;
    let item = ScheduleItem {
        id: format!("sched-{}", store.next_seq),
        title,
        kind,
        mode,
        content,
        time_hhmm,
        weekdays,
        interval_seconds,
        enabled: true,
        next_run_at,
        last_run_at: None,
        last_result: None,
        created_at: current,
    };
    store.items.push(item.clone());
    save_store(&store)?;
    Ok(item)
}

pub fn delete(id: &str) -> Result<usize> {
    let target = id.trim();
    if target.is_empty() {
        return Err(invalid("请提供要删除的定时任务 ID。"));
    }
    let mut store = load_store()?;
    let before = store.items.len();
    if target == "all" {
        store.items.clear();
    } else {
        store.items.retain(|s| s.id != target);
    }
    let removed = before - store.items.len();
    if removed > 0 {
        save_store(&store)?;
    }
    Ok(removed)
}

pub fn toggle(id: &str, enabled: Option<bool>) -> Result<ScheduleItem> {
    let target = id.trim();
    let current = now();
    let mut store = load_store()?;
    let item = store
        .items
        .iter_mut()
        .find(|s| s.id == target)
        .ok_or_else(|| invalid("未找到该定时任务。"))?;
    let next_state = enabled.unwrap_or(!item.enabled);
    item.enabled = next_state;
    if next_state && item.next_run_at <= current {
        match item.kind {
            ScheduleKind::Daily => {
                if let Some(ref hhmm) = item.time_hhmm
                    && let Some(next) = next_daily_after(current, hhmm, &item.weekdays)
                {
                    item.next_run_at = next;
                }
            }
            ScheduleKind::Interval => {
                if let Some(secs) = item.interval_seconds {
                    item.next_run_at = current + secs.max(60);
                }
            }
            ScheduleKind::Once => {
                item.next_run_at = current + 60;
            }
        }
    }
    let out = item.clone();
    save_store(&store)?;
    Ok(out)
}

pub fn seconds_until_next_due(current: u64) -> Option<u64> {
    let store = load_store().ok()?;
    store
        .items
        .iter()
        .filter(|item| item.enabled)
        .map(|item| item.next_run_at.saturating_sub(current))
        .min()
}

pub fn take_due_items(current: u64) -> Result<Vec<ScheduleItem>> {
    let mut store = load_store()?;
    let mut due = Vec::new();
    let mut changed = false;

    for item in &mut store.items {
        if !item.enabled || item.next_run_at > current {
            continue;
        }
        due.push(item.clone());
        item.last_run_at = Some(current);
        changed = true;
        match item.kind {
            ScheduleKind::Once => {
                item.enabled = false;
            }
            ScheduleKind::Daily => {
                if let Some(ref hhmm) = item.time_hhmm
                    && let Some(next) = next_daily_after(current, hhmm, &item.weekdays)
                {
                    item.next_run_at = next;
                } else {
                    item.enabled = false;
                }
            }
            ScheduleKind::Interval => {
                let step = item.interval_seconds.unwrap_or(3600).max(60);
                let mut next = item.next_run_at + step;
                if next <= current {
                    next = current + step;
                }
                item.next_run_at = next;
            }
        }
    }
    // Automatically prune finished one-shot tasks older than 7 days to keep storage bounded
    let before = store.items.len();
    store.items.retain(|item| {
        !(item.kind == ScheduleKind::Once
            && !item.enabled
            && item
                .last_run_at
                .is_some_and(|ran| current.saturating_sub(ran) > 7 * 86400))
    });
    if changed || store.items.len() != before {
        save_store(&store)?;
    }
    Ok(due)
}

pub fn record_outcome(id: &str, outcome: &str) {
    let Ok(mut store) = load_store() else {
        return;
    };
    if let Some(item) = store.items.iter_mut().find(|s| s.id == id) {
        item.last_result = Some(truncate(outcome.trim(), 240));
        let _ = save_store(&store);
    }
}

pub fn prompt_block() -> String {
    let Ok(items) = list() else {
        return "（定时任务列表暂时无法读取）".into();
    };
    let active: Vec<_> = items.iter().filter(|i| i.enabled).collect();
    if active.is_empty() {
        return "（当前没有启用中的定时提醒或定时任务）".into();
    }
    active
        .iter()
        .take(25)
        .map(|item| {
            let kind_label = match item.kind {
                ScheduleKind::Once => "单次".into(),
                ScheduleKind::Daily => {
                    let t = item.time_hhmm.as_deref().unwrap_or("--:--");
                    if item.weekdays.is_empty() {
                        format!("每日 {t}")
                    } else {
                        let days: Vec<_> = item.weekdays.iter().map(|&d| weekday_name(d)).collect();
                        format!("{} {t}", days.join("、"))
                    }
                }
                ScheduleKind::Interval => {
                    format!("每 {} 秒", item.interval_seconds.unwrap_or(0))
                }
            };
            let mode_label = match item.mode {
                ScheduleMode::Notify => "消息提醒",
                ScheduleMode::AgentTask => "全权限智能体执行",
            };
            format!(
                "- [{}] {} ({} | {} | 下次执行: {}): {}",
                item.id,
                item.title,
                kind_label,
                mode_label,
                format_local_time(item.next_run_at),
                item.content
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_local_datetime_and_computes_daily_next_run() {
        let ref_ts = 1_765_300_000; // Dec 2025/2026 range
        let clock = local_clock(ref_ts);
        let formatted = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:00",
            clock.year, clock.month, clock.day, clock.hour, clock.minute
        );
        let parsed = parse_local_datetime(&formatted, ref_ts).unwrap();
        assert_eq!(parsed, ref_ts - u64::from(clock.second));

        let next = next_daily_after(ref_ts, "23:59", &[]).unwrap();
        assert!(next > ref_ts);
        assert!(next - ref_ts <= 86400);
    }
}
