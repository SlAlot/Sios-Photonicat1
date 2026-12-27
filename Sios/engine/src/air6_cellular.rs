//! SoftBank AIR6 manual AT diagnostics and native SMS.
#[cfg(unix)]
mod sms_inbox;
use crate::platform::{Error, Result, access, call};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    process::{Command, Stdio},
};

const AT: &str = "/usr/bin/modem5g-at";
const SMS: &str = "/usr/bin/air6-native-sms";
const MODEM: &str = "air6";
#[cfg(unix)]
const SMS_LOCK: &str = "/var/lock/sios-air6-sms.lock";
#[cfg(unix)]
const LIVE_SMS_CACHE: &str = "/run/sios-air6-sms.json";
#[cfg(unix)]
const SAVED_OUTBOX: &str = "/etc/sios-air6-sms.json";
const MAX_OUTBOX: usize = 150;
#[cfg(unix)]
const INBOX_LOCK: &str = "/var/lock/sios-air6-inbox.lock";

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveSmsCache {
    #[serde(default)]
    sim: String,
    #[serde(default)]
    storage_full: Option<bool>,
    updated_ms: u64,
    unparsed: usize,
    messages: Vec<Value>,
}

#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboxStore {
    next_seq: u64,
    records: Vec<OutboxRecord>,
}

#[derive(Clone, Debug, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OutboxRecord {
    id: String,
    phone: String,
    content: String,
    timestamp: String,
    timestamp_ms: u64,
    segments: usize,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn format_beijing_iso8601(ms: u64) -> String {
    let total_secs = (ms / 1000) as i64 + 8 * 3600;
    let days = total_secs.div_euclid(86_400);
    let day_secs = total_secs.rem_euclid(86_400);
    let hour = day_secs / 3600;
    let minute = (day_secs % 3600) / 60;
    let second = day_secs % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}+08:00")
}

impl OutboxRecord {
    fn to_message_value(&self) -> Value {
        json!({
            "id": self.id,
            "ids": [self.id],
            "box": "outbox",
            "direction": "outgoing",
            "phone": self.phone,
            "content": self.content,
            "timestamp": self.timestamp,
            "timestampMs": self.timestamp_ms,
            "segments": self.segments,
        })
    }
}

#[cfg(unix)]
fn sms_lock() -> Result<std::fs::File> {
    lock_path(SMS_LOCK)
}

#[cfg(unix)]
pub(crate) fn lock_path(path: &str) -> Result<std::fs::File> {
    use std::os::{fd::AsRawFd, unix::fs::OpenOptionsExt};
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(|_| Error::unavailable("短信状态锁"))?;
    for attempt in 0..=20 {
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            break;
        }
        if attempt == 20 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::WouldBlock {
            return Err(Error::new("busy", "短信正在同步，请稍后重试。"));
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    Ok(file)
}

fn write_json_atomic<T: serde::Serialize>(path: &std::path::Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|_| Error::unavailable("短信缓存写入"))?
    };
    #[cfg(not(unix))]
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)
        .map_err(|_| Error::unavailable("短信缓存写入"))?;
    if serde_json::to_writer(&mut file, value).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::unavailable("短信缓存编码"));
    }
    let durable = path.starts_with("/etc");
    if durable && file.sync_all().is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(Error::unavailable("短信缓存落盘"));
    }
    drop(file);
    std::fs::rename(&tmp, path).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        Error::unavailable("短信缓存更新")
    })?;
    #[cfg(unix)]
    if durable && let Some(parent) = path.parent() {
        std::fs::File::open(parent).and_then(|dir| dir.sync_all())
            .map_err(|_| Error::unavailable("短信存档落盘"))?;
    }
    Ok(())
}

fn read_json_opt<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Option<T> {
    let bytes = std::fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn append_outbox_at(path: &std::path::Path, phone: &str, content: &str, segments: usize, ms: u64) -> Result<OutboxRecord> {
    let mut store: OutboxStore = read_json_opt(path).unwrap_or_default();
    store.next_seq = store.next_seq.wrapping_add(1).max(1);
    let record = OutboxRecord {
        id: format!("out-{ms}-{}", store.next_seq),
        phone: phone.trim().to_owned(),
        content: content.to_owned(),
        timestamp: format_beijing_iso8601(ms),
        timestamp_ms: ms,
        segments: segments.max(1),
    };
    store.records.push(record.clone());
    if store.records.len() > MAX_OUTBOX {
        let drop_n = store.records.len() - MAX_OUTBOX;
        store.records.drain(0..drop_n);
    }
    write_json_atomic(path, &store)?;
    Ok(record)
}

fn delete_outbox_at(path: &std::path::Path, targets: &BTreeSet<String>) -> Result<Vec<String>> {
    let mut store: OutboxStore = read_json_opt(path).unwrap_or_default();
    let mut removed = Vec::new();
    store.records.retain(|rec| {
        if targets.contains(&rec.id) {
            removed.push(rec.id.clone());
            false
        } else {
            true
        }
    });
    if !removed.is_empty() {
        write_json_atomic(path, &store)?;
    }
    Ok(removed)
}

fn merge_cached_and_outbox(cache: &LiveSmsCache, outbox: &OutboxStore) -> Value {
    let mut messages = cache.messages.clone();
    for rec in &outbox.records {
        messages.push(rec.to_message_value());
    }
    json!({
        "loaded": true,
        "stale": false,
        "updatedMs": cache.updated_ms,
        "unparsed": cache.unparsed,
        "storageFull": cache.storage_full,
        "messages": messages,
    })
}

pub fn at_available() -> bool {
    std::path::Path::new(AT).is_file()
}

pub fn sms_available() -> bool {
    #[cfg(unix)]
    { std::path::Path::new(SMS).is_file() && std::path::Path::new(sms_inbox::HELPER).is_file() }
    #[cfg(not(unix))]
    { false }
}

fn modem(args: &Value, field: &str) -> Result<()> {
    if args[field] != MODEM {
        return Err(Error::new("modem_unavailable", "请选择 AIR6 内置模组。"));
    }
    Ok(())
}

pub(crate) fn modem_initializing() -> bool {
    let low_uptime = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok())
        .is_some_and(|uptime| uptime < 150.0);
    if !low_uptime {
        return false;
    }
    let state_ready = std::fs::read_to_string("/tmp/air6-modem-chain-status.state")
        .ok()
        .is_some_and(|s| s.lines().any(|l| l.starts_with("UPDATED=") && l.len() > 8));
    let atcid_ready = std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], 17171)),
        std::time::Duration::from_millis(80),
    )
    .is_ok();
    !(state_ready && atcid_ready)
}

