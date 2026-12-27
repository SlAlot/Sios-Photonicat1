// Only the local QModem worker publishes these volatile records. Keep AT
// measurements authoritative and never infer a 5QI from QCI or AMBR.
use serde_json::{Value, json};
use std::fs;

fn status<'a>(record: &'a str, generation: &str, now: u64) -> Option<(u32, &'a str, u64)> {
    let tokens: Vec<_> = record.split_whitespace().collect();
    let ["state", gen_id, pid, stamp, state] = tokens.as_slice() else {
        return None;
    };
    if generation.is_empty()
        || *gen_id != generation
        || !matches!(
            *state,
            "qmiEmpty" | "qmiTimeout" | "qmiError" | "qmiUnparsed" | "qmiInactive" | "qmiUnbound"
        )
    {
        return None;
    }
    let age = now.checked_sub(stamp.parse().ok()?)?;
    let pid = pid.parse().ok()?;
    (age < 60 && pid > 1).then_some((pid, *state, age))
}

fn decode(record: &str, generation: &str, now: u64, sa: bool) -> Option<(u32, u8, u64)> {
    let tokens: Vec<_> = record.split_whitespace().collect();
    let ["v2", gen_id, pid, stamp, lte, nr] = tokens.as_slice() else {
        return None;
    };
    if generation.is_empty() || *gen_id != generation {
        return None;
    }
    let age = now.checked_sub(stamp.parse().ok()?)?;
    let pid = pid.parse().ok()?;
    let lte = lte.parse::<u8>().ok()?;
    let nr = nr.parse::<u8>().ok()?;
    if lte == 255 || nr == 255 {
        return None;
    }
    let qi = if sa { nr } else { lte };
    (age < 60 && pid > 1 && (1..=254).contains(&qi)).then_some((pid, qi, age))
}

// qmodem.network_info already caches its reply for ten seconds. Reuse it
// without a second round of AT commands on each Sios page refresh.
fn downlink(reply: &Value) -> Option<u8> {
    let mut rows = reply["modem_info"]
        .as_array()?
        .iter()
        .filter(|r| r["key"] == "CQI DL");
    let value = &rows.next()?["value"];
    let n = match value {
        Value::String(s) => s.trim().parse::<u8>().ok()?,
        _ => u8::try_from(value.as_u64()?).ok()?,
    };
    (rows.next().is_none() && n <= 15).then_some(n)
}

fn cached_downlink(slot: &str) -> Option<u8> {
    use std::os::unix::fs::MetadataExt;
    let path = format!("/tmp/cache_network_info_{slot}");
    let meta = fs::symlink_metadata(&path).ok()?;
    let start = fs::metadata(format!("/var/run/qmodem/{slot}_dir/generation"))
        .ok()?
        .modified()
        .ok()?;
    let stamp = meta.modified().ok()?;
    if !meta.is_file()
        || meta.uid() != 0
        || meta.len() > 65536
        || stamp <= start
        || stamp.elapsed().ok()?.as_secs() >= 10
    {
        return None;
    }
    let reply = serde_json::from_slice(&fs::read(&path).ok()?).ok()?;
    downlink(&reply)
}

