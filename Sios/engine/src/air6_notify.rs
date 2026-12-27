//! SoftBank Air 6 real-time notification engine, event collector, and history store.
use crate::platform::{ConfigTransaction, Error, Result, call};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::{
    fd::AsRawFd,
    unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::UnixDatagram,
    },
};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "air6_notify_events.rs"]
mod events;
pub(crate) use events::suggest_backup;

const SOCKET: &str = "/var/run/sios-air6-notify.sock";
const LOCK_PATH: &str = "/var/lock/sios-air6-notify-state.lock";
const LIVE_STATE: &str = "/run/sios-air6-notifications.json";
const SAVED_STATE: &str = "/etc/sios-air6-notifications.json";
const PREFS_FILE: &str = "/etc/config/sios_air6_hardware";
const MAX_HISTORY: usize = 100;
const MAX_SEEN_SMS: usize = 240;
const TICK_INTERVAL: Duration = Duration::from_millis(1500);
const SMS_POLL_INTERVAL: Duration = Duration::from_secs(60);
const SMS_INDEX_RETRY_WINDOW: Duration = Duration::from_secs(15);
const SAVE_INTERVAL: Duration = Duration::from_secs(180);
const PORT_SETTLE: Duration = Duration::from_millis(1200);
const CALL_RING_TIMEOUT: Duration = Duration::from_secs(38);

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct CategorySettings {
    pub wired: bool,
    pub sms: bool,
    pub call: bool,
    pub usb: bool,
    pub network: bool,
    pub quota: bool,
    pub system: bool,
    pub update: bool,
    pub button: bool,
}