fn at_failure(output: &std::process::Output) -> Error {
    let reply = String::from_utf8_lossy(&output.stdout);
    match output.status.code() {
        Some(7)
            if reply.lines().any(|line| {
                line.trim().starts_with("+CMS ERROR:")
                    || line.trim().starts_with("+CME ERROR:")
                    || line.trim() == "ERROR"
            }) =>
        {
            Error::new("rejected", "模组拒绝了该请求。")
        }
        _ if modem_initializing() => Error::new(
            "initializing",
            "模组正在初始化（开机后约需 1～2 分钟），请稍候再试。",
        ),
        Some(75) => Error::new("busy", "模组通道正在被其他任务使用，请稍后重试。"),
        _ => Error::unavailable("AIR6 AT 响应"),
    }
}

/// Manual AT commands: wait longer for the shared channel, ignore the breaker left by
/// background probes, and retry a busy channel a few times before giving up.
pub(crate) fn transact(command: &str) -> Result<String> {
    let mut failure = None;
    for attempt in 0..3 {
        let output = Command::new("/usr/bin/timeout")
            .args(["-k", "1", "12", AT, command])
            .env("MODEM5G_AT_FORCE", "1")
            .env("MODEM5G_AT_LOCK_WAIT_MS", "3000")
            .output()
            .map_err(|_| Error::unavailable("AIR6 AT 通道"))?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
        }
        let busy = output.status.code() == Some(75);
        failure = Some(at_failure(&output));
        if !busy || attempt == 2 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Err(failure.unwrap_or_else(|| Error::unavailable("AIR6 AT 响应")))
}

fn query(command: &str) -> bool {
    matches!(
        command,
        "AT" | "ATI"
            | "AT+CSQ"
            | "AT+CESQ"
            | "AT+CEREG?"
            | "AT+CREG?"
            | "AT+CGREG?"
            | "AT+COPS?"
            | "AT+CGDCONT?"
            | "AT+CGCONTRDP"
            | "AT+CGATT?"
            | "AT+C5GREG?"
            | "AT+CPIN?"
            | "AT+CGMI"
            | "AT+CGMM"
            | "AT+CGMR"
            | "AT+ECELL"
            | "AT+CMEE?"
            | "AT+CGSN"
            | "AT+CFUN?"
            | "AT+CGACT?"
            | "AT+CEER"
    )
}

pub fn at(args: &Value) -> Result<Value> {
    modem(args, "section")?;
    let command = crate::string(args, "command")?.trim().to_ascii_uppercase();
    if !query(&command) {
        return Err(Error::new(
            "invalid_input",
            "请选择 AIR6 支持的只读查询，例如 AT+CESQ 或 AT+ECELL。",
        ));
    }
    Ok(json!({"response":transact(&command)?}))
}

const AT_SETTINGS: &str = "sios_air6_at";
const AT_TICKET: &str = "sios_air6_at_ticket";

fn session_values(session: &str) -> Result<Value> {
    Ok(call(
        "session",
        "get",
        json!({"ubus_rpc_session":session,"keys":[AT_SETTINGS,AT_TICKET]}),
    )?["values"]
        .clone())
}

fn save_session(session: &str, values: Value) -> Result<()> {
    call(
        "session",
        "set",
        json!({"ubus_rpc_session":session,"values":values}),
    )?;
    Ok(())
}

pub fn at_settings(session: &str) -> Result<Value> {
    access(session, "modem_at")?;
    let initializing = modem_initializing();
    Ok(json!({
        "allowUnsafeAt": session_values(session)?[AT_SETTINGS] == true,
        "initializing": initializing,
        "transport": "ubus+atcid",
    }))
}

fn at_command(input: &str) -> Result<(&str, bool)> {
    let command = input.trim();
    let canonical = command.to_ascii_uppercase();
    let read_only = query(&canonical);
    if read_only
        || canonical.starts_with("AT+")
            && (4..=192).contains(&command.len())
            && command
                .bytes()
                .all(|b| (0x20..=0x7e).contains(&b) && b != b';')
            && !["AT+CMGS", "AT+CMGW", "AT+CMGC", "AT+QISEND", "AT+QSSLSEND"]
                .iter()
                .any(|prefix| canonical.starts_with(prefix))
    {
        return Ok((command, read_only));
    }
    Err(Error::new(
        "invalid_input",
        "请输入一条完整的 AT 指令。交互式指令请使用对应功能页面。",
    ))
}

