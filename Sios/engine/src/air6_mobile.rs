//! AIR6 cellular settings through the vendor MIPC API and the netifd dialer.
use crate::platform::{ConfigTransaction, Error, Result, call, uci};
use serde_json::{Value, json};
use std::{process::Command, thread, time::Duration};

const SECTION: &str = "modem5g";
const INTERFACE: &str = "network.interface.modem5g";
const NATIVE: &str = "/usr/bin/mipc_wan_cli";
const MODES: [(&str, &str); 4] = [
    ("21", "自动（3G / 4G / 5G）"),
    ("19", "自动（4G / 5G）"),
    ("15", "仅 5G"),
    ("3", "仅 4G"),
];

fn failure(message: &str) -> Error {
    Error::new("mobile_network", message)
}

fn configured(option: &str) -> Option<String> {
    uci("network", SECTION, Some(option))
}

fn supported() -> Result<()> {
    if !crate::air6::firmware()
        || configured("proto").as_deref() != Some("ql_datacall")
        || !std::path::Path::new(NATIVE).is_file()
    {
        return Err(failure("当前系统未启用 AIR6 原生拨号接口。"));
    }
    Ok(())
}

fn native(args: &[&str]) -> Result<String> {
    let output = Command::new("/usr/bin/timeout")
        .args(["-k", "1", "3", NATIVE])
        .args(args)
        .output()
        .map_err(|_| failure("无法启动原生模组接口。"))?;
    if !output.status.success() {
        return Err(failure("模组未响应，请稍后重试。"));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn read_rat() -> Result<String> {
    native(&["--nw_get_rat"])?
        .lines()
        .find_map(|line| line.trim().strip_prefix("RAT Mode Value:"))
        .map(str::trim)
        .filter(|v| v.parse::<u8>().is_ok())
        .map(str::to_owned)
        .ok_or_else(|| failure("模组未返回驻网策略。"))
}

fn read_radio() -> Result<bool> {
    for line in native(&["--nw_radio_state_get", "0"])?.lines() {
        match line
            .trim()
            .strip_prefix("Get SW radio state:")
            .map(str::trim)
        {
            Some("MIPC_NW_RADIO_STATE_ON") => return Ok(true),
            Some("MIPC_NW_RADIO_STATE_OFF") => return Ok(false),
            _ => {}
        }
    }
    Err(failure("模组未返回射频状态。"))
}

fn wan_status() -> Result<Value> {
    call(INTERFACE, "status", json!({}))
}

pub fn status() -> Result<Value> {
    supported()?;
    // The two MIPC requests share a device transport. Keep them serialized.
    let radio = read_radio().ok();
    let rat = read_rat().ok();
    let live = wan_status().unwrap_or_default();
    let configured_apn = configured("apn").unwrap_or_default();
    let active_apn = if live["up"] == true {
        crate::air6::current_session_apn(&live)
    } else {
        None
    };
    let ip = configured("sios_iptype").or_else(|| configured("iptype"));
    Ok(
        json!({"flight":radio.map(|on| !on),"rat":rat,"options":MODES,
        "connected":live["up"] == true,"currentApn":active_apn,"apn":configured_apn,
        "automatic":configured("auto_conf").as_deref() != Some("0"),
        "iptype":ip.as_deref().filter(|v| matches!(*v,"1"|"2"|"3")).unwrap_or("3")}),
    )
}

fn valid_apn(apn: &str) -> bool {
    !apn.is_empty()
        && apn.len() <= 100
        && apn.split('.').all(|part| {
            part.as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && part
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn dial_active(state: &Value) -> bool {
    state["up"] == true || state["pending"] == true || state["autostart"] == true
}

fn wait_idle() -> Result<()> {
    for _ in 0..12 {
        let state = wan_status()?;
        if state["up"] == false && state["pending"] == false {
            return Ok(());
        }
        thread::sleep(Duration::from_millis(150));
    }
    Err(failure("蜂窝接口仍在切换，请稍后重试。"))
}

fn down() -> Result<()> {
    call(INTERFACE, "down", json!({}))?;
    wait_idle()
}

fn up() -> Result<()> {
    call(INTERFACE, "up", json!({})).map(|_| ())
}

fn resume_after_config() -> Result<()> {
    // Reload only netifd configuration. The unchanged LAN and Wi-Fi remain up.
    call("network", "reload", json!({}))?;
    up()
}

fn set_verified(option: &str, value: &str, readback: impl Fn() -> bool) -> Result<()> {
    let command = native(&[option, value]);
    // Some vendor builds return status text even for rejected commands.
    for _ in 0..2 {
        if readback() {
            return Ok(());
        }
        if command.is_err() {
            break;
        }
        thread::sleep(Duration::from_millis(200));
    }
    Err(failure("模组未确认本次修改。"))
}

fn save_profile(args: &Value, tx: &ConfigTransaction) -> Result<Value> {
    let automatic = args["automatic"]
        .as_bool()
        .ok_or_else(|| failure("请选择 APN 模式。"))?;
    let apn = crate::string(args, "apn")?.trim();
    let ip = crate::string(args, "iptype")?;
    if !matches!(ip, "1" | "2" | "3") || (!automatic && !valid_apn(apn)) {
        return Err(failure("请输入有效的 APN，并选择拨号协议。"));
    }
    let was_auto = configured("auto_conf").as_deref() != Some("0");
    let current_ip = configured("sios_iptype").or_else(|| configured("iptype"));
    if was_auto == automatic
        && (automatic || configured("apn").as_deref() == Some(apn))
        && current_ip.as_deref().unwrap_or("3") == ip
    {
        return Ok(json!({"changed":false}));
    }
    let flight = configured("sios_flight").as_deref() == Some("1");
    let reconnect = !flight && dial_active(&wan_status()?);
    tx.set(SECTION, "auto_conf", if automatic { "1" } else { "0" })?;
    tx.set(SECTION, "sios_iptype", ip)?;
    tx.set(SECTION, "iptype", ip)?;
    tx.set(SECTION, "iaiptype", ip)?;
    if !automatic || automatic != was_auto {
        let apn = if automatic { "" } else { apn };
        tx.set(SECTION, "apn", apn)?;
        tx.set(SECTION, "iaapn", apn)?;
        if automatic {
            tx.set(SECTION, "plmn", "")?;
        }
    }
    if reconnect && let Err(err) = down() {
        let _ = up();
        return Err(err);
    }
    if let Err(err) = tx.commit() {
        if reconnect {
            let _ = up();
        }
        return Err(err);
    }
    if reconnect {
        resume_after_config()?;
    } else {
        call("network", "reload", json!({}))?;
    }
    Ok(json!({"changed":true,"reconnecting":reconnect}))
}

fn save_rat(args: &Value, tx: &ConfigTransaction) -> Result<Value> {
    let mode = crate::string(args, "rat")?;
    if !MODES.iter().any(|(v, _)| *v == mode) {
        return Err(failure("不支持该驻网策略。"));
    }
    if !read_radio()? {
        return Err(failure("请先关闭飞行模式。"));
    }
    let prior = read_rat()?;
    if prior == mode {
        return Ok(json!({"changed":false,"rat":mode}));
    }
    let reconnect = dial_active(&wan_status()?);
    if reconnect && let Err(err) = down() {
        let _ = up();
        return Err(err);
    }
    let change = set_verified("--nw_set_rat", mode, || {
        read_rat().as_deref().ok() == Some(mode)
    })
    .and_then(|_| tx.set(SECTION, "rattype", mode))
    .and_then(|_| tx.commit());
    if change.is_err() {
        let restored = set_verified("--nw_set_rat", &prior, || {
            read_rat().as_deref().ok() == Some(prior.as_str())
        });
        if reconnect {
            let _ = up();
        }
        restored.map_err(|_| failure("无法确认原驻网策略是否已恢复，请重新读取。"))?;
        return Err(failure("修改驻网策略失败，已恢复原策略。"));
    }
    if reconnect {
        resume_after_config()?;
    } else {
        call("network", "reload", json!({}))?;
    }
    Ok(json!({"changed":true,"rat":mode,"reconnecting":reconnect}))
}

fn save_radio(args: &Value, tx: &ConfigTransaction) -> Result<Value> {
    let flight = args["flight"]
        .as_bool()
        .ok_or_else(|| failure("飞行模式参数不正确。"))?;
    let was_on = read_radio()?;
    let current = configured("sios_flight").as_deref() == Some("1");
    if was_on != flight && current == flight {
        return Ok(json!({"changed":false,"flight":flight}));
    }
    let state = wan_status()?;
    let resume = if current {
        configured("sios_flight_resume").as_deref() == Some("1")
    } else {
        dial_active(&state)
    };
    if dial_active(&state)
        && let Err(err) = down()
    {
        if was_on {
            let _ = up();
        }
        return Err(err);
    }
    let flag = if flight { "0" } else { "1" };
    let change = set_verified("--nw_radio_state_set", flag, || {
        read_radio().ok() == Some(!flight)
    })
    .and_then(|_| tx.set(SECTION, "sios_flight", if flight { "1" } else { "0" }))
    .and_then(|_| {
        tx.set(
            SECTION,
            "sios_flight_resume",
            if flight && resume { "1" } else { "0" },
        )
    })
    .and_then(|_| tx.commit());
    if change.is_err() {
        let restored = set_verified(
            "--nw_radio_state_set",
            if was_on { "1" } else { "0" },
            || read_radio().ok() == Some(was_on),
        );
        if was_on && dial_active(&state) && restored.is_ok() {
            let _ = up();
        }
        restored.map_err(|_| failure("无法确认射频是否已恢复，请重新读取。"))?;
        return Err(failure("切换飞行模式失败，已恢复原射频状态。"));
    }
    if !flight && resume {
        up()?;
    }
    Ok(json!({"changed":true,"flight":flight,"reconnecting":!flight && resume}))
}

pub fn save(args: &Value) -> Result<Value> {
    supported()?;
    let _guard = crate::config::lock()?;
    crate::config::idle(crate::config::Scope::Network)?;
    let tx = ConfigTransaction::new("network")?;
    match crate::string(args, "action")? {
        "profile" => save_profile(args, &tx),
        "rat" => save_rat(args, &tx),
        "flight" => save_radio(args, &tx),
        _ => Err(failure("不支持该移动网络操作。")),
    }
}
