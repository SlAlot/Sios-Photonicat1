// Sios settings use the scheduler's root-only local socket. Only the worker
// may edit its private file. No public RPC, HTTP endpoint or AT operation.
use super::{Error, Files, Result, Value, invalid, json};
use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
    },
    path::Path,
    time::Duration,
};

pub(super) const TITLE: &str = "定时锁频与锁小区";
const KEY: &str = "sios.lock_schedule";
const SOCKET: &str = "/var/run/wlmb-server/control.sock";

pub(super) fn ready() -> bool {
    Path::new("/etc/sios/lock-schedule-v1").is_file()
        && Path::new("/var/run/wlmb-server/lock-schedule.ready").is_file()
}

pub(super) fn permitted(session: &str) -> Result<bool> {
    if !ready() {
        return Ok(false);
    }
    grants(|object, method| crate::maintenance::permit(session, "ubus", object, method))
}
fn grants(mut allow: impl FnMut(&str, &str) -> Result<bool>) -> Result<bool> {
    for (object, method) in [
        ("sios", "cellular"),
        ("sios", "panel_read"),
        ("sios", "panel_control"),
        ("network-panel", "lock_status"),
        ("network-panel", "lock_execute"),
        ("network-panel", "control_result"),
        ("network-panel", "lock_schedule_save"),
    ] {
        if !allow(object, method)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn unavailable() -> Error {
    Error::unavailable("定时锁定服务")
}
fn exchange(mut stream: UnixStream, args: Value) -> Result<Value> {
    let raw = serde_json::to_vec(&json!({"method":"weekly_archive","args":args}))
        .map_err(|_| unavailable())?;
    if raw.len() > 32768 {
        return Err(invalid("定时任务超出容量，请减少任务后重试。"));
    }
    let io = |_: std::io::Error| unavailable();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .map_err(io)?;
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .map_err(io)?;
    stream
        .write_all(format!("{:08x}", raw.len()).as_bytes())
        .map_err(io)?;
    stream.write_all(&raw).map_err(io)?;
    let mut header = [0u8; 8];
    stream.read_exact(&mut header).map_err(io)?;
    let size = std::str::from_utf8(&header)
        .ok()
        .and_then(|s| usize::from_str_radix(s, 16).ok())
        .filter(|n| (1..=32768).contains(n))
        .ok_or_else(unavailable)?;
    let mut body = vec![0; size];
    stream.read_exact(&mut body).map_err(io)?;
    let mut reply: Value = serde_json::from_slice(&body).map_err(|_| unavailable())?;
    if reply["ok"] == true && reply["data"].is_object() {
        return Ok(reply["data"].take());
    }
    Err(match reply["error"]["code"].as_str() {
        Some("MODEM_CHANGED") => invalid("计划对应的模组或端口不匹配，请连接原模组后重新检查。"),
        Some("LOCK_PLAN_CHANGED") => Error::new("conflict", "定时任务已变化，请重新检查备份。"),
        Some("LOCK_BUSY") => Error::new("busy", "锁定通道正忙，请稍后检查计划。"),
        Some("LOCK_PLAN_STORAGE") => Error::unavailable("定时任务存储"),
        Some(code) if code.starts_with("LOCK_") => {
            invalid("定时任务无效、时段冲突或模组不支持该目标。")
        }
        _ => unavailable(),
    })
}

fn request(args: Value) -> Result<Value> {
    let dir = fs::symlink_metadata("/var/run/wlmb-server").map_err(|_| unavailable())?;
    let socket = fs::symlink_metadata(SOCKET).map_err(|_| unavailable())?;
    if !ready()
        || !dir.is_dir()
        || dir.uid() != 0
        || dir.mode() & 0o777 != 0o700
        || !socket.file_type().is_socket()
        || socket.uid() != 0
        || socket.mode() & 0o777 != 0o600
    {
        return Err(unavailable());
    }
    exchange(
        UnixStream::connect(SOCKET).map_err(|_| unavailable())?,
        args,
    )
}

pub(super) fn snapshot() -> Result<Value> {
    request(json!({"action":"snapshot"}))
}

pub(super) fn record(files: &mut Files) -> Result<()> {
    if ready() {
        // Exclude timestamps and outcomes from the revision and the archive.
        files.insert(KEY.into(), snapshot()?.to_string().into_bytes());
    }
    Ok(())
}

fn contains(all: &Value, patch: &Value) -> bool {
    all.is_object()
        && patch.as_object().is_some_and(|targets| {
            !targets.is_empty()
                && targets.iter().all(|(id, rules)| {
                    rules
                        .as_array()
                        .is_some_and(|r| !r.is_empty() && all.get(id) == Some(rules))
                })
        })
}

pub(super) fn matches(rules: &Value) -> bool {
    snapshot().is_ok_and(|all| contains(&all, rules))
}

pub(super) fn validate(session: &str, rules: &Value) -> Result<()> {
    crate::platform::access(session, "settings_backup_inspect")?;
    crate::platform::access(session, "config_submit")?;
    if !permitted(session)? {
        return Err(Error::new(
            "unsupported",
            "定时锁定服务未就绪或当前账号无权恢复计划。",
        ));
    }
    let after = request(json!({"action":"check","rules":rules}))?;
    if !contains(&after, rules) {
        return Err(invalid("未确认定时任务预览。"));
    }
    Ok(())
}

pub(super) fn apply(rules: &Value, before: &Files) -> Result<()> {
    let previous: Value = serde_json::from_slice(before.get(KEY).ok_or_else(unavailable)?)
        .map_err(|_| unavailable())?;
    // Never resend a restore after a transport failure.
    let saved = request(json!({"action":"restore","rules":rules,"previous":previous}))?;
    if !contains(&saved, rules) || !matches(rules) {
        return Err(unavailable());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{Archive, FORMAT, SECTIONS, Settings, VERSION, decode};
    use super::*;

    #[test]
    fn optional_archive_section_roundtrip_and_board_check() {
        let plans = json!({"a".repeat(64):[{"enabled":false,"operation":{"mode":"automatic"}}]});
        let settings = Settings {
            lock_schedule: Some(plans.clone()),
            ..Default::default()
        };
        let archive = Archive {
            format: FORMAT.into(),
            schema: VERSION,
            board: "lab".into(),
            settings,
        };
        let file = serde_json::to_string(&archive).unwrap();
        let saved = decode(&file, "lab").unwrap().settings;
        assert_eq!(saved.lock_schedule.as_ref(), Some(&plans));
        assert_eq!(
            saved.report([true; SECTIONS.len()])["sections"],
            json!([TITLE])
        );
        assert!(decode(&file, "different").is_err());
        let mut legacy = json!(&archive);
        legacy["settings"] = json!({"timezone":"UTC"});
        let old = decode(&legacy.to_string(), "lab").unwrap();
        assert!(old.settings.lock_schedule.is_none());
        assert!(json!(old.settings).get("lock_schedule").is_none());
        assert!(!contains(&plans, &json!({})));
        assert!(!contains(&json!({}), &json!({"a".repeat(64):[]})));
        assert!(contains(&plans, &plans));
    }

    #[test]
    fn every_schedule_grant_is_required() {
        let mut seen = std::collections::BTreeSet::new();
        assert!(
            grants(|o, m| {
                seen.insert((o.to_string(), m.to_string()));
                Ok(true)
            })
            .unwrap()
        );
        assert_eq!(seen.len(), 7);
        for (obj, method) in seen {
            assert!(!grants(|o, m| Ok(o != obj || m != method)).unwrap());
        }
    }

    fn simulate(reply: &[u8]) -> Result<Value> {
        let (client, mut server) = UnixStream::pair().unwrap();
        let reply = reply.to_vec();
        let worker = std::thread::spawn(move || {
            let mut header = [0; 8];
            server.read_exact(&mut header).unwrap();
            let mut body =
                vec![0; usize::from_str_radix(std::str::from_utf8(&header).unwrap(), 16).unwrap()];
            server.read_exact(&mut body).unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"method":"weekly_archive","args":{"action":"snapshot"}})
            );
            for part in reply.chunks(3) {
                server.write_all(part).unwrap();
            }
        });
        let result = exchange(client, json!({"action":"snapshot"}));
        worker.join().unwrap();
        result
    }
    #[test]
    fn socket_frames_reject_lost_oversized_and_negative_replies() {
        let frame = |s: &str| format!("{:08x}{}", s.len(), s);
        assert_eq!(
            simulate(frame(r#"{"ok":true,"data":{}}"#).as_bytes()).unwrap(),
            json!({})
        );
        for invalid in [
            "",
            "00000027{}",
            "00008001",
            "not-hex!",
            &frame(r#"{"ok":false,"error":{"code":"LOCK_BUSY"}}"#),
            &frame(r#"{"ok":true}"#),
        ] {
            assert!(simulate(invalid.as_bytes()).is_err());
        }
    }
}
