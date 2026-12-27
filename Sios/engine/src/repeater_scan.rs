use crate::{
    config::{self, Scope, Snapshot},
    extra_links::{RadioTarget, local_ap_name, radio_targets},
    platform::{Error, Result, call, valid_section},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs::OpenOptions};

pub fn scan(radio: &str) -> Result<Value> {
    if !valid_section(radio) {
        return Err(Error::new("invalid_input", "请选择有效的无线电。"));
    }
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open("/var/lock/sios-repeater-scan.lock")
        .map_err(|_| Error::unavailable("无线扫描"))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(Error::new("busy", "设备正在扫描 Wi-Fi，请稍后重试。"));
        }
    }
    let snapshot = config::snapshot_for(Scope::WirelessRadio, None)?;
    let targets = radio_targets(&snapshot);
    let Some(target) = targets.iter().find(|target| target.id == radio) else {
        return Err(Error::new("unsupported", "该无线电当前无法用于中继扫描。"));
    };

    // On a shared PHY the requested link can return a busy/empty scan while
    // another interface on that PHY can scan all bands.
    let mut primary = scan_on(target);
    if !primary.as_ref().is_ok_and(|data| has_band(data, &target.band)) {
        for alternate in targets.iter().filter(|alternate| {
            alternate.phy == target.phy && alternate.interface != target.interface
        }) {
            if let Ok(data) = scan_on(alternate) {
                if has_band(&data, &target.band) {
                    return scan_results(&data, &snapshot, &target.band);
                }
                if primary.is_err() && data["results"].is_array() {
                    primary = Ok(data);
                }
            }
        }
    }
    scan_results(&primary?, &snapshot, &target.band)
}

fn scan_on(target: &RadioTarget) -> Result<Value> {
    call("iwinfo", "scan", json!({"device":target.interface}))
        .map_err(|_| Error::unavailable("无线扫描"))
}

fn on_band(row: &Value, band: &str) -> bool {
    row["mhz"].as_u64().is_some_and(|mhz| match band {
        "2g" => (2400..=2500).contains(&mhz),
        "5g" => (5000..5900).contains(&mhz),
        _ => false,
    })
}

fn has_band(data: &Value, band: &str) -> bool {
    data["results"]
        .as_array()
        .is_some_and(|rows| rows.iter().any(|row| on_band(row, band)))
}

fn security(encryption: &Value) -> Option<&'static str> {
    if !encryption["enabled"].as_bool()? {
        return Some("none");
    }
    let auth = encryption["authentication"].as_array()?;
    let wpa = encryption["wpa"].as_array()?;
    let psk = auth.iter().any(|v| v == "psk") && wpa.iter().any(|v| v == 2);
    let sae = auth.iter().any(|v| v == "sae") && wpa.iter().any(|v| v == 2 || v == 3);
    match (psk, sae) {
        (true, true) => Some("sae-mixed"),
        (true, false)
            if encryption["ciphers"]
                .as_array()
                .is_some_and(|list| list.iter().any(|v| v == "ccmp")) =>
        {
            Some("psk2")
        }
        (false, true) => Some("sae"),
        _ => None,
    }
}

fn scan_results(data: &Value, snapshot: &Snapshot, band: &str) -> Result<Value> {
    let entries = data["results"]
        .as_array()
        .ok_or_else(|| Error::unavailable("无线扫描"))?;
    let mut rows: Vec<_> = entries
        .iter()
        .filter_map(|row| {
            let ssid = row["ssid"].as_str()?;
            if !on_band(row, band)
                || row["mode"] != "Master"
                || ssid.trim().is_empty()
                || ssid.len() > 32
                || ssid.chars().any(char::is_control)
                || local_ap_name(snapshot, ssid)
            {
                return None;
            }
            let signal = row["signal"].as_i64().filter(|v| (-120..=-1).contains(v))?;
            let channel = row["channel"].as_u64().filter(|v| (1..=233).contains(v));
            Some((ssid, security(&row["encryption"]), signal, channel))
        })
        .collect();
    rows.sort_by_key(|(_, _, signal, _)| std::cmp::Reverse(*signal));
    let mut networks = BTreeSet::new();
    let unsupported = rows
        .iter()
        .filter(|(_, security, _, _)| security.is_none())
        .count();
    let results: Vec<_> = rows.into_iter().filter_map(|(ssid, security, signal, channel)| {
        let security = security?;
        networks.insert((ssid, security)).then(|| json!({"ssid":ssid,"band":band,"security":security,"signal":signal,"channel":channel}))
    }).take(40).collect();
    Ok(json!({"results":results,"unsupported":unsupported}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_personal_enterprise_and_open_security() {
        for (enabled, wpa, authentication, ciphers, expected) in [
            (false, json!([]), json!([]), json!([]), Some("none")),
            (
                true,
                json!([1, 2]),
                json!(["psk"]),
                json!(["tkip", "ccmp"]),
                Some("psk2"),
            ),
            (true, json!([2]), json!(["psk"]), json!(["tkip"]), None),
            (
                true,
                json!([2, 3]),
                json!(["sae", "psk"]),
                json!(["ccmp"]),
                Some("sae-mixed"),
            ),
            (
                true,
                json!([2]),
                json!(["sae"]),
                json!(["ccmp"]),
                Some("sae"),
            ),
            (true, json!([2]), json!(["802.1x"]), json!(["ccmp"]), None),
            (true, json!([3]), json!(["owe"]), json!(["ccmp"]), None),
        ] {
            assert_eq!(
                security(
                    &json!({"enabled":enabled,"wpa":wpa,"authentication":authentication,"ciphers":ciphers})
                ),
                expected
            );
        }
        assert_eq!(security(&Value::Null), None);
    }

    #[test]
    fn shared_phy_results_are_checked_for_the_requested_band() {
        let two_only = json!({"results":[{"mhz":2437},{"mhz":6135}]});
        assert!(!has_band(&json!({"results":[]}), "5g"));
        assert!(!has_band(&two_only, "5g"));
        assert!(has_band(&two_only, "2g"));
        assert!(has_band(&json!({"results":[{"mhz":5180}]}), "5g"));
    }

    #[test]
    fn keeps_strongest_network_per_name_and_security_without_local_or_wrong_band_rows() {
        let snapshot = Snapshot::from([(
            "wireless".into(),
            json!({"ap":{"mode":"ap","ssid":"local"}}),
        )]);
        let row = |ssid: &str, mhz, signal| json!({"ssid":ssid,"mhz":mhz,"signal":signal,"channel":36,"mode":"Master","bssid":"fixture","encryption":{"enabled":false}});
        let data = json!({"results":[row("near",5180,-69),row("near",5180,-51),row("local",5180,-20),row("",5180,-40),row("other band",2412,-31)]});
        assert_eq!(
            scan_results(&data, &snapshot, "5g").unwrap(),
            json!({"results":[{"ssid":"near","band":"5g","signal":-51,"channel":36,"security":"none"}],"unsupported":0})
        );
        assert!(scan_results(&json!({}), &snapshot, "5g").is_err());
        assert_eq!(
            scan_results(&json!({"results":[]}), &snapshot, "5g").unwrap()["results"],
            json!([])
        );
    }
}
