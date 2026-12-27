//! Protected changes to an existing HE access point radio. Display caches are not capabilities.
use crate::{
    config::{self, Plan, Scope, Snapshot},
    platform::{Error, Result, call, run, valid_section},
    string,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const PROBE: &str = include_str!("wifi_probe.uc");
fn unsupported(msg: &str) -> Error {
    Error::new("unsupported", msg)
}
fn sources() -> (Value, Value) {
    let s = call("network.wireless", "status", json!({})).unwrap_or_default();
    let k = run("ucode", &["-e", PROBE])
        .ok()
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default();
    (s, k)
}
type Choices = BTreeMap<u16, Vec<String>>;
type Freqs<'a> = BTreeMap<u16, &'a Value>;
fn width(m: &str) -> Option<u16> {
    match m {
        "HE20" => Some(20),
        "HE40" => Some(40),
        "HE80" => Some(80),
        "HE160" => Some(160),
        _ => None,
    }
}
fn air6_mode(mode: &str) -> Option<(&'static str, u16)> {
    let (standard, rest) = ["EHT", "HE", "VHT", "HT"].into_iter()
        .find_map(|prefix| Some((prefix, mode.strip_prefix(prefix)?)))?;
    let width = match rest {
        "20" => 20,
        "40" => 40,
        "80" if standard != "HT" => 80,
        "160" if standard != "HT" => 160,
        "320" if standard == "EHT" => 320,
        _ => return None,
    };
    Some((standard, width))
}

fn air6_width(mode: &str) -> Option<u16> {
    air6_mode(mode).map(|(_, width)| width)
}

fn air6_hardware(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match id {
        "MT7992_1_1" => Some(("ra0", "phy0", "2g")),
        "MT7992_1_2" => Some(("rai0", "phy1", "5g")),
        "MT7992_1_3" => Some(("rax0", "phy2", "6g")),
        _ => None,
    }
}

fn air6_modes(band: &str, frequencies: &Value) -> BTreeMap<String, Vec<String>> {
    let mut modes = BTreeMap::new();
    let band_number = match band { "2g" => 2, "5g" => 5, _ => 6 };
    let available: BTreeMap<u16, &Value> = frequencies["results"].as_array().into_iter().flatten()
        .filter(|entry| entry["band"] == band_number && entry["restricted"] == false
            && (band != "6g" || entry["channel"].as_u64().is_some_and(|ch| (1..=93).contains(&ch))))
        .filter_map(|entry| Some((u16::try_from(entry["channel"].as_u64()?).ok()?, entry)))
        .collect();
    let standards: &[&str] = if band == "5g" { &["VHT", "HE", "EHT"] } else { &["HE", "EHT"] };
    for &standard in standards {
        for width in [20, 40, 80, 160, 320] {
            if band == "2g" && width > 40 || width == 320 && !(band == "6g" && standard == "EHT") {
                continue;
            }
            let mut channels = Vec::new();
            for &ch in available.keys() {
                if band == "2g" && !(1..=13).contains(&ch) || band == "6g" && (ch == 0 || ch % 4 != 1) {
                    continue;
                }
                let group = if band == "6g" {
                    let count = width / 20;
                    let base = 1 + (ch - 1) / (4 * count) * (4 * count);
                    Some((0..count).map(|i| base + 4 * i).collect::<Vec<_>>())
                } else if band == "2g" && width == 40 {
                    // The MTK profile/hostapd pair uses HT40+ through ch 7.
                    Some(if ch <= 7 { vec![ch, ch + 4] } else { vec![ch - 4, ch] })
                } else if width == 20 { Some(vec![ch]) } else { block(band, ch, width) };
                if group.is_some_and(|group| group.iter().all(|sub| available.get(sub).is_some_and(|entry| {
                    !entry["flags"].as_array().into_iter().flatten().any(|flag| match flag.as_str() {
                        Some("disabled" | "no_ir") => true,
                        Some("no_he") => standard != "VHT",
                        Some("no_eht") => standard == "EHT",
                        Some("no_80mhz") => width >= 80,
                        Some("no_160mhz") => width >= 160,
                        Some("no_320mhz") => width >= 320,
                        _ => false,
                    })
                }))) {
                    channels.push(ch.to_string());
                }
            }
            if !channels.is_empty() {
                channels.insert(0, "auto".into());
                modes.insert(format!("{standard}{width}"), channels);
            }
        }
    }
    modes
}

pub(crate) fn may_need_dfs(radio: &Value) -> bool {
    if radio["band"] != "5g" { return false; }
    match radio["channel"].as_str() {
        Some("auto" | "0") => !matches!(radio["acs_exclude_dfs"].as_str(), Some("1" | "true")),
        Some(channel) => channel.parse().ok()
            .and_then(|ch| native_channel_block("5g", ch, radio["htmode"].as_str().and_then(air6_width).unwrap_or(20)))
            .is_some_and(|channels| channels.iter().any(|ch| (52..=144).contains(ch))),
        None => false,
    }
}

fn native_channel(band: &str, mhz: u16) -> Option<u16> {
    match (band, mhz) {
        ("6g", 5935) => Some(2),
        ("6g", 5955..=7115) if (mhz - 5955).is_multiple_of(20) => Some((mhz - 5950) / 5),
        _ => channel(band, mhz),
    }
}

fn native_channel_block(band: &str, ch: u16, width: u16) -> Option<Vec<u16>> {
    if width == 20 {
        return Some(vec![ch]);
    }
    if band != "6g" {
        return block(band, ch, width);
    }
    if ch % 4 != 1 || (width == 320 && ch > 221) {
        return None;
    }
    let count = width / 20;
    // Match the native wifi-scripts center mapping for a fixed 320 MHz primary.
    let base = if width == 320 && ch >= 193 { 161 }
        else { 1 + (ch - 1) / (4 * count) * (4 * count) };
    Some((0..count).map(|i| base + 4 * i).collect())
}

fn automatic_channel(radio: &Value, ch: u16) -> bool {
    let ranges = ["chanlist", "channel_list", "channels"].into_iter()
        .find_map(|key| radio.get(key));
    let contains = |range: &str| {
        let (lo, hi) = range.split_once('-').unwrap_or((range, range));
        lo.parse::<u16>().ok().zip(hi.parse::<u16>().ok())
            .is_some_and(|(lo, hi)| (lo..=hi).contains(&ch))
    };
    match ranges {
        Some(Value::String(value)) => value.is_empty() || value.split_whitespace().any(contains),
        Some(Value::Array(values)) => values.is_empty() || values.iter()
            .filter_map(Value::as_str).flat_map(str::split_whitespace).any(contains),
        None => true,
        _ => false,
    }
}

fn native_modes(band: &str, phy: &Value, capabilities: &Value, radio: &Value) -> BTreeMap<String, Vec<String>> {
    let frequencies: BTreeMap<_, _> = phy["bands"].as_array().into_iter().flatten()
        .flat_map(|b| b["freqs"].as_array().into_iter().flatten())
        .filter_map(|f| {
            let mhz = u16::try_from(f["freq"].as_u64()?).ok()?;
            Some((native_channel(band, mhz)?, f))
        }).collect();
    let exclude_dfs = matches!(radio["acs_exclude_dfs"].as_str(), Some("1" | "true"));
    let mut modes = BTreeMap::new();
    for mode in capabilities.as_array().into_iter().flatten().filter_map(Value::as_str) {
        let Some((standard, width)) = air6_mode(mode) else { continue };
        if (band == "2g" && width > 40) || (band != "5g" && standard == "VHT")
            || (band == "6g" && standard == "HT") || (band != "6g" && width == 320) {
            continue;
        }
        let mut channels = Vec::new();
        let mut automatic = false;
        for &ch in frequencies.keys() {
            let Some(group) = native_channel_block(band, ch, width) else { continue };
            if !group.iter().enumerate().all(|(i, sub)| frequencies.get(sub).is_some_and(|f| {
                f["disabled"] != true && f["no_ir"] != true && f["dfs_state"] != 1
                    && (!matches!(standard, "HE" | "EHT") || f["no_he"] != true)
                    && (standard != "EHT" || f["no_eht"] != true)
                    && (band != "6g" && width != 20 || f["no_20mhz"] != true)
                    && (width < 80 || f["no_80mhz"] != true)
                    && (width < 160 || f["no_160mhz"] != true)
                    && (width < 320 || f["no_320mhz"] != true)
                    && (width == 20 || f[if i % 2 == 0 { "no_ht40_plus" } else { "no_ht40_minus" }] != true)
            })) {
                continue;
            }
            channels.push(ch.to_string());
            automatic |= group.iter().all(|sub| automatic_channel(radio, *sub)
                && (!exclude_dfs || frequencies[sub]["radar"] != true));
        }
        if automatic {
            channels.insert(0, "auto".into());
        }
        if !channels.is_empty() {
            modes.insert(mode.into(), channels);
        }
    }
    modes
}

fn shared_region<'a, 'b>(
    id: &str, db: &'a Value, status: &Value, kernel: &'b Value,
) -> Option<(&'b str, &'b Value, Vec<&'a str>)> {
    let radio = &db[id];
    let path = radio["path"].as_str().filter(|path| !path.is_empty())?;
    let split = |row: &Value| row[".type"] == "wifi-device" && row["type"] == "mac80211"
        && row["path"] == path && row["radio"].as_str().is_some_and(|n| n.parse::<u8>().is_ok());
    if !split(radio) { return None; }
    let peers: Vec<_> = db.as_object()?.iter()
        .filter(|(id, row)| valid_section(id) && split(row))
        .map(|(id, _)| id.as_str()).collect();
    let phys: BTreeSet<_> = peers.iter().filter_map(|id| status[*id]["interfaces"].as_array())
        .flatten()
        .filter_map(|ap| {
            let iface = &kernel["interfaces"][ap["ifname"].as_str()?];
            (iface["type"] == 3).then(|| iface["phy"].as_u64()).flatten()
        }).collect();
    let mut phys = phys.into_iter();
    let phy = phys.next()?;
    if phys.next().is_some() { return None; }
    let phy = &kernel["phys"][phy.to_string()];
    let country = phy["reg"]["reg_alpha2"].as_str()
        .filter(|country| *country == "00" || country.len() == 2 && country.bytes().all(|byte| byte.is_ascii_uppercase()))?;
    Some((country, phy, peers))
}

fn region_preserves_active_configs(db: &Value, phy: &Value, peers: &[&str]) -> bool {
    peers.iter().all(|id| {
        let radio = &db[*id];
        let has_interface = db.as_object().into_iter().flatten().any(|(_, ap)| {
            ap[".type"] == "wifi-iface" && ap["disabled"] != "1" &&
                (ap["device"] == *id || ap["device"].as_array().is_some_and(|list| list.iter().any(|dev| dev == *id)))
        });
        if radio["disabled"] == "1" || !has_interface { return true; }
        let (Some(band @ ("2g" | "5g" | "6g")), Some(mode), Some(channel)) = (
            radio["band"].as_str(), radio["htmode"].as_str(), radio["channel"].as_str(),
        ) else { return false };
        let channel = if channel == "0" { "auto" } else { channel };
        native_modes(band, phy, &json!([mode]), radio).get(mode)
            .is_some_and(|channels| channels.iter().any(|available| available == channel))
    })
}

fn configured_country(radio: &Value) -> Option<&str> {
    radio["country_code"].as_str().or_else(|| radio["country"].as_str())
}

fn country_choices(id: &str) -> Value {
    let row = call("iwinfo", "countrylist", json!({"device":id})).unwrap_or_default();
    json!(row["results"].as_array().into_iter().flatten().filter_map(|entry| {
        let code = entry["iso3166"].as_str()?;
        let name = entry["country"].as_str()?;
        let valid = code == "00" || code.len() == 2 && code.bytes().all(|byte| byte.is_ascii_uppercase());
        valid.then(|| json!({"code":code,"name":name}))
    }).collect::<Vec<_>>())
}

fn region_plan(args: &Value, db: &Value, status: &Value, kernel: &Value) -> Result<Plan> {
    let id = string(args, "radio")?;
    let country = string(args, "country")?;
    let pending = || unsupported("暂时无法核实同一芯片的实际无线地区，请刷新后重试。");
    let (actual, phy, peers) = shared_region(id, db, status, kernel).ok_or_else(pending)?;
    if args.as_object().is_none_or(|fields| fields.len() != 2) {
        return Err(pending());
    }
    if country != actual && !country_choices(id).as_array().is_some_and(|entries| {
        entries.iter().any(|entry| entry["code"] == country)
    }) {
        return Err(unsupported("请选择路由器支持的无线地区。"));
    }
    region_changes(country, actual, phy, db, &peers)
}

fn region_changes(country: &str, actual: &str, phy: &Value, db: &Value, peers: &[&str]) -> Result<Plan> {
    let mut plan = Plan::default();
    let changing = country != actual;
    let mut check = db.clone();
    for peer in peers {
        let radio = &db[*peer];
        let mut values = json!({});
        let has_alias = radio["country_code"].is_string();
        if has_alias { plan.delete("wireless", peer, Some("country_code")); }
        if has_alias || radio["country"] != country { values["country"] = json!(country); }
        if radio["band"] == "6g" && (country == "CN" || changing) {
            check[*peer]["disabled"] = json!("1");
            if radio["disabled"] != "1" { values["disabled"] = json!("1"); }
        } else if changing {
            if radio["channel"] != "auto" { values["channel"] = json!("auto"); }
        }
        if values.as_object().is_some_and(|changes| !changes.is_empty()) {
            values["country"] = json!(country);
            plan.set("wireless", peer, values);
        }
    }

    if !changing && !region_preserves_active_configs(&check, phy, peers) {
        return Err(unsupported("此地区无法保留当前信道或频宽，请先核对无线电设置。"));
    }

    let mlo = &db["sios_air6_mlo"];
    if (country == "CN" || changing) && mlo["mlo"] == "1" && mlo["disabled"] != "1"
        && mlo["device"].as_array().is_some_and(|devices| devices.iter().any(|radio| {
            radio.as_str().is_some_and(|id| peers.contains(&id) && db[id]["band"] == "6g")
        }))
    {
        plan.set("wireless", "sios_air6_mlo", json!({"disabled":"1"}));
    }
    plan.summary.push(format!("将同一芯片的无线地区设为 {country}。"));
    if changing {
        plan.summary.push("启用的 2.4 和 5 GHz 会自动选信道，功率限值恢复为驱动默认。".into());
    }
    Ok(plan)
}

fn native_power(interface: &str) -> Vec<u64> {
    call("iwinfo", "txpowerlist", json!({"device":interface})).ok()
        .and_then(|v| v["results"].as_array().map(|rows| rows.iter()
            .filter_map(|row| row["dbm"].as_u64().filter(|dbm| *dbm <= 50)).collect()))
        .unwrap_or_default()
}

fn power_request(args: &Value, db: &Value, status: &Value, kernel: &Value) -> Result<Plan> {
    let id = string(args, "radio")?;
    let power = string(args, "txpower")?;
    if args.as_object().is_none_or(|fields| fields.len() != 2) || db[id][".type"] != "wifi-device"
        || !valid_section(id) || !crate::air6::uses_mac80211() {
        return Err(unsupported("此无线电不支持发射功率设置。"));
    }
    let row = describe(id, db, status, kernel);
    if row["interfaces"][0]["name"].as_str().is_none() {
        return Err(unsupported("请先启用频段，再设置发射功率。"));
    }
    if power != "auto" && !power.parse::<u64>().ok().is_some_and(|dbm| row["power_choices"].as_array()
        .is_some_and(|choices| choices.iter().any(|option| *option == dbm))) {
        return Err(unsupported("请选择驱动列出的功率值。"));
    }
    if row["effective_country"].as_str() != configured_country(&db[id]) {
        return Err(unsupported("请先统一同一芯片的无线地区。"));
    }
    let mut plan = Plan::default();
    if power == "auto" {
        if db[id].get("txpower").is_some() {
            plan.delete("wireless", id, Some("txpower"));
        }
    } else if db[id]["txpower"] != power {
        plan.set("wireless", id, json!({"txpower":power}));
    }
    plan.summary.push(if power == "auto" { "发射功率上限使用驱动默认。".into() }
        else { format!("限制此频段发射功率为 {power} dBm。") });
    Ok(plan)
}

fn six_reason(phy: &Value) -> &'static str {
    let mut present = false;
    for f in phy["bands"].as_array().into_iter().flatten()
        .flat_map(|band| band["freqs"].as_array().into_iter().flatten()) {
        if !f["freq"].as_u64().is_some_and(|mhz| (5955..=7115).contains(&mhz)) || f["disabled"] == true {
            continue;
        }
        present = true;
        if f["no_ir"] != true {
            return "当前地区与驱动未提供可用于 6 GHz 热点的信道和频宽组合。";
        }
    }
    if present { "当前地区的驱动规则不允许 6 GHz 主动广播（NO-IR），无法启用热点或选择频宽。" }
    else { "当前地区或硬件没有可用的 6 GHz 信道。" }
}

