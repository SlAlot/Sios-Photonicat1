use crate::platform::{call, run as command};
use serde_json::{Value, json};
use std::fs;
use std::io;
use std::os::unix::{fs::PermissionsExt, net::UnixDatagram};
use std::path::Path;
use std::time::{Duration, Instant};

const SOCKET: &str = "/var/run/sios-air6-lights.sock";
const WIFI_LED: &str = "/sys/class/leds/green:wlan";
const UPDATE_INTERVAL: Duration = Duration::from_secs(3);
const WPS_WINDOW: Duration = Duration::from_secs(30);

const PREFS: &str = "/etc/config/sios_air6_hardware";
const GROUPS: [&str; 8] = [
    "power", "status", "wifi", "sim", "mobile", "signal_1", "signal_2", "signal_3",
];

fn minute(text: &str) -> Option<u32> {
    let (hour, minute) = text.split_once(':')?;
    if hour.len() != 2
        || minute.len() != 2
        || !text
            .bytes()
            .filter(|&b| b != b':')
            .all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let (hour, minute) = (hour.parse::<u32>().ok()?, minute.parse::<u32>().ok()?);
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

fn local_minute() -> Option<u32> {
    // OpenWrt's date uses /etc/TZ even when the zoneinfo link is absent.
    let clock = command("date", &["+%Y %H:%M"]).ok()?;
    let (year, time) = clock.trim().split_once(' ')?;
    (year.parse::<u32>().ok()? >= 2020)
        .then(|| minute(time))
        .flatten()
}

fn in_window(now: u32, start: u32, end: u32) -> bool {
    if start <= end {
        (start..end).contains(&now)
    } else {
        now >= start || now < end
    }
}

fn allowed_groups(prefs: &Value, now: Option<u32>) -> [bool; 8] {
    if prefs["dark"] == "1" {
        return [false; 8];
    }
    if let Some((now, start, end)) = now
        .zip(prefs["schedule_start"].as_str().and_then(minute))
        .zip(prefs["schedule_end"].as_str().and_then(minute))
        .map(|((a, b), c)| (a, b, c))
    {
        if in_window(now, start, end) {
            match prefs["schedule_mode"].as_str() {
                Some("off") => return [false; 8],
                Some("selected") => {
                    let selected = prefs["schedule_lamps"].as_str().unwrap_or("");
                    return GROUPS
                        .map(|group| selected.split_whitespace().any(|name| name == group));
                }
                _ => {}
            }
        }
    }
    GROUPS.map(|group| prefs[format!("light_{group}")] != "0")
}

fn signal_bars(radio: &Value) -> u8 {
    if radio["stale"] != false {
        return 0;
    }
    let Some(cells) = radio["serving"].as_array() else {
        return 0;
    };
    let mut valid = cells.iter().filter(|cell| cell["stale"] != true);
    let cell = valid
        .clone()
        .find(|cell| cell["rat"] == "NR")
        .or_else(|| valid.next());
    match cell.and_then(|cell| cell["rsrp"].as_f64()) {
        Some(value) if (-70.0..=-30.0).contains(&value) => 3,
        Some(value) if (-80.0..-70.0).contains(&value) => 2,
        Some(value) if (-100.0..-80.0).contains(&value) => 1,
        _ => 0,
    }
}

fn wifi_up() -> bool {
    let Ok(devices) = fs::read_dir("/sys/class/net") else {
        return false;
    };
    devices.flatten().any(|device| {
        let name = device.file_name();
        let Some(name) = name.to_str() else {
            return false;
        };
        let ap = name.starts_with("phy") && name.contains("-ap")
            || ["ra", "rai", "rax", "rae"].iter().any(|prefix| {
                name.strip_prefix(prefix).is_some_and(|tail| {
                    !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit())
                })
            });
        ap && fs::read_link(device.path().join("master")).is_ok_and(|link| link.ends_with("br-lan"))
            && fs::read_to_string(device.path().join("operstate"))
                .is_ok_and(|state| state.trim() == "up")
    })
}

