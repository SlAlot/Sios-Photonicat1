//! SoftBank Air6 / 39Wrt native status provider.
use crate::{
    clients, network,
    platform::{Error, Result, call, uci},
};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, thread};

const BOARD: &str = "softbank,air6-a775";
const FIRMWARE_BOARD: &str = "softbank,air6";
const MODEM: &str = "air6";
const MODEL: &str = "RG620";
const RADIOS: [(&str, &str); 3] = [("ra0", "2g"), ("rai0", "5g"), ("rax0", "6g")];

pub fn active() -> bool {
    fs::read_to_string("/tmp/sysinfo/board_name")
        .is_ok_and(|board| board.trim() == BOARD || (board.trim() == FIRMWARE_BOARD && firmware()))
}

pub fn firmware() -> bool {
    fs::read_to_string("/etc/sios/air6").is_ok_and(|board| board.trim() == FIRMWARE_BOARD)
}

pub(crate) fn firmware_version() -> Option<String> {
    if !firmware() {
        return None;
    }
    let module = fs::read_to_string("/usr/share/ucode/luci/version.uc").ok()?;
    let (_, value) = module.split_once("export const revision = '")?;
    let (version, _) = value.split_once('\'')?;
    Some(format!("Sios {} / LuCI {version}", super::VERSION))
}

pub(crate) fn uses_mac80211() -> bool {
    firmware() && fs::read_to_string("/etc/sios/air6-wifi-backend")
        .is_ok_and(|backend| backend.trim() == "mac80211")
}

pub(crate) fn ap_interfaces() -> Vec<(String, String)> {
    if !uses_mac80211() {
        return RADIOS.into_iter().map(|(name, band)| (name.into(), band.into())).collect();
    }
    let status = call("network.wireless", "status", json!({})).unwrap_or_default();
    let mut interfaces = Vec::new();
    for (_, radio) in status.as_object().into_iter().flatten() {
        let Some(band @ ("2g" | "5g" | "6g")) = radio["config"]["band"].as_str() else { continue };
        if radio["up"] != true {
            continue;
        }
        for ap in radio["interfaces"].as_array().into_iter().flatten() {
            if ap["config"]["mode"] == "ap"
                && let Some(name) = ap["ifname"].as_str().filter(|name| crate::platform::valid_ifname(name))
                && !interfaces.iter().any(|(iface, _)| iface == name)
            {
                interfaces.push((name.into(), band.into()));
            }
        }
    }
    interfaces
}

pub(crate) fn lan_ap_active() -> bool {
    ap_interfaces().iter().any(|(iface, _)| {
        fs::read_link(format!("/sys/class/net/{iface}/master"))
            .is_ok_and(|name| name.ends_with("br-lan"))
    })
}

pub fn unsupported() -> Error {
    Error::new(
        "unsupported",
        if firmware() {
            "当前 Air 6 的 Sios 未接入此功能。可在 LuCI 检查相关设置。"
        } else {
            "该设置暂未适配 Air6，请使用设备原有管理界面。"
        },
    )
}

pub fn modems() -> Value {
    json!([{"id":MODEM,"model":MODEL}])
}

#[cfg(unix)]
fn telemetry() -> Option<Value> {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        os::unix::net::UnixStream,
        time::Duration,
    };

    let mut socket = UnixStream::connect("/var/run/quectel-rg620-singal/rpc.sock").ok()?;
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    socket
        .set_write_timeout(Some(Duration::from_millis(500)))
        .ok()?;
    let request = json!({"jsonrpc":"2.0","id":1,"method":"telemetry.get","params":{"topics":[
        "cellular.network.registration", "cellular.radio.presentation", "cellular.radio.cells",
        "cellular.radio.carriers"
    ]}});
    writeln!(socket, "{request}").ok()?;
    let mut reply = String::new();
    BufReader::new(socket.take(256 * 1024))
        .read_line(&mut reply)
        .ok()?;
    if !reply.ends_with('\n') {
        return None;
    }
    let reply: Value = serde_json::from_str(&reply).ok()?;
    let result = &reply["result"];
    (reply["id"] == 1 && result["schema_version"] == 1 && result["topics"].is_object())
        .then(|| result.clone())
}

#[cfg(not(unix))]
fn telemetry() -> Option<Value> {
    None
}

fn measurement<'a>(row: &'a Value, key: &str) -> &'a Value {
    let field = &row[key];
    if field["status"] == "valid" {
        &field["value"]
    } else {
        &Value::Null
    }
}

fn operator(reported: &str) -> &str {
    let name = reported.trim();
    let key: String = name.chars()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '-' | '_' | '.'))
        .flat_map(char::to_lowercase)
        .collect();
    match key.as_str() {
        "46000" | "46002" | "46004" | "46007" | "46008" | "46013" | "chinamobile" | "chnmobile" | "cmcc"
        | "中國移動" | "中国移动通信" => "中国移动",
        "46001" | "46006" | "46009" | "46010" | "chinaunicom" | "unicom" | "cucc" | "chunicom" | "chnunicom"
        | "中國聯通" | "中国联合网络通信" => "中国联通",
        "46003" | "46005" | "46011" | "46012" | "chinatelecom" | "chntelecom" | "ctcc" | "中國電信" => "中国电信",
        "46015" | "chinabroadnet" | "broadnet" | "cbn" | "chinabroadcastingnetwork"
        | "中國廣電" | "中国广播电视网络" | "中国广电网络" => "中国广电",
        "46020" | "chinatietong" | "chinarailcom" | "中國鐵通" => "中国铁通",
        _ => name,
    }
}

#[cfg(test)]
#[test]
fn mainland_operator_names_match_modem_labels_and_numeric_codes() {
    for (reported, expected) in [
        (" CHINA BROADNET ", "中国广电"),
        ("460-15", "中国广电"),
        ("China Unicom", "中国联通"),
        ("CHN-UNICOM", "中国联通"),
        ("460 09", "中国联通"),
        ("CMCC", "中国移动"),
        ("CHINA TELECOM", "中国电信"),
        ("中国移动VIP服务", "中国移动VIP服务"),
        ("46020", "中国铁通"),
        ("46099", "46099"),
        ("SoftBank", "SoftBank"),
        ("45407", "45407"),
    ] {
        assert_eq!(operator(reported), expected);
        let cache = format!("UPDATED=1000\nRAT=5G\nREGISTERED=YES\nOPERATOR={reported}\n");
        assert_eq!(modem_cache(&cache, 1000)["operator"], expected);
        assert!(modem_cache(&cache, 1121)["operator"].is_null());
    }
}

fn rat(row: &Value, generation: &str) -> &'static str {
    match row["rat"].as_str() {
        Some("nr") => "NR",
        Some("lte") => "LTE",
        Some("wcdma" | "umts" | "tdscdma" | "3g") => "3G",
        Some("gsm" | "geran" | "2g") => "2G",
        _ => match generation {
            "5G" => "NR",
            "4G" => "LTE",
            "3G" => "3G",
            "2G" => "2G",
            _ => "",
        },
    }
}