pub(crate) fn check_six_start(id: &str, db: &Value, request: Option<&Value>) -> Result<()> {
    let (status, kernel) = sources();
    let row = describe(id, db, &status, &kernel);
    let target = request.unwrap_or(&row);
    let mode = target["mode"].as_str().unwrap_or("");
    let ch = target["channel"].as_str().unwrap_or("");
    if row["modes"][mode].as_array().is_some_and(|v| v.iter().any(|c| c == if ch == "0" { "auto" } else { ch })) {
        return Ok(());
    }
    Err(unsupported(row["reason"].as_str().filter(|s| !s.is_empty())
        .unwrap_or("已保存的 6 GHz 配置在当前地区不可用。请先在信道与标准中选择可用频宽和信道。")))
}

fn air6_radio(id: &str, mut row: Value, radio: &Value, kernel: &Value) -> Value {
    let native = crate::air6::uses_mac80211();
    if native {
        row["native_regulatory"] = json!(true);
        row["effective_country"] = kernel["global_country"].clone();
        if row["band"] == "6g" && (row["country"] == "CN" || row["effective_country"] == "CN") {
            row["reason"] = json!("中国大陆地区停用 6 GHz。");
            return row;
        }
    }
    let (name, phy, band) = if native {
        let name = row["interfaces"].as_array().and_then(|items| items.first())
            .and_then(|item| item["name"].as_str()).unwrap_or(id);
        let Some(band @ ("2g" | "5g" | "6g")) = row["band"].as_str() else { return row };
        (name.to_owned(), row["phy"].as_str().unwrap_or("").to_owned(), band.to_owned())
    } else {
        let Some((name, phy, band)) = air6_hardware(id) else { return row };
        if row["band"] != band || row["phy"] != phy {
            row["reason"] = json!("无法确认无线电与频段的对应关系。");
            return row;
        }
        (name.to_owned(), phy.to_owned(), band.to_owned())
    };
    let info = call("iwinfo", "info", json!({"device":name})).unwrap_or_default();
    let bound = row["interfaces"].as_array().is_some_and(|items| items.iter().any(|item| item["name"] == name));
    if bound && let Some(mode) = info["htmode"].as_str() {
        let width = air6_width(mode);
        row["runtime"] = json!({"channel":info["channel"],"width":width,"frequency":info["frequency"]});
    }
    if native {
        if info["country"].as_str().is_some_and(|country| !country.is_empty()) {
            row["effective_country"] = info["country"].clone();
        }
        row["txpower"] = radio["txpower"].clone();
        row["current_power"] = info["txpower"].clone();
        if bound {
            let mut choices = native_power(&name);
            if matches!(band.as_str(), "2g" | "5g") {
                choices.retain(|&dbm| dbm <= 23);
            }
            row["power_choices"] = json!(choices);
        }
    }
    if (if native { &row["effective_country"] } else { &info["country"] }) != &row["country"]
        || row["country"].as_str().is_none_or(str::is_empty) {
        row["reason"] = json!(if native && info["country"].as_str().is_some_and(|x| !x.is_empty()) {
            "设置的地区和无线实际使用的地区不一致。请在无线地区设置中统一地区后再选信道。"
        } else { "无法确认当前地区的可用信道。" });
        return row;
    }
    let modes = if native {
        let index = &kernel["interfaces"][&name]["phy"];
        let kernel_phy = if index.is_number() { &kernel["phys"][index.to_string()] }
            else if let Some(index) = info["phy"].as_str().and_then(|phy| phy.strip_prefix("phy")) { &kernel["phys"][index] }
            else { &Value::Null };
        if kernel_phy["reg"]["reg_alpha2"] != row["effective_country"] {
            row["reason"] = json!("无线地区正在更新，请刷新后再选信道。");
            return row;
        }
        let available = native_modes(&band, kernel_phy, &info["htmodes"], radio);
        if band == "6g" && available.is_empty() {
            row["reason"] = json!(six_reason(kernel_phy));
            return row;
        }
        available
    } else {
        if band == "6g" && row["country"] != "JP" {
            row["reason"] = json!("此固件尚未核实该地区的 6 GHz 信道范围。");
            return row;
        }
        let read = |device: &str| call("iwinfo", "freqlist", json!({"device":device}));
        let frequencies = read(&name).or_else(|_| read(&phy)).unwrap_or_default();
        let mut modes = air6_modes(&band, &frequencies);
        if let Some(htmodes) = info["htmodes"].as_array().filter(|modes| !modes.is_empty()) {
            modes.retain(|mode, _| htmodes.iter().any(|supported| supported == mode));
        }
        modes
    };
    let prefix = row["mode"].as_str().and_then(air6_mode).map_or("EHT", |m| m.0);
    let options: Choices = modes.iter().filter_map(|(mode, channels)| {
        let (standard, width) = air6_mode(mode)?;
        (standard == prefix).then_some((width, channels.clone()))
    }).collect();
    row["reason"] = json!(if modes.is_empty() { "驱动未报告可用的信道组合。" } else { "" });
    row["options"] = json!(options);
    row["modes"] = json!(modes);
    row["mode_prefix"] = json!(prefix);
    row
}