fn imei_repair_argument(command: &str) -> Option<&str> {
    let (name, arguments) = command.split_once('=')?;
    if !name.trim().eq_ignore_ascii_case("AT+EGMR") {
        return None;
    }
    let mut fields = arguments.splitn(3, ',');
    if fields.next()?.trim() != "1" || fields.next()?.trim() != "7" {
        return None;
    }
    Some(fields.next().unwrap_or_default().trim())
}

#[test]
fn imei_write_uses_configurable_at_rules() {
    for input in [r#"AT+EGMR=1,7,"00000000000000""#,r#"at+egmr=1,7,"000000000000001""#] {
        let (command, read_only) = at_command(input).unwrap();
        assert_eq!(command, input);
        assert!(!read_only);
        assert!(imei_repair_argument(command).is_some());
    }
    assert!(at_command("AT+EGMR=1,7,0;AT+CGSN").is_err());
    assert!(at_command("AT+EGMR=1,7,0\rAT+CGSN").is_err());
    assert!(imei_repair_argument("AT+EGMR=0,7").is_none());
}

pub(crate) fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    use std::io::Read;
    let mut bytes = [0; N];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|_| Error::unavailable("设备随机数"))?;
    Ok(bytes)
}

pub fn at_control(session: &str, args: &Value) -> Result<Value> {
    access(session, "modem_at")?;
    let method = crate::string(args, "method")?;
    let values: Value = serde_json::from_str(crate::string(args, "payload")?)
        .map_err(|_| Error::new("invalid_input", "AT 参数无效。"))?;
    // Serialize ticket consumption so concurrent RPCs cannot execute it twice.
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/lock/sios-air6-at-confirm.lock")
        .map_err(|_| Error::unavailable("AT 确认锁"))?;
    use std::os::fd::AsRawFd;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(Error::new("busy", "另一条 AT 请求正在确认，请稍后重试。"));
    }
    let state = session_values(session)?;
    if method == "configure" {
        let enabled = values["enabled"]
            .as_bool()
            .ok_or_else(|| Error::new("invalid_input", "请选择 AT 权限。"))?;
        save_session(session, json!({AT_SETTINGS:enabled,AT_TICKET:null}))?;
        return Ok(json!({"allowUnsafeAt":enabled}));
    }
    modem(&values, "modem")?;
    let (command, read_only) = at_command(crate::string(&values, "command")?)?;
    if !read_only && state[AT_SETTINGS] != true {
        return Err(Error::new("denied", "请先启用本次登录的配置型 AT 权限。"));
    }
    let repair_imei = imei_repair_argument(command);
    if method == "at_prepare" {
        let token: String = random_bytes::<16>()?
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        save_session(
            session,
            json!({AT_TICKET:{"command":command,"token":token,"expires":crate::config::uptime()+90}}),
        )?;
        let warning = if repair_imei.is_some() {
            "这条指令会尝试写入模组 IMEI，可能影响蜂窝网络注册。请确认指令内容。"
        } else {
            "此指令可能更改模组设置或中断蜂窝连接。"
        };
        return Ok(json!({
            "readOnly": read_only, "confirmation": token, "warning": warning,
            "repairImei": repair_imei.is_some(),
        }));
    }
    let ticket = &state[AT_TICKET];
    if method != "at_execute"
        || ticket["command"] != command
        || ticket["token"] != crate::string(&values, "confirmation")?
        || ticket["expires"]
            .as_u64()
            .is_none_or(|expiry| expiry <= crate::config::uptime())
    {
        return Err(Error::new("invalid_input", "AT 确认已失效，请重新确认。"));
    }
    save_session(session, json!({AT_TICKET:null}))?;
    drop(lock);
    Ok(json!({"response":transact(command)?}))
}

fn decode_inbox(reply: &str) -> Option<Value> {
    let mut lines = reply.lines();
    let total: usize = lines.next()?.strip_prefix("TOTAL ")?.parse().ok()?;
    let mut messages = Vec::new();
    let mut seen = BTreeSet::new();
    for line in lines {
        if messages.len() == total {
            break;
        }
        let Some((id, hex)) = line.strip_prefix("PDU ").and_then(|line| line.split_once(' ')) else {
            continue;
        };
        let Some(id) = id.parse::<u16>().ok().map(u32::from) else {
            continue;
        };
        if hex.len() <= 512 && let Some(mut message) = unpack(id, hex)
            && seen.insert(id)
        {
            message["_pdu"] = hex.to_ascii_uppercase().into();
            messages.push(message);
        }
    }
    let unparsed = total - messages.len();
    Some(json!({"loaded":true,"stale":false,"messages":messages,"unparsed":unparsed}))
}

