use crate::platform::{Error, Result};
use serde_json::{Value, json};
use std::{fs, io::ErrorKind, path::Path};

const STATE: &str = "/etc/sios-onboarding";

fn read(path: &Path) -> Result<u8> {
    match fs::read_to_string(path) {
        Ok(text) => match text.trim() {
            "0" | "completed" | "skipped" => Ok(0),
            "1" => Ok(1),
            "2" => Ok(2),
            "3" => Ok(3),
            "4" => Ok(4),
            _ => Err(Error::unavailable("新手引导进度")),
        },
        Err(err) if err.kind() == ErrorKind::NotFound => {
            // Older OTA restores may only have a receipt. Reuse this rule under
            // the progress lock so read and write cannot disagree.
            match path.with_file_name("sios-ota-restored").metadata() {
                Ok(meta) if meta.is_file() => Ok(0),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(1),
                _ => Err(Error::unavailable("新手引导进度")),
            }
        }
        Err(_) => Err(Error::unavailable("新手引导进度")),
    }
}

pub fn status() -> Result<Value> {
    Ok(json!({"step":current_step()?}))
}

pub fn current_step() -> Result<u8> {
    read(Path::new(STATE))
}

#[cfg(any(unix, test))]
fn transition(current: u8, expected: u8, next: u8, skip: bool) -> Result<()> {
    let adjacent =
        (1..=4).contains(&expected) && (1..=4).contains(&next) && expected.abs_diff(next) == 1;
    let finishing = expected == 4 && next == 0;
    // A retry may already have been persisted, but must describe a valid move.
    if !skip && (adjacent || finishing) && (current == expected || current == next) {
        return Ok(());
    }
    Err(Error::new(
        "conflict",
        "请按顺序完成首次设置，再进入 Sios。",
    ))
}

#[cfg(any(unix, test))]
fn advance(path: &Path, expected: u8, next: u8, skip: bool) -> Result<u8> {
    let current = read(path)?;
    transition(current, expected, next, skip)?;
    // A completed or skipped guide stays closed, even with other tabs open.
    if current == next {
        return Ok(current);
    }
    use std::io::Write;
    let stored = if next == 0 {
        "completed".to_owned()
    } else {
        next.to_string()
    };
    let temp = path.with_extension("new");
    fs::File::create(&temp)
        .and_then(|mut file| {
            writeln!(file, "{stored}")?;
            file.sync_all()
        })
        .and_then(|_| fs::rename(&temp, path))
        .map_err(|_| Error::unavailable("保存新手引导进度"))?;
    if let Some(parent) = path.parent() {
        fs::File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| Error::unavailable("保存新手引导进度"))?;
    }
    Ok(next)
}

#[cfg(unix)]
pub fn progress(session: &str, args: &Value) -> Result<Value> {
    use std::os::fd::AsRawFd;
    if !crate::maintenance::permit(session, "ubus", "sios", "admin_change")? {
        return Err(Error::new("denied", "只有设备管理员可以更改引导进度。"));
    }
    let step = |name: &str| {
        args[name]
            .as_str()
            .and_then(|s| s.parse::<u8>().ok())
            .filter(|step| *step <= 4)
            .ok_or_else(|| Error::new("invalid_input", "请核对引导步骤。"))
    };
    let (expected, next) = (step("expected")?, step("step")?);
    let skip = args["skip"].as_str() == Some("1");
    if skip {
        return Err(Error::new("invalid_input", "请核对引导步骤。"));
    }
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/lock/sios-onboarding.lock")
        .map_err(|_| Error::unavailable("保存新手引导进度"))?;
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(Error::new("busy", "其他页面正在保存引导进度，请重试。"));
    }
    let current = current_step()?;
    transition(current, expected, next, skip)?;
    if current == 3 && next == 4 {
        let actual = crate::admin::password_state(session)?;
        if args["password_mode"].as_str() != Some(actual) {
            return Err(Error::new(
                "conflict",
                "管理员密码状态已变化，请重新读取并选择。",
            ));
        }
    }
    Ok(json!({"step":advance(Path::new(STATE), expected, next, skip)?}))
}

#[cfg(not(unix))]
pub fn progress(_: &str, _: &Value) -> Result<Value> {
    Err(Error::unavailable("保存新手引导进度"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ota_receipt_and_stale_tabs() {
        let dir = std::env::temp_dir().join(format!("sios-ota-guide-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("sios-onboarding");
        let receipt = dir.join("sios-ota-restored");
        fs::write(&receipt, "air6-settings-v1").unwrap();
        assert_eq!(read(&path).unwrap(), 0);
        assert_eq!(advance(&path, 4, 0, false).unwrap(), 0);
        assert!(advance(&path, 1, 2, false).is_err());
        assert!(!path.exists());
        assert!(advance(&path, 1, 0, false).is_err());
        fs::write(&path, "3").unwrap();
        assert_eq!(read(&path).unwrap(), 3);
        assert!(advance(&path, 1, 3, false).is_err());
        assert!(advance(&path, 1, 2, false).is_err());
        fs::write(&path, "invalid").unwrap();
        assert!(read(&path).is_err());
        fs::remove_file(path).unwrap();
        fs::remove_file(receipt).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn fresh_reset_and_saved_outcomes() {
        let path = std::env::temp_dir().join(format!("sios-guide-test-{}", std::process::id()));
        assert_eq!(read(&path).unwrap(), 1);
        assert!(advance(&path, 1, 0, false).is_err());
        assert!(advance(&path, 1, 3, false).is_err());
        assert_eq!(advance(&path, 1, 2, false).unwrap(), 2);
        assert_eq!(advance(&path, 1, 2, false).unwrap(), 2);
        assert_eq!(advance(&path, 2, 1, false).unwrap(), 1);
        assert!(advance(&path, 1, 0, true).is_err());
        assert_eq!(read(&path).unwrap(), 1);
        fs::write(&path, "skipped").unwrap(); // old installations
        assert_eq!(read(&path).unwrap(), 0);
        assert!(advance(&path, 1, 2, false).is_err());

        fs::remove_file(&path).unwrap();
        assert_eq!(read(&path).unwrap(), 1);
        assert_eq!(advance(&path, 1, 2, false).unwrap(), 2);
        assert_eq!(advance(&path, 2, 3, false).unwrap(), 3);
        assert!(advance(&path, 3, 0, false).is_err());
        assert_eq!(advance(&path, 3, 4, false).unwrap(), 4);
        assert_eq!(advance(&path, 4, 0, false).unwrap(), 0);
        assert_eq!(fs::read_to_string(&path).unwrap().trim(), "completed");
        assert_eq!(read(&path).unwrap(), 0);
        fs::write(&path, "0\n").unwrap();
        assert_eq!(read(&path).unwrap(), 0);
        fs::remove_file(&path).unwrap();
    }
}