fn channel(band: &str, f: u16) -> Option<u16> {
    let base = match (band, f) {
        ("2g", 2412..=2472) => 2407,
        ("5g", 5180..=5885) => 5000,
        _ => return None,
    };
    (f - base).is_multiple_of(5).then_some((f - base) / 5)
}
fn freq(band: &str, ch: u16) -> u16 {
    (if band == "2g" { 2407 } else { 5000 }) + ch * 5
}
fn block(band: &str, ch: u16, w: u16) -> Option<Vec<u16>> {
    if band == "2g" {
        if !(1..=13).contains(&ch) {
            return None;
        }
        return match w {
            20 => Some(vec![ch]),
            40 if ch < 7 => Some(vec![ch, ch + 4]),
            40 => Some(vec![ch - 4, ch]),
            _ => None,
        };
    }
    // Contiguous IEEE blocks. A wide-capable primary alone proves nothing about its partners.
    let bases: &[u16] = if w == 160 {
        &[36, 100, 149]
    } else {
        &[36, 52, 100, 116, 132, 149, 165]
    };
    let n = w / 20;
    for &base in bases {
        if ch >= base && ch < base + if w == 160 { 32 } else { 16 } && (ch - base).is_multiple_of(4)
        {
            let first = base + ((ch - base) / (4 * n)) * 4 * n;
            return Some((0..n).map(|i| first + i * 4).collect());
        }
    }
    None
}
fn unrestricted(v: &Value, w: u16) -> bool {
    // Require a recognized record. Exclude DFS, no-IR, indoor-only and unknown constraints.
    v.as_object().is_some_and(|m| {
        m.iter().all(|(k, v)| match k.as_str() {
            "freq" | "max_tx_power" => v.is_u64(),
            "offset" => v == 0,
            "no_ht40_minus" | "no_ht40_plus" | "no_10mhz" | "no_320mhz" | "no_eht" => {
                v.is_boolean()
            }
            "no_80mhz" => v == false || (v == true && w < 80),
            "no_160mhz" => v == false || (v == true && w < 160),
            _ => v == false,
        })
    })
}
fn fits_rules(rules: &[Value], lo: u16, hi: u16, w: u16) -> bool {
    let (lo, hi) = ((u64::from(lo) - 10) * 1000, (u64::from(hi) + 10) * 1000);
    let mut covered = false;
    for r in rules {
        let (Some(a), Some(b), Some(bw), Some(flags)) = (
            r["freq_range_start"].as_u64(),
            r["freq_range_end"].as_u64(),
            r["freq_range_max_bw"].as_u64(),
            r["reg_rule_flags"].as_u64(),
        ) else {
            return false;
        };
        if a >= b || bw == 0 {
            return false;
        }
        if a >= hi || b <= lo {
            continue;
        }
        if flags != 0 || bw < u64::from(w) * 1000 || r["dfs_cac_time"].as_u64().unwrap_or(0) != 0 {
            return false;
        }
        covered |= a <= lo && b >= hi;
    }
    covered
}
fn permits(band: &str, ch: u16, w: u16, fs: &Freqs, rules: &[Value]) -> bool {
    let Some(chs) = block(band, ch, w) else {
        return false;
    };
    if !fits_rules(
        rules,
        freq(band, chs[0]),
        freq(band, *chs.last().unwrap()),
        w,
    ) {
        return false;
    }
    chs.iter().enumerate().all(|(i, c)| {
        fs.get(&freq(band, *c)).is_some_and(|f| {
            unrestricted(f, w)
                && (w == 20
                    || f[if i % 2 == 0 {
                        "no_ht40_plus"
                    } else {
                        "no_ht40_minus"
                    }] != true)
        })
    })
}
fn choices(band: &str, country: &str, phy: &Value, current_freq: u16) -> Option<Choices> {
    let reg = &phy["reg"];
    if !matches!(band, "2g" | "5g")
        || country.len() != 2
        || !country.bytes().all(|b| b.is_ascii_uppercase())
        || reg["reg_alpha2"] != country
        || phy["split"] != false
    {
        return None;
    }
    let rules = reg["reg_rules"].as_array()?;
    let mut matching = phy["bands"].as_array()?.iter().filter(|b| {
        b["freqs"]
            .as_array()
            .is_some_and(|rows| rows.iter().any(|r| r["freq"] == current_freq))
    });
    let b = matching.next()?;
    if matching.next().is_some() {
        return None;
    }
    let he = u8::try_from(b["he"].as_u64()?).ok()?;
    let mut fs = Freqs::new();
    for r in b["freqs"].as_array()? {
        let f = u16::try_from(r["freq"].as_u64()?).ok()?;
        if fs.insert(f, r).is_some() {
            return None;
        }
    }
    let enabled: Vec<_> = fs
        .iter()
        .filter(|(_, r)| r["disabled"] != true)
        .map(|(f, _)| channel(band, *f))
        .collect();
    let mut out = Choices::new();
    for w in [20, 40, 80, 160] {
        if !(w == 20
            || (band == "2g" && w == 40 && he & 2 != 0)
            || (band == "5g" && matches!(w, 40 | 80) && he & 4 != 0)
            || (band == "5g" && w == 160 && he & 12 == 12))
        {
            continue;
        }
        let mut list: Vec<_> = enabled
            .iter()
            .flatten()
            .filter(|ch| permits(band, **ch, w, &fs, rules))
            .map(u16::to_string)
            .collect();
        // Unbounded ACS: every enabled primary must be accounted for. Never overwrite channels lists.
        if !list.is_empty() {
            // Wide ACS may select a different secondary / orientation than a fixed primary.
            if w == 20 && list.len() == enabled.len() {
                list.insert(0, "auto".into());
            }
            out.insert(w, list);
        }
    }
    Some(out)
}