pub fn supplement(data: &mut Value) -> Option<()> {
    let slot = data["modem"].as_str()?;
    if slot.is_empty()
        || slot.len() > 64
        || !slot
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return None;
    }
    let radio = &data["radio"];
    if data["profile"]["section"] != slot
        || radio["model"] != "rm550v-gl"
        || radio["stale"] != false
    {
        return None;
    }
    if radio["subscriptionAmbiguous"] != true && radio["subscription"]["stale"] != true {
        if let Some(dl) = cached_downlink(slot) {
            data["radio"]["qmodemCqiDl"] = json!(dl);
        }
    }
    let slot = data["modem"].as_str()?;
    let radio = &data["radio"];
    if !radio["sessionQos"].is_null() {
        return None;
    }
    let sa = match radio["serving"][0]["networkMode"].as_str()? {
        "5G SA" => true,
        "4G LTE" | "5G NSA" => false,
        _ => return None,
    };
    let dir = format!("/var/run/qmodem/{slot}_dir");
    let generation = fs::read_to_string(format!("{dir}/generation")).ok()?;
    let record = fs::read_to_string(format!("{dir}/sios-qos")).ok()?;
    let uptime = fs::read_to_string("/proc/uptime").ok()?;
    let now = uptime.split_once('.')?.0.parse().ok()?;
    let (pid, qi, age, state) = match decode(&record, generation.trim(), now, sa) {
        Some((pid, qi, age)) => (pid, Some(qi), age, "reported"),
        None => {
            let (pid, state, age) = status(&record, generation.trim(), now)?;
            (pid, None, age, state)
        }
    };
    let exe = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    if exe != std::path::Path::new("/usr/bin/quectel-CM-M")
        || fs::read_to_string(format!("{dir}/generation")).ok()? != generation
    {
        return None;
    }
    data["radio"]["qosState"] = json!(state);
    let Some(qi) = qi else {
        return Some(());
    };
    let mut value = json!({"source":"QMI-QOS","ageMs":age*1000,"stale":false});
    if sa {
        value["kind"] = json!("Session-AMBR");
        value["fiveQi"] = json!(qi);
    } else {
        value["qci"] = json!(qi);
    }
    data["radio"]["sessionQos"] = value;
    Some(())
}

#[test]
fn reject_stale_wrong_worker_and_invalid_class() {
    assert_eq!(
        decode("v2 1-2 55 91 0 9", "1-2", 100, true),
        Some((55, 9, 9))
    );
    assert_eq!(
        decode("v2 1-2 55 91 7 9", "1-2", 100, false),
        Some((55, 7, 9))
    );
    assert_eq!(decode("v2 1-2 55 91 0 9", "1-2", 100, false), None);
    for bad in [
        "v2 1-3 55 91 0 9",
        "v2 1-2 1 91 0 9",
        "v2 1-2 55 40 0 9",
        "v2 1-2 55 101 0 9",
        "v2 1-2 55 91 7 0",
        "v2 1-2 55 91 0 255",
        "v2 1-2 55 91 0 9 7",
        "",
        "1-3 55 91 9",
        "1-2 1 91 9",
        "1-2 55 40 9",
        "1-2 55 101 9",
        "1-2 55 91 0",
        "1-2 55 91 255",
        "1-2 55 91 9 7",
    ] {
        assert_eq!(decode(bad, "1-2", 100, true), None);
    }
}

#[test]
fn require_fresh_known_state_for_current_session() {
    let record = "state 1-2 55 91 qmiEmpty";
    assert_eq!(status(record, "1-2", 100), Some((55, "qmiEmpty", 9)));
    assert_eq!(decode(record, "1-2", 100, true), None);
    assert_eq!(status(record, "1-3", 100), None);
    assert_eq!(status(record, "1-2", 151), None);
    assert_eq!(status(record, "1-2", 90), None);
    assert_eq!(status("state 1-2 55 91 reported", "1-2", 100), None);
    assert_eq!(status("state 1-2 1 91 qmiEmpty", "1-2", 100), None);
}

#[test]
fn only_unambiguous_qmodem_downlink() {
    let dl = json!({"key":"CQI DL","value":"7"});
    let ul = json!({"key":"CQI UL","value":"13"});
    assert_eq!(downlink(&json!({"modem_info":[ul,dl]})), Some(7));
    assert_eq!(downlink(&json!({"modem_info":[ul]})), None);
    assert_eq!(downlink(&json!({"modem_info":[dl,dl]})), None);
    assert_eq!(
        downlink(&json!({"modem_info":[{"key":"CQI DL","value":0}]})),
        Some(0)
    );
    assert_eq!(
        downlink(&json!({"modem_info":[{"key":"CQI DL","value":"16"}]})),
        None
    );
}