fn radio(snapshot: Option<Value>) -> Value {
    let snapshot = snapshot.unwrap_or(Value::Null);
    let topic = |name: &str| &snapshot["topics"][format!("cellular.{name}")];
    let fresh = |name: &str| {
        let row = topic(name);
        if matches!(row["status"].as_str(), Some("ok" | "partial"))
            && row["radio_epoch"] == snapshot["radio_epoch"]
        {
            &row["data"]
        } else {
            &Value::Null
        }
    };
    let presentation = fresh("radio.presentation");
    let registration = fresh("network.registration");
    let cells = fresh("radio.cells");
    let generation = presentation["generation"].as_str().unwrap_or("");
    let mode = match presentation["mode"].as_str() {
        Some("nr_sa") => "5G SA",
        Some("nr_nsa") => "5G NSA",
        _ => generation,
    };
    let plmn = match (
        measurement(registration, "mcc").as_str(),
        measurement(registration, "mnc").as_str(),
    ) {
        (Some(mcc), Some(mnc)) => format!("{mcc}{mnc}"),
        _ => String::new(),
    };
    let inventory = fresh("radio.carriers");
    let mut carriers = Vec::new();
    for (group, role) in [("primary", "pcc"), ("secondary", "scc")] {
        for entry in inventory[group].as_array().into_iter().flatten().take(32) {
            let rat = rat(entry, generation);
            let band = measurement(entry, "band")
                .as_u64()
                .and_then(|band| match rat {
                    "NR" => Some(format!("n{band}")),
                    "LTE" => Some(format!("B{band}")),
                    _ => None,
                });
            carriers.push(json!({"rat":rat,"role":role,"band":band,
                "active":role=="pcc" || entry["active"]==true,
                "pci":measurement(entry,"pci"),"channel":measurement(entry,"arfcn"),
                "dlBandwidthMHz":measurement(entry,"dl_bandwidth"),"ulBandwidthMHz":measurement(entry,"ul_bandwidth")}));
        }
    }
    let mut serving = Vec::new();
    let mut neighbors = Vec::new();
    for entry in cells["cells"].as_array().into_iter().flatten().take(64) {
        let role = match entry["role"].as_str() {
            Some("neighbor") => "neighbor",
            Some("secondary") => "scc",
            Some("primary" | "serving") => "pcc",
            _ => continue,
        };
        let rat = rat(entry, generation);
        let channel = measurement(entry, "arfcn");
        let pci = measurement(entry, "pci");
        let same_channel = |carrier: &&Value| {
            !channel.is_null() && carrier["rat"] == rat && carrier["channel"] == *channel
        };
        let matched = carriers
            .iter()
            .filter(same_channel)
            .find(|row| !pci.is_null() && row["pci"] == *pci);
        let band = measurement(entry, "band").as_u64()
            .filter(|band| (1..=1024).contains(band))
            .and_then(|band| match rat {
                "NR" => Some(format!("n{band}")),
                "LTE" => Some(format!("B{band}")),
                _ => None,
            });
        let mut row = json!({"rat":rat,"role":role,"networkMode":mode,"band":band,"pci":pci,"channel":channel,
            "rsrp":measurement(entry,"rsrp"), "rsrq":measurement(entry,"rsrq"),
            "rssi":measurement(entry,"rssi"), "sinr":measurement(entry,"sinr"),
            "cellId":measurement(entry,"cell_id"), "tac":measurement(entry,"tac"),
            "observedAtMs":topic("radio.cells")["observed_at_ms"],
            "dlBandwidthMHz":matched.map(|item| &item["dlBandwidthMHz"]),
            "ulBandwidthMHz":matched.map(|item| &item["ulBandwidthMHz"])});
        if band.is_some() {
            row["bandSource"] = json!("reported");
        }
        attach_cell_band(&mut row, &carriers);
        if role == "neighbor" {
            neighbors.push(row);
        } else {
            serving.push(row);
        }
    }
    let pending = cells.is_null() && topic("radio.cells")["reason"] == "initializing";
    let neighbor_status = if cells.is_object() {
        "reported"
    } else if pending {
        "pending"
    } else {
        "unavailable"
    };
    json!({"operator":operator(&plmn),"networkGeneration":generation,"modemId":MODEM,"model":MODEL,
        "stale":cells.is_null(),"pending":pending,"age":topic("radio.cells")["age_ms"],
        "serving":serving,"carriers":carriers,"neighbors":neighbors,"neighborsSupported":true,
        "neighborState":{"status":neighbor_status},"lockCell":false,"temperature":modem_temperature()})
}

// The native helper places the cell matching the registration CID first.
fn native_cells(records: &str, rat: &str) -> Option<(Value, Vec<Value>)> {
    let nr = rat == "NR";
    let mut rows = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for record in records.split(';').take(20) {
        let fields: Vec<_> = record.split(',').collect();
        let [index, cid, tac, plmn, pci, channel, rssi, rsrp, rsrq, sinr] = fields.as_slice() else {
            continue;
        };
        let (Ok(index @ 0..=19), Ok(pci), Ok(channel)) =
            (index.parse::<u8>(), pci.parse::<u16>(), channel.parse::<u32>()) else {
            continue;
        };
        if pci > if nr { 1007 } else { 503 } ||
            channel > if nr { 3_279_165 } else { 65_535 } || nr && channel == 0 {
            continue;
        }
        let metric = |text: &str, scale, range: std::ops::RangeInclusive<f64>| {
            text.parse::<f64>().ok().map(|value| value / scale)
                .filter(|value| range.contains(value))
        };
        let cell_id = |text: &str, max, sentinels: &[u64]| {
            u64::from_str_radix(text, 16).ok()
                .filter(|value| *value <= max && !sentinels.contains(value))
                .map(|value| format!("{value:X}"))
        };
        if !seen.insert((channel, pci)) {
            continue;
        }
        let mut cell = json!({"rat":rat,"role":if index == 0 { "pcc" } else { "neighbor" },
            "pci":pci,"channel":channel,"rssi":metric(rssi, 1.0, -140.0..=-20.0),
            "rsrp":metric(rsrp, 1.0, -170.0..=-31.0),"rsrq":metric(rsrq, 1.0, -45.0..=20.0),
            "sinr":metric(sinr, if nr { 1.0 } else { 10.0 }, -40.0..=50.0)});
        if index == 0 {
            cell["cellId"] = json!(cell_id(cid, if nr { 0xF_FFFF_FFFF } else { 0xFFF_FFFF },
                &[0, 0xFFF_FFFF, 0xF_FFFF_FFFF]));
            cell["tac"] = json!(cell_id(tac, if nr { 0xFF_FFFF } else { 0xFFFF },
                &[if nr { 0xFF_FFFF } else { 0xFFFF }]));
            if (5..=6).contains(&plmn.len()) && plmn.bytes().all(|byte| byte.is_ascii_digit()) {
                cell["mcc"] = json!(&plmn[..3]);
                cell["mnc"] = json!(&plmn[3..]);
            }
            rows.insert(0, cell);
        } else {
            rows.push(cell);
        }
    }
    if rows.first()?["role"] != "pcc" {
        return None;
    }
    let neighbors = rows.split_off(1);
    Some((rows.pop()?, neighbors))
}