fn bound<'a>(id: &str, db: &Value, status: &Value, k: &'a Value) -> Option<&'a Value> {
    let s = &status[id];
    if s["up"] != true || s["pending"] != false {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut current: Option<&Value> = None;
    let ifs = k["interfaces"].as_object()?;
    for row in s["interfaces"].as_array()? {
        let name = row["ifname"].as_str()?;
        let section = row["section"].as_str()?;
        let d = ifs.get(name)?;
        if db[section][".type"] != "wifi-iface"
            || db[section]["device"] != id
            || db[section]["mode"] != "ap"
            || d["type"] != 3
            || !seen.insert(name)
            || d["phy"].as_u64().is_none()
        {
            return None;
        }
        if current.is_some_and(|v| {
            ["phy", "width", "freq", "center"]
                .iter()
                .any(|key| v[key] != d[key])
        }) {
            return None;
        }
        current = Some(d);
    }
    let d = current?;
    if status.as_object()?.iter().any(|(other, r)| {
        other != id
            && r["interfaces"].as_array().is_some_and(|ifs| {
                ifs.iter()
                    .any(|i| i["ifname"].as_str().is_some_and(|n| seen.contains(n)))
            })
    }) {
        return None;
    }
    if ifs
        .iter()
        .any(|(n, r)| r["phy"] == d["phy"] && !seen.contains(n.as_str()))
    {
        return None;
    }
    Some(d)
}
fn live(band: &str, d: &Value) -> Option<Value> {
    let f = u16::try_from(d["freq"].as_u64()?).ok()?;
    let ch = channel(band, f)?;
    let w = match d["width"].as_u64()? {
        0 | 1 => 20,
        2 => 40,
        3 => 80,
        5 => 160,
        _ => return None,
    };
    Some(json!({"channel":ch,"width":w,"frequency":f,"center":d["center"].as_u64()}))
}
fn describe(id: &str, db: &Value, status: &Value, k: &Value) -> Value {
    let r = &db[id];
    let txt = |key: &str| r[key].as_str().unwrap_or("");
    let band = txt("band");
    let country = r["country_code"].as_str().unwrap_or_else(|| txt("country"));
    let channel = if txt("channel") == "0" { "auto" } else { txt("channel") };
    let aps: Vec<_> = db
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, a)| a[".type"] == "wifi-iface" && a["device"] == id)
        .collect();
    let binding = bound(id, db, status, k);
    let mut options = Choices::new();
    let runtime = binding.and_then(|d| live(band, d));
    let reason = if r["type"] != "mac80211"
        || !matches!(band, "2g" | "5g")
        || width(txt("htmode")).is_none()
    {
        "目前仅支持标准 2.4 / 5 GHz Wi-Fi 6 AP；其他制式可查看配置。"
    } else if txt("channel") != "auto"
        && txt("channel")
            .parse::<u16>()
            .ok()
            .filter(|ch| (1..=177).contains(ch) && ch.to_string() == txt("channel"))
            .is_none()
    {
        "设备使用了未识别的信道配置，暂不能编辑。"
    } else if !r["disabled"].is_null() && r["disabled"] != "0" {
        "无线电已停用或启停状态不明。"
    } else if aps.is_empty()
        || aps.iter().any(|(_, a)| {
            a["mode"] != "ap" || !a["mld"].is_null() || !a["wds"].is_null() && a["wds"] != "0"
        })
        || r.as_object().is_none_or(|m| {
            m.keys().any(|key| {
                !key.starts_with('.')
                    && !matches!(
                        key.as_str(),
                        "type"
                            | "band"
                            | "path"
                            | "phy"
                            | "channel"
                            | "htmode"
                            | "country"
                            | "cell_density"
                            | "disabled"
                    )
            })
        })
    {
        "检测到自定义无线配置、中继或多链路，已保留原设置。"
    } else if let (Some(d), Some(v)) = (binding, &runtime) {
        let phy = &k["phys"][d["phy"].to_string()];
        options = choices(
            band,
            txt("country"),
            phy,
            v["frequency"].as_u64().unwrap_or(0) as u16,
        )
        .unwrap_or_default();
        let active_channel = v["channel"].as_u64().unwrap_or(0) as u16;
        let active_width = v["width"].as_u64().unwrap_or(0) as u16;
        let center = block(band, active_channel, active_width)
            .map(|chs| (freq(band, chs[0]) + freq(band, *chs.last().unwrap())) / 2);
        if !options.is_empty()
            && (center.is_none()
                || center.map(u64::from) != v["center"].as_u64()
                || !options
                    .get(&active_width)
                    .is_some_and(|chs| chs.contains(&active_channel.to_string())))
        {
            options.clear();
            "运行信道与可验证的频谱范围不一致，此频段仅供查看。"
        } else if options.is_empty() {
            "当前地区、驱动或 AP 能力不能确认可用组合。"
        } else {
            ""
        }
    } else {
        "无线电未运行，或运行接口无法核实，暂不能编辑。"
    };
    // Keep the exact netifd profile/interface pair for cached wlmb readouts even if the
    // optional kernel decoder is missing. A stopped radio has no active bindings.
    let configured = &status[id];
    let interfaces: Vec<_> = configured["interfaces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| {
            configured["up"] == true
                && configured["pending"] == false
                && i["section"]
                    .as_str()
                    .is_some_and(|s| db[s]["device"] == id && db[s]["mode"] == "ap")
        })
        .filter_map(|i| Some(json!({"id":i["section"].as_str()?,"name":i["ifname"].as_str()?})))
        .collect();
    let row = json!({"id":id,"band":band,"country":country,"phy":txt("phy"),"channel":channel,"mode":txt("htmode"),"runtime":runtime,"interfaces":interfaces,"profiles":aps.iter().filter(|(_,a)|a["mode"]=="ap").map(|(s,a)|json!({"id":s,"ssid":a["ssid"].as_str()})).collect::<Vec<_>>(),"options":options,"reason":reason});
    if !crate::air6::firmware() { return row; }
    let mut row = air6_radio(id, row, r, k);
    if crate::air6::uses_mac80211() && let Some((actual, phy, peers)) = shared_region(id, db, status, k)
        && peers.iter().any(|peer| {
            let radio = &db[*peer];
            radio["country_code"].as_str().or_else(|| radio["country"].as_str()) != Some(actual)
        })
    {
        if region_preserves_active_configs(db, phy, &peers) {
            row["sync_country"] = json!(actual);
        } else {
            row["sync_unavailable"] = json!("同步会影响现有频段的信道配置，请先核对无线地区和信道。");
        }
    }
    row
}
fn allowed(s: &str) -> Result<bool> {
    for m in ["wifi_radios", "config_submit", "config_status"] {
        if !crate::maintenance::permit(s, "ubus", "sios", m)? {
            return Ok(false);
        }
    }
    Ok(true)
}
pub fn authorize(s: &str) -> Result<()> {
    if allowed(s)? {
        Ok(())
    } else {
        Err(Error::new("permission", "此账号没有完整的无线电变更权限。"))
    }
}
fn six_clients(report: &Value, freq: u64, leases: &str, now: u64) -> Value {
    let Some(clients) = report["clients"].as_object().filter(|_| report["freq"] == freq)
        else { return Value::Null };
    let mut linked = BTreeSet::new();
    let mut associated = 0;
    for (mac, sta) in clients {
        if sta["assoc"] != true { continue; }
        associated += 1;
        if sta["authorized"] == true { linked.insert(mac.to_ascii_lowercase()); }
    }
    let mut leased = BTreeSet::new();
    for line in leases.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(end) = fields.next().and_then(|s| s.parse::<u64>().ok()) else { continue };
        if end != 0 && end <= now { continue; }
        let Some(mac) = fields.next() else { continue };
        if fields.next().is_some_and(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok())
            && let Some(key) = linked.get(&mac.to_ascii_lowercase()) {
            leased.insert(key);
        }
    }
    json!({"associated":associated,"authorized":linked.len(),"leased":leased.len()})
}

pub fn inspect_six(section: &str) -> Result<Value> {
    let pending = || unsupported("尚未确认 6 GHz 接口及其运行频率，请刷新后重试。");
    let db = call("uci", "get", json!({"config":"wireless"}))?;
    let db = &db["values"];
    let id = db[section]["device"].as_str().ok_or_else(pending)?;
    if !valid_section(id) || !crate::wireless::aps(db)?.contains(&section) || db[id]["band"] != "6g" {
        return Err(unsupported("请选择 6 GHz 主网络。"));
    }
    let status = call("network.wireless", "status", json!({}))?;
    let iface = status[id]["interfaces"].as_array().into_iter().flatten()
        .find(|r| r["section"] == section)
        .and_then(|r| r["ifname"].as_str()).filter(|name| crate::platform::valid_ifname(name))
        .ok_or_else(|| unsupported("未发现 6 GHz 主网络接口，请核对启用状态和系统日志。"))?;
    let object = format!("hostapd.{iface}");
    let ap = call(&object,"get_status",json!({}))?;
    let freq = ap["freq"].as_u64().filter(|f| u16::try_from(*f).ok()
        .and_then(|mhz| native_channel("6g",mhz)).is_some()).ok_or_else(pending)?;
    if ap["status"] != "ENABLED" || crate::wireless::ap_carrier(iface) != Some(true) {
        return Err(unsupported("6 GHz 热点尚未完成启动。"));
    }
    let clients = call(&object,"get_clients",json!({})).unwrap_or_default();
    let leases = std::fs::read_to_string("/tmp/dhcp.leases").ok();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let mut counts = six_clients(&clients, freq, leases.as_deref().unwrap_or(""), now);
    if leases.is_none() && counts.is_object() { counts["leased"] = Value::Null; }
    let mlo = if crate::wireless::uses_mlo_radio(db, id) {
        let name = status[id]["interfaces"].as_array().into_iter().flatten()
            .find(|r| r["section"] == "sios_air6_mlo")
            .and_then(|r| r["ifname"].as_str()).filter(|name| crate::platform::valid_ifname(name));
        let data = name.and_then(|n| call(&format!("hostapd.{n}"),"get_status",json!({})).ok())
            .unwrap_or_default();
        let links: Vec<_> = data["links"].as_array().into_iter().flatten()
            .filter(|l| l["freq"] == freq).collect();
        if data["ssid"] != db["sios_air6_mlo"]["ssid"] || links.len() != 1 {
            json!({"matched":false})
        } else {
            let same = ap["bssid"].as_str().zip(links[0]["bssid"].as_str())
                .map(|(a,b)| a.eq_ignore_ascii_case(b));
            json!({"matched":true,"same_bssid":same,"stats":links[0]["join_stats"]})
        }
    } else { Value::Null };
    Ok(json!({"iface":iface,"freq":freq,"counts":counts,"stats":ap["join_stats"],"mlo":mlo}))
}

#[test]
fn six_snapshot_excludes_stale_other_and_unapproved_clients() {
    let report = json!({"freq":6135,"clients":{
        "aa":{"assoc":true,"authorized":true},"bb":{"assoc":true,"authorized":false},
        "cc":{"assoc":true,"authorized":true},"dd":{"assoc":false,"authorized":true}
    }});
    let leases = "101 AA 10.1.1.1\n0 aa 10.1.1.2\n99 cc 10.1.1.3\n0 bb 10.1.1.4\n0 dd 10.1.1.5";
    assert_eq!(six_clients(&report,6135,leases,100),json!({"associated":3,"authorized":2,"leased":1}));
    assert_eq!(six_clients(&report,5955,leases,100),Value::Null);
}

