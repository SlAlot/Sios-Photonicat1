// Bind a flight-mode change to the device and CFUN state this session read.
use super::*;
use sha2::{Digest, Sha256};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
const RESUME: &str = "/var/run/sios-flight-resume";
#[derive(PartialEq)]
struct Unit {
    id: String,
    port: String,
    identity: String,
    dial: bool,
    transport: u8,
}
fn fingerprint(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn target() -> Result<Unit> {
    let raw = call("uci", "get", json!({"config":"qmodem"}))?;
    let cfg = &raw["values"];
    let mut rows = cfg
        .as_object()
        .ok_or_else(offline)?
        .iter()
        .filter(|(_, r)| r[".type"] == "modem-device" && r["state"] == "enabled");
    let (id, row) = rows.next().ok_or_else(unsupported)?;
    let name = row["name"]
        .as_str()
        .ok_or_else(unsupported)?
        .to_ascii_lowercase();
    if rows.next().is_some()
        || !matches!(name.as_str(), "rm550v-gl" | "rm551e-gl" | "rm551-gl")
        || !(1..=64).contains(&id.len())
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(unsupported());
    }
    let port = row["override_at_port"]
        .as_str()
        .filter(|p| !p.is_empty())
        .or(row["at_port"].as_str())
        .ok_or_else(offline)?;
    if !["/dev/ttyUSB", "/dev/ttyACM", "/dev/mhi_"].iter().any(|p| {
        port.strip_prefix(p).is_some_and(|s| {
            !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    }) || !fs::metadata(port).is_ok_and(|m| m.file_type().is_char_device())
    {
        return Err(unsupported());
    }
    let yes = |v: &Value| match v.as_str() {
        Some("1") => Ok(true),
        Some("0") => Ok(false),
        _ => Err(offline()),
    };
    let dial = yes(&cfg["main"]["enable_dial"])? && yes(&row["enable_dial"])?;
    let identity = fingerprint(
        json!([id, name, port, row["path"], row["imei"], row["device"]])
            .to_string()
            .as_bytes(),
    );
    Ok(Unit {
        id: id.clone(),
        port: port.to_string(),
        identity,
        dial,
        transport: u8::from(row["use_ubus"] != "0"),
    })
}
pub fn available() -> bool {
    target().is_ok()
}
fn at(u: &Unit, cmd: &'static str) -> Result<String> {
    if &target()? != u {
        return Err(conflict());
    }
    let c = call("qmodem", "get_at_cfg", json!({"config_section":u.id}))?;
    if c["at_cfg"]["using_port"] != u.port {
        return Err(conflict());
    }
    let response = call(
        "qmodem",
        "send_at",
        json!({"config_section":u.id,
      "params":json!({"at":cmd,"port":u.port,"use_ubus_flag":u.transport}).to_string()}),
    )?;
    if response["at_cfg"]["status"] != "1" {
        return Err(offline());
    }
    response["at_cfg"]["res"]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains("ERROR"))
        .map(str::to_owned)
        .ok_or_else(offline)
}
fn parse(s: &str) -> Result<bool> {
    let mut values = s
        .lines()
        .filter_map(|l| l.trim().strip_prefix("+CFUN:").map(str::trim));
    match (values.next(), values.next()) {
        (Some("4"), None) => Ok(true),
        (Some("1"), None) => Ok(false),
        _ => Err(offline()),
    }
}
fn write_private(path: &str, s: &str) -> Result<()> {
    fs::OpenOptions::new()
        .mode(0o600)
        .write(true)
        .create(true)
        .truncate(true)
        .open(path)
        .and_then(|mut f| f.write_all(s.as_bytes()))
        .map_err(|_| offline())
}
fn network(u: &Unit, op: &'static str) -> Result<()> {
    if &target()? != u {
        return Err(conflict());
    }
    crate::platform::run("/etc/init.d/qmodem_network", &[op, &u.id]).map(|_| ())
}
pub fn request(method: &str, args: &Value, session: &str) -> Result<Value> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open("/var/lock/sios-config.lock")
        .map_err(|_| offline())?;
    lock.try_lock()
        .map_err(|_| Error::new("busy", "配置任务正在执行。"))?;
    let u = target()?;
    let path = format!("/var/run/sios-flight-{}", fingerprint(session.as_bytes()));
    let current = parse(&at(&u, "AT+CFUN?")?)?;
    let proof = format!("{}-{}-{}", u.identity, u.dial, current);
    if method == "mobile_network_status" {
        write_private(&path, &proof)?;
        return Ok(json!({"flight":current}));
    }
    let next = args["flight"].as_bool().ok_or_else(invalid)?;
    if args["action"] != "flight" || args.as_object().is_none_or(|o| o.len() != 2) {
        return Err(invalid());
    }
    if next == current || fs::read_to_string(&path).ok().as_deref() != Some(&proof) {
        return Err(conflict());
    }
    fs::remove_file(path).map_err(|_| conflict())?;
    let marker = format!("/var/run/qmodem/{}_dir/generation", u.id);
    let mut reconnect = false;
    if next {
        let active = u.dial && fs::read_to_string(&marker).is_ok_and(|s| !s.trim().is_empty());
        write_private(RESUME, if active { &u.identity } else { "off" })?;
        if active {
            network(&u, "hang")?;
        }
    }
    // Never repeat a command on a lost reply. Query the actual radio state.
    let _reply = at(&u, if next { "AT+CFUN=4" } else { "AT+CFUN=1" });
    let readback = parse(&at(&u, "AT+CFUN?")?)?;
    if !readback
        && u.dial
        && fs::read_to_string(RESUME).ok().as_deref() == Some(&u.identity)
        && !file(&marker)
    {
        network(&u, "reconfigure")?;
        reconnect = true;
    }
    if !readback {
        let _ = fs::remove_file(RESUME);
    }
    if readback != next {
        return Err(Error::new("verification", "射频状态未改变，请重新读取。"));
    }
    Ok(json!({"flight":readback,"reconnecting":reconnect}))
}
#[test]
fn swrt_cfun_readback() {
    assert!(!parse("AT+CFUN?\r\n+CFUN: 1\r\nOK").unwrap());
    assert!(parse("+CFUN:4").unwrap());
    for s in ["", "OK", "+CFUN:0", "+CFUN: 4\n+CFUN: 1"] {
        assert!(parse(s).is_err())
    }
}
