// Weekly actions use the device's local clock. Hardware adapters validate the target.
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub time: String,
    pub days: String,
    pub enabled: bool,
    pub operation: Value,
}
pub fn parse(value: &Value, valid: impl Fn(&Value) -> bool) -> Option<Vec<Rule>> {
    let rules: Vec<Rule> = serde_json::from_value(value.clone()).ok()?;
    if rules.len() > 16 {
        return None;
    }
    for (i, r) in rules.iter().enumerate() {
        let t = r.time.as_bytes();
        if t.len() != 5
            || t[2] != b':'
            || !t[..2].iter().all(u8::is_ascii_digit)
            || t[..2] > b"23"[..]
            || !(b'0'..=b'5').contains(&t[3])
            || !t[4].is_ascii_digit()
            || r.days.is_empty()
            || !r.days.bytes().all(|d| (b'1'..=b'7').contains(&d))
            || r.days.as_bytes().windows(2).any(|p| p[0] >= p[1])
            || !valid(&r.operation)
            || r.enabled
                && rules[..i].iter().any(|a| {
                    a.enabled && a.time == r.time && a.days.chars().any(|d| r.days.contains(d))
                })
        {
            return None;
        }
    }
    Some(rules)
}
#[allow(dead_code)] // Device schedulers can reuse the local-clock lookup.
pub fn due<'a>(rules: &'a [Rule], weekday: char, time: &str) -> Option<&'a Value> {
    rules
        .iter()
        .find(|r| r.enabled && r.days.contains(weekday) && r.time == time)
        .map(|r| &r.operation)
}
#[test]
fn weekly_rules() {
    use serde_json::json;
    let r = json!({"enabled":true,"time":"00:00","days":"17","operation":{"mode":"auto"}});
    let v = parse(&json!([r]), |_| true).unwrap();
    assert!(due(&v, '7', "00:00").is_some());
    assert!(due(&v, '2', "00:00").is_none());
    assert!(parse(&json!([r, r]), |_| true).is_none());
    let mut bad = r.clone();
    bad["time"] = json!("24:00");
    assert!(parse(&json!([bad]), |_| true).is_none());
    assert!(parse(&json!([r]), |_| false).is_none());
}

pub fn valid_request(payload: &Value) -> bool {
    let fields = |obj: &Value, keys: &[&str]| {
        obj.as_object()
            .is_some_and(|map| map.keys().all(|k| keys.contains(&k.as_str())))
    };
    let valid = |op: &Value| {
        if !fields(op, &["mode", "rat", "entries", "target"]) {
            return false;
        }
        if op["mode"] == "automatic" {
            return op.as_object().is_some_and(|o| o.len() == 1);
        }
        let Some(entries) = op["entries"].as_array() else {
            return false;
        };
        if !matches!(op["rat"].as_str(), Some("NR" | "LTE" | "NR_NSA"))
            || entries.is_empty()
            || entries.len() > 128
        {
            return false;
        }
        match op["mode"].as_str() {
            Some("band") if op.get("target").is_none_or(|v| v == "band") => entries
                .iter()
                .all(|v| fields(v, &["band"]) && matches!(v["band"].as_u64(), Some(1..=1024))),
            Some("cell") if op["rat"] != "NR_NSA" && op.get("target").is_none() => {
                entries.iter().all(|v| {
                    let (pci, arfcn) = if op["rat"] == "LTE" {
                        (503, 262143)
                    } else {
                        (1007, 3279165)
                    };
                    fields(v, &["pci", "arfcn", "band", "scsType"])
                        && v.get("band")
                            .is_none_or(|b| matches!(b.as_u64(), Some(1..=1024)))
                        && v.get("scsType")
                            .is_none_or(|s| op["rat"] == "NR" && s.as_u64().is_some())
                        && v["pci"].as_u64().is_some_and(|n| n <= pci)
                        && v["arfcn"].as_u64().is_some_and(|n| n <= arfcn)
                })
            }
            _ => false,
        }
    };
    payload.as_object().is_some_and(|o| o.len() == 3)
        && payload["modem"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 128)
        && parse(&payload["previous"], valid).is_some()
        && parse(&payload["rules"], valid).is_some()
}
#[test]
fn schedule_payload() {
    let mut v = serde_json::json!({"modem":"slot1","previous":[],"rules":[{"enabled":true,"days":"12345","time":"09:00","operation":{"mode":"cell","rat":"NR","entries":[{"pci":0,"arfcn":640000}]}}]});
    assert!(valid_request(&v));
    for (field, value) in [("band", 0), ("scsType", -1), ("unknown", 1)] {
        let mut invalid = v.clone();
        invalid["rules"][0]["operation"]["entries"][0][field] = value.into();
        assert!(!valid_request(&invalid));
    }
    v["rules"][0]["operation"]["entries"][0]["pci"] = 1008.into();
    assert!(!valid_request(&v));
}