impl Default for CategorySettings {
    fn default() -> Self {
        Self {
            wired: true,
            sms: true,
            call: true,
            usb: true,
            network: true,
            quota: true,
            system: true,
            update: true,
            button: true,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifySettings {
    pub enabled: bool,
    pub popup_enabled: bool,
    pub auto_close_seconds: u32,
    pub categories: CategorySettings,
}

impl Default for NotifySettings {
    fn default() -> Self {
        Self {
            enabled: true,
            popup_enabled: true,
            auto_close_seconds: 3,
            categories: CategorySettings::default(),
        }
    }
}

impl NotifySettings {
    pub fn allows(&self, category: &str) -> bool {
        if !self.enabled {
            return false;
        }
        match category {
            "wired" => self.categories.wired,
            "sms" => self.categories.sms,
            "call" => self.categories.call,
            "usb" => self.categories.usb,
            "network" => self.categories.network,
            "quota" => self.categories.quota,
            "system" => self.categories.system,
            "update" => self.categories.update,
            "button" => self.categories.button,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotifyItem {
    pub id: u64,
    pub category: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub href: Option<String>,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    pub read: bool,
    #[serde(rename = "test", default, skip_serializing)]
    legacy_preview: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Store {
    next_id: u64,
    revision: u64,
    items: Vec<NotifyItem>,
    #[serde(default)]
    seen_sms: Vec<String>,
    #[serde(default)]
    sms_initialized: bool,
    #[serde(default)]
    events: events::PersistentEvents,
}

impl Store {
    fn unread_count(&self) -> usize {
        self.items.iter().filter(|item| !item.read).count()
    }

    fn latest_id(&self) -> u64 {
        self.next_id
            .max(self.items.first().map_or(0, |item| item.id))
    }

    fn remove_legacy_previews(&mut self) {
        let before = self.items.len();
        let latest = self.latest_id();
        self.items.retain(|item| !item.legacy_preview);
        if self.items.len() != before {
            self.next_id = latest;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    fn push(&mut self, mut item: NotifyItem) -> u64 {
        self.next_id = self.next_id.max(self.latest_id()) + 1;
        item.id = self.next_id;
        self.revision = self.revision.wrapping_add(1);
        self.items.insert(0, item);
        if self.items.len() > MAX_HISTORY {
            self.items.truncate(MAX_HISTORY);
        }
        self.next_id
    }

    fn remember_sms(&mut self, key: String) -> bool {
        if self.seen_sms.iter().any(|existing| existing == &key) {
            return false;
        }
        self.seen_sms.push(key);
        if self.seen_sms.len() > MAX_SEEN_SMS {
            let drain = self.seen_sms.len() - MAX_SEEN_SMS;
            self.seen_sms.drain(0..drain);
        }
        true
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn parse_uci_settings(content: &str) -> NotifySettings {
    let mut settings = NotifySettings::default();
    let mut in_settings = false;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("config ") {
            in_settings = rest
                .split_whitespace()
                .nth(1)
                .is_some_and(|name| name.trim_matches(|c| c == '\'' || c == '"') == "settings");
            continue;
        }
        if !in_settings {
            continue;
        }
        let Some(rest) = line.strip_prefix("option ") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(key) = parts.next() else {
            continue;
        };
        let Some(val_raw) = parts.next() else {
            continue;
        };
        let val = val_raw.trim_matches(|c| c == '\'' || c == '"');
        let flag = val != "0" && !val.eq_ignore_ascii_case("false");
        match key {
            "notify_enabled" => settings.enabled = flag,
            "notify_popup" => settings.popup_enabled = flag,
            "notify_duration" => {
                if let Ok(sec) = val.parse::<u32>()
                    && matches!(sec, 0 | 3 | 5 | 8)
                {
                    settings.auto_close_seconds = sec;
                }
            }
            "notify_wired" => settings.categories.wired = flag,
            "notify_sms" => settings.categories.sms = flag,
            "notify_call" => settings.categories.call = flag,
            "notify_usb" => settings.categories.usb = flag,
            "notify_network" => settings.categories.network = flag,
            "notify_quota" => settings.categories.quota = flag,
            "notify_system" => settings.categories.system = flag,
            "notify_update" => settings.categories.update = flag,
            "notify_button" => settings.categories.button = flag,
            _ => {}
        }
    }
    settings
}

pub fn read_settings() -> NotifySettings {
    fs::read_to_string(PREFS_FILE)
        .map(|text| parse_uci_settings(&text))
        .unwrap_or_default()
}

struct StateLock(File);

impl StateLock {
    fn acquire() -> io::Result<Self> {
        let _ = fs::create_dir_all("/var/lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(LOCK_PATH)?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(file))
    }
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn load_store_unlocked() -> Store {
    for path in [LIVE_STATE, SAVED_STATE] {
        if let Ok(text) = fs::read_to_string(path)
            && let Ok(mut store) = serde_json::from_str::<Store>(&text)
        {
            store.remove_legacy_previews();
            return store;
        }
    }
    Store::default()
}

pub(crate) fn write_atomic(path: &str, data: &[u8]) -> io::Result<()> {
    if let Some(parent) = Path::new(path).parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = format!("{path}.tmp.{}", std::process::id());
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    file.write_all(data)?;
    file.flush()?;
    drop(file);
    fs::rename(&tmp, path)
}

fn save_store_unlocked(store: &Store, persist: bool) -> io::Result<()> {
    let bytes =
        serde_json::to_vec(store).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    write_atomic(LIVE_STATE, &bytes)?;
    if persist && fs::read(SAVED_STATE).ok().as_deref() != Some(bytes.as_slice()) {
        write_atomic(SAVED_STATE, &bytes)?;
    }
    Ok(())
}

fn mutate_store<T>(persist: bool, f: impl FnOnce(&mut Store) -> T) -> io::Result<T> {
    let _lock = StateLock::acquire()?;
    let mut store = load_store_unlocked();
    let out = f(&mut store);
    save_store_unlocked(&store, persist)?;
    Ok(out)
}

pub(crate) fn button_notice(
    kind: &str, title: &str, body: &str, href: &str, duration: Option<Duration>,
) -> Option<u64> {
    if !read_settings().allows("button") {
        return None;
    }
    let now = now_ms();
    mutate_store(false, |store| store.push(NotifyItem {
        id: 0, category: "button".into(), kind: kind.into(), title: title.into(),
        body: body.into(), code: None, phone: None, href: Some(href.into()),
        timestamp_ms: now, expires_at_ms: duration.map(|time| now + time.as_millis() as u64),
        read: false, legacy_preview: false,
    })).ok()
}

pub(crate) fn agent_notice(title: &str, body: &str, href: Option<&str>) -> Option<u64> {
    if !read_settings().allows("system") {
        return None;
    }
    let now = now_ms();
    mutate_store(true, |store| {
        store.push(NotifyItem {
            id: 0,
            category: "system".into(),
            kind: "ai_agent".into(),
            title: title.into(),
            body: body.into(),
            code: extract_verification_code(body),
            phone: None,
            href: Some(href.unwrap_or("#system/agent").into()),
            timestamp_ms: now,
            expires_at_ms: None,
            read: false,
            legacy_preview: false,
        })
    })
    .ok()
}

pub(crate) fn finish_wps_notice(id: u64, title: &str, body: &str) {
    let _ = mutate_store(false, |store| {
        if let Some(item) = store.items.iter_mut().find(|item| item.id == id && item.kind == "wps_active") {
            item.kind = "wps_finished".into();
            item.title = title.into();
            item.body = body.into();
            item.expires_at_ms = None;
            store.revision = store.revision.wrapping_add(1);
        }
    });
}

pub fn overview_summary() -> Value {
    let settings = read_settings();
    let store = load_store_unlocked();
    json!({
        "enabled": settings.enabled,
        "popupEnabled": settings.popup_enabled,
        "autoCloseSeconds": settings.auto_close_seconds,
        "unreadCount": store.unread_count(),
    })
}

pub fn status(args: &Value) -> Result<Value> {
    let mut data = status_snapshot(read_settings(), &load_store_unlocked(), args);
    if let Some(conflict) = crate::wired::gateway_conflict() {
        data["gatewayConflict"] = conflict;
    }
    Ok(data)
}

fn status_snapshot(settings: NotifySettings, store: &Store, args: &Value) -> Value {
    let unchanged = args["revision"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok())
        == Some(store.revision)
        && args["latest_id"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            == Some(store.latest_id());
    let mut response = json!({
        "settings": settings,
        "nowMs": now_ms(),
        "latestId": store.latest_id(),
        "smsRevision": crate::air6_cellular::sms_revision(),
        "revision": store.revision,
        "unreadCount": store.unread_count(),
        "totalCount": store.items.len(),
    });
    if !unchanged {
        response["items"] = json!(store.items);
        if let Ok(boot) = fs::read_to_string("/proc/sys/kernel/random/boot_id") {
            let (qos, lock) = store.events.boot_notices(boot.trim());
            if let Some(id) = qos {
                response["qosBootId"] = json!(id);
            }
            if let Some(id) = lock {
                response["lockBootId"] = json!(id);
            }
        }
    }
    response
}

fn url_encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn action(args: &Value) -> Result<Value> {
    let act = crate::string(args, "action")?;
    match act {
        "save_settings" => {
            let raw = crate::string(args, "payload")?;
            let next: NotifySettings = serde_json::from_str(raw)
                .map_err(|_| Error::new("invalid_input", "通知提醒配置格式无效。"))?;
            if !matches!(next.auto_close_seconds, 0 | 3 | 5 | 8) {
                return Err(Error::new(
                    "invalid_input",
                    "请选择有效的小窗自动关闭时长。",
                ));
            }
            let tx = ConfigTransaction::new("sios_air6_hardware")?;
            let flag = |v: bool| if v { "1" } else { "0" };
            tx.set("settings", "notify_enabled", flag(next.enabled))?;
            tx.set("settings", "notify_popup", flag(next.popup_enabled))?;
            tx.set(
                "settings",
                "notify_duration",
                &next.auto_close_seconds.to_string(),
            )?;
            tx.set("settings", "notify_wired", flag(next.categories.wired))?;
            tx.set("settings", "notify_sms", flag(next.categories.sms))?;
            tx.set("settings", "notify_call", flag(next.categories.call))?;
            tx.set("settings", "notify_usb", flag(next.categories.usb))?;
            tx.set("settings", "notify_network", flag(next.categories.network))?;
            tx.set("settings", "notify_quota", flag(next.categories.quota))?;
            tx.set("settings", "notify_system", flag(next.categories.system))?;
            tx.set("settings", "notify_update", flag(next.categories.update))?;
            tx.set("settings", "notify_button", flag(next.categories.button))?;
            tx.commit()?;
            let _ = wake("config");
            status(&json!({}))
        }
        "mark_read" => {
            let target = args["id"].as_str().unwrap_or("");
            mutate_store(false, |store| {
                let mut changed = false;
                if target == "all" {
                    for item in &mut store.items {
                        if !item.read {
                            item.read = true;
                            changed = true;
                        }
                    }
                } else if let Ok(id) = target.parse::<u64>() {
                    for item in &mut store.items {
                        if item.id == id && !item.read {
                            item.read = true;
                            changed = true;
                        }
                    }
                }
                if changed {
                    store.revision = store.revision.wrapping_add(1);
                }
            })
            .map_err(|_| Error::unavailable("通知记录"))?;
            status(&json!({}))
        }
        "dismiss" => {
            let id = crate::string(args, "id")?
                .parse::<u64>()
                .map_err(|_| Error::new("invalid_input", "通知编号无效。"))?;
            mutate_store(false, |store| {
                let before = store.items.len();
                store.items.retain(|item| item.id != id);
                if store.items.len() != before {
                    store.revision = store.revision.wrapping_add(1);
                }
            })
            .map_err(|_| Error::unavailable("通知记录"))?;
            status(&json!({}))
        }
        "clear" => {
            mutate_store(true, |store| {
                if !store.items.is_empty() {
                    store.items.clear();
                    store.revision = store.revision.wrapping_add(1);
                }
            })
            .map_err(|_| Error::unavailable("通知记录"))?;
            status(&json!({}))
        }
        _ => Err(Error::new("invalid_input", "不支持的通知操作。")),
    }
}

pub fn wake(event: &str) -> io::Result<()> {
    if !matches!(event, "wake" | "sms" | "synced" | "call" | "config" | "net" | "usb") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unknown notification event",
        ));
    }
    let socket = UnixDatagram::unbound()?;
    socket.set_nonblocking(true)?;
    let _ = socket.send_to(event.as_bytes(), SOCKET);
    Ok(())
}

/// Extract a 4-8 character verification code from an SMS message when OTP keywords are present.
pub fn extract_verification_code(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    const KEYWORDS: &[&str] = &[
        "验证码",
        "校验码",
        "动态码",
        "确认码",
        "安全码",
        "认证码",
        "登录码",
        "授权码",
        "驗證碼",
        "確認碼",
        "認証番号",
        "確認コード",
        "認証コード",
        "パスコード",
        "ワンタイムパスワード",
        "セキュリティコード",
        "verification code",
        "authentication code",
        "security code",
        "login code",
        "auth code",
        "passcode",
        "one-time password",
        "verification",
        "otp",
        "code is",
        "code:",
    ];
    let mut keyword_spans = Vec::new();
    for &kw in KEYWORDS {
        let mut start = 0;
        while let Some(pos) = lower[start..].find(kw) {
            let abs = start + pos;
            keyword_spans.push((abs, abs + kw.len()));
            start = abs + kw.len().max(1);
        }
    }
    if keyword_spans.is_empty() {
        return None;
    }

    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut best: Option<(i32, String)> = None;

    let mut i = 0;
    while i < len {
        // Support Google/Apple style "G-582910" -> "582910"
        if bytes[i].is_ascii_alphabetic()
            && i + 2 < len
            && bytes[i + 1] == b'-'
            && bytes[i + 2].is_ascii_digit()
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
        {
            i += 2;
        }
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < len && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let end = i;
            let digits = &text[start..end];
            if !(4..=8).contains(&digits.len()) {
                continue;
            }
            if is_excluded_number(text, start, end) {
                continue;
            }
            let score = score_candidate(text, &lower, start, end, digits.len(), &keyword_spans);
            if score > 0
                && best
                    .as_ref()
                    .is_none_or(|(best_score, _)| score > *best_score)
            {
                best = Some((score, digits.to_owned()));
            }
        } else {
            i += 1;
        }
    }

    if let Some((_, code)) = best {
        return Some(code);
    }

    // Fallback: alphanumeric OTP immediately following an explicit OTP keyword (e.g. "验证码：A8F92K")
    for &(kw_start, kw_end) in &keyword_spans {
        let _ = kw_start;
        let tail = &text[kw_end..];
        let trimmed = tail.trim_start_matches(|c: char| {
            c.is_whitespace() || matches!(c, ':' | '：' | '为' | '是' | '[' | '【' | '(' | '（')
        });
        let token: String = trimmed
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        if (4..=8).contains(&token.len())
            && token.bytes().any(|b| b.is_ascii_digit())
            && token.bytes().any(|b| b.is_ascii_alphabetic())
        {
            return Some(token);
        }
    }

    None
}

fn is_excluded_number(text: &str, start: usize, end: usize) -> bool {
    let before = text[..start].chars().next_back();
    let after = text[end..].chars().next();
    let after_next = text[end..].chars().nth(1);
    // Dates, times, decimals (only when '.' is adjacent to another digit), ratios, percentages
    if matches!(before, Some('/' | ':')) || matches!(after, Some('/' | ':' | '%')) {
        return true;
    }
    if before == Some('.')
        && text[..start.saturating_sub(1)]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_digit())
    {
        return true;
    }
    if after == Some('.') && after_next.is_some_and(|c| c.is_ascii_digit()) {
        return true;
    }
    if before == Some('-') {
        // Allow single-letter prefix like G-123456, reject 2026-1203 or 090-1234
        let prev2 = text[..start.saturating_sub(1)].chars().next_back();
        if !prev2.is_some_and(|c| c.is_ascii_alphabetic()) {
            return true;
        }
    }
    if after == Some('-') {
        return true;
    }
    let tail = text[end..].trim_start_matches(' ');
    for unit in [
        "年", "月", "日", "秒", "分", "分钟", "小时", "天", "元", "円", "块", "GB", "MB", "KB",
        "Mbps", "Gbps", "min", "mins", "sec",
    ] {
        if tail.starts_with(unit) {
            return true;
        }
    }
    let head = text[..start].trim_end_matches([' ', ':', '：', '为', '是']);
    for bad_prefix in ["尾号", "末四位", "后四位", "客服", "专线", "热线", "退订"] {
        if head.ends_with(bad_prefix) {
            return true;
        }
    }
    false
}

fn score_candidate(
    text: &str,
    _lower: &str,
    start: usize,
    end: usize,
    digit_len: usize,
    spans: &[(usize, usize)],
) -> i32 {
    let mut best = 0;
    for &(kw_start, kw_end) in spans {
        let dist = if start >= kw_end {
            let between = &text[kw_end..start];
            let chars = between.chars().count() as i32;
            if chars <= 24 { 120 - chars * 3 } else { 20 }
        } else if kw_start >= end {
            let between = &text[end..kw_start];
            let chars = between.chars().count() as i32;
            if chars <= 18 { 105 - chars * 3 } else { 15 }
        } else {
            0
        };
        let len_bonus = match digit_len {
            6 => 18,
            4 | 5 => 12,
            _ => 6,
        };
        best = best.max(dist + len_bonus);
    }
    best
}

#[derive(Clone, Debug, PartialEq)]
enum CallSignal {
    Ringing { phone: Option<String> },
    Connected { phone: Option<String> },
    Ended { phone: Option<String> },
}

fn clean_phone(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| c == '"' || c == '\'' || c.is_whitespace());
    if trimmed.is_empty() {
        return None;
    }
    let valid: String = trimmed
        .chars()
        .filter(|c| c.is_ascii_digit() || matches!(c, '+' | '-' | '*' | '#'))
        .collect();
    (valid.len() >= 3 && valid.len() <= 24).then_some(valid)
}

fn extract_quoted_phone(line: &str) -> Option<String> {
    let mut rest = line;
    while let Some(first) = rest.find('"') {
        let after = &rest[first + 1..];
        let Some(second) = after.find('"') else {
            break;
        };
        if let Some(phone) = clean_phone(&after[..second]) {
            return Some(phone);
        }
        rest = &after[second + 1..];
    }
    None
}

fn parse_call_urc(payload: &str) -> Option<CallSignal> {
    // Check structured JSON fields if present
    if let Ok(val) = serde_json::from_str::<Value>(payload) {
        if let Some(msg) = val
            .as_object()
            .into_iter()
            .flat_map(|m| m.values())
            .find_map(|v| {
                v.as_str().or_else(|| {
                    v["msg"]
                        .as_str()
                        .or_else(|| v["urc"].as_str())
                        .or_else(|| v["data"].as_str())
                })
            })
            && let Some(sig) = parse_call_text(msg)
        {
            return Some(sig);
        }
        // Check direct JSON call object fields
        for inner in val.as_object().into_iter().flat_map(|m| m.values()) {
            let phone = inner["number"]
                .as_str()
                .or_else(|| inner["caller"].as_str())
                .or_else(|| inner["phone"].as_str())
                .and_then(clean_phone);
            if let Some(state) = inner["state"].as_str().or_else(|| inner["status"].as_str()) {
                let s = state.to_ascii_lowercase();
                if s.contains("ring") || s.contains("incoming") || s.contains("waiting") {
                    return Some(CallSignal::Ringing { phone });
                }
                if s.contains("end") || s.contains("disconnect") || s.contains("hangup") {
                    return Some(CallSignal::Ended { phone });
                }
                if s.contains("active") || s.contains("connect") {
                    return Some(CallSignal::Connected { phone });
                }
            }
        }
    }
    parse_call_text(payload)
}

fn parse_call_text(text: &str) -> Option<CallSignal> {
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let upper = line.to_ascii_uppercase();
        if let Some(pos) = upper.find("+CLIP:") {
            let phone = extract_quoted_phone(&line[pos..]);
            return Some(CallSignal::Ringing { phone });
        }
        if let Some(pos) = upper.find("+CCWA:") {
            let phone = extract_quoted_phone(&line[pos..]);
            return Some(CallSignal::Ringing { phone });
        }
        if let Some(pos) = upper.find("+ECPI:") {
            // MediaTek +ECPI: <call_id>,<msg_type>,<is_ibt>,<is_tch>,<dir>,<call_mode>,["<number>"],<type>
            let rest = line[pos + 6..].trim();
            let fields: Vec<&str> = rest.split(',').map(str::trim).collect();
            let msg_type = fields.get(1).and_then(|s| s.parse::<u32>().ok());
            let dir = fields.get(4).and_then(|s| s.parse::<u32>().ok());
            let phone = extract_quoted_phone(rest);
            // dir == 1 is MT (incoming), or msg_type == 0 is incoming call setup/ring
            match msg_type {
                Some(0 | 2) if dir.unwrap_or(1) == 1 => {
                    return Some(CallSignal::Ringing { phone });
                }
                Some(6 | 132) => return Some(CallSignal::Connected { phone }),
                Some(133) => return Some(CallSignal::Ended { phone }),
                _ => {}
            }
        }
        if let Some(pos) = upper.find("+CLCC:") {
            // 3GPP +CLCC: <id>,<dir>,<stat>,<mode>,<mpty>[,<number>,<type>]
            let rest = line[pos + 6..].trim();
            let fields: Vec<&str> = rest.split(',').map(str::trim).collect();
            let dir = fields.get(1).and_then(|s| s.parse::<u32>().ok());
            let stat = fields.get(2).and_then(|s| s.parse::<u32>().ok());
            let phone = extract_quoted_phone(rest);
            if dir == Some(1) {
                match stat {
                    Some(4 | 5) => return Some(CallSignal::Ringing { phone }),
                    Some(0) => return Some(CallSignal::Connected { phone }),
                    Some(6) => return Some(CallSignal::Ended { phone }),
                    _ => {}
                }
            }
        }
        if upper == "RING" || upper.starts_with("+CRING:") || upper.contains("\"RING\"") {
            return Some(CallSignal::Ringing { phone: None });
        }
        if upper == "NO CARRIER" || upper == "BUSY" || upper == "NO ANSWER" {
            return Some(CallSignal::Ended { phone: None });
        }
    }
    None
}

struct ActiveCall {
    started: Instant,
    phone: Option<String>,
    answered: bool,
    notify_id: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct PortSample {
    carrier: bool,
    speed_mbps: Option<u32>,
}

fn read_port(dev: &str) -> Option<PortSample> {
    let base = Path::new("/sys/class/net").join(dev);
    if !base.exists() {
        return None;
    }
    let oper = fs::read_to_string(base.join("operstate")).unwrap_or_default();
    let carrier = fs::read_to_string(base.join("carrier"))
        .ok()
        .is_some_and(|v| v.trim() == "1")
        && oper.trim() != "down";
    let speed_mbps = if carrier {
        fs::read_to_string(base.join("speed"))
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .filter(|&s| s > 0)
            .map(|s| s as u32)
    } else {
        None
    };
    Some(PortSample {
        carrier,
        speed_mbps,
    })
}

fn format_speed(mbps: Option<u32>) -> String {
    match mbps {
        Some(10000) => "10 Gbps".into(),
        Some(5000) => "5 Gbps".into(),
        Some(2500) => "2.5 Gbps".into(),
        Some(s) if s > 0 => format!("{s} Mbps"),
        _ => "自动协商".into(),
    }
}

fn port_label(dev: &str) -> &'static str {
    match dev {
        "wan" => "WAN 网口",
        "lan" => "LAN 网口",
        _ => "以太网口",
    }
}

fn scan_external_usb() -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Ok(entries) = fs::read_dir("/sys/bus/usb/devices") else {
        return map;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("usb") || name.contains(':') {
            continue;
        }
        let path = entry.path();
        if !path.join("idVendor").is_file() {
            continue;
        }
        let class = fs::read_to_string(path.join("bDeviceClass"))
            .unwrap_or_default()
            .trim()
            .to_owned();
        if class == "09" {
            continue;
        }
        let manufacturer = fs::read_to_string(path.join("manufacturer"))
            .unwrap_or_default()
            .trim()
            .to_owned();
        let product = fs::read_to_string(path.join("product"))
            .unwrap_or_default()
            .trim()
            .to_owned();
        let label = match (manufacturer.is_empty(), product.is_empty()) {
            (false, false) if !product.starts_with(&manufacturer) => {
                format!("{manufacturer} {product}")
            }
            (_, false) => product,
            (false, true) => manufacturer,
            (true, true) => format!("USB 外设 ({name})"),
        };
        map.insert(name, label);
    }
    map
}

fn cellular_data_up() -> bool {
    if let Some(online) = crate::radio_feed::connected(false) { return online; }
    for iface in ["modem5g", "modem5g_6"] {
        if let Ok(status) = call(&format!("network.interface.{iface}"), "status", json!({}))
            && status["up"] == true
        {
            return true;
        }
    }
    false
}

fn usb_uplink_up() -> bool {
    call("network.interface.sios_usb", "status", json!({})).is_ok_and(|status| status["up"] == true)
}

enum DaemonEvent {
    UbusLine(String),
    SmsInbox(Result<Value>),
}

fn spawn_ubus_subscriber(tx: mpsc::Sender<DaemonEvent>) {
    const TARGETS: &[&str] = &[
        "submonitor_call",
        "submonitor_ims",
        // SMS objects are subscribed by sios-radio-events without serializing PDUs.
        "ril.unsol.nw.voice",
    ];
    thread::spawn(move || {
        loop {
            let list_out = Command::new("ubus")
                .arg("list")
                .stdin(Stdio::null())
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
                .unwrap_or_default();
            let available: BTreeSet<&str> = list_out.lines().map(str::trim).collect();
            let active: Vec<&str> = TARGETS
                .iter()
                .copied()
                .filter(|obj| available.contains(obj))
                .collect();
            if active.is_empty() {
                thread::sleep(Duration::from_secs(5));
                continue;
            }
            // ubus drops subscriptions when the modem recreates its objects.
            // Periodically resolve their new IDs even while ubus itself stays up.
            let Ok(mut child) = Command::new("ubus")
                .args(["-t", "60", "subscribe"])
                .args(&active)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            else {
                thread::sleep(Duration::from_secs(5));
                continue;
            };
            if let Some(stdout) = child.stdout.take() {
                let reader = BufReader::new(stdout);
                for line in reader.lines().map_while(std::result::Result::ok) {
                    if !line.trim().is_empty() {
                        let _ = tx.send(DaemonEvent::UbusLine(line));
                        let _ = wake("wake");
                    }
                }
            }
            if !child.wait().is_ok_and(|status| status.success()) {
                thread::sleep(Duration::from_secs(3));
            }
        }
    });
}

#[derive(Default, PartialEq, Eq)]
struct SmsNetworkStatus {
    registration: Option<u8>,
    pdn_active: Option<bool>,
    sms_allowed: Option<bool>,
    registration_error: Option<u32>,
    pdn_error: Option<u32>,
}

fn sms_network_status() -> SmsNetworkStatus {
    let Ok(output) = Command::new("/usr/bin/timeout")
        .args(["-k", "1", "5", "/usr/libexec/air6-mipc-attach", "--sms_health"])
        .output() else { return SmsNetworkStatus::default(); };
    if !output.status.success() {
        return SmsNetworkStatus::default();
    }
    let state = String::from_utf8_lossy(&output.stdout);
    let value = |name: &str, max| -> Option<u32> {
        let code = state.lines().find_map(|line| line.strip_prefix(name))?.parse().ok()?;
        (code <= max).then_some(code)
    };
    SmsNetworkStatus {
        registration: value("IMS_REG_STATE=", 4).map(|code| code as u8),
        pdn_active: value("IMS_PDN_ACTIVE=", 1).map(|code| code == 1),
        sms_allowed: value("SMS_IMS_ALLOWED=", 1).map(|code| code == 1),
        registration_error: value("IMS_REG_ERROR=", u32::MAX).filter(|code| *code != 0),
        pdn_error: value("IMS_PDN_ERROR=", u32::MAX).filter(|code| *code != 0),
    }
}

fn sms_signature(msg: &Value) -> String {
    format!(
        "{}|{}|{}",
        msg["phone"].as_str().unwrap_or(""),
        msg["timestamp"].as_str().unwrap_or(""),
        msg["content"].as_str().unwrap_or("")
    )
}

fn inbox_messages(messages: &[Value]) -> Vec<(String, String, Vec<String>, Option<u64>)> {
    crate::air6_cellular::message_groups(messages).into_iter().filter_map(|parts| {
        let first = parts[0];
        if first["direction"] != "incoming" || parts.len() == 1 && first["concat"].is_array() {
            return None;
        }
        let content = parts.iter().filter_map(|part| part["content"].as_str()).collect::<String>();
        if content.is_empty() {
            return None;
        }
        let phone = first["phone"].as_str().unwrap_or("未知号码").to_owned();
        let signatures = parts.iter().map(|part| sms_signature(part)).collect();
        Some((phone, content, signatures, first["timestampMs"].as_u64()))
    }).collect()
}

fn collect_sms(inbox: &Value, settings: &NotifySettings) {
    let Some(messages) = inbox["messages"].as_array() else {
        return;
    };
    let messages = inbox_messages(messages);
    let _ = mutate_store(false, |store| {
        let initial = !store.sms_initialized && store.seen_sms.is_empty();
        store.sms_initialized = true;
        for (phone, content, signatures, received) in messages {
            let mut is_new = false;
            for signature in signatures {
                is_new |= store.remember_sms(signature);
            }
            let recent = received.is_some_and(|ms| now_ms().abs_diff(ms) <= 60000);
            if !is_new || (initial && !recent) || !settings.allows("sms") {
                continue;
            }
            let code = extract_verification_code(&content);
            let href = if phone == "未知号码" {
                "#internet/cellular/sms".to_owned()
            } else {
                format!(
                    "#internet/cellular/sms?thread={}",
                    url_encode_component(&phone)
                )
            };
            let title = if code.is_some() {
                format!("收到验证码短信 · {phone}")
            } else {
                format!("收到新短信 · {phone}")
            };
            store.push(NotifyItem {
                id: 0,
                category: "sms".into(),
                kind: "sms_incoming".into(),
                title,
                body: content,
                code,
                phone: Some(phone),
                href: Some(href),
                timestamp_ms: now_ms(),
                expires_at_ms: None,
                read: false,
                legacy_preview: false,
            });
        }
    });
}

fn handle_call_signal(
    signal: CallSignal,
    active_call: &mut Option<ActiveCall>,
    settings: &NotifySettings,
) {
    match signal {
        CallSignal::Ringing { phone } => {
            if let Some(call_state) = active_call.as_mut() {
                // Enrich existing ringing notification if caller ID arrived right after RING
                if call_state.phone.is_none()
                    && let Some(num) = phone
                {
                    call_state.phone = Some(num.clone());
                    if let Some(target_id) = call_state.notify_id {
                        let _ = mutate_store(false, |store| {
                            if let Some(item) =
                                store.items.iter_mut().find(|item| item.id == target_id)
                            {
                                item.title = format!("收到来电 · {num}");
                                item.body = format!("来电号码 {num} · 正在振铃");
                                item.phone = Some(num);
                                store.revision = store.revision.wrapping_add(1);
                            }
                        });
                    }
                }
                return;
            }
            let mut created_id = None;
            if settings.allows("call") {
                let label = phone.as_deref().unwrap_or("未知号码");
                let body = match phone.as_deref() {
                    Some(num) => format!("来电号码 {num} · 正在振铃"),
                    None => "检测到移动网络语音来电 · 正在振铃".into(),
                };
                if let Ok(id) = mutate_store(false, |store| {
                    store.push(NotifyItem {
                        id: 0,
                        category: "call".into(),
                        kind: "call_incoming".into(),
                        title: format!("收到来电 · {label}"),
                        body,
                        code: None,
                        phone: phone.clone(),
                        href: Some("#internet/cellular".into()),
                        timestamp_ms: now_ms(),
                        expires_at_ms: None,
                        read: false,
                        legacy_preview: false,
                    })
                }) {
                    created_id = Some(id);
                }
            }
            *active_call = Some(ActiveCall {
                started: Instant::now(),
                phone,
                answered: false,
                notify_id: created_id,
            });
        }
        CallSignal::Connected { phone } => {
            if let Some(call_state) = active_call.as_mut() {
                call_state.answered = true;
                if call_state.phone.is_none() {
                    call_state.phone = phone;
                }
            } else {
                *active_call = Some(ActiveCall {
                    started: Instant::now(),
                    phone,
                    answered: true,
                    notify_id: None,
                });
            }
        }
        CallSignal::Ended { phone } => {
            if let Some(call_state) = active_call.take()
                && let Some(id) = call_state.notify_id
            {
                let phone = call_state.phone.or(phone);
                let _ = mutate_store(false, |store| {
                    if let Some(item) = store.items.iter_mut().find(|item| item.id == id) {
                        finish_call(item, phone, call_state.answered, settings.allows("call"));
                        store.revision = store.revision.wrapping_add(1);
                    }
                });
            }
        }
    }
}

fn finish_call(item: &mut NotifyItem, phone: Option<String>, answered: bool, notify: bool) {
    let label = phone.as_deref().unwrap_or("未知号码");
    if answered {
        item.kind = "call_ended".into();
        item.title = format!("来电已结束 · {label}");
        item.body = "本次来电已接听，通话已结束。".into();
    } else {
        item.kind = "call_missed".into();
        item.title = format!("未接来电 · {label}");
        item.body = "本次来电未接听。".into();
        if notify {
            item.read = false;
        }
    }
    item.phone = phone;
}

fn query_clcc_signal() -> Option<CallSignal> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/lock/modem5g-at.lock")
        .ok()?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return None;
    }
    drop(lock);
    let out = Command::new("/usr/bin/timeout")
        .args(["3", "/usr/bin/modem5g-at", "AT+CLCC"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let reply = String::from_utf8_lossy(&out.stdout);
    if let Some(sig) = parse_call_text(&reply) {
        return Some(sig);
    }
    if reply.contains("OK") && !reply.contains("+CLCC:") {
        return Some(CallSignal::Ended { phone: None });
    }
    None
}

pub fn run() -> io::Result<()> {
    let _ = fs::remove_file(SOCKET);
    let socket = UnixDatagram::bind(SOCKET)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o600))?;

    // Ensure live state is warm from saved state on boot
    let _ = mutate_store(false, |_| {});

    events::spawn();
    let (tx, rx) = mpsc::channel::<DaemonEvent>();
    spawn_ubus_subscriber(tx.clone());

    let mut settings = read_settings();
    let mut prefs_mtime = fs::metadata(PREFS_FILE).and_then(|m| m.modified()).ok();

    // Hardware & network baselines (silent on daemon startup so boot never spams)
    let mut port_state: BTreeMap<&'static str, PortSample> = BTreeMap::new();
    let mut port_pending: BTreeMap<&'static str, (PortSample, Instant)> = BTreeMap::new();
    for dev in ["wan", "lan"] {
        if let Some(sample) = read_port(dev) {
            port_state.insert(dev, sample);
        }
    }

    let mut usb_devices = scan_external_usb();
    let mut usb_tether = usb_uplink_up();
    let mut cell_up = cellular_data_up();
    let mut last_radio_notice = None::<Instant>;
    let mut previous_fault = None;
    let mut cell_pending: Option<(bool, u8)> = None;
    let mut sim_ready = crate::air6::cached_radio()["simReady"].as_bool();
    let mut active_call: Option<ActiveCall> = None;

    // The modem inbox may take several seconds. Keep it off the event loop.
    let (sms_tx, sms_rx) = mpsc::sync_channel::<(bool, bool, Vec<u16>)>(1);
    let inbox_tx = tx.clone();
    thread::spawn(move || {
        let mut last_network_check = None;
        let mut last_network_status = None;
        let mut network_check_pending = true;
        while let Ok((reset, ims_changed, hints)) = sms_rx.recv() {
            network_check_pending |= ims_changed || reset;
            if inbox_tx
                .send(DaemonEvent::SmsInbox(crate::air6_cellular::sync_modem_cache_with_hints(&hints)))
                .is_err()
            {
                break;
            }
            let _ = wake("wake");
            let interval = Duration::from_secs(if network_check_pending { 10 } else { 300 });
            if last_network_check.is_none_or(|last: Instant| last.elapsed() >= interval) {
                let status = sms_network_status();
                network_check_pending = status.registration.is_none();
                if last_network_status.as_ref() != Some(&status) {
                    eprintln!("SMS network state: IMS registration={:?}, IMS PDN active={:?}, SMS over IMS allowed={:?}, registration error={:?}, PDN error={:?}",
                        status.registration, status.pdn_active, status.sms_allowed, status.registration_error, status.pdn_error);
                    last_network_status = Some(status);
                }
                last_network_check = Some(Instant::now());
            }
        }
    });
    let mut sms_in_flight = false;
    let mut sms_hints = BTreeMap::<u16, Instant>::new();
    let mut ims_changed = false;
    let mut sms_failures = 0u32;
    let mut reset_sms_network_check = false;
    let mut last_sms_poll = Instant::now();
    let mut urgent_sms_at = Some(Instant::now());
    let mut followup_sms_at: Option<Instant> = None;
    let mut last_checkpoint = Instant::now();

    let mut reboot_timer = crate::reboot_schedule::Timer::default();
    loop {
        reboot_timer.tick();
        let mtime = fs::metadata(PREFS_FILE).and_then(|m| m.modified()).ok();
        if mtime != prefs_mtime {
            settings = read_settings();
            prefs_mtime = mtime;
        }

        // Process queued ubus URC lines
        while let Ok(event) = rx.try_recv() {
            let line = match event {
                DaemonEvent::UbusLine(line) => line,
                DaemonEvent::SmsInbox(inbox) => {
                    sms_in_flight = false;
                    if let Ok(ref data) = inbox {
                        sms_hints.retain(|index, _| !crate::air6_cellular::has_notified_slot(data, &[*index]));
                        collect_sms(data, &settings);
                    }
                    if inbox.as_ref().is_ok_and(|data| data["unparsed"] == 0) {
                        sms_failures = 0;
                    } else {
                        sms_failures = (sms_failures + 1).min(4);
                        if sms_failures < 4 {
                            urgent_sms_at.get_or_insert(Instant::now() + Duration::from_secs(1 << sms_failures));
                        }
                    }
                    continue;
                }
            };
            if line.contains("submonitor_ims") {
                ims_changed = true;
                continue;
            }
            if line.contains("sms") || line.contains("pdu") || line.contains("+CMT") {
                urgent_sms_at = Some(Instant::now() + Duration::from_millis(650));
                followup_sms_at = Some(Instant::now() + Duration::from_millis(2800));
            }
            if let Some(sig) = parse_call_urc(&line) {
                let enriched = match sig {
                    CallSignal::Ringing { phone: None } => match query_clcc_signal() {
                        Some(CallSignal::Ringing { phone }) => CallSignal::Ringing { phone },
                        _ => CallSignal::Ringing { phone: None },
                    },
                    other => other,
                };
                handle_call_signal(enriched, &mut active_call, &settings);
            } else if !line.contains("sms")
                && !line.contains("pdu")
                && let Some(sig) = query_clcc_signal()
            {
                match (&active_call, &sig) {
                    (None, CallSignal::Ended { .. }) => {}
                    _ => handle_call_signal(sig, &mut active_call, &settings),
                }
            }
        }

        // Expire unanswered ringing calls into missed calls if hangup URC was missed
        if active_call
            .as_ref()
            .is_some_and(|c| !c.answered && c.started.elapsed() > CALL_RING_TIMEOUT)
        {
            handle_call_signal(
                CallSignal::Ended { phone: None },
                &mut active_call,
                &settings,
            );
        }

        // 1. Ethernet link & speed changes (debounced for auto-negotiation settle)
        for dev in ["wan", "lan"] {
            let Some(current) = read_port(dev) else {
                continue;
            };
            let prev = port_state.get(dev).copied();
            if Some(current) == prev {
                port_pending.remove(dev);
                continue;
            }
            match port_pending.get(dev).copied() {
                Some((cand, since)) if cand == current => {
                    if since.elapsed() >= PORT_SETTLE {
                        port_pending.remove(dev);
                        port_state.insert(dev, current);
                        if let Some(old) = prev
                            && settings.allows("wired")
                        {
                            let name = port_label(dev);
                            let item = if !old.carrier && current.carrier {
                                Some(NotifyItem {
                                    id: 0,
                                    category: "wired".into(),
                                    kind: "port_up".into(),
                                    title: format!("{name}已接入网线"),
                                    body: format!(
                                        "物理链路已连通 · 协商速率 {}",
                                        format_speed(current.speed_mbps)
                                    ),
                                    code: None,
                                    phone: None,
                                    href: Some("#devices/ports".into()),
                                    timestamp_ms: now_ms(),
                                    expires_at_ms: None,
                                    read: false,
                                    legacy_preview: false,
                                })
                            } else if old.carrier && !current.carrier {
                                Some(NotifyItem {
                                    id: 0,
                                    category: "wired".into(),
                                    kind: "port_down".into(),
                                    title: format!("{name}网线已拔出"),
                                    body: "物理链路已断开连接".into(),
                                    code: None,
                                    phone: None,
                                    href: Some("#devices/ports".into()),
                                    timestamp_ms: now_ms(),
                                    expires_at_ms: None,
                                    read: false,
                                    legacy_preview: false,
                                })
                            } else if old.speed_mbps != current.speed_mbps
                                && current.speed_mbps.is_some()
                            {
                                Some(NotifyItem {
                                    id: 0,
                                    category: "wired".into(),
                                    kind: "port_speed".into(),
                                    title: format!("{name}速率变化"),
                                    body: format!(
                                        "协商速率更新为 {}",
                                        format_speed(current.speed_mbps)
                                    ),
                                    code: None,
                                    phone: None,
                                    href: Some("#devices/ports".into()),
                                    timestamp_ms: now_ms(),
                                    expires_at_ms: None,
                                    read: false,
                                    legacy_preview: false,
                                })
                            } else {
                                None
                            };
                            if let Some(notif) = item {
                                let _ = mutate_store(false, |store| {
                                    store.push(notif);
                                });
                            }
                        }
                    }
                }
                _ => {
                    port_pending.insert(dev, (current, Instant::now()));
                }
            }
        }

        // 2. External USB device & USB tethering state changes
        let next_usb = scan_external_usb();
        if next_usb != usb_devices {
            if settings.allows("usb") {
                for (id, label) in &next_usb {
                    if !usb_devices.contains_key(id) {
                        let _ = mutate_store(false, |store| {
                            store.push(NotifyItem {
                                id: 0,
                                category: "usb".into(),
                                kind: "usb_attached".into(),
                                title: "USB 设备已接入".into(),
                                body: format!("{label} 已连接至路由器"),
                                code: None,
                                phone: None,
                                href: Some("#system/usb".into()),
                                timestamp_ms: now_ms(),
                                expires_at_ms: None,
                                read: false,
                                legacy_preview: false,
                            });
                        });
                    }
                }
                for (id, label) in &usb_devices {
                    if !next_usb.contains_key(id) {
                        let _ = mutate_store(false, |store| {
                            store.push(NotifyItem {
                                id: 0,
                                category: "usb".into(),
                                kind: "usb_detached".into(),
                                title: "USB 设备已拔出".into(),
                                body: format!("{label} 已断开连接"),
                                code: None,
                                phone: None,
                                href: Some("#system/usb".into()),
                                timestamp_ms: now_ms(),
                                expires_at_ms: None,
                                read: false,
                                legacy_preview: false,
                            });
                        });
                    }
                }
            }
            usb_devices = next_usb;
        }

        let next_tether = usb_uplink_up();
        if next_tether != usb_tether {
            usb_tether = next_tether;
            if settings.allows("usb") {
                let _ = mutate_store(false, |store| {
                    store.push(NotifyItem {
                        id: 0,
                        category: "usb".into(),
                        kind: "usb_link".into(),
                        title: if next_tether {
                            "USB 上联网络已连接".into()
                        } else {
                            "USB 上联网络已断开".into()
                        },
                        body: if next_tether {
                            "外部 USB 共享网络已就绪".into()
                        } else {
                            "外部 USB 共享网络已停止".into()
                        },
                        code: None,
                        phone: None,
                        href: Some("#system/usb".into()),
                        timestamp_ms: now_ms(),
                        expires_at_ms: None,
                        read: false,
                        legacy_preview: false,
                    });
                });
            }
        }

        // 3. Cellular data & SIM status transitions
        let next_cell = cellular_data_up();
        if next_cell != cell_up {
            match cell_pending {
                Some((cand, count)) if cand == next_cell && count >= 1 => {
                    cell_pending = None;
                    cell_up = next_cell;
                    if settings.allows("network") {
                        let radio = crate::air6::cached_radio();
                        let rat = radio["networkGeneration"].as_str().unwrap_or("蜂窝");
                        let _ = mutate_store(false, |store| {
                            store.push(NotifyItem {
                                id: 0,
                                category: "network".into(),
                                kind: if next_cell {
                                    "cellular_up".into()
                                } else {
                                    "cellular_down".into()
                                },
                                title: if next_cell {
                                    "蜂窝移动网络已连接".into()
                                } else {
                                    "蜂窝移动网络已断开".into()
                                },
                                body: if next_cell {
                                    format!("{rat} 数据通道已恢复在线")
                                } else {
                                    "移动数据连接已中断，系统将自动尝试重连".into()
                                },
                                code: None,
                                phone: None,
                                href: Some("#internet/cellular".into()),
                                timestamp_ms: now_ms(),
                                expires_at_ms: None,
                                read: false,
                                legacy_preview: false,
                            });
                        });
                    }
                }
                _ => cell_pending = Some((next_cell, 1)),
            }
        } else {
            cell_pending = None;
        }

        let shared = crate::air6::cached_radio();
        let next_sim = shared["simReady"].as_bool();
        let d = &shared["diagnostic"];
        let reject = &d["live"]["enwrejac"];
        let faults = &d["access"];
        if let (Some(nr), Some(lte)) = (faults["nr"]["linkFail"].as_u64(), faults["lte"]["linkFail"].as_u64()) {
            let code = ["auth","core","attach","registration","service","esm"].iter()
                .find_map(|key| reject[*key].as_u64().filter(|x| (1..255).contains(x)).map(|x| (*key,x)));
            if let Some((old_nr,old_lte,old_code)) = previous_fault
                && settings.allows("network")
                && last_radio_notice.is_none_or(|t| t.elapsed() >= Duration::from_secs(300))
            {
                let message = if let Some((key,n)) = code.filter(|_| code != old_code) {
                    let label = match key { "auth"=>"鉴权","core"=>"核心网","attach"=>"接入","registration"=>"注册更新","service"=>"服务",_=>"LTE 会话" };
                    Some(format!("模组报告{label}拒绝，原因码 {n}。"))
                } else if nr > old_nr || lte > old_lte {
                    Some(format!("新增无线链路故障，5G {} 次，LTE {} 次。请查看信号与服务小区。",nr.saturating_sub(old_nr),lte.saturating_sub(old_lte)))
                } else { None };
                if let Some(body) = message {
                    last_radio_notice = Some(Instant::now());
                    let _ = mutate_store(false, |store| {
                        store.push(NotifyItem {
                            id:0, category:"network".into(), kind:"cellular_radio_event".into(),
                            title:"蜂窝无线链路提醒".into(), body, code:None, phone:None,
                            href:Some("#internet/cellular/signal".into()), timestamp_ms:now_ms(),
                            expires_at_ms:None, read:false, legacy_preview:false,
                        });
                    });
                }
            }
            previous_fault = Some((nr,lte,code));
        }
        if let (Some(prev_sim), Some(curr_sim)) = (sim_ready, next_sim)
            && prev_sim != curr_sim
        {
            sim_ready = Some(curr_sim);
            if curr_sim {
                reset_sms_network_check = true;
                urgent_sms_at = Some(Instant::now());
                followup_sms_at = Some(Instant::now() + Duration::from_secs(4));
            }
            if settings.allows("network") {
                let _ = mutate_store(false, |store| {
                    store.push(NotifyItem {
                        id: 0,
                        category: "network".into(),
                        kind: "sim_state".into(),
                        title: if curr_sim {
                            "SIM 卡已就绪".into()
                        } else {
                            "SIM 卡状态异常或已移除".into()
                        },
                        body: if curr_sim {
                            "模组已成功识别 SIM 卡".into()
                        } else {
                            "未检测到可用 SIM 卡，请检查卡槽状态".into()
                        },
                        code: None,
                        phone: None,
                        href: Some("#internet/cellular/signal".into()),
                        timestamp_ms: now_ms(),
                        expires_at_ms: None,
                        read: false,
                        legacy_preview: false,
                    });
                });
            }
        } else if sim_ready.is_none() && next_sim.is_some() {
            sim_ready = next_sim;
        }

        // 4. Incoming SMS check (immediate on URC wakeup + periodic fallback)
        let now = Instant::now();
        let due_urgent = urgent_sms_at.is_some_and(|t| now >= t);
        let due_followup = followup_sms_at.is_some_and(|t| now >= t);
        if !sms_in_flight
            && (due_urgent
                || due_followup
                || now.duration_since(last_sms_poll) >= SMS_POLL_INTERVAL)
        {
            if due_urgent {
                urgent_sms_at = None;
            }
            if due_followup {
                followup_sms_at = None;
            }
            last_sms_poll = now;
            sms_hints.retain(|_, expires_at| *expires_at > now);
            let hints: Vec<u16> = sms_hints.keys().copied().collect();
            sms_in_flight = sms_tx.try_send((reset_sms_network_check, ims_changed, hints)).is_ok();
            if sms_in_flight {
                reset_sms_network_check = false;
                ims_changed = false;
                if due_followup && !sms_hints.is_empty() {
                    followup_sms_at.get_or_insert(now + Duration::from_secs(3));
                }
            }
        }

        // Periodic checkpoint to flash (/etc) if state exists
        if now.duration_since(last_checkpoint) >= SAVE_INTERVAL {
            last_checkpoint = now;
            let _ = mutate_store(true, |_| {});
        }

        let mut wait = TICK_INTERVAL;
        if !sms_in_flight {
            for next_at in [urgent_sms_at, followup_sms_at].into_iter().flatten() {
                wait = wait.min(next_at.saturating_duration_since(Instant::now()));
            }
        }
        if !port_pending.is_empty() {
            wait = wait.min(Duration::from_millis(450));
        }
        socket.set_read_timeout(Some(wait.max(Duration::from_millis(40))))?;
        let mut buf = [0u8; 32];
        match socket.recv(&mut buf) {
            Ok(len) => {
                let msg = String::from_utf8_lossy(&buf[..len]);
                match msg.trim() {
                    "synced" => {
                        urgent_sms_at.get_or_insert(Instant::now());
                    }
                    notice if notice == "sms" || notice.starts_with("sms-index ") => {
                        if let Some(index) = notice.strip_prefix("sms-index ").and_then(|index| index.parse().ok())
                        {
                            let now = Instant::now();
                            sms_hints.retain(|_, expires_at| *expires_at > now);
                            if sms_hints.len() < 8 || sms_hints.contains_key(&index) {
                                sms_hints.insert(index, now + SMS_INDEX_RETRY_WINDOW);
                            }
                        }
                        let due = Instant::now() + Duration::from_millis(500);
                        urgent_sms_at = Some(urgent_sms_at.map_or(due, |t| t.min(due)));
                        followup_sms_at = Some(Instant::now() + Duration::from_millis(2500));
                    }
                    "config" => {
                        settings = read_settings();
                        prefs_mtime = fs::metadata(PREFS_FILE).and_then(|m| m.modified()).ok();
                    }
                    _ => {}
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_only_legacy_preview_records_and_preserves_the_cursor() {
        let mut store: Store = serde_json::from_value(json!({
            "nextId": 0, "revision": 10, "items": [
                {"id": 42, "category": "sms", "kind": "sms_incoming",
                 "title": "preview", "body": "", "timestampMs": 2, "read": false, "test": true},
                {"id": 41, "category": "sms", "kind": "sms_incoming",
                 "title": "real", "body": "", "timestampMs": 1, "read": true}
            ]
        }))
        .unwrap();
        store.remove_legacy_previews();
        store.remove_legacy_previews();
        assert_eq!(store.items.len(), 1);
        assert_eq!(store.items[0].id, 41);
        assert!(store.items[0].read);
        assert_eq!(store.latest_id(), 42);
        assert_eq!(store.revision, 11);
        assert_eq!(store.unread_count(), 0);
    }

    #[test]
    fn assembles_multipart_sms_in_order_without_merging_standalone_messages() {
        let messages = [
            json!({"phone":"12345","direction":"incoming","content":"319","concat":[7,2,2]}),
            json!({"phone":"12345","direction":"incoming","content":"余额查询"}),
            json!({"phone":"12345","direction":"incoming","content":"验证码 602","concat":[7,2,1]}),
        ];
        assert_eq!(inbox_messages(&messages[..2]).len(), 1);
        let combined = inbox_messages(&messages);
        assert_eq!(combined[0].1, "余额查询");
        assert_eq!(
            extract_verification_code(&combined[1].1).as_deref(),
            Some("602319")
        );
    }

    #[test]
    fn refreshes_updated_or_cleared_history_and_keeps_the_cursor() {
        let mut store = Store {
            next_id: 42,
            revision: 9,
            ..Store::default()
        };
        let requested = json!({"latest_id": "42", "revision": "9"});
        let unchanged = status_snapshot(NotifySettings::default(), &store, &requested);
        assert!(unchanged.get("items").is_none());
        store.revision += 1;
        let cleared = status_snapshot(NotifySettings::default(), &store, &requested);
        assert_eq!(cleared["items"], json!([]));
        assert_eq!(cleared["latestId"], 42);
    }

    #[test]
    fn extracts_verification_codes_accurately_across_languages() {
        assert_eq!(
            extract_verification_code("【阿里云】验证码 482910，用于手机验证，5分钟内有效。")
                .as_deref(),
            Some("482910")
        );
        assert_eq!(
            extract_verification_code("【招商银行】您的动态码为8392，切勿向他人泄露（尾号9812）。")
                .as_deref(),
            Some("8392")
        );
        assert_eq!(
            extract_verification_code("SoftBank 認証番号：710492 有効期限は10分間です。")
                .as_deref(),
            Some("710492")
        );
        assert_eq!(
            extract_verification_code("[PayPay] 確認コード: 3948 (有効期限 2026/12/03 14:30)")
                .as_deref(),
            Some("3948")
        );
        assert_eq!(
            extract_verification_code("Your Google verification code is G-592041.").as_deref(),
            Some("592041")
        );
        assert_eq!(
            extract_verification_code("881920 is your GitHub authentication code.").as_deref(),
            Some("881920")
        );
        assert_eq!(
            extract_verification_code("881920 is your verification code.").as_deref(),
            Some("881920")
        );
        // Normal non-OTP messages must return None
        assert_eq!(
            extract_verification_code("您好，您尾号 8899 的套餐本月已使用 1024 MB 流量。"),
            None
        );
    }

    #[test]
    fn parses_mtk_and_3gpp_call_urcs() {
        assert_eq!(
            parse_call_urc("+CLIP: \"09012345678\",129,\"\",0,\"\",0"),
            Some(CallSignal::Ringing {
                phone: Some("09012345678".into())
            })
        );
        assert_eq!(
            parse_call_urc("+ECPI: 1,0,0,0,1,20,\"+819012345678\",145,\"\""),
            Some(CallSignal::Ringing {
                phone: Some("+819012345678".into())
            })
        );
        assert_eq!(
            parse_call_urc("+ECPI: 1,133,0,0,1,20,\"+819012345678\",145,\"\""),
            Some(CallSignal::Ended {
                phone: Some("+819012345678".into())
            })
        );
        assert_eq!(
            parse_call_urc(r#"{"call":{"state":"disconnected","phone":"09012345678"}}"#),
            Some(CallSignal::Ended {
                phone: Some("09012345678".into())
            })
        );
        assert_eq!(
            parse_call_urc("{\"urc\":\"RING\"}"),
            Some(CallSignal::Ringing { phone: None })
        );
    }

    #[test]
    fn parses_uci_notification_settings() {
        let sample = "
config hardware 'settings'
\toption front 'lights'
\toption notify_enabled '1'
\toption notify_popup '0'
\toption notify_duration '5'
\toption notify_sms '1'
\toption notify_call '0'
";
        let parsed = parse_uci_settings(sample);
        assert!(parsed.enabled);
        assert!(!parsed.popup_enabled);
        assert_eq!(parsed.auto_close_seconds, 5);
        assert!(parsed.categories.sms);
        assert!(!parsed.categories.call);
        assert!(parsed.categories.wired);
    }
}