fn mobile_up() -> bool {
    if let Some(online) = crate::radio_feed::connected(true) { return online; }
    ["-4", "-6"]
        .into_iter()
        .zip(["modem5g", "modem5g_6"])
        .any(|(family, interface)| {
            let Ok(data) = call(
                &format!("network.interface.{interface}"),
                "status",
                json!({}),
            ) else {
                return false;
            };
            data["up"] == true
                && data["l3_device"].as_str().is_some_and(|device| {
                    command("ip", &[family, "route", "show", "default", "dev", device])
                        .is_ok_and(|routes| !routes.trim().is_empty())
                })
        })
}

fn mobile_lamp(enabled: bool, online: bool, generation: Option<&str>) -> Option<&'static str> {
    match (enabled, online, generation) {
        (false, _, _) => None,
        (true, false, _) => Some("red:mobile"),
        (true, true, Some("5G" | "5GA")) => Some("green:mobile"),
        (true, true, _) => Some("blue:mobile"),
    }
}

fn lamp(led: &str, on: bool) {
    let path = Path::new("/sys/class/leds").join(led);
    let trigger = path.join("trigger");
    if fs::read_to_string(&trigger)
        .is_ok_and(|active| !active.split_whitespace().any(|entry| entry == "[none]"))
    {
        let _ = fs::write(trigger, "none\n");
    }
    let brightness = path.join("brightness");
    let value = if on { "255" } else { "0" };
    if fs::read_to_string(&brightness).is_ok_and(|current| current.trim() != value) {
        let _ = fs::write(brightness, value);
    }
}

pub(crate) fn notify(event: &str) -> io::Result<()> {
    if !matches!(event, "refresh" | "button-lights" | "wps") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unknown button action",
        ));
    }
    let socket = UnixDatagram::unbound()?;
    socket.set_nonblocking(true)?;
    socket.send_to(event.as_bytes(), SOCKET)?;
    Ok(())
}

fn start_wps() -> Option<String> {
    // Select one primary BSS to avoid overlapping PBC sessions on a
    // multi-band router. Hostapd rejects the request if WPS is disabled.
    let mut interfaces = crate::air6::ap_interfaces();
    interfaces.sort_by_key(|(_, band)| band == "5g");
    interfaces.into_iter().filter(|(_, band)| band != "6g").find_map(|(iface, _)| {
        let object = format!("hostapd.{iface}");
        (call(&object, "wps_start", json!({})).is_ok()
            && wps_status(&object).is_some_and(|status| status["pbc_status"] == "Active"))
            .then_some(object)
    })
}

fn only_open_wps_bands(runtime: &Value) -> bool {
    let mut has_open = false;
    for (_, radio) in runtime.as_object().into_iter().flatten() {
        if radio["up"] != true || !matches!(radio["config"]["band"].as_str(), Some("2g" | "5g")) {
            continue;
        }
        for iface in radio["interfaces"].as_array().into_iter().flatten() {
            let ap = &iface["config"];
            if ap["mode"] != "ap" || !iface["ifname"].as_str().is_some_and(crate::platform::valid_ifname) {
                continue;
            }
            match ap["encryption"].as_str() {
                Some("none" | "owe") => has_open = true,
                _ => return false,
            }
        }
    }
    has_open
}

fn wps_unavailable() -> (&'static str, &'static str) {
    if crate::air6::uses_mac80211()
        && call("network.wireless", "status", json!({})).is_ok_and(|runtime| only_open_wps_bands(&runtime))
    {
        ("开放网络可直接连接", "当前广播的 2.4 或 5 GHz 网络无需密码。请在设备上直接选择 Wi-Fi；如需测试 WPS，请使用已启用 WPS 的密码网络。")
    } else {
        ("WPS 未启动", "当前没有无线网络接受按键配对。请检查 Wi-Fi 和 WPS 设置。")
    }
}