fn wants_refresh(args: &Value) -> bool {
    for key in ["refresh", "force"] {
        if args[key] == true || matches!(args[key].as_str(), Some("1" | "true")) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
pub(crate) fn sync_modem_cache() -> Result<Value> {
    sync_modem_cache_with_hints(&[])
}

#[cfg(unix)]
pub(crate) fn sync_modem_cache_with_hints(hints: &[u16]) -> Result<Value> {
    let _guard = lock_path(INBOX_LOCK)?;
    let mut snapshot = sms_inbox::Snapshot::read(hints)?;
    let path = std::path::Path::new(LIVE_SMS_CACHE);
    let previous = read_json_opt::<LiveSmsCache>(path);
    let assembled = assembled_inbox(snapshot.raw.clone());
    let unparsed = assembled["unparsed"].as_u64().unwrap_or(0) as usize;
    let mut messages = assembled["messages"].as_array().cloned().unwrap_or_default();
    if unparsed != 0 && let Some(old) = previous.as_ref().filter(|old| old.sim == snapshot.sim) {
        let ids: BTreeSet<_> = messages.iter().flat_map(|msg| msg["ids"].as_array().into_iter().flatten())
            .filter_map(Value::as_u64).collect();
        messages.extend(old.messages.iter().filter(|msg| {
            msg["ids"].as_array().is_some_and(|parts| parts.iter().all(|id| {
                id.as_u64().is_some_and(|id| !ids.contains(&id))
            }))
        }).cloned());
    }
    let cache = LiveSmsCache {
        updated_ms: now_ms(), sim: snapshot.sim, storage_full: snapshot.storage_full, unparsed, messages,
    };
    if previous.as_ref().is_none_or(|old| old.sim != cache.sim || old.messages != cache.messages
        || old.unparsed != cache.unparsed || old.storage_full != cache.storage_full
        || cache.updated_ms.abs_diff(old.updated_ms) >= 60_000) {
        write_json_atomic(path, &cache)?;
    }
    for msg in snapshot.raw["messages"].as_array_mut().into_iter().flatten() {
        if let Some(fields) = msg.as_object_mut() {
            fields.remove("_pdu");
            fields.remove("_delete");
        }
    }
    Ok(snapshot.raw)
}

#[cfg(unix)]
pub fn refresh(args: &Value) -> Result<Value> {
    if args["modem"] == MODEM {
        modem(args, "modem")?;
    } else if args["section"] == MODEM {
        modem(args, "section")?;
    } else if let Some(payload_str) = args["payload"].as_str() {
        let parsed: Value = serde_json::from_str(payload_str)
            .map_err(|_| Error::new("invalid_input", "刷新参数无效。"))?;
        modem(&parsed, "modem")?;
    } else {
        return Err(Error::new("modem_unavailable", "请选择 AIR6 内置模组。"));
    }
    let _ = sync_modem_cache()?;
    let _ = crate::air6_notify::wake("synced");
    Ok(json!({"refreshed": true}))
}

#[cfg(unix)]
pub(crate) fn sms_revision() -> Option<u64> {
    std::fs::metadata(LIVE_SMS_CACHE).ok()?.modified().ok()?
        .duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

pub fn inbox(args: &Value, field: &str) -> Result<Value> {
    modem(args, field)?;
    #[cfg(unix)]
    {
        let path = std::path::Path::new(LIVE_SMS_CACHE);
        let force = wants_refresh(args);
        let active = sms_inbox::active_sim();
        let cached = read_json_opt::<LiveSmsCache>(path).filter(|cache| {
            Some(&cache.sim) == active.as_ref() && now_ms().abs_diff(cache.updated_ms) < 120_000
        });
        let use_cache = !force && cached.is_some();
        let cache = if use_cache {
            cached.unwrap_or_default()
        } else {
            sync_modem_cache()?;
            if force {
                let _ = crate::air6_notify::wake("synced");
            }
            read_json_opt::<LiveSmsCache>(path).filter(|cache| {
                sms_inbox::active_sim().is_none_or(|sim| sim == cache.sim)
            }).ok_or_else(|| Error::unavailable("短信缓存"))?
        };
        let outbox = read_json_opt(std::path::Path::new(SAVED_OUTBOX)).unwrap_or_default();
        let mut combined = merge_cached_and_outbox(&cache, &outbox);
        combined["cached"] = json!(use_cache);
        combined["smsRevision"] = json!(sms_revision());
        Ok(combined)
    }
    #[cfg(not(unix))]
    Err(Error::unavailable("AIR6 原生短信接口"))
}

fn assembled_inbox(mut inbox: Value) -> Value {
    if let Some(raw) = inbox["messages"].as_array() {
        inbox["messages"] = json!(message_groups(raw).into_iter().map(|group| {
            let mut message = group[0].clone();
            // Every stored segment index, so the UI can delete a whole long message.
            message["ids"] = json!(group.iter().filter_map(|part| part["id"].as_u64()).collect::<Vec<_>>());
            message["deleteIds"] = json!(group.iter().filter_map(|part| part["_delete"].as_str()).collect::<Vec<_>>());
            if group.len() > 1 {
                message["content"] = json!(group.iter().filter_map(|part| part["content"].as_str()).collect::<String>());
                message["segments"] = json!(group.len());
            }
            let outgoing = message["direction"] == "outgoing";
            message["box"] = json!(if outgoing { "outbox" } else { "inbox" });
            #[cfg(unix)]
            if !outgoing && message["binary"] != true
                && let Some(text) = message["content"].as_str()
                && let Some(code) = crate::air6_notify::extract_verification_code(text)
            {
                message["code"] = json!(code);
            }
            if let Some(fields) = message.as_object_mut() {
                if group.len() > 1 {
                    fields.remove("concat");
                }
                for key in ["smsc", "smsTime", "pid", "dcs", "concatBits", "_pdu", "_delete"] {
                    fields.remove(key);
                }
            }
            message
        }).collect::<Vec<_>>());
    }
    inbox
}

pub(crate) fn raw_inbox() -> Result<Value> {
    #[cfg(unix)]
    { sync_modem_cache() }
    #[cfg(not(unix))]
    Err(Error::unavailable("AIR6 原生短信接口"))
}

pub(crate) fn has_notified_slot(inbox: &Value, hints: &[u16]) -> bool {
    inbox["messages"].as_array().into_iter().flatten().any(|message|
        message["id"].as_u64().and_then(|id| u16::try_from(id).ok())
            .is_some_and(|id| hints.contains(&id)))
}

fn bytes(hex: &str) -> Option<Vec<u8>> {
    if !hex.is_ascii() || hex.len() > 1024 || hex.len() % 2 != 0 {
        return None;
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

fn phone(data: &[u8], count: usize, toa: u8) -> Option<String> {
    if count == 0 || count > 20 {
        return None;
    }
    if toa & 0x70 == 0x50 {
        return gsm7(data, 0, count * 4 / 7);
    }
    let mut digits = String::new();
    if toa & 0x70 == 0x10 {
        digits.push('+');
    }
    for value in data
        .iter()
        .flat_map(|&byte| [byte & 15, byte >> 4])
        .take(count)
    {
        digits.push(char::from(*b"0123456789*#abc".get(usize::from(value))?));
    }
    Some(digits)
}

fn gsm7(data: &[u8], skip: usize, count: usize) -> Option<String> {
    const GSM: &str = "@£$¥èéùìòÇ\nØø\rÅåΔ_ΦΓΛΩΠΨΣΘΞ\u{001b}ÆæßÉ !\"#¤%&'()*+,-./0123456789:;<=>?¡ABCDEFGHIJKLMNOPQRSTUVWXYZÄÖÑÜ§¿abcdefghijklmnopqrstuvwxyzäöñüà";
    if count > 160 || skip.checked_add(count * 7)? > data.len() * 8 {
        return None;
    }
    let alphabet: Vec<_> = GSM.chars().collect();
    let mut text = String::new();
    let mut escape = false;
    for bit in (skip..skip + count * 7).step_by(7) {
        let word =
            u16::from(data[bit / 8]) | (u16::from(*data.get(bit / 8 + 1).unwrap_or(&0)) << 8);
        let septet = ((word >> (bit % 8)) & 127) as usize;
        if escape {
            text.push(match septet {
                10 => '\u{000c}',
                20 => '^',
                40 => '{',
                41 => '}',
                47 => '\\',
                60 => '[',
                61 => '~',
                62 => ']',
                64 => '|',
                101 => '€',
                _ => '�',
            });
            escape = false;
        } else if septet == 27 {
            escape = true;
        } else {
            text.push(*alphabet.get(septet)?);
        }
    }
    Some(text)
}

fn timestamp(value: &[u8]) -> Option<(String, i64)> {
    let digits = |n: u8| ((n & 15) <= 9 && (n >> 4) <= 9).then(|| (n & 15) * 10 + (n >> 4));
    let year = digits(value[0])?;
    let month = digits(value[1])?;
    let day = digits(value[2])?;
    let hour = digits(value[3])?;
    let minute = digits(value[4])?;
    let second = digits(value[5])?;
    let offset = i64::from(digits(value[6] & !8)?) * 15;
    let negative = value[6] & 8 != 0;
    let months = [31, if year % 4 == 0 { 29 } else { 28 }, 31,30,31,30,31,31,30,31,30,31];
    if !(1..=12).contains(&month) || !(1..=months[usize::from(month - 1)]).contains(&day)
        || hour >= 24 || minute >= 60 || second >= 60
    {
        return None;
    }
    let year = i64::from(year);
    let days = year * 365 + (year + 3) / 4 + months[..usize::from(month - 1)].iter().map(|&n| i64::from(n)).sum::<i64>() + i64::from(day - 1);
    let utc = (((days * 24 + i64::from(hour)) * 60 + i64::from(minute))
        + if negative { offset } else { -offset }) * 60 + i64::from(second);
    let sign = if negative { '-' } else { '+' };
    Some((format!("20{year:02}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{sign}{:02}:{:02}", offset / 60, offset % 60), utc))
}

// 3GPP TS 23.040 concatenation elements use an 8- or 16-bit reference.
fn sms_concat(mut header: &[u8]) -> Option<(u16, u8, u8, u8)> {
    while let [tag, len, rest @ ..] = header {
        let (bytes, next) = rest.split_at_checked(usize::from(*len))?;
        let segment = match (*tag, bytes) {
            (0, [reference, total, part]) => Some((u16::from(*reference), *total, *part)),
            (8, [high, low, total, part]) => Some((u16::from_be_bytes([*high, *low]), *total, *part)),
            _ => None,
        };
        if let Some((reference, total, part)) = segment
            && total > 1 && (1..=total).contains(&part)
        {
            return Some((reference, total, part, if *tag == 0 { 8 } else { 16 }));
        }
        header = next;
    }
    None
}

fn unpack(id: u32, hex: &str) -> Option<Value> {
    let pdu = bytes(hex)?;
    let offset = 1 + usize::from(*pdu.first()?);
    let message = pdu.get(offset..)?;
    let flags = *message.first()?;
    let outgoing = flags & 3 == 1;
    if flags & 3 > 1 {
        return None;
    }
    let pos = if outgoing { 2 } else { 1 };
    let digits = usize::from(*message.get(pos)?);
    let address_end = pos + 2 + digits.div_ceil(2);
    let number = phone(
        message.get(pos + 2..address_end)?,
        digits,
        *message.get(pos + 1)?,
    )?;
    let pid = *message.get(address_end)?;
    let dcs = *message.get(address_end + 1)?;
    let start = address_end + 2;
    let (len_pos, date) = if outgoing {
        let validity = match (flags >> 3) & 3 {
            0 => 0,
            2 => 1,
            _ => 7,
        };
        (start + validity, None)
    } else {
        (start + 7, timestamp(message.get(start..start + 7)?))
    };
    let length = usize::from(*message.get(len_pos)?);
    let payload = message.get(len_pos + 1..)?;
    let header = if flags & 64 != 0 {
        usize::from(*payload.first()?) + 1
    } else {
        0
    };
    let encoding = if dcs & 0xf0 == 0xf0 {
        (dcs >> 2) & 1
    } else if dcs & 0xc0 == 0xc0 {
        u8::from(dcs & 0x30 == 0x20) * 2
    } else {
        (dcs >> 2) & 3
    };
    let content = match encoding {
        0 => {
            let skip = (header * 8).div_ceil(7);
            gsm7(payload, skip * 7, length.checked_sub(skip)?)?
        }
        1 => {
            let raw = payload.get(header..length)?;
            format!("二进制短信（{} 字节）", raw.len())
        }
        2 => {
            let raw = payload.get(header..length)?;
            if raw.len() % 2 != 0 {
                return None;
            }
            String::from_utf16_lossy(
                &raw.chunks_exact(2)
                    .map(|v| u16::from_be_bytes([v[0], v[1]]))
                    .collect::<Vec<_>>(),
            )
        }
        _ => return None,
    };
    let mut result = json!({"id":id,"phone":number,"timestamp":date.as_ref().map(|(text, _)| text),
        "timestampMs":date.as_ref().map(|(_, seconds)| (seconds + 946684800) * 1000),
        "direction":if outgoing {"outgoing"} else {"incoming"},"content":content});
    if encoding == 1 {
        result["binary"] = json!(true);
    }
    if let Some((reference, total, part, bits)) = payload.get(1..header).and_then(sms_concat) {
        result["concat"] = json!([reference, total, part]);
        result["concatBits"] = json!(bits);
        result["smsc"] = json!(hex[2..offset * 2].to_ascii_uppercase());
        result["smsTime"] = json!(date.map(|(_, time)| time));
        result["pid"] = json!(pid);
        result["dcs"] = json!(dcs);
    }
    Some(result)
}

// TS 23.040 §9.2.3.24: match the reference, origin and service centre.
pub(crate) fn message_groups(messages: &[Value]) -> Vec<Vec<&Value>> {
    let mut groups = Vec::new();
    let mut multipart = BTreeMap::<_, Vec<(u8, &Value)>>::new();
    for message in messages {
        let segment = serde_json::from_value::<(u16, u8, u8)>(message["concat"].clone()).ok();
        if let Some((reference, total, part)) = segment.filter(|&(_, total, part)| total > 1 && (1..=total).contains(&part)) {
            let text = |key| message[key].as_str().unwrap_or("");
            let number = |key| message[key].as_u64().unwrap_or(0);
            let key = (text("phone"), text("smsc"), text("direction"), number("concatBits"),
                number("pid"), number("dcs"), reference, total);
            multipart.entry(key).or_default().push((part, message));
        } else {
            groups.push(vec![message]);
        }
    }
    for ((_, _, _, _, _, _, _, total), mut parts) in multipart {
        parts.sort_by_key(|(_, message)| message["smsTime"].as_i64());
        for window in parts.chunk_by(|(_, first), (_, next)| {
            match (first["smsTime"].as_i64(), next["smsTime"].as_i64()) {
                (Some(first), Some(next)) => next - first <= 24 * 60 * 60,
                (None, None) => true,
                _ => false,
            }
        }) {
            let mut sequence = BTreeMap::new();
            let mut ambiguous = false;
            for &(part, message) in window {
                let previous = *sequence.entry(part).or_insert(message);
                ambiguous |= previous["content"] != message["content"] || previous["timestamp"] != message["timestamp"];
            }
            if !ambiguous && sequence.len() == usize::from(total) {
                groups.push(sequence.into_values().collect());
            } else {
                groups.extend(window.iter().map(|&(_, message)| vec![message]));
            }
        }
    }
    groups.sort_by_key(|parts| parts[0]["id"].as_u64());
    groups
}

fn encode(recipient: &str, content: &str, reference: u8) -> Result<Vec<String>> {
    let digits = recipient.strip_prefix('+').unwrap_or(recipient);
    if digits.is_empty()
        || digits.len() > 20
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || content.trim().is_empty()
        || content.chars().count() > 160
        || content.contains('\0')
    {
        return Err(Error::new(
            "invalid_input",
            "请填写有效号码和 1 至 160 个字符。",
        ));
    }
    let mut address = Vec::new();
    for pair in digits.as_bytes().chunks(2) {
        address.push(pair[0] - b'0' | (pair.get(1).map_or(15, |b| b - b'0') << 4));
    }
    let limit = if content.encode_utf16().count() <= 70 {
        70
    } else {
        67
    };
    let mut parts = vec![Vec::new()];
    for character in content.chars() {
        let part = parts.last_mut().unwrap();
        if part.len() + character.len_utf16() > limit {
            parts.push(Vec::new());
        }
        parts
            .last_mut()
            .unwrap()
            .extend_from_slice(character.encode_utf16(&mut [0; 2]));
    }
    let count = parts.len() as u8;
    Ok(parts
        .into_iter()
        .enumerate()
        .map(|(i, part)| {
            let mut pdu = vec![
                0,
                if count > 1 { 0x41 } else { 1 },
                0,
                digits.len() as u8,
                if recipient.starts_with('+') {
                    0x91
                } else {
                    0x81
                },
            ];
            pdu.extend_from_slice(&address);
            pdu.extend([0, 8, (part.len() * 2 + if count > 1 { 6 } else { 0 }) as u8]);
            if count > 1 {
                pdu.extend([5, 0, 3, reference, count, i as u8 + 1]);
            }
            pdu.extend(part.iter().flat_map(|v| v.to_be_bytes()));
            pdu.iter().map(|v| format!("{v:02X}")).collect::<String>()
        })
        .collect())
}

pub fn send(args: &Value) -> Result<Value> {
    modem(args, "section")?;
    let recipient = crate::string(args, "recipient")?.trim();
    let content = crate::string(args, "content")?;
    let reference = random_bytes::<1>()?;
    let segments = encode(recipient, content, reference[0])?;
    let mut child = Command::new("/usr/bin/timeout")
        .args(["-k", "1", "22", SMS, "send"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|_| Error::unavailable("AIR6 短信接口"))?;
    let input = format!("{}\n", segments.join("\n"));
    let wrote = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(input.as_bytes()).is_ok());
    let output = child
        .wait_with_output()
        .map_err(|_| Error::unavailable("短信提交回执"))?;
    let accepted = accepted_segments(&String::from_utf8_lossy(&output.stdout), segments.len());
    if accepted == segments.len() {
        #[cfg(unix)]
        let sent_id = {
            let _guard = sms_lock()?;
            append_outbox_at(
                std::path::Path::new(SAVED_OUTBOX),
                recipient,
                content,
                accepted,
                now_ms(),
            )
            .ok()
            .map(|r| r.id)
        };
        #[cfg(not(unix))]
        let sent_id: Option<String> = None;
        return Ok(json!({"accepted":true,"segments":accepted,"id":sent_id}));
    }
    if accepted > 0 {
        return Err(Error::new(
            "sms_partial",
            format!("模组确认了 {accepted}/{} 段，其余段结果未确认。请核对后再发送。", segments.len()),
        ));
    }
    match output.status.code() {
        Some(75) => Err(Error::new("busy", "模组通道正在使用，请稍后重试。")),
        Some(4) => Err(Error::new("rejected", "模组未确认短信提交，请核对后再发送。")),
        Some(2 | 3) if !wrote => Err(Error::unavailable("AIR6 短信接口")),
        _ => Err(Error::new("unavailable", "短信提交结果未确认，请核对后再发送。")),
    }
}

#[cfg(unix)]
#[derive(Default)]
struct SmsDeleteTargets {
    inbox: BTreeSet<String>,
    outbox: BTreeSet<String>,
}

#[cfg(unix)]
fn parse_delete_targets(raw: &str) -> Result<SmsDeleteTargets> {
    let mut targets = SmsDeleteTargets::default();
    for token in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if token.starts_with("out-") && token.len() <= 48
            && token.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            targets.outbox.insert(token.to_owned());
        } else if sms_inbox::is_message_token(token) {
            targets.inbox.insert(token.to_owned());
        } else {
            return Err(Error::new("invalid_input", "短信编号已过期或无效，请刷新后重试。"));
        }
    }
    let total = targets.inbox.len() + targets.outbox.len();
    if total == 0 || total > 120 {
        return Err(Error::new("invalid_input", "请选择 1 至 120 个短信分段进行删除。"));
    }
    Ok(targets)
}

pub fn delete(args: &Value) -> Result<Value> {
    modem(args, "section")?;
    #[cfg(unix)]
    {
        let targets = parse_delete_targets(crate::string(args, "ids")?)?;
        let (mut deleted, failed) = if targets.inbox.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            let _guard = lock_path(INBOX_LOCK)?;
            let mut snapshot = sms_inbox::Snapshot::read(&[])?;
            let result = snapshot.delete(targets.inbox)?;
            if !result.0.is_empty() {
                // Drop any partial snapshot that still displays a deleted slot.
                let _ = std::fs::remove_file(LIVE_SMS_CACHE);
            }
            result
        };
        if !targets.outbox.is_empty() {
            let _guard = sms_lock()?;
            delete_outbox_at(std::path::Path::new(SAVED_OUTBOX), &targets.outbox)?;
            deleted.extend(targets.outbox);
        }
        if !deleted.is_empty() {
            let _ = sync_modem_cache();
        }
        Ok(json!({"deleted":deleted,"failed":failed}))
    }
    #[cfg(not(unix))]
    Err(Error::unavailable("AIR6 原生短信接口"))
}

fn accepted_segments(reply: &str, total: usize) -> usize {
    reply.lines().take(total).enumerate().take_while(|(offset, line)| {
        line.strip_prefix("ACCEPTED ").and_then(|n| n.parse::<usize>().ok()) == Some(offset + 1)
    }).count()
}

#[test]
fn native_sms_preserves_valid_messages_and_reports_partial_results() {
    let pdu = encode("+8613800000000", "测试", 1).unwrap();
    let inbox = decode_inbox(&format!("TOTAL 4\nPDU 1 {}\nPDU 2 bad\nPDU 1 {}\n", pdu[0], pdu[0])).unwrap();
    assert_eq!(inbox["messages"].as_array().unwrap().len(), 1);
    assert_eq!(inbox["messages"][0]["content"], "测试");
    assert_eq!(inbox["unparsed"], 3);
    assert_eq!(decode_inbox("TOTAL 0\n").unwrap()["unparsed"], 0);
    assert!(decode_inbox("").is_none());
    assert_eq!(accepted_segments("ACCEPTED 1\nACCEPTED 2\n", 3), 2);
    assert_eq!(accepted_segments("ACCEPTED 1\nACCEPTED 3\n", 3), 1);
}

#[test]
fn prepares_unicode_and_rejects_modem_command_injection() {
    let pdu = encode("+8613800000000", "测试", 1).unwrap();
    assert_eq!(pdu.len(), 1);
    assert!(pdu[0].ends_with("0008046D4B8BD5"));
    assert_eq!(encode("1234", &"字".repeat(160), 25).unwrap().len(), 3);
    assert_eq!(unpack(1, &pdu[0]).unwrap()["content"], "测试");
    assert_eq!(
        gsm7(&[0xE8, 0x32, 0x9B, 0xFD, 0x06], 0, 5).as_deref(),
        Some("hello")
    );
    assert!(!query("AT+CSQ\rAT+CFUN=0"));
}


#[test]
fn long_sms_groups_out_of_order_across_midnight_and_keeps_conflicts_separate() {
    let make = |id, day, hour, part, text, smsc: [u8;3], long_ref| {
        let mut pdu = smsc.to_vec();
        pdu.extend([0x40, 4, 0x81, 0x21, 0x43, 0, 8,
            0x62,0x21,day,hour,0,0,0x23]);
        let udh = if long_ref { vec![6,8,4,0,23,2,part] } else { vec![5,0,3,23,2,part] };
        pdu.push((udh.len() + 2) as u8);
        pdu.extend(udh);
        pdu.extend(u16::to_be_bytes(text));
        let hex = pdu.into_iter().map(|v| format!("{v:02X}")).collect::<String>();
        unpack(id, &hex).unwrap()
    };
    let centre = [2, 0x91, 0x21];
    let second = make(2, 0x50, 0, 2, 0x597D, centre, true);
    let first = make(1, 0x40, 0x32, 1, 0x4F60, centre, true);
    let foreign_centre = make(3, 0x50, 0, 1, 0x4E00, [2,0x91,0x43], true);
    let other_reference_width = make(4, 0x50, 0, 2, 0x4E8C, centre, false);
    let assembled = assembled_inbox(json!({"messages":[second.clone(),foreign_centre,first.clone(),other_reference_width]}));
    assert_eq!(assembled["messages"][0]["content"], "你好");
    assert_eq!(assembled["messages"][0]["segments"], 2);
    assert!(assembled["messages"][0]["smsc"].is_null());
    assert_eq!(assembled["messages"].as_array().unwrap().len(), 3);
    assert_eq!(assembled["messages"][1]["concat"], json!([23,2,1]));
    let conflict = make(5, 0x40, 0x32, 1, 0x4E09, centre, true);
    assert!(message_groups(&[first, second, conflict]).iter().all(|group| group.len() == 1));
}

#[test]
fn gsm_septets_skip_udh_fill_and_decode_extended_characters() {
    let septets = [0x41u8, 0x1b, 0x65, 0x5f];
    let mut data = vec![5,0,3,42,2,1,0,0,0,0];
    for (index, septet) in septets.into_iter().enumerate() {
        let bit = 49 + index * 7;
        let word = u16::from(septet) << (bit % 8);
        data[bit / 8] |= word as u8;
        if let Some(next) = data.get_mut(bit / 8 + 1) { *next |= (word >> 8) as u8; }
    }
    assert_eq!(gsm7(&data, 49, 4).as_deref(), Some("A€§"));
}

#[test]
fn persists_and_deletes_outbox_and_merges_live_cache() {
    let dir = std::env::temp_dir().join(format!("sios-sms-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let outbox_path = dir.join("outbox.json");

    let r1 = append_outbox_at(&outbox_path, "10086", "CXLL", 1, 1_765_324_860_000).unwrap();
    let r2 = append_outbox_at(&outbox_path, "+8613800138000", "测试发件箱", 1, 1_765_324_920_000).unwrap();
    assert!(r1.id.starts_with("out-"));
    assert!(r1.timestamp.ends_with("+08:00"));

    let tag = "in-12-0011223344556677";
    let SmsDeleteTargets { inbox: modem_ids, outbox: out_ids } =
        parse_delete_targets(&format!("{tag}, {}, {tag}, {}", r1.id, r2.id)).unwrap();
    assert_eq!(modem_ids, BTreeSet::from([tag.to_owned()]));
    assert_eq!(out_ids.len(), 2);

    let single_target: BTreeSet<String> = [r1.id.clone()].into_iter().collect();
    let removed = delete_outbox_at(&outbox_path, &single_target).unwrap();
    assert_eq!(removed, vec![r1.id]);

    let store: OutboxStore = read_json_opt(&outbox_path).unwrap();
    assert_eq!(store.records.len(), 1);
    assert_eq!(store.records[0].id, r2.id);

    let cache = LiveSmsCache {
        sim: String::new(),
        storage_full: None,
        updated_ms: 1_765_324_950_000,
        unparsed: 0,
        messages: vec![json!({
            "id": 7,
            "ids": [7],
            "box": "inbox",
            "direction": "incoming",
            "phone": "10010",
            "content": "【中国联通】验证码 918273",
            "code": "918273"
        })],
    };
    let merged = merge_cached_and_outbox(&cache, &store);
    let msgs = merged["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0]["box"], "inbox");
    assert_eq!(msgs[1]["box"], "outbox");
    assert_eq!(msgs[1]["phone"], "+8613800138000");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn native_inbox_retains_binary_records_and_finds_a_signalled_slot() {
    let binary = "0000038121F30004622112614365000141";
    let read = decode_inbox(&format!("TOTAL 1\nPDU 68 {binary}\n")).unwrap();
    assert!(has_notified_slot(&read, &[68]));
    assert!(!has_notified_slot(&read, &[67]));
    assert_eq!(read["messages"][0]["binary"], true);
    assert_eq!(read["unparsed"], 0);
}
