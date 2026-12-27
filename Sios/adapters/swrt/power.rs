// The SWRT driver owns the MCU, calibration and schedule rollback.
use super::*;
use crate::platform::run;
const SERVICE: &str = "luci.swrt_power";
fn request(op: &str, args: Value) -> Result<Value> {
    let raw = run(
        "ubus",
        &["-t", "24", "call", SERVICE, op, &args.to_string()],
    )?;
    let v: Value = serde_json::from_str(&raw).map_err(|_| offline())?;
    if v["ok"] != true {
        return Err(Error::new(
            "unconfirmed",
            "光影猫电源服务未确认操作，请重新读取。",
        ));
    }
    Ok(v)
}
fn range(v: &Value, lo: i64, hi: i64) -> Result<i64> {
    v.as_i64()
        .filter(|x| (lo..=hi).contains(x))
        .ok_or_else(offline)
}
fn time(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && [b[0], b[1], b[3], b[4]].iter().all(u8::is_ascii_digit)
        && &b[..2] <= b"23"
        && &b[3..] <= b"59"
}
fn clock(row: &Value) -> Option<String> {
    Some(format!(
        "{:02}:{:02}",
        range(&row["hour"], 0, 23).ok()?,
        range(&row["minute"], 0, 59).ok()?
    ))
}
fn normalize(s: &Value, p: &Value) -> Result<Value> {
    let b = &s["battery"];
    let reference = range(&p["full_reference"], 0, 99)?;
    if (reference != 0 && reference < 90) || b["full_reference"] != reference {
        return Err(offline());
    }
    let revision = s["revision"]
        .as_str()
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(offline)?;
    let car = &s["car"];
    let seconds = range(&car["timeout"], 0, 36000)?;
    let events = s["events"]
        .as_array()
        .filter(|e| e.len() <= 12)
        .ok_or_else(offline)?;
    let mut start = None;
    let mut stop = None;
    let daily = events.len() == 2
        && events.iter().all(|e| {
            if e["enabled"] != 1 || e["enable-bits"] != 56 || e["dow-bits"] != 127 {
                return false;
            }
            match e["action"].as_i64() {
                Some(1) => start = clock(e),
                Some(0) => stop = clock(e),
                _ => return false,
            }
            true
        })
        && start.is_some()
        && stop.is_some()
        && start != stop;
    let mode = match range(&car["state"], 0, 1)? {
        1 if events.is_empty() && seconds >= 60 && seconds % 60 == 0 => "ups",
        0 if events.is_empty() => "manual",
        0 if daily => "daily",
        _ => "custom",
    };
    let temp = range(&b["temperature"], -40, 125)?;
    Ok(
        json!({"revision":revision,"mode":mode,"start":start,"stop":stop,"minutes":seconds/60,
        "armed":car["armed"].as_bool(),"countdown":car["countdown"].as_i64().filter(|x|*x>=0),
        "capacity":range(&p["capacity_mah"],1000,20000)?,"reference":reference,
        "percent":range(&b["display_percentage"],0,100)?,"raw":range(&b["percentage"],0,100)?,
        "external":b["external_power"].as_bool().ok_or_else(offline)?,
        "batteryMv":range(&b["battery_mv"],2500,5000)?,"supplyMv":range(&b["supply_mv"],0,24000)?,
        "boardC":(temp!=0).then_some(temp)}),
    )
}
pub fn read() -> Result<Value> {
    if !matches!(std::fs::symlink_metadata("/etc/sios/disable-battery"), Err(e) if e.kind()==std::io::ErrorKind::NotFound) { return Err(unsupported()); }
    normalize(
        &request("status", json!({}))?,
        &request("battery_capacity", json!({}))?,
    )
}
#[derive(Deserialize)]
struct Edit {
    section: String,
    revision: String,
    capacity: i64,
    reference: i64,
    confirm: bool,
    #[serde(flatten)]
    change: Change,
}
#[derive(Deserialize)]
#[serde(tag = "action", deny_unknown_fields)]
enum Change {
    Manual,
    Ups { minutes: u16 },
    Daily { start: String, stop: String },
    Capacity { mah: u32 },
    Full,
    Reset,
}
fn plan(p: &Edit, old: &Value) -> Result<(&'static str, Value)> {
    if p.section != "power" || !p.confirm {
        return Err(invalid());
    }
    if old["revision"] != p.revision
        || old["capacity"] != p.capacity
        || old["reference"] != p.reference
    {
        return Err(conflict());
    }
    let mode = match &p.change {
        Change::Manual => "manual",
        Change::Ups { minutes } if (1..=600).contains(minutes) && old["external"] == true => "ups",
        Change::Daily { start, stop } if time(start) && time(stop) && start != stop => "daily",
        Change::Capacity { mah } if (1000..=20000).contains(mah) => {
            return Ok(("set_battery_capacity", json!({"capacity_mah":mah})));
        }
        Change::Reset => return Ok(("reset_battery_calibration", json!({}))),
        Change::Full
            if old["external"] == true
                && old["supplyMv"].as_i64() >= Some(4700)
                && old["raw"].as_i64() >= Some(90) =>
        {
            return Ok(("record_battery_full", json!({})));
        }
        _ => return Err(invalid()),
    };
    let mut args =
        json!({"mode":mode,"minutes":0,"start":"","stop":"","confirm":1,"revision":p.revision});
    match &p.change {
        Change::Ups { minutes } => args["minutes"] = json!(minutes),
        Change::Daily { start, stop } => {
            args["start"] = json!(start);
            args["stop"] = json!(stop);
        }
        _ => {}
    }
    Ok(("configure", args))
}
pub fn save(args: &Value) -> Result<Value> {
    if args["section"] != "power" {
        return Err(invalid());
    }
    let edit: Edit = serde_json::from_str(args["payload"].as_str().ok_or_else(invalid)?)
        .map_err(|_| invalid())?;
    let old = read()?;
    let (op, body) = plan(&edit, &old)?;
    let reply = request(op, body.clone())?;
    let new = read()?;
    let verified = match edit.change {
        Change::Full => {
            new["reference"] == reply["full_reference"] && new["capacity"] == edit.capacity
        }
        Change::Reset => new["reference"] == 0 && new["capacity"] == edit.capacity,
        Change::Capacity { mah } => new["capacity"] == mah,
        Change::Manual => new["mode"] == "manual",
        Change::Ups { minutes } => new["mode"] == "ups" && new["minutes"] == minutes,
        Change::Daily { start, stop } => {
            new["mode"] == "daily" && new["start"] == start && new["stop"] == stop
        }
    };
    if !verified {
        return Err(Error::new(
            "verification",
            "电源设置回读不一致，请重新读取。",
        ));
    }
    Ok(json!({"ok":true,"power":new}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn policy() {
        let mut body = json!({"section":"power","revision":"r","capacity":6800,"reference":0,"confirm":true,"action":"Ups","minutes":5});
        let old = json!({"revision":"r","capacity":6800,"reference":0,"external":true});
        let run = |v: Value| plan(&serde_json::from_value(v).map_err(|_| invalid())?, &old);
        assert!(run(body.clone()).is_ok());
        body["minutes"] = json!(601);
        assert!(run(body.clone()).is_err());
        body["minutes"] = json!(5);
        body["extra"] = json!(1);
        assert!(run(body).is_err());
        assert!(time("23:59") && !time("24:00") && !time("08:60") && !time("a1:10"));
    }
}