fn native_session(kind: &str, cid: &str, down: &str, up: &str, apn: &str, qi: &str) -> (Value, Value) {
    let kind = match kind {
        "5gs" => "Session-AMBR",
        "eps" => "APN-AMBR",
        _ => return (Value::Null, Value::Null),
    };
    let Ok(cid @ 0..=199) = cid.parse::<u8>() else { return (Value::Null, Value::Null) };
    let apn = (!apn.is_empty() && apn.len() <= 100 &&
        apn.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-'))
        .then_some(apn);
    let rates = match (down.parse::<u64>(), up.parse::<u64>()) {
        (Ok(dl @ 1..=10_000_000_000), Ok(ul @ 1..=10_000_000_000)) =>
            json!({"kind":kind,"cid":cid,"dlKbps":dl,"ulKbps":ul,"apn":apn,"source":"mipc_session_qos"}),
        _ => Value::Null,
    };
    let mut session = json!({"kind":kind,"cid":cid,"apn":apn,"source":"mipc_session_qos"});
    if let Ok(qi @ 1..=254) = qi.parse::<u8>() {
        session[if kind == "Session-AMBR" { "fiveQi" } else { "qci" }] = json!(qi);
    }
    (rates, session)
}

const NR_CA_WIDTHS: &[&[u64]] = &[
    &[5, 10, 15, 20, 25, 30, 40, 50, 60, 80, 90, 100, 200, 400],
    &[5, 10, 15, 20, 25, 30, 40, 50, 60, 70, 80, 90, 100, 200, 400, 35, 45],
];

fn nr_ca_width(code: &str, anchors: [(&str, Option<u64>); 2]) -> Option<u64> {
    let code = code.parse::<usize>().ok().filter(|&value| value < 255)?;
    let mut widths = NR_CA_WIDTHS.iter().filter_map(|table| {
        let mut matched = false;
        for (pcc, width) in anchors {
            if let (Ok(pcc), Some(width)) = (pcc.parse::<usize>(), width)
                && pcc != 255
            {
                if table.get(pcc) != Some(&width) {
                    return None;
                }
                matched = true;
            }
        }
        matched.then_some(table.get(code).copied())
    });
    let first = widths.next()??;
    widths.all(|width| width == Some(first)).then_some(first)
}

fn nr_ca(records: &str, primary: &Value) -> Option<Vec<Value>> {
    let mut rows = Vec::new();
    let mut primary_code = None;
    let mut keys = std::collections::BTreeSet::new();
    for record in records.split(';').take(16) {
        let f: Vec<_> = record.split(',').collect();
        let [role, band, pci, channel, dl, ul, state] = f.as_slice() else { return None };
        let band = band.parse::<u16>().ok().filter(|v| (1..=1024).contains(v))?;
        let pci = pci.parse::<u16>().ok().filter(|v| *v <= 1007)?;
        let channel = channel.parse::<u32>().ok().filter(|v| (1..=3_279_165).contains(v))?;
        let band = format!("n{band}");
        if !keys.insert((band.clone(), pci, channel)) { return None; }
        if *role == "pcc" {
            if !rows.is_empty() || primary["band"] != band || primary["channel"] != channel
                || (!primary["pci"].is_null() && primary["pci"] != pci) { return None; }
            primary_code = Some([
                (*dl, primary["dlBandwidthMHz"].as_u64()),
                (*ul, primary["ulBandwidthMHz"].as_u64()),
            ]);
            rows.push(primary.clone());
            rows[0]["pci"] = json!(pci);
        } else if let ("scc", Some(anchors)) = (*role, primary_code) {
            rows.push(json!({"role":"scc","rat":"NR","band":band,"pci":pci,"channel":channel,
                "configured":true,"active":match *state {"2"=>Some(true),"1"=>Some(false),_=>None},
                "dlConfigured":*dl != "255","ulConfigured":*ul != "255",
                "dlBandwidthMHz":nr_ca_width(dl, anchors),"ulBandwidthMHz":nr_ca_width(ul, anchors)}));
        } else { return None; }
    }
    primary_code.map(|_| rows)
}

// Air 6 downlink channel rasters, 3GPP TS 38.104 §5.4.2.3 and TS 36.101 §5.7.3.
const NR_CHANNELS: &[(u16, u32, u32, u32)] = &[
    (1, 422000, 434000, 20), (3, 361000, 376000, 20), (5, 173800, 178800, 20),
    (7, 524000, 538000, 20), (8, 185000, 192000, 20), (20, 158200, 164200, 20),
    (28, 151600, 160600, 20), (28, 155608, 155608, 1), (38, 514000, 524000, 20),
    (40, 460000, 480000, 20), (41, 499200, 537999, 3), (77, 620000, 680000, 1),
    (78, 620000, 653333, 1), (79, 693334, 733333, 1),
];
const LTE_CHANNELS: &[(u16, u32, u32, u32)] = &[
    (1, 0, 599, 1), (3, 1200, 1949, 1), (5, 2400, 2649, 1), (7, 2750, 3449, 1),
    (8, 3450, 3799, 1), (20, 6150, 6449, 1), (28, 9210, 9659, 1), (38, 37750, 38249, 1),
    (40, 38650, 39649, 1), (41, 39650, 41589, 1), (42, 41590, 43589, 1), (43, 43590, 45589, 1),
];

// TS 38.104 §5.4.3, FR1 synchronization raster for the Air 6 bands.
const NR_SYNC: &[(u16, u32, u32, u32)] = &[
    (1, 5279, 5419, 1), (3, 4517, 4693, 1), (5, 2177, 2230, 1),
    (7, 6554, 6718, 1), (8, 2318, 2395, 1), (20, 1982, 2047, 1),
    (28, 1901, 2002, 1), (38, 6437, 6538, 1), (40, 5762, 5989, 1),
    (41, 6246, 6717, 3), (77, 7711, 8329, 1), (78, 7711, 8051, 1),
    (79, 8475, 8884, 1),
];
const N38_SYNC_EXCEPTIONS: &[u32] = &[6432, 6543];
type Raster = (u16, u32, u32, u32);

fn ssb_arfcn(gscn: u32) -> u32 {
    if gscn >= 7499 {
        600_000 + (gscn - 7499) * 96
    } else {
        let n = (gscn + 1) / 3;
        let m = match gscn % 3 { 2 => 1, 0 => 3, _ => 5 };
        240 * n + 10 * m
    }
}

fn sync_rasters() -> &'static [Raster] {
    static RASTERS: std::sync::LazyLock<Vec<Raster>> = std::sync::LazyLock::new(|| {
        let mut rows = Vec::new();
        for &(band, first, last, step) in NR_SYNC {
            if first >= 7499 {
                let last = first + ((last - first) / step) * step;
                rows.push((band, ssb_arfcn(first), ssb_arfcn(last), step * 96));
            } else {
                // Below 3 GHz the three M offsets are separate arithmetic progressions.
                let phases = if step.is_multiple_of(3) { 1 } else { 3 };
                let period = step * phases;
                for phase in 0..phases {
                    let start = first + phase * step;
                    let end = start + ((last - start) / period) * period;
                    rows.push((band, ssb_arfcn(start), ssb_arfcn(end), period / 3 * 240));
                }
            }
        }
        rows.extend(N38_SYNC_EXCEPTIONS.iter().map(|&gscn| {
            let arfcn = ssb_arfcn(gscn);
            (38, arfcn, arfcn, 1)
        }));
        rows
    });
    RASTERS.as_slice()
}

