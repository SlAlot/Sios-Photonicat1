//! Reader for the versioned, local radio feed. No modem linkage, shell or RPC.
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};

fn clock() -> Option<u64> {
    fs::read_to_string("/proc/uptime")
        .ok()?
        .split('.')
        .next()?
        .parse()
        .ok()
}
fn fresh(at: u64, now: u64, limit: u64) -> bool {
    now.checked_sub(at).is_some_and(|age| age <= limit)
}
pub(crate) fn links() -> Option<Value> {
    let v: Value = serde_json::from_slice(&fs::read("/tmp/sios-radio/links").ok()?).ok()?;
    fresh(v["uptime"].as_u64()?, clock()?, 8).then_some(v)
}
pub(crate) fn connected(route: bool) -> Option<bool> {
    let net = links()?;
    Some(["modem5g", "modem5g_6"].iter().any(|&key| {
        let link = &net[key];
        link["up"] == true
            && (!route
                || link["route"].as_array().is_some_and(|rs| {
                    rs.iter().any(|r| {
                        r["mask"] == 0
                            && (r["target"] == "0.0.0.0" || r["target"] == "::")
                            && r["table"].is_null()
                    })
                }))
    }))
}
fn vector(text: &str, count: usize) -> Option<Vec<i64>> {
    let row: Vec<_> = text
        .split(',')
        .take(count + 1)
        .map(str::parse::<i64>)
        .collect::<Result<_, _>>()
        .ok()?;
    (row.len() == count).then_some(row)
}
fn live(text: &str, now: u64) -> Option<Value> {
    let m: BTreeMap<_, _> = text
        .split_whitespace()
        .filter_map(|p| p.split_once('='))
        .collect();
    let up = m.get("uptime")?.parse().ok()?;
    if !fresh(up, now, 4) {
        return None;
    }
    let mut v = json!({"uptime":up,"schema":1});
    for (key, size, ttl) in [
        ("nrthroughput", 6, 5),
        ("ltethroughput", 6, 5),
        ("cscon", 4, 300),
        ("enwrejac", 12, 300),
    ] {
        let Some(age) = m
            .get(format!("{key}_age").as_str())
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        let Some(a) = m.get(key).and_then(|s| vector(s, size)) else {
            continue;
        };
        if age.saturating_add(now - up) > ttl || a.iter().any(|&n| n < 0 || n > u32::MAX as i64) {
            continue;
        }
        v[key] = if size == 6 {
            json!({"dl":a[0],"ul":a[1],"dlBler":a[2],"ulBler":a[3],"dlGrant":a[4],"ulGrant":a[5]})
        } else if size == 4 {
            json!({"mode":a[0],"state":a[1],"access":a[2],"core":a[3]})
        } else {
            json!({"auth":a[0],"core":a[1],"attach":a[2],"registration":a[3],"rat":a[7],"service":a[8],"esm":a[9],"result":a[10],"procedure":a[11]})
        };
        v[key]["ageSec"] = json!(age + now - up);
    }
    for (k, val) in m {
        if let Some(iface) = k.strip_suffix(".kbps")
            && (iface.starts_with("phy") || iface.starts_with("ccmni") || iface == "eth0")
            && let Some(rate) = vector(val, 2)
            && rate.iter().all(|&x| (0..=100_000_000).contains(&x))
        {
            v["kbps"][iface] = json!(rate);
        }
        if let Some(iface) = k.strip_suffix(".delta")
            && iface.starts_with("phy")
            && let Some(delta) = vector(val, 2)
            && delta.iter().all(|&x| x >= 0)
        {
            v["radioDelta"][iface] = json!({"mpdu":delta[0],"delimiter":delta[1]});
        }
        if k.starts_with("phy")
            && k.ends_with(".rx")
            && let Some(a) = vector(val, 4)
        {
            v["wifi"][k.trim_end_matches(".rx")] =
                json!({"mpdu":a[0],"delimiter":a[1],"length":a[2],"fifo":a[3]});
        }
    }
    Some(v)
}
pub(crate) fn latest() -> Value {
    fs::read_to_string("/tmp/sios-radio/latest")
        .ok()
        .and_then(|s| live(&s, clock()?))
        .unwrap_or(Value::Null)
}
pub(crate) fn diagnostic(cache: &str, now: u64) -> Value {
    let mut v = json!({"live":latest()});
    let m: BTreeMap<_, _> = cache.lines().filter_map(|p| p.split_once('=')).collect();
    let Some(at) = m.get("DETAIL_UPDATED").and_then(|s| s.parse::<u64>().ok()) else {
        return v;
    };
    if !fresh(at, now, 120) {
        return v;
    }
    v["sampleEpoch"] = json!(at);
    let row = |key: &str, n| m.get(key).and_then(|s| vector(s, n));
    if let Some(a) = row("ACCESS_TOTALS", 19)
        && a.iter().all(|&x| x >= 0)
    {
        for (i, rat) in ["lte", "nr"].iter().enumerate() {
            let j = i * 2;
            let k = 8 + 4 * i;
            v["access"][*rat] = json!({"rach":a[j],"rachFail":a[j+1],"handover":a[4+j],"handoverFail":a[5+j],"rrc":a[k],"rrcFail":a[k+1],"linkFail":a[k+2],"durationRaw":a[k+3]});
        }
        v["access"]["scg"] = json!({"changes":a[16],"changeFail":a[17],"loadFail":a[18]});
    }
    if m.get("REGISTERED") != Some(&"YES") {
        return v;
    }
    if let Some(a) = row("ENDC", 2)
        && a.iter().all(|x| matches!(x, 0 | 1))
    {
        v["endc"] = json!({"available":a[0]==1,"restricted":a[1]==1});
    }
    for key in ["SSB_RSRP", "TRS_RSRP", "SSB_SNR", "TRS_SNR"] {
        if let Some(a) = row(key, 4) {
            let range = if key.ends_with("RSRP") {
                -170..=-20
            } else {
                -60..=80
            };
            let paths: Vec<_> = a.iter().map(|n| range.contains(n).then_some(n)).collect();
            if paths.iter().any(Option::is_some) {
                v["paths"][key] = json!(paths)
            }
        }
    }
    for rat in ["NR", "LTE"] {
        let Some(raw) = m.get(format!("RF_{rat}").as_str()) else {
            continue;
        };
        let mut carriers = Vec::new();
        for (i, r) in raw.split(';').take(9).enumerate() {
            let Some(a) = vector(r, 18) else { continue };
            if !(1..=1024).contains(&a[0])
                || !(0..=1007).contains(&a[1])
                || !(0..=3279165).contains(&a[2])
            {
                continue;
            }
            let checked = |j: usize, lo: i64, hi: i64| {
                (a[j] != 255 && (lo..=hi).contains(&a[j])).then_some(a[j])
            };
            let ul = i == 0 || a[17] == 1;
            let uplink = |j, lo, hi| if ul { checked(j, lo, hi) } else { None };
            carriers.push(json!({"primary":i==0,"band":a[0],"pci":a[1],"channel":a[2],"ulConfigured":checked(17,0,1),
                "mcs":[checked(3,0,31),uplink(4,0,31)],"rb":[checked(5,0,275),uplink(6,0,275)],
                "mimo":[checked(7,1,8),uplink(8,1,8)],"modRaw":[checked(9,0,16),uplink(10,0,16)],
                "puschRaw":uplink(11,-60,50),"pucchRaw":uplink(12,-60,50),
                "bwpRaw":[checked(13,0,254),uplink(14,0,254)],"throughputRaw":[checked(15,0,65534),uplink(16,0,65534)]}));
        }
        v["carriers"][rat] = json!(carriers);
        if let Some(s) = m.get(format!("MEAS_{rat}").as_str()) {
            let measurements: Vec<_> = s.split(';').take(9).filter_map(|r| vector(r, 6)).collect();
            v["measurementsRaw"][rat] = json!(measurements);
        }
    }
    v
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn background_errors_do_not_imply_client_loss() {
        let v = live(
            "uptime=100 phy3.1-ap0.kbps=0,0 phy3.1-ap0.delta=185,1162 ccmni2.kbps=200,30",
            101,
        )
        .unwrap();
        assert_eq!(v["kbps"]["phy3.1-ap0"], json!([0, 0]));
        assert_eq!(v["radioDelta"]["phy3.1-ap0"]["delimiter"], 1162);
        assert!(v["loss"].is_null());
    }
    #[test]
    fn expiry_and_shape() {
        let s =
            "uptime=10 nrthroughput_age=3 nrthroughput=100,80,2,3,4,5 cscon_age=0 cscon=1,8,5,1";
        assert_eq!(live(s, 11).unwrap()["nrthroughput"]["ul"], 80);
        assert!(live(s, 13).unwrap()["nrthroughput"].is_null());
        assert!(live(s, 15).is_none() && live(s, 9).is_none());
        assert!(live("uptime=1 cscon_age=0 cscon=1,2", 1).unwrap()["cscon"].is_null());
    }
    #[test]
    fn sentinels_and_privacy() {
        let s = "DETAIL_UPDATED=8\nREGISTERED=YES\nIMEI=private\nSSB_RSRP=-255,-255,-255,-255\nTRS_SNR=2,4,-255,7\nRF_NR=78,488,627264,1,25,16,4,4,2,1,4,10,5,11,11,62,86,1;78,505,633984,30,255,241,255,3,255,3,255,255,255,11,255,0,0,0";
        let d = diagnostic(s, 10);
        assert_eq!(d["carriers"]["NR"][0]["puschRaw"], 10);
        assert!(d["carriers"]["NR"][1]["mcs"][1].is_null());
        assert!(d["paths"]["TRS_SNR"][2].is_null() && d["paths"]["SSB_RSRP"].is_null());
        assert!(!d.to_string().contains("private"));
        assert!(diagnostic(s, 129)["carriers"].is_null());
    }
}
