//! Apply cellular limits to the same sample that is published on the dashboard.
use crate::air6_traffic::{MonthlyReset, Totals, save};
use crate::platform::{Error, Result, call};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, io, path::Path};

const INTERFACE: &str = "network.interface.modem5g";
const CONFIG: &str = "/etc/sios-air6-quota.json";
const OWNED: &str = "/run/sios-air6-quota-hold";
const MAX_BYTES: u64 = 100_000_000 << 20;

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Debug)]
enum Unit {
    #[default]
    MB,
    GB,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Limits {
    #[serde(default)]
    pub(super) monthly_reset: MonthlyReset,
    daily_bytes: u64,
    monthly_bytes: u64,
    daily_unit: Unit,
    monthly_unit: Unit,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Stored {
    Current(Limits),
    Legacy { daily_mb: u64, monthly_mb: u64 },
}
impl Stored {
    fn limits(self) -> Limits {
        match self {
            Self::Current(limits) => limits,
            Self::Legacy {
                daily_mb,
                monthly_mb,
            } => Limits {
                daily_bytes: daily_mb.saturating_mul(1_000_000),
                monthly_bytes: monthly_mb.saturating_mul(1_000_000),
                ..Limits::default()
            },
        }
    }
}
pub(super) fn limits() -> io::Result<Limits> {
    match fs::read(CONFIG) {
        Ok(data) => {
            let limits = serde_json::from_slice::<Stored>(&data)?.limits();
            if !limits.monthly_reset.valid() {
                return Err(io::Error::other("invalid monthly reset schedule"));
            }
            Ok(limits)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Limits::default()),
        Err(e) => Err(e),
    }
}
impl Limits {
    fn reason(&self, total: &Totals) -> Option<&'static str> {
        match (
            self.daily_bytes > 0 && total.today >= self.daily_bytes,
            self.monthly_bytes > 0 && total.month >= self.monthly_bytes,
        ) {
            (true, true) => Some("both"),
            (true, false) => Some("daily"),
            (false, true) => Some("monthly"),
            _ => None,
        }
    }
}
fn parse_limits(args: &Value, previous: MonthlyReset) -> Result<Limits> {
    let monthly_reset = if args["reset_day"].is_null() && args["reset_minute"].is_null() {
        previous
    } else {
        let invalid = || Error::new("invalid_input", "请选择有效的月结日期和时间。");
        let reset = MonthlyReset {
            day: args["reset_day"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(invalid)?,
            minute: args["reset_minute"]
                .as_str()
                .and_then(|v| v.parse().ok())
                .ok_or_else(invalid)?,
        };
        if !reset.valid() {
            return Err(invalid());
        }
        reset
    };
    let invalid = || Error::new("invalid_input", "请检查流量限额和单位。");
    let number = |key: &str, max: u64| {
        args[key]
            .as_str()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|v| *v <= max)
            .ok_or_else(invalid)
    };
    if ["daily_bytes", "monthly_bytes", "daily_unit", "monthly_unit"]
        .iter()
        .all(|key| args[*key].is_null())
    {
        let mut limits = Stored::Legacy {
            daily_mb: number("daily_mb", 100_000_000)?,
            monthly_mb: number("monthly_mb", 100_000_000)?,
        }
        .limits();
        limits.monthly_reset = monthly_reset;
        return Ok(limits);
    }
    let unit = |key: &str| serde_json::from_value(args[key].clone()).map_err(|_| invalid());
    Ok(Limits {
        monthly_reset,
        daily_bytes: number("daily_bytes", MAX_BYTES)?,
        monthly_bytes: number("monthly_bytes", MAX_BYTES)?,
        daily_unit: unit("daily_unit")?,
        monthly_unit: unit("monthly_unit")?,
    })
}
pub fn configure(args: &Value) -> Result<Value> {
    let previous = limits()
        .ok()
        .map(|limits| limits.monthly_reset)
        .unwrap_or_default();
    save(CONFIG, &parse_limits(args, previous)?, true)
        .map_err(|_| Error::unavailable("保存限额"))?;
    Ok(status())
}
pub fn status() -> Value {
    let usage = crate::air6_traffic::status();
    json!({"limits":limits().ok(),"state":if usage["stale"]==false {usage["quota"]["state"].as_str().unwrap_or("waiting")} else {"waiting"},"reason":usage["quota"]["reason"], "usage":usage})
}

#[derive(Deserialize, Serialize, PartialEq)]
pub(super) struct Enforcement {
    pub(super) reason: Option<String>,
    state: String,
}
impl Default for Enforcement {
    fn default() -> Self {
        Self {
            reason: None,
            state: "waiting".into(),
        }
    }
}

pub(super) fn enforce(limits: Option<&Limits>, totals: &Totals, valid: bool) -> Enforcement {
    let owned = Path::new(OWNED).exists();
    let Some(limits) = limits else {
        return Enforcement {
            reason: None,
            state: "config_error".into(),
        };
    };
    let reason = limits.reason(totals);
    let hold = reason.is_some()
        || (!valid && owned && (limits.daily_bytes > 0 || limits.monthly_bytes > 0));
    let state = if hold || owned {
        call(INTERFACE, "status", json!({}))
            .ok()
            .and_then(|interface| reconcile(&interface, hold).ok())
            .unwrap_or("netifd_error")
    } else if valid {
        "monitoring"
    } else {
        "waiting"
    };
    Enforcement {
        reason: reason.map(str::to_owned),
        state: state.into(),
    }
}

// Change protocol availability, preserving netifd's independent administrative
// autostart flag. An explicit user ifdown during the hold remains effective.
fn reconcile(interface: &Value, hold: bool) -> io::Result<&'static str> {
    let available = interface["available"]
        .as_bool()
        .ok_or_else(|| io::Error::other("netifd status unavailable"))?;
    let owned = Path::new(OWNED).exists();
    let set_available = |value| {
        call(
            INTERFACE,
            "notify_proto",
            json!({"action":5,"available":value}),
        )
        .map_err(|e| io::Error::other(e.message().to_owned()))
    };
    if hold {
        if available {
            fs::write(OWNED, b"modem5g\n")?;
            set_available(false)?;
            return Ok("pausing");
        }
        return Ok(if interface["up"] == true {
            "pausing"
        } else {
            "paused"
        });
    }
    if owned {
        if !available {
            set_available(true)?;
        }
        fs::remove_file(OWNED)?;
    }
    Ok("monitoring")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::air6_traffic::ChinaMinute;
    #[test]
    fn existing_caps_keep_exact_bytes_and_new_caps_use_the_selected_units() {
        let old = serde_json::from_str::<Stored>(r#"{"daily_mb":1024,"monthly_mb":5000}"#)
            .unwrap()
            .limits();
        assert_eq!(old.daily_bytes, 1_024_000_000);
        let limits=parse_limits(&json!({"daily_bytes":"1048576","monthly_bytes":"1073741824","daily_unit":"MB","monthly_unit":"GB"}),MonthlyReset::default()).unwrap();
        assert_eq!(limits.monthly_unit, Unit::GB);
        assert!(parse_limits(&json!({"daily_bytes":"3"}), MonthlyReset::default()).is_err());
        assert_eq!(old.monthly_reset, MonthlyReset::default());
        let custom = MonthlyReset {
            day: 31,
            minute: 75,
        };
        let mut legacy = json!({"daily_mb":"0","monthly_mb":"100"});
        assert_eq!(parse_limits(&legacy, custom).unwrap().monthly_reset, custom);
        legacy["reset_day"] = json!("31");
        legacy["reset_minute"] = json!("1440");
        assert!(parse_limits(&legacy, custom).is_err());
        legacy["reset_minute"] = json!("1439");
        assert_eq!(
            parse_limits(&legacy, MonthlyReset::default())
                .unwrap()
                .monthly_reset,
            MonthlyReset {
                day: 31,
                minute: 1439
            }
        );
        let record = |totals: &mut Totals, date, observed, delta| {
            totals.record(
                date,
                ChinaMinute { date, minute: 1 },
                limits.monthly_reset,
                observed,
                delta,
            )
        };
        let mut totals = Totals::default();
        record(&mut totals, 20261128, true, None);
        record(&mut totals, 20261128, true, Some(1048575));
        assert_eq!(limits.reason(&totals), None);
        record(&mut totals, 20261128, true, Some(1));
        assert_eq!(limits.reason(&totals), Some("daily"));
        record(&mut totals, 20261128, true, Some(1 << 30));
        assert_eq!(limits.reason(&totals), Some("both"));
        record(&mut totals, 20261129, false, None);
        assert_eq!(limits.reason(&totals), Some("monthly"));
        record(&mut totals, 20261201, false, None);
        assert_eq!(limits.reason(&totals), None);
    }
}