fn raster_matches((_, first, last, step): Raster, channel: u32) -> bool {
    (first..=last).contains(&channel) && (channel - first).is_multiple_of(step)
}

pub(crate) fn nr_channel_presets() -> Vec<Value> {
    NR_CHANNELS.iter().chain(sync_rasters()).map(|&(band, first, last, step)| {
        json!({"band":band,"first":first,"last":last,"step":step})
    }).collect()
}

pub(crate) fn nr_band_matches(band: u16, channel: u32) -> bool {
    NR_CHANNELS.iter().chain(sync_rasters())
        .any(|&row| row.0 == band && raster_matches(row, channel))
}

fn infer_cell_band(cell: &mut Value) {
    if cell["band"].is_string() {
        return;
    }
    let Some(channel) = cell["channel"].as_u64().and_then(|n| u32::try_from(n).ok()) else {
        return;
    };
    let (ranges, sync, prefix) = match cell["rat"].as_str() {
        Some("NR" | "NR_NSA") => (NR_CHANNELS, sync_rasters(), "n"),
        Some("LTE") => (LTE_CHANNELS, &[][..], "B"),
        _ => return,
    };
    let carriers = ranges.iter().filter(|&&row| raster_matches(row, channel)).map(|row| row.0);
    let signals = sync.iter().filter(|&&row| raster_matches(row, channel)).map(|row| row.0);
    let candidates: std::collections::BTreeSet<_> = carriers.clone().chain(signals).collect();
    let mut labels = candidates.into_iter().map(|band| format!("{prefix}{band}"));
    if let Some(first) = labels.next() {
        if labels.len() == 0 {
            cell["band"] = json!(first);
            cell["bandSource"] = json!(if carriers.count() != 0 { "channel_raster" } else { "sync_raster" });
        } else {
            cell["bandCandidates"] = json!(std::iter::once(first).chain(labels).collect::<Vec<_>>());
        }
    }
}

fn unanimous_band<'a>(mut rows: impl Iterator<Item = &'a Value>) -> Option<Value> {
    let first = &rows.next()?["band"];
    rows.all(|row| &row["band"] == first).then(|| first.clone())
}

fn attach_cell_band(cell: &mut Value, carriers: &[Value]) {
    if cell["band"].is_string() { return; }
    if !cell["channel"].is_null() {
        let same = carriers.iter().filter(|carrier| {
            carrier["rat"] == cell["rat"] && carrier["channel"] == cell["channel"]
                && carrier["band"].is_string()
        });
        let exact = same.clone().filter(|carrier| !cell["pci"].is_null() && carrier["pci"] == cell["pci"]);
        // The current inventory includes both active and configured carriers.
        // Conflicting reports on an exact match cannot be resolved by a different PCI.
        if exact.clone().next().is_some() {
            if let Some(band) = unanimous_band(exact) {
                cell["band"] = band;
                cell["bandSource"] = json!("matched_cell");
            }
        } else if let Some(band) = unanimous_band(same) {
            cell["band"] = band;
            cell["bandSource"] = json!("same_channel");
        }
    }
    if cell["band"].is_string() {
        if let Some(row) = cell.as_object_mut() { row.remove("bandCandidates"); }
    } else {
        infer_cell_band(cell);
    }
}

fn attach_neighbor_bands(neighbors: &mut [Value], carriers: &[Value]) {
    for cell in neighbors {
        attach_cell_band(cell, carriers);
    }
}