fn wps_status(object: &str) -> Option<Value> {
    call(object, "wps_status", json!({})).ok()
}

fn start_wifi_blink() -> io::Result<()> {
    let led = Path::new(WIFI_LED);
    fs::write(led.join("trigger"), "timer\n")?;
    fs::write(led.join("delay_on"), "250\n")?;
    fs::write(led.join("delay_off"), "250\n")
}

struct WpsSession {
    object: String,
    deadline: Instant,
    notice_id: Option<u64>,
    blink: bool,
}

impl WpsSession {
    fn update(&self) -> bool {
        let expired = Instant::now() >= self.deadline;
        let Some((title, body)) = poll_wps(
            expired,
            || wps_status(&self.object),
            || { let _ = call(&self.object, "wps_cancel", json!({})); },
        ) else {
            return true;
        };
        if let Some(id) = self.notice_id {
            crate::air6_notify::finish_wps_notice(id, title, body);
        }
        false
    }
}

fn poll_wps(
    expired: bool,
    mut status: impl FnMut() -> Option<Value>,
    cancel: impl FnOnce(),
) -> Option<(&'static str, &'static str)> {
    let is_active = |s: &Value| s["pbc_status"] == "Active";
    let mut current = status();
    if current.as_ref().is_none_or(is_active) {
        if !expired {
            return None;
        }
        cancel();
        current = status();
        if current.as_ref().is_some_and(is_active) {
            return None;
        }
    }
    Some(wps_result(current.as_ref(), expired))
}

fn wps_result(status: Option<&Value>, expired: bool) -> (&'static str, &'static str) {
    if status.is_some_and(|status| status["last_wps_result"] == "Success" && status["pbc_status"] != "Active") {
        ("WPS 配对成功", "设备已通过 WPS 加入 Wi-Fi。")
    } else if expired {
        ("WPS 配对已超时", "30 秒配对窗口已结束。需要配对时可再次按下按键。")
    } else {
        ("WPS 配对已结束", "无线服务已停止本次配对。")
    }
}