pub fn read(s: &str) -> Result<Value> {
    let rev = || config::revision_for(Scope::WirelessRadio);
    let revision = rev()?;
    let profile_revision = config::revision()?;
    let db = call("uci", "get", json!({"config":"wireless"}))?;
    let db = &db["values"];
    let (status, k) = sources();
    let mut radios = Vec::new();
    for (id, r) in db
        .as_object()
        .ok_or_else(|| Error::unavailable("无线配置"))?
    {
        if valid_section(id) && r[".type"] == "wifi-device" {
            radios.push(describe(id, db, &status, &k));
        }
    }
    if rev()? != revision || config::revision()? != profile_revision {
        return Err(Error::new("conflict", "读取期间无线配置已变化，请刷新。"));
    }
    let pending_cn = db.as_object().into_iter().flatten().any(|(_, row)| {
        row[".type"] == "wifi-device" && row["band"] == "6g" && row["disabled"] != "1"
            && configured_country(row) == Some("CN")
    });
    let regions = radios.iter_mut().find(|row| row["band"] == "5g" && row["native_regulatory"] == true)
        .and_then(|row| {
            row["region_policy_pending"] = json!(pending_cn);
            Some(country_choices(row["id"].as_str()?))
        });
    Ok(json!({"revision":revision,"allowed":allowed(s)?,"radios":radios,"profile_revision":profile_revision,"regions":regions,"band_group":crate::wireless::band_group(db)}))
}
fn verified_row(args: &Value, db: &Value, status: &Value, k: &Value) -> Result<Value> {
    let id = string(args, "radio")?;
    let ch = string(args, "channel")?;
    let mode = string(args, "mode")?;
    let w = (if crate::air6::firmware() { air6_width(mode) } else { width(mode) }).ok_or_else(|| unsupported("带宽不受支持。"))?;
    if args.as_object().is_none_or(|m| m.len() != 3)
        || !valid_section(id)
        || db[id][".type"] != "wifi-device"
    {
        return Err(unsupported("请选择现有的无线电。"));
    }
    if !mode.starts_with("EHT") && crate::wireless::uses_mlo_radio(db, id) {
        return Err(unsupported("此频段正在参与 MLO，请保留 Wi-Fi 7，或先关闭 MLO。"));
    }
    let row = describe(id, db, status, k);
    let choices = if crate::air6::firmware() { &row["modes"][mode] } else { &row["options"][w.to_string()] };
    if !choices.as_array()
        .is_some_and(|v| v.iter().any(|c| c == ch))
    {
        return Err(unsupported("信道与带宽组合当前不可用，请刷新并重新选择。"));
    }
    Ok(row)
}
fn checked_plan(args: &Value, db: &Value, status: &Value, k: &Value) -> Result<Plan> {
    let row = verified_row(args, db, status, k)?;
    let (id, ch, mode) = (
        string(args, "radio")?,
        string(args, "channel")?,
        string(args, "mode")?,
    );
    let mut p = Plan::default();
    p.set("wireless", id, json!({"channel":ch,"htmode":mode}));
    let label = |s: &str| if s == "auto" { "自动" } else { s }.to_owned();
    p.summary.push(format!(
        "{}（{id}）：信道 {} → {}，{} → {mode}。",
        match row["band"].as_str() { Some("2g") => "2.4 GHz", Some("6g") => "6 GHz", _ => "5 GHz" },
        label(row["channel"].as_str().unwrap_or("—")),
        label(ch),
        row["mode"].as_str().unwrap_or("—")
    ));
    p.summary
        .push("同一无线电的主网和访客网络可能短暂断开。请先确认还有其他管理连接。".into());
    Ok(p)
}
pub(crate) fn plan_band_settings(radios: &Value, db: &Value, bands: &[&str], mlo: bool) -> Result<Plan> {
    let mut plan = Plan::default();
    if radios.is_null() { return Ok(plan); }
    let requests = radios.as_array().filter(|rows| rows.len() <= bands.len())
        .ok_or_else(|| unsupported("频段设置与当前网络模式不匹配。"))?;
    if requests.is_empty() { return Ok(plan); }
    let (status, kernel) = sources();
    let mut seen = std::collections::BTreeSet::new();
    for request in requests {
        let id = string(request, "radio")?;
        let band = db[id]["band"].as_str().unwrap_or_default();
        if !seen.insert(band) || !bands.contains(&band)
            || crate::extra_links::reserved_radio(db, id)
            || mlo && !string(request, "mode")?.starts_with("EHT")
        {
            return Err(unsupported("请核对子频段、Wi-Fi 标准和中继状态。"));
        }
        let mains = crate::wireless::aps(db)?;
        if mains.iter().filter(|section| db[**section]["device"] == id).count() != 1 {
            return Err(unsupported("无法唯一确认所选频段的主网络。"));
        }
        let item = checked_plan(request, db, &status, &kernel)?;
        plan.changes.extend(item.changes);
        if let Some(line) = item.summary.into_iter().next() { plan.summary.push(line); }
    }
    Ok(plan)
}

pub fn plan(args: &Value, db: &Value) -> Result<Plan> {
    let (s, k) = sources();
    if args.get("country").is_some() {
        if !crate::air6::uses_mac80211() { return Err(unsupported("当前驱动不支持地区同步。")); }
        return region_plan(args, db, &s, &k);
    }
    if args.get("txpower").is_some() { return power_request(args, db, &s, &k); }
    if !crate::wireless::independent_six(db, string(args, "radio")?) {
        crate::wireless::require_independent_bands(db)?;
    }
    checked_plan(args, db, &s, &k)
}
pub fn recheck(p: &Plan, snapshot: &Snapshot, confirm: bool) -> Result<()> {
    let db = snapshot.get("wireless").ok_or_else(|| Error::unavailable("无线配置"))?;
    let (s, k) = sources();
    if let Some((section, country)) = p.changes.iter().find_map(|change| match change {
        config::Change::Set { package, section, values } if package == "wireless" =>
            Some((section, values["country"].as_str()?)),
        _ => None,
    }) {
        let (actual, phy, peers) = shared_region(section, db, &s, &k)
            .ok_or_else(|| unsupported("尚未核实无线芯片的地区。"))?;
        if confirm && (country != actual || !region_preserves_active_configs(db, phy, &peers)
            || peers.iter().any(|id| configured_country(&db[*id]) != Some(country))) {
            return Err(unsupported("无线地区与提交内容不一致，请核对设备状态。"));
        }
        if confirm {
            crate::wireless::verify_config(snapshot, p)?;
        }
        return Ok(());
    }
    if let [change] = p.changes.as_slice() {
        let power = match change {
            config::Change::Set { package, section, values } if package == "wireless" && values.get("txpower").is_some() =>
                Some((section, values["txpower"].as_str().unwrap_or(""))),
            config::Change::Delete { package, section, option:Some(key) } if package == "wireless" && key == "txpower" =>
                Some((section, "auto")),
            _ => None,
        };
        if let Some((id, power)) = power {
            if !confirm {
                power_request(&json!({"radio":id,"txpower":power}), db, &s, &k)?;
                return Ok(());
            }
            let row = describe(id, db, &s, &k);
            let iface = row["interfaces"][0]["name"].as_str()
                .ok_or_else(|| unsupported("正在等待无线电恢复。"))?;
            let state = verify_native_applied(iface, &db[id])?;
            if std::fs::read_to_string(format!("{state}.power")).ok().as_deref() != Some(power) {
                return Err(unsupported("正在等待驱动应用发射功率上限。"));
            }
            if power != "auto" && !power.parse::<f64>().ok().is_some_and(|limit| {
                row["current_power"].as_f64().is_some_and(|actual| actual <= limit)
            }) {
                return Err(unsupported("正在等待驱动应用发射功率上限。"));
            }
            return Ok(());
        }
    }
    let [
        config::Change::Set {
            package,
            section,
            values,
        },
    ] = p.changes.as_slice()
    else {
        return Err(unsupported("无线电变更范围异常。"));
    };
    if package != "wireless" || values.as_object().is_none_or(|m| m.len() != 2) {
        return Err(unsupported("无线电变更字段异常。"));
    }
    let row = verified_row(
        &json!({"radio":section,"channel":values["channel"],"mode":values["htmode"]}),
        db,
        &s,
        &k,
    )?;
    if confirm && crate::air6::uses_mac80211() {
        if db[section]["disabled"] == "1" { return Ok(()); }
        let ap = row["interfaces"].as_array().and_then(|rows| rows.first());
        let (section_name, iface) = ap.and_then(|ap| Some((ap["id"].as_str()?, ap["name"].as_str()?)))
            .ok_or_else(|| Error::new("service_pending", "正在等待无线电的接入点恢复。"))?;
        verify_air6_ap(db, section_name, section, iface)?;
    } else if confirm {
        verify_target(&row["runtime"], values)?;
    }
    Ok(())
}

fn native_applied_matches(applied: &Value, radio: &Value) -> bool {
    let country = radio["country_code"].as_str().or_else(|| radio["country"].as_str());
    let channel = match radio["channel"].as_str() {
        Some("auto" | "0") => Some(0),
        Some(ch) => ch.parse::<u64>().ok(),
        None => None,
    };
    country.is_some_and(|country| applied["country"] == country)
        && channel.is_some_and(|ch| applied["channel"] == ch)
        && radio["htmode"].as_str().is_some_and(|mode| applied["mode"] == mode)
}
fn verify_native_applied(iface: &str, radio: &Value) -> Result<String> {
    let pending = || Error::new("service_pending", "正在等待无线电应用设定与完成选信道。");
    let report = call("hostapd", "status", json!({}))?;
    let ap = &report["interfaces"][iface];
    match ap["state"].as_str() {
        Some("DFS") => return Err(Error::new("service_pending", "正在进行 DFS 雷达检测，检测完成后恢复广播。")),
        Some("ACS") => return Err(Error::new("service_pending", "正在扫描并自动选择信道。")),
        _ => {}
    }
    if ap["running"] != true || ap["pending"] != false { return Err(pending()); }
    if crate::wireless::ap_carrier(iface) != Some(true) {
        return Err(Error::new("service_pending", "热点尚未就绪，正在等待无线接口上线。"));
    }
    let wiphy = ap["wiphy"].as_str().filter(|name| crate::platform::valid_ifname(name))
        .ok_or_else(pending)?;
    let suffix = ap["radio"].as_u64().map(|idx| format!(".{idx}")).unwrap_or_default();
    let path = format!("/var/run/hostapd-{wiphy}{suffix}.conf");
    let applied = std::fs::read_to_string(format!("{path}.applied"))
        .ok().and_then(|text| serde_json::from_str(&text).ok()).ok_or_else(pending)?;
    if !native_applied_matches(&applied, radio) { return Err(pending()); }
    Ok(path)
}