fn modem_cache(text: &str, now: u64) -> Value {
    let fields: BTreeMap<_, _> = text.lines().filter_map(|line| line.split_once('=')).collect();
    let field = |key| fields.get(key).copied().unwrap_or_default();
    let fresh_for = |key, limit| field(key).parse().ok()
        .and_then(|stamp| now.checked_sub(stamp)).is_some_and(|age| age <= limit);
    let fresh = fresh_for("UPDATED", 120);
    let generation = match (fresh, field("RAT")) {
        (true, "5G") => "5G",
        (true, "4G") => "4G",
        _ => "",
    };
    let registered = field("REGISTERED") == "YES";
    let details = fresh && registered && field("DETAIL_RAT") == generation && fresh_for("DETAIL_UPDATED", 420);
    let strength = |key, range: std::ops::RangeInclusive<f64>| {
        field(key).parse::<f64>().ok().filter(|value| range.contains(value))
    };
    let rat = if generation == "5G" && field("RAT_RAW") != "NR5G-NSA" { "NR" } else { "LTE" };
    let cells = (details && field("CELL_RAT") == rat)
        .then(|| native_cells(field("CELLS"), rat)).flatten();
    let reported = cells.is_some();
    let (mut serving, mut neighbors) = cells.unwrap_or_else(|| (json!({"rat":rat,"role":"pcc"}), Vec::new()));
    if fresh && serving["rsrp"].is_null() {
        serving["rsrp"] = json!(strength("RSRP", -170.0..=-30.0));
    }
    let mut carriers = Vec::new();
    if details && !generation.is_empty() {
        let (band_key, channel_key, dl_key, ul_key, label, limit) = if rat == "NR" {
            ("nr_band", "nr_dl_arfcn", "nr_dl_bandwidth", "nr_ul_bandwidth", "n", 3_279_165)
        } else {
            ("lte_band", "lte_dl_earfcn", "lte_dl_bandwidth", "lte_ul_bandwidth", "B", 262_143)
        };
        let channel = field(channel_key).parse::<u32>().ok().filter(|&n| n <= limit && (n > 0 || rat == "LTE"));
        let band = field(band_key).parse::<u16>().ok().filter(|&n| (1..=1024).contains(&n));
        let width = |key| field(key).strip_suffix('M')?.parse::<u16>().ok().filter(|&n| (1..=400).contains(&n));
        if let (Some(channel), Some(band)) = (channel, band) {
            if serving["channel"].is_null() || serving["channel"] == channel {
                serving["channel"] = json!(channel);
                if rat == "NR" {
                    let spacing = field("nr_subcarrier_spacing").parse::<u8>().ok().filter(|n|*n <= 4);
                    serving["scsKHz"] = json!(spacing.map(|n| 15u16 << n));
                }
                serving["band"] = json!(format!("{label}{band}"));
                serving["dlBandwidthMHz"] = json!(width(dl_key));
                serving["ulBandwidthMHz"] = json!(width(ul_key));
                carriers.push(json!({"rat":rat,"role":"pcc","active":true,"band":serving["band"],
                    "channel":channel,"pci":serving["pci"],"scsKHz":serving["scsKHz"],"dlBandwidthMHz":serving["dlBandwidthMHz"],
                    "ulBandwidthMHz":serving["ulBandwidthMHz"]}));
            }
        }
    }
    let ca = if rat == "NR" && details {
        carriers.first().and_then(|p| nr_ca(field("CA"), p))
    } else { None };
    let ca_reported = ca.is_some();
    // Only trust the same-batch NR PCC snapshot when its carrier inventory
    // matched the RIL serving cell by both ARFCN and PCI.
    let sample_at = field("DETAIL_UPDATED").parse::<u64>().ok()
        .and_then(|stamp| stamp.checked_mul(1000));
    if reported {
        serving["observedAtMs"] = json!(sample_at);
    }
    if reported && ca_reported {
        if let Some(rssi) = strength("NR_PCC_RSSI", -140.0..=-20.0) {
            serving["rssi"] = json!(rssi);
            serving["rssiSource"] = json!("ql_nw_get_signal_strength");
            serving["metricObservedAtMs"]["rssi"] = json!(sample_at);
        }
        let branches: Vec<_> = field("NR_PCC_RX_RSSI")
            .split(',')
            .take(5)
            .map(|v| v.parse::<i16>().ok().filter(|v| (-140..=-20).contains(v)))
            .collect();
        if branches.len() == 4 && branches.iter().any(Option::is_some) {
            serving["receiveRssi"] = json!({"branches":branches,
                "observedAtMs":sample_at,"source":"ql_nw_get_signal_strength"});
            serving["metricObservedAtMs"]["receiveRssi"] = json!(sample_at);
        }
    }
    if let Some(rows) = ca {
        carriers = rows;
    }
    infer_cell_band(&mut serving);
    attach_neighbor_bands(&mut neighbors, &carriers);
    let (subscription, qos) = if details {
        native_session(field("SESSION_KIND"), field("ACTIVE_CID"), field("SESSION_DL_KBPS"), field("SESSION_UL_KBPS"),
            field("ACTIVE_APN"), field("SESSION_QI"))
    } else { (Value::Null, Value::Null) };
    let observed_at = fresh.then(|| field("UPDATED").parse::<u64>().ok()).flatten().and_then(|stamp| stamp.checked_mul(1000));
    let reported_name = field("OPERATOR").trim();
    let cell_plmn = match (serving["mcc"].as_str(), serving["mnc"].as_str()) {
        (Some(mcc), Some(mnc)) if details && reported_name.is_empty() => format!("{mcc}{mnc}"),
        _ => String::new(),
    };
    let name = if reported_name.is_empty() { cell_plmn.as_str() } else { reported_name };
    json!({"operator":(fresh && !name.is_empty() && name.len() <= 64).then(|| operator(name)),
        "networkGeneration":generation,"modemId":MODEM,"model":MODEL,"stale":!fresh,"observedAtMs":observed_at,
        "simReady":(fresh && field("SIM").starts_with("MIPC_SIM_STATUS")).then(|| field("SIM") == "MIPC_SIM_STATUS_COMPLETE_READY"),
        "serving":if generation.is_empty() { vec![] } else { vec![serving] }, "carriers":carriers,
        "neighbors":neighbors,"neighborsSupported":true,"subscription":subscription,"sessionQos":qos,
        "carrierState":{"status":if ca_reported { "reported" } else { "unavailable" }},
        "neighborState":{"status":if reported { "reported" } else { "unavailable" }},"temperature":modem_temperature()})
}

#[test]
fn native_session_keeps_reported_units_and_maps_qi_by_radio_type() {
    let (data, session) = native_session("5gs", "2", "2048000", "204800", "internet", "6");
    assert_eq!(data["dlKbps"], 2_048_000);
    assert_eq!(data["ulKbps"], 204_800);
    assert_eq!(session["apn"], "internet");
    assert!(native_session("5gs", "", "2048000", "204800", "internet", "6").0.is_null());
    assert_eq!(session["fiveQi"], 6);
    assert!(session["qci"].is_null());
    let (rates, eps) = native_session("eps", "2", "0", "0", "internet", "9");
    assert!(rates.is_null());
    assert_eq!(eps["qci"], 9);
    assert!(eps["fiveQi"].is_null());
    let (rates, invalid) = native_session("5gs", "2", "2048000", "0", "internet", "255");
    assert!(rates.is_null() && invalid["fiveQi"].is_null());
}

#[test]
fn nr_ca_matches_the_current_pcc_and_leaves_unknown_widths_empty() {
    let primary = json!({"rat":"NR","role":"pcc","active":true,"band":"n78","channel":633984,"pci":505,"dlBandwidthMHz":100});
    let raw = "pcc,78,505,633984,11,11,;scc,78,488,627264,11,255,2";
    let rows = nr_ca(raw, &primary).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1]["role"], "scc");
    assert_eq!(rows[1]["active"], true);
    assert_eq!(rows[1]["dlBandwidthMHz"], 100);
    assert!(rows[1]["ulBandwidthMHz"].is_null());
    assert_eq!(rows[1]["ulConfigured"], false);
    let raw = "pcc,41,61,504990,11,11,;scc,28,525,152650,5,255,1;scc,41,388,533070,8,255,1";
    let primary = json!({"band":"n41","channel":504990,"pci":61,"dlBandwidthMHz":100,"ulBandwidthMHz":100});
    let rows = nr_ca(raw, &primary).unwrap();
    assert_eq!(rows[1]["dlBandwidthMHz"], 30);
    assert_eq!(rows[2]["dlBandwidthMHz"], 60);
    assert_eq!(rows[1]["active"], false);
    assert_eq!(nr_ca_width("9", [("8", Some(60)), ("255", None)]), None);
    assert_eq!(nr_ca_width("9", [("12", Some(100)), ("255", None)]), Some(70));
    assert_eq!(nr_ca_width("5", [("11", Some(99)), ("255", None)]), None);
    assert!(nr_ca(raw, &json!({"band":"n78","pci":6,"channel":633984})).is_none());
}

pub(crate) fn current_session_apn(live: &Value) -> Option<String> {
    let cid = live["data"]["cid"].as_u64().or_else(|| live["data"]["cid"].as_str()?.parse().ok())?;
    let radio = radio_status();
    let session = &radio["sessionQos"];
    if radio["stale"] == true || session["stale"] == true || session["cid"] != cid { return None; }
    session["apn"].as_str().map(str::to_owned)
}

fn radio_status() -> Value {
    if !firmware() {
        let mut radio = radio(telemetry());
        radio["lockCell"] = json!(lock_supported());
        return radio;
    }
    let mut radio = cached_radio();
    radio["lockCell"] = json!(lock_supported());
    radio
}

