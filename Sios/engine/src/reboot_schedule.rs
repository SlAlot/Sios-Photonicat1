use crate::platform::{self, Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    time::{SystemTime, UNIX_EPOCH},
};

const PATH: &str = "/etc/sios/reboot-schedule.json";
const LAST: &str = "/var/run/sios-scheduled-reboot.day";

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Schedule {
    enabled: bool,
    time: String,
    days: String,
}

impl Schedule {
    fn valid(&self) -> bool {
        let b = self.time.as_bytes();
        b.len() == 5
            && b[2] == b':'
            && b[0].is_ascii_digit()
            && b[1].is_ascii_digit()
            && &b[..2] <= b"23"
            && (b'0'..=b'5').contains(&b[3])
            && b[4].is_ascii_digit()
            && !self.days.is_empty()
            && self.days.bytes().all(|d| (b'1'..=b'7').contains(&d))
            && self.days.as_bytes().windows(2).all(|w| w[0] < w[1])
    }

    fn due(&self, local: &str, previous: &str) -> Option<String> {
        let mut parts = local.split_whitespace();
        let (day, weekday, time) = (parts.next()?, parts.next()?, parts.next()?);
        (self.enabled
            && day.len() == 8
            && day.bytes().all(|c| c.is_ascii_digit())
            && day >= "20240101"
            && day > previous
            && weekday.len() == 1
            && self.days.contains(weekday)
            && self.time == time)
            .then(|| day.to_owned())
    }
}

fn read() -> Result<Schedule> {
    match fs::read(PATH) {
        Ok(raw) => serde_json::from_slice::<Schedule>(&raw)
            .ok()
            .filter(Schedule::valid),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Schedule {
            enabled: false,
            time: "04:00".into(),
            days: "1234567".into(),
        }),
        _ => None,
    }
    .ok_or_else(|| Error::new("invalid_config", "无法读取定时重启设置。"))
}

pub fn status() -> Result<Value> {
    Ok(json!(read()?))
}

pub fn save(args: &Value) -> Result<Value> {
    let next = serde_json::from_value::<Schedule>(args.clone())
        .ok()
        .filter(Schedule::valid)
        .ok_or_else(|| Error::new("invalid_input", "请检查重启时间和重复日期。"))?;
    if read().ok().as_ref() != Some(&next) {
        crate::air6_notify::write_atomic(PATH, json!(next).to_string().as_bytes())
            .map_err(|_| Error::new("write_failed", "无法保存定时重启设置。"))?;
    }
    Ok(json!(next))
}

#[derive(Default)]
pub struct Timer(Option<u64>);

impl Timer {
    pub fn tick(&mut self) {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return;
        };
        let minute = now.as_secs() / 60;
        // Never catch up a missed reboot at service startup or after a clock jump.
        if self.0.replace(minute) != minute.checked_sub(1) || minute == 0 {
            return;
        }
        let Ok(plan) = read() else { return };
        if !plan.enabled {
            return;
        }
        let mut boot: libc::timespec = unsafe { std::mem::zeroed() };
        if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut boot) } != 0 || boot.tv_sec < 300
        {
            return;
        }
        // Use the same OpenWrt local timezone as the panel lights.
        let Ok(local) = platform::run("date", &["+%Y%m%d %u %H:%M"]) else {
            return;
        };
        let previous = fs::read_to_string(LAST).unwrap_or_default();
        let Some(day) = plan.due(&local, &previous) else {
            return;
        };
        if read().ok() != Some(plan)
            || crate::air6_notify::write_atomic(LAST, day.as_bytes()).is_err()
        {
            return;
        }
        if let Err(e) = crate::air6_packages::reboot() {
            eprintln!("定时重启已跳过，{}", e.message());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn strict_settings() {
        let mut s = Schedule {
            enabled: true,
            time: "23:59".into(),
            days: "17".into(),
        };
        assert!(s.valid());
        for bad in ["24:00", "3:00", "00:60", "-1:05", "04:1x", "00:00:00"] {
            s.time = bad.into();
            assert!(!s.valid());
        }
        s.time = "00:00".into();
        for bad in ["", "11", "0", "8", "21", "1,2"] {
            s.days = bad.into();
            assert!(!s.valid());
        }
    }
    #[test]
    fn weekdays_and_repeats() {
        let mut s = Schedule {
            enabled: true,
            time: "04:00".into(),
            days: "17".into(),
        };
        assert!(s.due("20261220 7 04:00", "").is_some());
        assert!(s.due("20261221 1 04:00", "20261220").is_some());
        for line in [
            "20261220 7 04:00",
            "20261221 1 04:01",
            "20261222 2 04:00",
            "19700101 1 04:00",
        ] {
            assert!(s.due(line, "20261220").is_none());
        }
        s.enabled = false;
        assert!(s.due("20261221 1 04:00", "").is_none());
    }
}