// Check both the configured hostapd generation and the actual active radio.
pub(crate) fn verify_air6_ap(db: &Value, section: &str, id: &str, iface: &str) -> Result<()> {
    let pending = || Error::new("service_pending", "正在等待无线电应用设定与完成选信道。");
    let native = crate::air6::uses_mac80211();
    if !crate::platform::valid_ifname(iface) || !valid_section(section) { return Err(pending()); }
    let radio = &db[id];
    let band = radio["band"].as_str().ok_or_else(pending)?;
    let mode = radio["htmode"].as_str().and_then(air6_mode).ok_or_else(pending)?;
    if native {
        verify_native_applied(iface, radio)?;
    }
    let output = run("hostapd_cli", &["-i", iface, "status"])?;
    let status: BTreeMap<_, _> = output.lines().filter_map(|line| line.split_once('=')).collect();
    let standard = if status.get("ieee80211be") == Some(&"1") { "EHT" }
        else if status.get("ieee80211ax") == Some(&"1") { "HE" }
        else if status.get("ieee80211ac") == Some(&"1") { "VHT" }
        else if status.get("ieee80211n") == Some(&"1") { "HT" }
        else { "" };
    let info = call("iwinfo", "info", json!({"device":iface}))?;
    let intended = radio["channel"].as_str().unwrap_or("");
    let automatic = matches!(intended, "auto" | "0");
    let channel = info["channel"].as_u64().filter(|n| *n > 0).ok_or_else(pending)?;
    let max_channel = if mode.1 == 320 { 61 } else { 93 };
    if !native {
        if band == "6g" && radio["country"] == "JP" && channel > max_channel {
            return Err(pending());
        }
        if automatic {
            let (_, phy, _) = air6_hardware(id).ok_or_else(pending)?;
            let config = std::fs::read_to_string(format!("/var/run/hostapd-{phy}.conf")).ok();
            if !config.as_ref().is_some_and(|text| text.lines().any(|line| line == "channel=0")) {
                return Err(pending());
            }
        }
    }
    let effective = radio["country_code"].as_str().or_else(|| radio["country"].as_str());
    if native && effective.is_none_or(|country| info["country"] != country) {
        return Err(pending());
    }
    let running_width = info["htmode"].as_str().and_then(air6_width);
    let width_matches = applied_width_matches(native, band, automatic, mode.1, running_width);
    if status.get("state") != Some(&"ENABLED") || standard != mode.0 || !width_matches ||
        (native && status.get("channel").and_then(|value| value.parse().ok()) != Some(channel)) ||
        (!automatic && intended.parse().ok() != Some(channel)) {
        return Err(pending());
    }
    Ok(())
}

fn applied_width_matches(
    native: bool,
    band: &str,
    automatic: bool,
    wanted: u16,
    running: Option<u16>,
) -> bool {
    let fixed_ht40 = native && band == "2g" && wanted == 40;
    running == Some(wanted)
        || !fixed_ht40 && (automatic || band == "2g") && running.is_some_and(|width| width < wanted)
}

fn verify_target(actual: &Value, values: &Value) -> Result<()> {
    if matches_target(actual, values) {
        Ok(())
    } else {
        Err(Error::new(
            "service_failed",
            "尚未核实无线电正在使用所设的信道和带宽。",
        ))
    }
}

fn matches_target(actual: &Value, values: &Value) -> bool {
    let Some(wanted) = values["htmode"].as_str().and_then(|mode| width(mode).or_else(|| air6_width(mode))) else {
        return false;
    };
    actual["channel"].as_u64().is_some_and(|n| {
        n > 0
            && (values["channel"] == "auto"
                || values["channel"].as_str().and_then(|s| s.parse().ok()) == Some(n))
    }) && actual["width"].as_u64() == Some(u64::from(wanted))
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RadioSetting {
    pub(crate) band: String,
    channel: String,
    mode: String,
}

fn unique_radio<'a>(db: &'a Value, band: &str) -> Option<&'a str> {
    let mut radios = db.as_object()?.iter().filter(|(id, row)| {
        valid_section(id) && row[".type"] == "wifi-device" && row["band"] == band
    });
    let (id, _) = radios.next()?;
    radios.next().is_none().then_some(id)
}

fn backup_rows(db: &Value, status: &Value, kernel: &Value) -> Option<Vec<RadioSetting>> {
    let mut rows = Vec::new();
    for band in ["2g", "5g"] {
        let Some(id) = unique_radio(db, band) else {
            continue;
        };
        // Only include channels that can be safely applied as AP settings.
        // SSID, credentials and radio enablement have a separate profile.
        if ensure_target_ap(db,id).is_err(){continue;}
        let r = &db[id];
        let (Some(channel), Some(mode)) = (r["channel"].as_str(), r["htmode"].as_str()) else {
            continue;
        };
        if verified_row(
            &json!({"radio":id,"channel":channel,"mode":mode}),
            db,
            status,
            kernel,
        )
        .is_ok()
        {
            rows.push(RadioSetting {
                band: band.into(),
                channel: channel.into(),
                mode: mode.into(),
            });
        }
    }
    (!rows.is_empty()).then_some(rows)
}

pub(crate) fn backup(s: &Snapshot) -> Option<Vec<RadioSetting>> {
    let db = s.get("wireless")?;
    let (status, kernel) = sources();
    backup_rows(db, &status, &kernel)
}

fn restore_rows(
    before: &Value,
    target: &Value,
    rows: &[RadioSetting],
    status: &Value,
    kernel: &Value,
) -> Result<Plan> {
    if rows.is_empty() || rows.len() > 2 {
        return Err(unsupported("备份中的无线信道设置数量无效。"));
    }
    let mut bands = BTreeSet::new();
    let mut plan = Plan::default();
    for row in rows {
        if !matches!(row.band.as_str(), "2g" | "5g") || !bands.insert(row.band.as_str()) {
            return Err(unsupported("备份中有不支持或重复的无线频段。"));
        }
        let id = unique_radio(before, &row.band)
            .filter(|id| unique_radio(target, &row.band) == Some(*id))
            .ok_or_else(|| unsupported("当前设备没有唯一匹配的无线频段。"))?;
        // Older archives included inactive APs. A no-op on an already
        // inactive radio must neither trigger an RF change nor require CAC.
        if before[id] == target[id] && target[id]["channel"] == row.channel
            && target[id]["htmode"] == row.mode
            && inactive_ap(before,id) && inactive_ap(target,id) {
            plan.summary.push(format!("{} 已停用，保留当前信道和带宽。",row.band));
            continue;
        }
        ensure_target_ap(target, id)?;
        let args = json!({"radio":id,"channel":row.channel,"mode":row.mode});
        let next = checked_plan(&args, before, status, kernel)?;
        plan.backup_radios.push(id.into());
        if target[id]["channel"] != row.channel || target[id]["htmode"] != row.mode {
            plan.changes.extend(next.changes);
            plan.summary.extend(next.summary.into_iter().take(1));
        }
    }
    plan.summary.push("无线信道与带宽".into());
    if !plan.changes.is_empty() {
        plan.summary
            .push("恢复信道与带宽可能暂时断开当前 Wi-Fi。".into());
    }
    Ok(plan)
}

fn inactive_ap(db:&Value,id:&str)->bool{
    let mut found=false;
    for ap in db.as_object().into_iter().flat_map(|m|m.values())
        .filter(|ap|ap[".type"]=="wifi-iface" && ap["device"]==id) {
        found=true;
        if ap["mode"]!="ap" || !ap["mld"].is_null() ||
            (db[id]["disabled"]!="1" && ap["disabled"]!="1"){return false;}
    }
    found
}

fn ensure_target_ap(db: &Value, id: &str) -> Result<()> {
    let enabled = |v: &Value| v.is_null() || v == "0";
    let profiles = db
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, ap)| ap[".type"] == "wifi-iface" && ap["device"] == id);
    if enabled(&db[id]["disabled"])
        && profiles.clone().any(|(_, ap)| enabled(&ap["disabled"]))
        && profiles
            .clone()
            .all(|(_, ap)| ap["mode"] == "ap" && ap["mld"].is_null() && enabled(&ap["wds"]))
    {
        Ok(())
    } else {
        Err(unsupported(
            "同一频段的无线启停、中继或多链路配置与信道恢复冲突。",
        ))
    }
}

pub(crate) fn restore(before: &Snapshot, target: &Snapshot, rows: &[RadioSetting]) -> Result<Plan> {
    let old = before
        .get("wireless")
        .ok_or_else(|| Error::unavailable("无线配置"))?;
    let new = target
        .get("wireless")
        .ok_or_else(|| Error::unavailable("无线配置"))?;
    let (status, kernel) = sources();
    restore_rows(old, new, rows, &status, &kernel)
}

pub(crate) fn check_restore(
    plan: &Plan,
    before: &Snapshot,
    after: &Snapshot,
    confirm: bool,
) -> Result<()> {
    if plan.backup_radios.is_empty() {
        return Ok(());
    }
    let db = if confirm { after } else { before }
        .get("wireless")
        .ok_or_else(|| Error::unavailable("无线配置"))?;
    let wanted = after
        .get("wireless")
        .ok_or_else(|| Error::unavailable("无线配置"))?;
    let (status, kernel) = sources();
    check_restored_rows(&plan.backup_radios, db, wanted, &status, &kernel, confirm)
}