pub(crate) fn cached_radio() -> Value {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let cache = fs::read_to_string("/tmp/air6-modem-chain-status.state").unwrap_or_default();
    let mut radio = modem_cache(&cache, now);
    radio["diagnostic"] = crate::radio_feed::diagnostic(&cache, now);
    radio
}

#[cfg(test)]
#[test]
fn modem_cache_expires_and_never_exports_identifiers() {
    let cache = "UPDATED=1000\nRAT=5G\nRSRP=-89\nSINR=500\nIMSI=private\n";
    let current = modem_cache(cache, 1005);
    assert_eq!(current["serving"][0]["rsrp"].as_f64(), Some(-89.0));
    assert!(current["serving"][0]["sinr"].is_null());
    assert!(!current.to_string().contains("private"));
    assert_eq!(modem_cache(cache, 1121)["serving"], json!([]));
    assert_eq!(modem_cache(cache, 999)["stale"], true);
}

#[cfg(test)]
#[test]
fn nr_telemetry_matches_the_native_cell_to_carrier() {
    let sample = concat!(
        "UPDATED=1000\nRAT=5G\nREGISTERED=YES\nOPERATOR=46001\n",
        "DETAIL_UPDATED=998\nDETAIL_RAT=5G\nnr_band=78\nnr_dl_arfcn=627264\nnr_dl_bandwidth=100M\n",
        "CA=pcc,78,488,627264,11,11,;scc,78,505,633984,11,255,1\n",
        "NR_PCC_RSSI=-73\nNR_PCC_RX_RSSI=-58,-255,-53,-56\n",
        "CELL_RAT=NR\nCELLS=0,812345678,123456,46001,488,627264,-69,-79,-11,13;",
        "1,fffffff,fffffff,,216,627264,0,-88,-12,5;",
        "2,fffffff,fffffff,,11,633984,0,-85,-12,4;",
        "3,fffffff,fffffff,,12,640000,0,-93,-14,0\n"
    );
    let radio = modem_cache(sample, 1010);
    assert_eq!(radio["operator"], "中国联通");
    let cell = &radio["serving"][0];
    assert_eq!(cell["pci"], 488);
    assert_eq!(cell["mcc"], "460");
    assert_eq!(cell["mnc"], "01");
    assert_eq!(cell["rssi"].as_f64(), Some(-73.0));
    assert_eq!(cell["receiveRssi"]["branches"], json!([-58, null, -53, -56]));
    assert_eq!(cell["receiveRssi"]["observedAtMs"], 998_000);
    assert_eq!(cell["rsrq"].as_f64(), Some(-11.0));
    assert_eq!(cell["sinr"].as_f64(), Some(13.0));
    assert_eq!(radio["carriers"][0]["dlBandwidthMHz"], 100);
    assert_eq!(radio["carriers"][0]["band"], "n78");
    assert_eq!(radio["neighbors"][0]["pci"], 216);
    assert!(radio["neighbors"][0]["rssi"].is_null());
    assert_eq!(radio["carriers"][1]["configured"], true);
    assert_eq!(radio["carriers"][1]["active"], false);
    assert_eq!(radio["neighbors"][0]["band"], "n78");
    assert_eq!(radio["neighbors"][1]["band"], "n78");
    assert_eq!(radio["neighbors"][1]["bandSource"], "same_channel");
    assert!(radio["neighbors"][2]["band"].is_null());
    assert_eq!(radio["neighbors"][2]["bandCandidates"], json!(["n77","n78"]));
    let mismatch = sample.replace("nr_dl_arfcn=627264", "nr_dl_arfcn=633984");
    assert_eq!(modem_cache(&mismatch, 1010)["carriers"], json!([]));
    let switched_cell = sample.replace("pcc,78,488", "pcc,78,158");
    let wrong_pcc = modem_cache(&switched_cell, 1010);
    assert_eq!(wrong_pcc["serving"][0]["rssi"].as_f64(), Some(-69.0));
    assert!(wrong_pcc["serving"][0]["receiveRssi"].is_null());
    let expired = modem_cache(&sample.replace("DETAIL_UPDATED=998", "DETAIL_UPDATED=10"), 1010);
    assert_eq!(expired["neighbors"], json!([]));
    assert!(expired["serving"][0]["rssi"].is_null());
}

#[test]
fn neighbors_resolve_the_reported_channel_raster_without_guessing_overlaps() {
    let mut neighbors = [
        json!({"rat":"NR","pci":290,"channel":528990}),
        json!({"rat":"NR","pci":368,"channel":723360}),
        json!({"rat":"NR","pci":80,"channel":627264}),
        json!({"rat":"LTE","pci":10,"channel":40000}),
    ];
    attach_neighbor_bands(&mut neighbors, &[]);
    assert_eq!(neighbors[0]["bandCandidates"], json!(["n7", "n41"]));
    assert_eq!(neighbors[1]["band"], "n79");
    assert_eq!(neighbors[2]["bandCandidates"], json!(["n77","n78"]));
    assert_eq!(neighbors[3]["band"], "B41");
    let live = json!({"rat":"NR","pci":80,"channel":627264,"band":"n78"});
    // Reconcile a new sample when matching modem evidence becomes available.
    attach_neighbor_bands(&mut neighbors, &[live]);
    assert_eq!(neighbors[2]["band"], "n78");
}

#[test]
fn resolves_synchronized_neighbors_and_keeps_overlaps_visible() {
    let mut neighbors = [
        json!({"rat":"NR","pci":308,"channel":156490}),
        json!({"rat":"NR","pci":677,"channel":152890}),
        json!({"rat":"NR","pci":101,"channel":425810}),
        json!({"rat":"NR","pci":107,"channel":627264}),
        json!({"rat":"NR","pci":109,"channel":156491}),
    ];
    attach_neighbor_bands(&mut neighbors, &[]);
    assert_eq!(ssb_arfcn(1955), 156490);
    assert_eq!(ssb_arfcn(1910), 152890);
    for (cell, band) in neighbors[..3].iter().zip([28, 28, 1]) {
        let channel = cell["channel"].as_u64().unwrap() as u32;
        assert_eq!(cell["band"], format!("n{band}"));
        assert_eq!(cell["bandSource"], "sync_raster");
        assert!(nr_band_matches(band, channel));
    }
    assert_eq!(neighbors[3]["bandCandidates"], json!(["n77","n78"]));
    assert!(neighbors[4]["band"].is_null());
    assert!(!nr_band_matches(78, 156490));
    assert!(!nr_band_matches(28, 156491));
}

#[test]
fn publishes_every_supported_sync_channel_to_the_lock_presets() {
    for &(band, first, last, step) in NR_SYNC {
        for gscn in (first..=last).step_by(step as usize) {
            let channel = ssb_arfcn(gscn);
            assert!(nr_band_matches(band, channel), "n{band} GSCN {gscn}");
        }
    }
    for gscn in N38_SYNC_EXCEPTIONS {
        assert!(nr_band_matches(38, ssb_arfcn(*gscn)));
    }
}