pub(crate) fn run() -> io::Result<()> {
    match fs::remove_file(SOCKET) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let socket = UnixDatagram::bind(SOCKET)?;
    fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o600))?;
    let mut wps: Option<WpsSession> = None;
    let mut light_button = false;
    let mut revision = None;
    let mut prefs = Value::Null;
    loop {
        let version = fs::metadata(PREFS).and_then(|meta| meta.modified()).ok();
        if prefs.is_null() || version != revision {
            if let Ok(data) = call(
                "uci",
                "get",
                json!({"config":"sios_air6_hardware", "section":"settings"}),
            ) {
                prefs = data["values"].clone();
                revision = version;
            }
        }
        let system_lights_off = fs::read_to_string("/etc/config/system").is_ok_and(|_| {
            // OpenWrt's global LED switch remains authoritative.
            crate::platform::uci("system", "@system[-1]", Some("leds_off")).as_deref() == Some("1")
        });
        let [power, status, wifi, sim, mobile, signal1, signal2, signal3] = if system_lights_off {
            [false; 8]
        } else {
            let clock = matches!(prefs["schedule_mode"].as_str(), Some("off" | "selected"))
                .then(local_minute)
                .flatten();
            allowed_groups(&prefs, clock)
        };

        if light_button && revision == version && !prefs.is_null() {
            light_button = false;
            let (title, body) = if prefs["dark"] == "1" {
                ("面板灯已关闭", "机身按键已开启熄灯模式。")
            } else if system_lights_off || ![power, status, wifi, sim, mobile, signal1, signal2, signal3].contains(&true) {
                ("熄灯模式已解除", "面板灯仍按系统开关或灯光计划运行。")
            } else {
                ("面板灯已恢复", "机身按键已恢复按灯光设置显示。")
            };
            crate::air6_notify::button_notice("button_lights", title, body, "#system/lights", None);
        }
        if wps.as_ref().is_some_and(|session| !session.update()) {
            wps = None;
        }

        let radio = crate::air6::cached_radio();
        let online = (sim || mobile) && mobile_up();
        let sim_ready = radio["simReady"].as_bool();
        let selected_mobile_lamp = mobile_lamp(mobile, online, radio["networkGeneration"].as_str());
        let bars = signal_bars(&radio);
        lamp("green:power", power);
        lamp("red:power", false);
        if !Path::new("/tmp/sios-air6-reset-held").is_dir() {
            lamp("green:status", status);
        }
        if !wps.as_ref().is_some_and(|session| session.blink && session.deadline > Instant::now()) {
            lamp("green:wlan", wifi && wifi_up());
        }
        lamp("red:wlan", false);
        lamp("blue:wlan", false);
        lamp("green:sim", sim && (online || sim_ready == Some(true)));
        lamp("red:sim", sim && !online && sim_ready == Some(false));
        for led in ["green:mobile", "blue:mobile", "red:mobile"] {
            if Some(led) != selected_mobile_lamp {
                lamp(led, false);
            }
        }
        if let Some(led) = selected_mobile_lamp {
            lamp(led, true);
        }
        // Panel numbering follows the enclosure. The driver numbers the two outer channels in reverse.
        lamp("blue:signal-3", signal1 && bars >= 3);
        lamp("blue:signal-2", signal2 && bars >= 2);
        lamp("blue:signal-1", signal3 && bars >= 1);
        lamp("red:signal-1", false);
        let wait = wps.as_ref().map_or(UPDATE_INTERVAL, |session| {
            session.deadline.checked_duration_since(Instant::now())
                .filter(|remaining| !remaining.is_zero())
                .map_or(Duration::from_secs(1), |remaining| remaining.min(Duration::from_secs(1)))
        });
        socket.set_read_timeout(Some(wait))?;
        let mut event = [0; 16];
        match socket.recv(&mut event) {
            Ok(len) => match &event[..len] {
                b"refresh" => revision = None,
                b"button-lights" => {
                    revision = None;
                    light_button = true;
                }
                b"wps" if wps.is_none() => {
                    if let Some(object) = start_wps() {
                        let deadline = Instant::now() + WPS_WINDOW;
                        let blink = start_wifi_blink().is_ok();
                        let notice_id = crate::air6_notify::button_notice(
                            "wps_active", "正在 WPS 配对", "请在 30 秒内启动要连接设备上的 WPS。",
                            "#wifi", Some(deadline.saturating_duration_since(Instant::now())),
                        );
                        wps = Some(WpsSession { object, deadline, notice_id, blink });
                    } else {
                        let (title, body) = wps_unavailable();
                        crate::air6_notify::button_notice("wps_unavailable", title, body, "#wifi", None);
                        eprintln!("AIR6 WPS: no primary AP accepted push-button pairing");
                    }
                }
                _ => {}
            },
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_hint_requires_an_active_open_2g_or_5g_ap_and_no_password_ap() {
        let mut runtime = json!({
            "radio0":{"up":true,"config":{"band":"2g"},"interfaces":[{"ifname":"phy18.0-sta0","config":{"mode":"sta","encryption":"psk2"}}]},
            "radio1":{"up":true,"config":{"band":"5g"},"interfaces":[{"ifname":"phy18.1-ap0","config":{"mode":"ap","encryption":"owe"}}]},
            "radio2":{"up":true,"config":{"band":"6g"},"interfaces":[{"ifname":"phy18.2-ap0","config":{"mode":"ap","encryption":"sae"}}]}
        });
        assert!(only_open_wps_bands(&runtime));
        runtime["radio1"]["interfaces"][0]["config"]["encryption"] = json!("psk2");
        assert!(!only_open_wps_bands(&runtime));
        runtime["radio1"]["up"] = json!(false);
        assert!(!only_open_wps_bands(&runtime));
    }

    #[test]
    fn wps_waits_for_completion_and_verifies_native_cancellation() {
        let active = || Some(json!({"pbc_status":"Active"}));
        assert_eq!(poll_wps(false, active, || panic!("cancel before expiry")), None);
        assert_eq!(poll_wps(true, active, || {}), None);
        let canceled = std::cell::Cell::new(false);
        let status = || Some(json!({"pbc_status": if canceled.get() {"Disabled"} else {"Active"}}));
        assert_eq!(poll_wps(true, status, || canceled.set(true)).unwrap().0, "WPS 配对已超时");
        let success = || Some(json!({"pbc_status":"Disabled","last_wps_result":"Success"}));
        assert_eq!(poll_wps(false, success, || panic!("cancel after success")).unwrap().0,"WPS 配对成功");
    }

    #[test]
    fn wps_outcome_checks_native_result_before_timeout() {
        assert_eq!(wps_result(Some(&json!({"pbc_status":"Disabled","last_wps_result":"Success"})),true).0,"WPS 配对成功");
        assert_eq!(wps_result(Some(&json!({"pbc_status":"Active","last_wps_result":"Success"})),true).0,"WPS 配对已超时");
        assert_eq!(wps_result(Some(&json!({"pbc_status":"Disabled"})),false).0,"WPS 配对已结束");
    }

    #[test]
    fn mobile_indicator_prioritizes_connectivity_over_radio_generation() {
        assert_eq!(mobile_lamp(true, true, Some("5G")), Some("green:mobile"));
        assert_eq!(mobile_lamp(true, true, Some("5GA")), Some("green:mobile"));
        assert_eq!(mobile_lamp(true, true, Some("4G")), Some("blue:mobile"));
        assert_eq!(mobile_lamp(true, true, None), Some("blue:mobile"));
        assert_eq!(mobile_lamp(true, false, Some("5G")), Some("red:mobile"));
        assert_eq!(mobile_lamp(true, false, None), Some("red:mobile"));
        assert_eq!(mobile_lamp(false, true, Some("5GA")), None);
        assert_eq!(mobile_lamp(false, false, None), None);
    }

    #[test]
    fn signal_thresholds_use_fresh_serving_measurements() {
        for (rsrp, expected) in [
            (-68.0, 3),
            (-70.0, 3),
            (-70.1, 2),
            (-80.0, 2),
            (-90.0, 1),
            (-100.0, 1),
            (-100.1, 0),
            (0.0, 0),
        ] {
            assert_eq!(
                signal_bars(&json!({"stale":false,"serving":[{"rat":"NR","rsrp":rsrp}]})),
                expected
            );
        }
        assert_eq!(
            signal_bars(&json!({"stale":true,"serving":[{"rsrp":-68}]})),
            0
        );
        assert_eq!(signal_bars(&json!({"stale":false,"serving":[{}]})), 0);
    }

    #[test]
    fn schedule_handles_midnight_and_restores_manual_preferences() {
        let mut prefs = json!({"light_wifi":"0","schedule_mode":"selected","schedule_start":"22:00",
            "schedule_end":"07:00","schedule_lamps":"status wifi"});
        assert!(in_window(22 * 60, 22 * 60, 7 * 60));
        assert!(!in_window(7 * 60, 22 * 60, 7 * 60));
        assert_eq!(
            allowed_groups(&prefs, Some(0)),
            [false, true, true, false, false, false, false, false]
        );
        assert_eq!(
            allowed_groups(&prefs, Some(7 * 60)),
            [true, true, false, true, true, true, true, true]
        );
        assert_eq!(
            allowed_groups(&prefs, None),
            allowed_groups(&prefs, Some(12 * 60))
        );
        prefs["schedule_mode"] = json!("off");
        assert_eq!(allowed_groups(&prefs, Some(0)), [false; 8]);
        prefs["dark"] = json!("1");
        assert_eq!(allowed_groups(&prefs, Some(12 * 60)), [false; 8]);
    }
}