fn check_restored_rows(
    ids: &[String],
    db: &Value,
    wanted: &Value,
    status: &Value,
    kernel: &Value,
    confirm: bool,
) -> Result<()> {
    for id in ids {
        ensure_target_ap(wanted, id)?;
        let target = &wanted[id];
        let row = verified_row(
            &json!({"radio":id,"channel":target["channel"],"mode":target["htmode"]}),
            db,
            status,
            kernel,
        )?;
        if confirm {
            verify_target(&row["runtime"], target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cac_window_accounts_for_the_whole_occupied_channel() {
        assert!(may_need_dfs(&json!({"band":"5g","channel":"36","htmode":"EHT160"})));
        assert!(!may_need_dfs(&json!({"band":"5g","channel":"36","htmode":"EHT80"})));
        assert!(may_need_dfs(&json!({"band":"5g","channel":"52","htmode":"EHT20"})));
        assert!(!may_need_dfs(&json!({"band":"5g","channel":"149","htmode":"EHT80"})));
        assert!(may_need_dfs(&json!({"band":"5g","channel":"auto","htmode":"EHT160"})));
        assert!(!may_need_dfs(&json!({"band":"5g","channel":"auto","htmode":"EHT80","acs_exclude_dfs":"1"})));
    }

    #[test]
    fn native_acs_uses_the_current_region_and_can_skip_dfs() {
        fn phy(channels: &[(u16, bool)]) -> Value {
            json!({"bands":[{"freqs":channels.iter().map(|(ch,radar)|
                json!({"freq":5000 + 5 * ch,"radar":radar})).collect::<Vec<_>>()}]})
        }
        let modes = json!(["EHT80", "EHT160"]);
        let cn = phy(&[(36,false),(40,false),(44,false),(48,false),(52,true),(56,true),
            (60,true),(64,true),(149,false),(153,false),(157,false),(161,false)]);
        let jp = phy(&[(100,true),(104,true),(108,true),(112,true),
            (116,true),(120,true),(124,true),(128,true)]);
        let cn_choices = native_modes("5g", &cn, &modes, &json!({"acs_exclude_dfs":"1"}));
        assert!(cn_choices["EHT80"].iter().any(|ch| ch == "auto"));
        assert!(cn_choices["EHT80"].iter().any(|ch| ch == "149"));
        assert!(!cn_choices["EHT80"].iter().any(|ch| ch == "100"));
        assert!(!cn_choices["EHT160"].iter().any(|ch| ch == "auto"));
        let jp_choices = native_modes("5g", &jp, &modes, &json!({"channels":["100-128"]}));
        assert_eq!(jp_choices["EHT160"].first().map(String::as_str), Some("auto"));
        assert!(!jp_choices["EHT80"].iter().any(|ch| ch == "149"));
    }

    #[test]
    fn six_region_width_matrix() {
        let modes = json!(["HE20","HE40","HE80","HE160","EHT320"]);
        // Complete 20 MHz subchannels within 6425, 6585 and 7125 MHz.
        for (count, expected) in [(24,[24,24,24,24,16]), (32,[32,32,32,32,32]), (59,[59,58,56,56,56])] {
            let mut phy = json!({"bands":[{"freqs":(0..count).map(|n|
                json!({"freq":5955 + 20*n})).collect::<Vec<_>>()}]});
            let result = native_modes("6g", &phy, &modes, &json!({}));
            for (mode, n) in modes.as_array().unwrap().iter().zip(expected) {
                assert_eq!(result[mode.as_str().unwrap()].len(), n + 1);
            }
            for flag in ["no_ir","disabled","no_20mhz","no_eht","no_320mhz"] {
                phy["bands"][0]["freqs"][2] = json!({"freq":5995,flag:true});
                let filtered = native_modes("6g", &phy, &modes, &json!({}));
                assert!(!filtered.get("EHT320").is_some_and(|v| v.iter().any(|c| c=="5")));
                assert!(filtered["HE80"].iter().any(|c| c=="21"));
            }
        }
    }

    #[test]
    fn native_six_ghz_uses_driver_limits_for_each_width() {
        let mut phy = json!({"bands":[{"freqs":(0u16..59).map(|n|
            json!({"freq":5955 + 20 * n,"indoor_only":true})).collect::<Vec<_>>()}]});
        let modes = json!(["HE160", "EHT320", "VHT80"]);
        let us = native_modes("6g", &phy, &modes, &json!({}));
        assert!(us["EHT320"].iter().any(|ch| ch == "221"));
        assert!(!us["EHT320"].iter().any(|ch| ch == "225" || ch == "233"));
        assert_eq!(us["EHT320"].first().map(String::as_str), Some("auto"));
        assert!(us["EHT320"].iter().any(|ch| ch == "213"));
        assert!(!us.contains_key("VHT80"));
        for entry in phy["bands"][0]["freqs"].as_array_mut().unwrap().iter_mut().skip(24) {
            entry["disabled"] = json!(true);
        }
        let jp = native_modes("6g", &phy, &modes, &json!({}));
        assert!(jp["HE160"].iter().any(|ch| ch == "93"));
        assert!(!jp["EHT320"].iter().any(|ch| ch == "65"));
        for entry in phy["bands"][0]["freqs"].as_array_mut().unwrap().iter_mut() {
            entry["no_ir"] = json!(true);
        }
        assert!(native_modes("6g", &phy, &modes, &json!({})).is_empty());
        assert!(six_reason(&phy).contains("NO-IR"));
        assert!(!six_reason(&json!({})).contains("NO-IR"));
    }

    #[test]
    fn native_24ghz_ap_must_apply_40mhz_even_with_automatic_channel() {
        for automatic in [true, false] {
            assert!(applied_width_matches(true, "2g", automatic, 40, Some(40)));
            assert!(!applied_width_matches(true, "2g", automatic, 40, Some(20)));
            assert!(!applied_width_matches(true, "2g", automatic, 40, None));
        }
        assert!(applied_width_matches(false, "2g", true, 40, Some(20)));
        assert!(applied_width_matches(true, "5g", true, 160, Some(80)));
        assert!(!applied_width_matches(true, "5g", false, 160, Some(80)));
    }

    #[test]
    fn confirm_requires_observed_channel_and_known_width() {
        let target = json!({"channel":"149","htmode":"HE80"});
        assert!(matches_target(&json!({"channel":149,"width":80}), &target));
        for bad in [
            Value::Null,
            json!({"channel":36,"width":80}),
            json!({"channel":149,"width":40}),
            json!({"channel":149,"width":160}),
            json!({"channel":149,"width":0}),
        ] {
            assert!(!matches_target(&bad, &target));
        }
        assert!(matches_target(
            &json!({"channel":1,"width":20}),
            &json!({"channel":"auto","htmode":"HE20"})
        ));
    }
    fn fixture() -> (Value, Value, Value) {
        let db = json!({"r1":{".type":"wifi-device","type":"mac80211","channel":"auto","htmode":"HE160","country":"CN","band":"5g"},"main":{".type":"wifi-iface","device":"r1","mode":"ap","ssid":"Main","key":"never-publish"},"guest":{".type":"wifi-iface","device":"r1","mode":"ap","ssid":"Guest","key":"also-private"}});
        let s = json!({"r1":{"up":true,"pending":false,"interfaces":[{"section":"main","ifname":"ap-test"}]}});
        let fs: Vec<_> = [36, 40, 44, 48, 52, 56, 60, 64, 149, 153, 157, 161, 165]
            .into_iter()
            .map(|c| json!({"freq":freq("5g",c),"offset":0}))
            .collect();
        let k = json!({"interfaces":{"ap-test":{"phy":7,"type":3,"freq":5180,"width":5,"center":5250}},"phys":{"7":{"split":false,"bands":[{"he":12,"freqs":fs}],"reg":{"reg_alpha2":"CN","reg_rules":[{"reg_rule_flags":0,"freq_range_start":5150000,"freq_range_end":5350000,"freq_range_max_bw":160000},{"reg_rule_flags":0,"freq_range_start":5725000,"freq_range_end":5850000,"freq_range_max_bw":80000}]}}}});
        (db, s, k)
    }
    #[test]
    fn auto_configuration_is_not_a_measured_channel() {
        let (db, s, k) = fixture();
        let row = describe("r1", &db, &s, &k);
        assert_eq!(row["channel"], "auto");
        assert_eq!(
            row["runtime"],
            json!({"channel":36,"width":160,"frequency":5180,"center":5250})
        );
        assert_eq!(row["profiles"].as_array().unwrap().len(), 2);
        assert!(!row.to_string().contains("private"));
        assert!(!row.to_string().contains("publish"));
        assert_eq!(row["options"]["20"][0], "auto");
        assert_eq!(
            row["options"]["160"],
            json!(["36", "40", "44", "48", "52", "56", "60", "64"])
        );
        assert!(
            row["options"]["80"]
                .as_array()
                .unwrap()
                .contains(&json!("149"))
        );
        assert!(
            !row["options"]["80"]
                .as_array()
                .unwrap()
                .contains(&json!("165"))
        );
    }
    #[test]
    fn restrictions_apply_to_every_twenty_mhz_member() {
        let (_, _, k) = fixture();
        let phy = &k["phys"]["7"];
        for flag in [
            "disabled",
            "no_ir",
            "no_he",
            "radar",
            "no_20mhz",
            "indoor_only",
            "no_80mhz",
            "unknown",
        ] {
            let mut p = phy.clone();
            p["bands"][0]["freqs"][2][flag] = json!(true);
            let chs = choices("5g", "CN", &p, 5180).unwrap();
            assert!(
                !chs.get(&80).is_some_and(|v| v.contains(&"36".to_owned())),
                "{flag}"
            );
            assert!(!chs.get(&160).is_some_and(|v| v.contains(&"36".to_owned())));
        }
        for key in ["reg_rule_flags", "freq_range_max_bw", "freq_range_end"] {
            let mut p = phy.clone();
            p["reg"]["reg_rules"][0][key] = json!(1);
            assert!(
                !choices("5g", "CN", &p, 5180)
                    .unwrap()
                    .get(&160)
                    .is_some_and(|v| v.contains(&"36".into()))
            );
        }
        let mut p = phy.clone();
        p["bands"][0]["freqs"][1]["no_ht40_minus"] = json!(true);
        assert!(!choices("5g", "CN", &p, 5180).unwrap()[&40].contains(&"36".into()));
    }
    #[test]
    fn mismatches_unknown_country_or_unbound_ap_are_read_only() {
        let (db, s, k) = fixture();
        let empty = |r: &Value| assert_eq!(r["options"], json!({}));
        for value in ["00", "US", ""] {
            let mut d = db.clone();
            d["r1"]["country"] = json!(value);
            let r = describe("r1", &d, &s, &k);
            empty(&r);
            assert_eq!(r["runtime"]["channel"], 36);
        }
        for key in ["channels", "acs_exclude_dfs", "legacy_rates"] {
            let mut d = db.clone();
            d["r1"][key] = json!("custom");
            empty(&describe("r1", &d, &s, &k));
        }
        let mut k2 = k.clone();
        k2["interfaces"]["ext-sta"] = json!({"phy":7,"type":2});
        empty(&describe("r1", &db, &s, &k2));
        k2 = k.clone();
        k2["interfaces"]["ap-test"]["center"] = json!(5190);
        empty(&describe("r1", &db, &s, &k2));
        k2 = k.clone();
        k2["phys"]["7"]["bands"][0]["he"] = Value::Null;
        empty(&describe("r1", &db, &s, &k2));
        let mut d = db.clone();
        d["guest"]["mode"] = json!("mesh");
        empty(&describe("r1", &d, &s, &k));
        empty(&describe("r1", &db, &s, &Value::Null));
    }
    #[test]
    fn business_plan_only_changes_the_selected_wifi_device() {
        let (db, s, k) = fixture();
        let args = json!({"radio":"r1","mode":"HE80","channel":"149"});
        let p = checked_plan(&args, &db, &s, &k).unwrap();
        let before = BTreeMap::from([("wireless".into(), db.clone())]);
        let mut expected = db.clone();
        expected["r1"]["channel"] = json!("149");
        expected["r1"]["htmode"] = json!("HE80");
        assert_eq!(p.expected(&before).unwrap()["wireless"], expected);
        assert_eq!(p.changes.len(), 1);
        for (key, value) in [
            ("section", "r1"),
            ("radio", "main"),
            ("mode", "VHT80"),
            ("channel", "100"),
            ("channel", "auto"),
            ("channel", "165"),
        ] {
            let mut a = args.clone();
            a[key] = json!(value);
            assert!(checked_plan(&a, &db, &s, &k).is_err());
        }
    }
    #[test]
    fn backup_maps_renamed_radio_and_rechecks_channel_only_restore() {
        let (mut db, mut status, mut kernel) = fixture();
        db["r1"]["channel"] = json!("149");
        db["r1"]["htmode"] = json!("HE80");
        let rows = backup_rows(&db, &status, &kernel).unwrap();
        assert_eq!(
            serde_json::to_value(&rows).unwrap(),
            json!([{"band":"5g","channel":"149","mode":"HE80"}])
        );
        let device = db.as_object_mut().unwrap().remove("r1").unwrap();
        db["new_radio"] = device;
        db["new_radio"]["channel"] = json!("36");
        db["main"]["device"] = json!("new_radio");
        db["guest"]["device"] = json!("new_radio");
        let netifd = status.as_object_mut().unwrap().remove("r1").unwrap();
        status["new_radio"] = netifd;
        kernel["interfaces"]["ap-test"] =
            json!({"phy":7,"type":3,"freq":5180,"width":3,"center":5210});
        let plan = restore_rows(&db, &db, &rows, &status, &kernel).unwrap();
        assert_eq!(plan.backup_radios, ["new_radio"]);
        let expected = plan
            .expected(&Snapshot::from([("wireless".into(), db.clone())]))
            .unwrap();
        let wanted = &expected["wireless"];
        assert_eq!(wanted["new_radio"]["htmode"], db["new_radio"]["htmode"]);
        assert_eq!(wanted["new_radio"]["channel"], "149");
        assert_eq!(wanted["main"], db["main"]);
        assert!(
            check_restored_rows(&plan.backup_radios, &db, wanted, &status, &kernel, false).is_ok()
        );
        assert!(
            check_restored_rows(&plan.backup_radios, wanted, wanted, &status, &kernel, true)
                .is_err()
        );
        kernel["interfaces"]["ap-test"] =
            json!({"phy":7,"type":3,"freq":5745,"width":2,"center":5755});
        assert!(
            check_restored_rows(&plan.backup_radios, wanted, wanted, &status, &kernel, true)
                .is_err()
        );
        kernel["interfaces"]["ap-test"] =
            json!({"phy":7,"type":3,"freq":5745,"width":3,"center":5775});
        assert!(
            check_restored_rows(&plan.backup_radios, wanted, wanted, &status, &kernel, true)
                .is_ok()
        );
    }
    #[test]
    fn inactive_ap_backup_does_not_require_a_running_channel(){
        let (mut db,status,kernel)=fixture();
        db["main"]["disabled"]=json!("1");
        db["guest"]["disabled"]=json!("1");
        db["r1"]["channel"]=json!("149");
        db["r1"]["htmode"]=json!("HE80");
        assert!(backup_rows(&db,&status,&kernel).is_none());
        let row=RadioSetting{band:"5g".into(),channel:"149".into(),mode:"HE80".into()};
        let plan=restore_rows(&db,&db,&[row],&status,&kernel).unwrap();
        assert!(plan.changes.is_empty() && plan.backup_radios.is_empty());
    }
    #[test]
    fn backup_rejects_ambiguous_band_and_conflicting_combined_restore() {
        let (db, status, kernel) = fixture();
        let radio = |channel: &str| RadioSetting {
            band: "5g".into(),
            channel: channel.into(),
            mode: "HE80".into(),
        };
        let mut target = db.clone();
        target["second"] = db["r1"].clone();
        assert!(restore_rows(&target, &target, &[radio("149")], &status, &kernel).is_err());
        assert!(restore_rows(&db, &db, &[radio("149"), radio("36")], &status, &kernel).is_err());
        assert!(restore_rows(&db, &db, &[radio("165")], &status, &kernel).is_err());
        assert!(restore_rows(&db, &db, &[], &status, &kernel).is_err());
        for target in [
            {
                let mut t = db.clone();
                t["r1"]["disabled"] = json!("1");
                t
            },
            {
                let mut t = db.clone();
                t["sta"] = json!({".type":"wifi-iface","device":"r1","mode":"sta"});
                t
            },
            {
                let mut t = db.clone();
                t["main"]["disabled"] = json!("1");
                t["guest"]["disabled"] = json!("1");
                t
            },
        ] {
            assert!(restore_rows(&db, &target, &[radio("149")], &status, &kernel).is_err());
        }
    }
    #[test]
    fn two_ghz_uses_the_firmware_secondary_direction() {
        assert_eq!(block("2g", 6, 40), Some(vec![6, 10]));
        assert_eq!(block("2g", 7, 40), Some(vec![3, 7]));
        assert_eq!(block("2g", 13, 40), Some(vec![9, 13]));
        assert_eq!(block("2g", 1, 80), None);
    }
    #[test]
    fn wlmb_projection_omits_configured_only_and_unverified_readings() {
        let sample = json!({"id":"main","interface":"ap-test","band":"5g","channel":36,"channelWidth":"HE80","configuredChannelWidth":"HE160","source":"netifd-status","enabled":true,"stateKnown":true,"lanVerified":true,"key":"private"});
        let mut cfg = sample.clone();
        cfg["source"] = json!("config");
        let mut guest = sample.clone();
        guest["lanVerified"] = json!(false);
        assert_eq!(
            crate::network::observed_radios(&json!([sample, cfg, guest])),
            json!([{"id":"main","interface":"ap-test","band":"5g","channel":36,"mode":"HE80"}])
        );
    }
}

#[test]
fn native_region_sync_preserves_radio_settings_and_other_chips() {
    let radio = |path, country, channel| json!({
        ".type":"wifi-device","type":"mac80211","path":path,"radio":"0",
        "country":country,"channel":channel,"htmode":"EHT20"
    });
    let mut db = json!({
        "a":radio("one","CN","36"),"b":radio("one","JP","37"),
        "c":radio("other","US","149"),
    });
    db["a"]["country_code"] = json!("CN");
    db["a"]["band"] = json!("5g");
    db["a"]["txpower"] = json!("23");
    db["b"]["band"] = json!("6g");
    db["ap_a"] = json!({".type":"wifi-iface","mode":"ap","device":"a"});
    db["ap_b"] = json!({".type":"wifi-iface","mode":"ap","device":"b"});
    let live = json!({
        "a":{"interfaces":[{"ifname":"ap_a"}]},
        "b":{"interfaces":[{"ifname":"ap_b"}]},
        "c":{"interfaces":[{"ifname":"ap_c"}]},
    });
    let mut kernel = json!({
        "interfaces":{
            "ap_a":{"type":3,"phy":18},
            "ap_b":{"type":3,"phy":18},
            "ap_c":{"type":3,"phy":19}
        },
        "phys":{
            "18":{"reg":{"reg_alpha2":"JP"},"bands":[{"freqs":[{"freq":5180},{"freq":6135}]}]},
            "19":{"reg":{"reg_alpha2":"US"}}
        }
    });
    let request = json!({"radio":"a","country":"JP"});
    let plan = region_plan(&request,&db,&live,&kernel).unwrap();
    let after = plan.expected(&[("wireless".into(), db.clone())].into_iter().collect()).unwrap();
    assert_eq!(after["wireless"]["a"]["country"], "JP");
    assert!(after["wireless"]["a"].get("country_code").is_none());
    assert_eq!(after["wireless"]["a"]["channel"], db["a"]["channel"]);
    assert_eq!(after["wireless"]["b"], db["b"]);
    assert_eq!(after["wireless"]["c"], db["c"]);
    let cn = region_changes("CN","JP",&kernel["phys"]["18"],&db,&["a","b"]).unwrap();
    let cn = cn.expected(&[("wireless".into(),db.clone())].into_iter().collect()).unwrap();
    assert_eq!(cn["wireless"]["b"]["disabled"], "1");
    assert_eq!(cn["wireless"]["a"]["channel"], "auto");
    assert_eq!(cn["wireless"]["a"]["txpower"], "23");
    kernel["phys"]["18"]["bands"][0]["freqs"][1]["disabled"] = json!(true);
    assert!(region_plan(&request,&db,&live,&kernel).is_err());
    kernel["phys"]["18"]["bands"][0]["freqs"][1]["disabled"] = json!(false);
    kernel["interfaces"]["ap_b"]["phy"] = json!(19);
    assert!(region_plan(&request,&db,&live,&kernel).is_err());
}


#[test]
fn native_auto_waits_for_the_matching_hostapd_generation() {
    let radio = json!({"channel":"auto","country":"JP","htmode":"EHT80"});
    assert!(!native_applied_matches(&json!({"channel":44,"country":"JP","mode":"EHT80"}), &radio));
    assert!(!native_applied_matches(&json!({"channel":0,"country":"JP","mode":"EHT160"}), &radio));
    assert!(!native_applied_matches(&json!({"channel":0,"country":"CN","mode":"EHT80"}), &radio));
    assert!(native_applied_matches(&json!({"channel":0,"country":"JP","mode":"EHT80"}), &radio));
}