fn lock_supported() -> bool {
    #[cfg(unix)]
    { firmware() && crate::air6_lock::available() }
    #[cfg(not(unix))]
    { false }
}

pub fn cellular(args: &Value) -> Result<Value> {
    if !matches!(args["modem"].as_str(), None | Some("" | MODEM)) {
        return Err(unsupported());
    }
    let locks = lock_supported();
    #[cfg(unix)]
    let quota = firmware().then(crate::air6_quota::status);
    #[cfg(not(unix))]
    let quota: Option<Value> = None;
    Ok(json!({"modem":MODEM,"modems":modems(),"profile":null,
        "quota":quota,"capabilities":{"quota":quota.is_some(),"neighbors":true,"lockCell":locks,"lockBand":locks,
            "sms":firmware() && crate::air6_cellular::sms_available(), "smsSend":firmware() && crate::air6_cellular::sms_available(),
            "smsSection":MODEM,"at":firmware() && crate::air6_cellular::at_available(),
            "configure":firmware() && crate::air6_cellular::at_available()},
        "radio":radio_status()}))
}

pub fn wireless() -> Value {
    json!(RADIOS.map(|(section, band)| {
        let status =
            call(&format!("hostapd.{section}"), "get_status", json!({})).unwrap_or(Value::Null);
        let (radio, profile) = if firmware() {
            match band {
                "2g" => ("MT7992_1_1", "wifinet0"),
                "5g" => ("MT7992_1_2", "wifinet2"),
                _ => ("MT7992_1_3", "wifinet3"),
            }
        } else {
            (section, section)
        };
        let disabled = [radio, profile].into_iter().any(|id| {
            uci("wireless", id, Some("disabled")).as_deref() == Some("1")
        });
        let active = match status["status"].as_str() {
            Some("ENABLED") => Some(true),
            Some("DISABLED") => Some(false),
            None if disabled => Some(false),
            _ => None,
        };
        let ssid = status["ssid"]
            .as_str()
            .filter(|ssid| !ssid.is_empty())
            .map(str::to_owned)
            .or_else(|| uci("wireless", profile, Some("ssid")));
        json!({"section":section,"band":band,"ssid":ssid,"active":active,"editable":false,
            "channel":status["channel"],"frequencyMHz":status["freq"],"lanVerified":true,
            "stateKnown":active.is_some(),"enabled":active})
    }))
}

fn wifi_link(band: &str, freq: &Value, client: &Value) -> Value {
    // hostapd reports rates in 10 bit/s units, from the AP perspective.
    let rate = |key: &str| client["rate"][key].as_u64()
        .filter(|n| (1..=4_000_000_000).contains(n)).map(|n| n as f64 / 100000.0);
    json!({"band":band, "frequencyMHz":freq.as_u64().filter(|v| (2300..=7125).contains(v)),
        "signalDbm":client["signal"].as_i64().filter(|v| (-127..=-1).contains(v)),
        "upMbps":rate("rx"), "downMbps":rate("tx")})
}

#[test]
fn client_rates_follow_station_direction() {
    let link = wifi_link("5g", &json!(5180), &json!({"rate":{"rx":216130000,"tx":600000},"signal":-34}));
    assert_eq!(link["upMbps"], 2161.3);
    assert_eq!(link["downMbps"], 6.0);
    assert!(wifi_link("2g", &Value::Null, &json!({"signal":0}))["signalDbm"].is_null());
}

fn devices(bridge: Option<&str>) -> Value {
    let mut rows = BTreeMap::new();
    if let Some(bridge) = bridge {
        let arp = fs::read_to_string("/proc/net/arp").unwrap_or_default();
        for line in arp.lines().skip(1) {
            let fields: Vec<_> = line.split_whitespace().collect();
            if let [ip, _, "0x2", mac, _, device] = fields.as_slice()
                && *device == bridge
            {
                let row = rows.entry(mac.to_ascii_lowercase()).or_insert_with(
                    || json!({"ip":ip,"mac":mac,"source":"lan-arp-cache","ips":[]}),
                );
                if let Some(ips) = row["ips"].as_array_mut() {
                    ips.push(json!(ip));
                }
            }
        }
    }
    let associated = {
        let mut stations = BTreeMap::new();
        for (section, band) in ap_interfaces() {
            let reply = call(&format!("hostapd.{section}"), "get_clients", json!({})).unwrap_or(Value::Null);
            for (mac, client) in reply["clients"].as_object().into_iter().flatten() {
                if client["assoc"].as_bool().unwrap_or(client["authorized"] == true) {
                    let links = stations.entry(mac.to_ascii_lowercase()).or_insert_with(|| json!([]));
                    if let Some(list) = links.as_array_mut() {
                        list.push(wifi_link(&band, &reply["freq"], client));
                    }
                }
            }
        }
        stations
    };
    for (mac, links) in associated {
        let row = rows.entry(mac.clone()).or_insert_with(|| json!({"mac":mac}));
        row["source"] = json!("hostapd");
        row["connectionKind"] = json!("wifi");
        row["band"] = links[0]["band"].clone();
        row["wifiLinks"] = links;
        row["online"] = json!(true);
    }
    clients::observed(
        &json!({"devices":rows.into_values().collect::<Vec<_>>()}),
        bridge,
    )
}

pub(crate) fn lan_clients() -> Result<Value> {
    let status = call("network.interface.lan", "status", json!({}))?;
    let bridge = status["l3_device"].as_str().filter(|_| status["up"] == true)
        .ok_or_else(|| Error::unavailable("局域网设备"))?;
    Ok(json!({"devices": devices(Some(bridge))}))
}

pub(crate) fn device_temperature() -> Option<f64> {
    temperature(0, "soc_max")
}

pub(crate) fn modem_temperature() -> Option<f64> {
    temperature(9, "md0")
}

fn temperature(zone: u8, kind: &str) -> Option<f64> {
    let base = std::path::Path::new("/sys/class/thermal");
    let matches = |path: &std::path::Path| {
        fs::read_to_string(path.join("type")).is_ok_and(|name| {
            let name = name.trim().strip_suffix("-thermal").unwrap_or(name.trim());
            name == kind || (kind == "soc_max" && name == "soc-max")
        })
    };
    let default = base.join(format!("thermal_zone{zone}"));
    let path = if matches(&default) { default } else {
        fs::read_dir(base).ok()?.filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .find(|path| matches(path))?
    };
    let milli = fs::read_to_string(path.join("temp"))
        .ok()?
        .trim()
        .parse::<i64>()
        .ok()?;
    (-40_000..=150_000)
        .contains(&milli)
        .then_some(milli as f64 / 1000.0)
}

#[cfg(unix)]
pub(crate) fn interface_path(device: &str) -> Option<std::path::PathBuf> {
    (!device.is_empty()
        && device.len() <= 15
        && device != "." && device != ".."
        && device.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')))
        .then(|| std::path::Path::new("/sys/class/net").join(device))
}

#[cfg(unix)]
fn interval(uptime: f64, route: Option<&str>) -> Option<(Value, Value)> {
    use std::io::{Read, Seek, Write};
    use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};

    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open("/var/run/sios-air6-overview")
        .ok()?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return None;
    }
    let mut previous = String::new();
    (&mut file).take(1024).read_to_string(&mut previous).ok()?;
    let previous: Value = serde_json::from_str(&previous).unwrap_or(Value::Null);
    let elapsed = uptime - previous["uptime"].as_f64().unwrap_or(-300.0);
    if (0.0..0.75).contains(&elapsed) && previous["device"].as_str() == route {
        return Some((previous["cpu"].clone(), previous["rates"].clone()));
    }

    let stat = fs::read_to_string("/proc/stat").ok()?;
    // Linux's guest time is already included in user/nice.
    let ticks = stat
        .lines()
        .next()?
        .strip_prefix("cpu ")?
        .split_whitespace()
        .take(8)
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()?;
    let total: u64 = ticks.iter().sum();
    let idle = ticks.get(3)? + ticks.get(4)?;
    let counter = |name: &str| -> Option<u64> {
        let path = interface_path(route?)?;
        fs::read_to_string(path.join("statistics").join(name))
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    let (rx, tx) = (counter("rx_bytes"), counter("tx_bytes"));
    let delta = |current: u64, key: &str| current.checked_sub(previous[key].as_u64()?);
    let valid = (0.75..=25.0).contains(&elapsed);
    let cpu = valid
        .then(|| {
            let total = delta(total, "total")?;
            let busy = total.checked_sub(delta(idle, "idle")?)?;
            (total > 0).then_some(100.0 * busy as f64 / total as f64)
        })
        .flatten();
    let rates = if valid && route.is_some() && route == previous["device"].as_str() {
        json!({"downloadBytesPerSecond":rx.and_then(|n| delta(n,"rx")).map(|n|n as f64 / elapsed),
            "uploadBytesPerSecond":tx.and_then(|n| delta(n,"tx")).map(|n|n as f64 / elapsed)})
    } else {
        Value::Null
    };
    file.rewind().ok()?;
    file.set_len(0).ok()?;
    write!(file,"{}",json!({"uptime":uptime,"total":total,"idle":idle,"device":route,"rx":rx,"tx":tx,"cpu":cpu,"rates":rates})).ok()?;
    Some((json!(cpu), rates))
}

#[cfg(not(unix))]
fn interval(_: f64, _: Option<&str>) -> Option<(Value, Value)> {
    None
}

fn system(routes: &Value) -> Value {
    let uptime = fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|text| text.split_whitespace().next()?.parse::<f64>().ok());
    let meminfo = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let memory = |key: &str| {
        meminfo.lines().find_map(|line| {
            line.strip_prefix(key)?
                .split_whitespace()
                .next()?
                .parse::<u64>()
                .ok()?
                .checked_mul(1024)
        })
    };
    let memory = match (memory("MemTotal:"), memory("MemAvailable:")) {
        (Some(total), Some(available)) if total > 0 && available <= total => {
            let used = total - available;
            json!({"usedBytes":used,"totalBytes":total,"availableBytes":available,"usedPercent":100.0 * used as f64 / total as f64})
        }
        _ => Value::Null,
    };
    let route = routes["ipv4"].as_str().or(routes["ipv6"].as_str());
    let (cpu, rates) = uptime
        .and_then(|uptime| interval(uptime, route))
        .unwrap_or_default();
    #[cfg(unix)]
    let traffic = crate::air6_traffic::status();
    #[cfg(not(unix))]
    let traffic = Value::Null;
    json!({"uptime":uptime,"memory":memory,"temperature":device_temperature(),"cpu":cpu,"rates":rates,"traffic":traffic,"stale":false})
}

fn overview_wireless() -> (Value, Option<Value>, Option<Value>) {
    if !uses_mac80211() {
        return (json!(network::wireless_overview(&wireless())), None, None);
    }
    let config = call("uci", "get", json!({"config":"wireless"})).unwrap_or_default();
    let db = &config["values"];
    if !db.is_object() {
        return (Value::Null, None, None);
    }
    let runtime = call("network.wireless", "status", json!({})).unwrap_or_default();
    (crate::wireless::lan_overview(db, &runtime),
     crate::extra_links::repeater_overview(db, &runtime),
     crate::wireless::overview_mlo(db, &runtime))
}

pub fn overview() -> Value {
    let (radio, (wireless, repeater, mlo), wan, routes, board) = thread::scope(|scope| {
        let radio = scope.spawn(radio_status);
        let wifi = scope.spawn(overview_wireless);
        let wan = scope.spawn(network::wan_status);
        let routes = network::routes();
        let board = call("system", "board", json!({})).unwrap_or(Value::Null);
        (
            radio.join().unwrap_or_default(),
            wifi.join().unwrap_or_default(),
            wan.join().unwrap_or_default(),
            routes,
            board,
        )
    });
    let bridge = wan["connections"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|row| row["id"] == "lan" && row["up"] == true)
        .and_then(|row| row["device"].as_str());
    let devices = devices(bridge);
    let system = system(&routes);
    let mut wan = wan;
    if firmware() && crate::platform::uci("network", "sios_ap_restore", None).as_deref() == Some("sios_ap") {
        wan["access_point"] = json!(true);
    }
    if firmware() {
        let modem = call("network.interface.modem5g", "status", json!({})).unwrap_or(Value::Null);
        for (field, key) in [("up", "up"), ("protocol", "proto"), ("device", "device"), ("l3_device", "l3_device")] {
            wan[field] = modem[key].clone();
        }
        wan["kind"] = json!("cellular");
    }
    if matches!(
        wan["protocol"].as_str(),
        Some("ql_datacall" | "ql_mipc" | "mipc")
    ) {
        wan["kind"] = json!("cellular");
    }
    #[cfg(unix)]
    let notifications = crate::air6_notify::overview_summary();
    #[cfg(not(unix))]
    let notifications = Value::Null;
    json!({"version":super::VERSION,"setup_step":if firmware() { crate::setup::current_step().ok() } else { Some(0) },"wlmb_available":false,"status_provider":"air6",
        "config_revision": crate::config::revision().ok(),
        "uplink": if firmware() { crate::wired::air6_uplink() } else { Value::Null },
        "link_features":if firmware() { crate::extra_links::features(FIRMWARE_BOARD) } else { Value::Null },
        "notifications":notifications,"board":board,"firmware_version":firmware_version(),"system":system,"radio":radio,"routes":routes,"wan":wan,
        "lan":{"devices":devices,"ports":network::physical_ports(if firmware() { FIRMWARE_BOARD } else { BOARD },&Value::Null),
            "wireless":wireless,"repeater":repeater,"mlo":mlo,"stale":false}})
}
