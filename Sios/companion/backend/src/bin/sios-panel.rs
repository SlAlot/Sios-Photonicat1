//! The companion uses Sios for telemetry and the published wlmb-server HTTP/auth contract.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    net::{Ipv4Addr, TcpListener},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use std::{sync::atomic::AtomicBool, thread};
use wlmb_server::{
    API_PORT, PROTOCOL, PanelError, Result, VERSION,
    http::{self, Handler},
    security::{Security, Ubus},
    service,
    transport::{Bus, NativeBus},
};
#[path = "sios-panel/marks.rs"]
mod marks;
use wlmb_server::sms_read_state::ReadStore;
const RPC_TIMEOUT: Duration = Duration::from_secs(8);
fn unavailable() -> PanelError {
    PanelError::new("SYSTEM_UNAVAILABLE", 503)
}
fn scoped_session(bus: &dyn Bus, timeout: u64, methods: &[&str]) -> Result<String> {
    let session = bus.call("session", "create", json!({"timeout":timeout}), RPC_TIMEOUT)?;
    let sid = session["ubus_rpc_session"]
        .as_str()
        .filter(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(unavailable)?;
    let objects: Vec<_> = methods.iter().map(|method| ["sios", *method]).collect();
    bus.call(
        "session",
        "grant",
        json!({"ubus_rpc_session":sid,"scope":"ubus","objects":objects}),
        RPC_TIMEOUT,
    )?;
    Ok(sid.to_owned())
}

fn sios_error(error: &Value, method: &str) -> PanelError {
    let code = error["code"].as_str().unwrap_or("");
    match (method, code) {
        ("panel_read" | "panel_control", "busy") => PanelError::new("CONTROL_BUSY", 409),
        ("panel_read" | "panel_control", "verification" | "unconfirmed") => {
            PanelError::new("CONTROL_UNKNOWN", 503)
        }
        (_, "permission" | "forbidden") => PanelError::new("FORBIDDEN", 403),
        ("panel_control" | "panel_read", "unsupported") => denied(),
        ("panel_control" | "panel_read", "invalid_input") => invalid(),
        ("panel_control" | "panel_read", "conflict") => PanelError::new("CONTROL_CHANGED", 409),
        ("sms_send", "busy") => PanelError::new("SMS_BUSY", 409),
        ("sms_send", _) => PanelError::new("SMS_SEND_UNKNOWN", 503),
        (_, "LOCK_BUSY" | "busy") => PanelError::new("LOCK_BUSY", 409),
        (_, "conflict") => PanelError::new("LOCK_CHANGED", 409),
        (_, "verification") => PanelError::new("LOCK_RESULT_UNKNOWN", 503),
        (_, "unsupported") => PanelError::new("LOCK_UNSUPPORTED", 422),
        (_, "invalid_input") => PanelError::new("LOCK_INVALID", 422),
        _ => unavailable(),
    }
}

fn sios_rpc(
    bus: &dyn Bus,
    sid: &str,
    method: &str,
    mut args: Value,
    timeout: Duration,
) -> Result<Value> {
    args["ubus_rpc_session"] = json!(sid);
    let response = bus.call("sios", method, args, timeout)?;
    if response["ok"] != true {
        return Err(sios_error(&response["error"], method));
    }
    Ok(response["data"].clone())
}

fn lock_presets(mut controls: Value) -> Value {
    controls["presets"] = json!({});
    for rat in ["NR", "LTE"] {
        controls["presets"][rat] = controls["bandGroups"][rat]["availableBands"].clone();
    }
    controls["presets"]["source"] = json!("negotiated-firmware");
    controls["presets"]["scsRequired"] = json!(false);
    controls
}

fn load_sms(
    modem: String,
    bus: &dyn Bus,
    sid: &str,
    inbox: &Mutex<Option<(Instant, Value)>>,
    store: &dyn ReadStore,
) -> Result<Value> {
    let mut cache = inbox.lock().map_err(|_| unavailable())?;
    if cache
        .as_ref()
        .is_some_and(|(_, data)| data["modem"] == modem)
        && cache
            .as_ref()
            .is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(3))
    {
        return Ok(json!({"refreshed":true}));
    }
    let mut data = sios_rpc(
        bus,
        sid,
        "sms_list",
        json!({"section":modem}),
        Duration::from_secs(15),
    )?;
    if data["stale"] == true || data["loaded"] != true {
        return Err(PanelError::new("SMS_STORAGE_UNAVAILABLE", 503));
    }
    data["modem"] = json!(modem);
    if data
        .get("mailboxId")
        .is_some_and(|id| !id.as_str().is_some_and(|v| !v.is_empty() && v.len() <= 128))
    {
        return Err(unavailable());
    }
    let scope = data["mailboxId"].clone();
    let messages = data["messages"].as_array_mut().ok_or_else(unavailable)?;
    messages.truncate(128);
    let mut ids = std::collections::HashSet::new();
    for msg in messages.iter_mut() {
        msg["id"] = json!(message_id(&msg["id"])?);
        if !ids.insert(msg["id"].clone()) {
            return Err(PanelError::new("SMS_CHANGED", 409));
        }
        if !msg["timestamp"].is_string() {
            msg["timestamp"] = json!("");
        }
    }
    // A damaged state file must not hide the inbox or be silently overwritten.
    let restored = marks::restore(store, &modem, &scope, messages).is_ok();
    data["readStateAvailable"] = json!(restored);
    *cache = Some((Instant::now(), data));
    Ok(json!({"refreshed":true}))
}

fn sms_operation(op: &Value) -> Result<(&str, &str, String)> {
    use sha2::{Digest, Sha256};
    let invalid = || PanelError::new("SMS_INVALID", 422);
    if op["type"] != "send" {
        return Err(PanelError::new("UNSUPPORTED", 422));
    }
    let number = op["number"].as_str().ok_or_else(invalid)?;
    let digits = number.strip_prefix('+').unwrap_or(number);
    let content = op["content"].as_str().ok_or_else(invalid)?;
    if digits.is_empty()
        || digits.len() > 20
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || content.trim().is_empty()
        || content.chars().count() > 160
        || content.contains('\0')
    {
        return Err(invalid());
    }
    // Changing the recipient or any part of a multipart message invalidates approval.
    let digest = Sha256::digest(serde_json::to_vec(&(number, content)).map_err(|_| invalid())?);
    let key = format!("sms:{digest:x}");
    Ok((number, content, key))
}

fn adapt_carriers(radio: &mut Value) {
    let mode = radio["networkGeneration"].clone();
    let aggregated = radio["carriers"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| {
            row["stale"] != true
                && row["role"] == "scc"
                && row["rat"] == "NR"
                && (row["configured"] == true || row["active"] == true)
        })
    });
    if let Some(rows) = radio["serving"].as_array_mut() {
        for row in rows {
            if row["networkMode"].is_null() {
                row["networkMode"] = if aggregated && mode == "5G" && row["rat"] == "NR" {
                    json!("5GA")
                } else if mode.is_string() {
                    mode.clone()
                } else {
                    row["rat"].clone()
                };
            }
        }
    }
    let serving = radio["serving"].clone();
    for row in radio["carriers"].as_array_mut().into_iter().flatten() {
        if matches!(row["role"].as_str(), Some("pcc" | "scc")) {
            row["roleKnown"] = json!(true);
        }
        if row["role"] == "scc" && row["configured"] == true && row["active"] == false {
            // Existing mini programs drop active:false records. Preserve the ready carrier
            // without reporting it as active or copying any other carrier's measurements.
            row.as_object_mut().unwrap().remove("active");
            row["activation"] = json!("ready");
        }
        if row["role"] == "pcc"
            && row["channel"].is_number()
            && row["pci"].is_number()
            && let Some(cell) = serving.as_array().into_iter().flatten().find(|cell| {
                cell["stale"] != true
                    && ["rat", "channel", "pci"]
                        .iter()
                        .all(|key| cell[key] == row[key])
            })
        {
            for key in ["rsrp", "rsrq", "sinr", "rssi", "scsKHz"] {
                if row[key].is_null() && cell[key].is_number() {
                    row[key] = cell[key].clone();
                }
            }
        }
    }
}

struct Auth<'a>(&'a dyn Bus);
impl Ubus for Auth<'_> {
    fn call(&mut self, o: &str, m: &str, p: Value) -> Result<Value> {
        self.0.call(o, m, p, RPC_TIMEOUT)
    }
}
type Approvals = Arc<Mutex<HashMap<(String, String), (Instant, Vec<u8>)>>>;
struct Panel {
    marks: Arc<dyn ReadStore>,
    approvals: Approvals,
    events: Arc<wlmb_server::events::Events>,
    bus: Arc<dyn Bus>,
    sessions: Mutex<Security>,
    born: Instant,
    jobs: wlmb_server::actions::Actions,
    inbox: Arc<Mutex<Option<(Instant, Value)>>>,
    reader: Mutex<Option<(Instant, String)>>,
    operators: Mutex<HashMap<String, (Instant, String)>>,
    cache: Arc<Mutex<Option<(Instant, Value)>>>,
}
const READER_METHODS: &[&str] = &[
    "overview",
    "wireless",
    "cellular",
    "sms_list",
    "sms_forward_settings",
];
impl Panel {
    // The overview provider filters modem data using the cellular read grant.
    // Keep the rpcd session separate from the plugin token.
    fn reader(&self) -> Result<String> {
        let mut current = self.reader.lock().map_err(|_| unavailable())?;
        if let Some((when, sid)) = &*current {
            if when.elapsed() < Duration::from_secs(50) {
                return Ok(sid.clone());
            }
        }
        let sid = scoped_session(self.bus.as_ref(), 60, READER_METHODS)?;
        *current = Some((Instant::now(), sid.clone()));
        Ok(sid)
    }
    fn operator(&self, owner: &str) -> Result<String> {
        let mut sessions = self.operators.lock().map_err(|_| unavailable())?;
        sessions.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(1790));
        if let Some((_, sid)) = sessions.get(owner) {
            return Ok(sid.clone());
        }
        if sessions.len() >= 32 {
            return Err(PanelError::new("CONTROL_BUSY", 409));
        }
        let sid = scoped_session(
            self.bus.as_ref(),
            1800,
            &[
                "panel_read",
                "panel_control",
                "sms_send",
                "sms_forward_configure",
            ],
        )?;
        sessions.insert(owner.to_owned(), (Instant::now(), sid.clone()));
        Ok(sid)
    }
    fn read(&self, method: &str, args: Value) -> Result<Value> {
        sios_rpc(
            self.bus.as_ref(),
            &self.reader()?,
            method,
            args,
            if method == "sms_list" {
                Duration::from_secs(15)
            } else {
                RPC_TIMEOUT
            },
        )
    }
    fn inbox(&self, modem: &str) -> Result<Value> {
        let cache = self.inbox.lock().map_err(|_| unavailable())?;
        Ok(cache
            .as_ref()
            .filter(|(_, data)| data["modem"] == modem)
            .map(|(_, data)| {
                let mut public = data.clone();
                if let Some(obj) = public.as_object_mut() {
                    obj.remove("mailboxId");
                }
                public
            })
            .unwrap_or_else(|| json!({"messages":[],"loaded":false})))
    }
    fn refresh_sms(&self, modem: String, owner: &str) -> Result<Value> {
        let inbox = Arc::clone(&self.inbox);
        let store = self.marks.clone();
        let bus = Arc::clone(&self.bus);
        let sid = self.reader()?;
        self.jobs.submit(owner, move || {
            load_sms(modem, bus.as_ref(), &sid, &inbox, store.as_ref())
        })
    }
    fn status(&self) -> Result<Value> {
        let mut cached = self.cache.lock().map_err(|_| unavailable())?;
        if let Some((when, v)) = &*cached {
            if when.elapsed() < Duration::from_secs(3) {
                return Ok(v.clone());
            }
        }
        let data = self.read("overview", json!({}))?;
        let value = project_status(data, || self.read("wireless", json!({})))?;
        *cached = Some((Instant::now(), value.clone()));
        Ok(value)
    }
}
fn project_status(data: Value, wireless: impl FnOnce() -> Result<Value>) -> Result<Value> {
    if !data["system"].is_object() || !data["lan"].is_object() {
        return Err(unavailable());
    }
    let mut radio = data["radio"].clone();
    let mut sys = data["system"].clone();
    let mut lan = data["lan"].clone();
    if !radio.is_object() {
        radio = json!({});
    }
    radio["networkOperator"] = json!({"name":radio["operator"]});
    radio["temperature"] = json!({"celsius":radio["temperature"]});
    let radio_sample = radio["observedAtMs"].clone();
    let radio_stale = radio["stale"].clone();
    if let Some(serving) = radio["serving"].as_array_mut() {
        for row in serving.iter_mut().filter_map(Value::as_object_mut) {
            // Sios tracks cell freshness on the snapshot and timestamps each measurement.
            row.entry("stale").or_insert_with(|| radio_stale.clone());
        }
    }
    adapt_carriers(&mut radio);

    if let Ok(profiles) = wireless() {
        if let Some(rows) = profiles.as_array() {
            lan["wireless"]=json!(rows.iter().map(|r|json!({"id":r["section"],"ssid":r["ssid"],"band":r["band"],"enabled":r["active"],"authMode":r["security"]})).collect::<Vec<_>>());
        }
    }
    lan["deviceListSupported"] = json!(lan["devices"].is_array() && lan["stale"] != true);
    lan["wifiReadSupported"] = json!(lan["wireless"].is_array());
    sys["lan"] = lan;
    sys["board"] = data["board"].clone();
    sys["uptimeSeconds"] = sys["uptime"].clone();
    sys["cpuUsage"] = sys["cpu"].clone();
    sys["temperature"] = json!({"celsius":sys["temperature"]});
    let uplink = data["routes"]["ipv4"]
        .as_str()
        .or(data["routes"]["ipv6"].as_str());
    let counters = uplink
        .filter(|device| {
            !device.is_empty()
                && device.len() <= 15
                && !matches!(*device, "." | "..")
                && device
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
        .map(|device| Path::new("/sys/class/net").join(device).join("statistics"));
    let counter = |name| -> Option<u64> {
        std::fs::read_to_string(counters.as_ref()?.join(name))
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    sys["network"] = json!({
        "interface":uplink, "rates":sys["rates"],
        "sinceBootRxBytes":counter("rx_bytes"), "sinceBootTxBytes":counter("tx_bytes")
    });
    if let Some(traffic) = sys["traffic"].as_object_mut() {
        let valid = traffic.get("todayBytes").is_some_and(Value::is_u64)
            && traffic.get("monthBytes").is_some_and(Value::is_u64);
        traffic.insert("clockValid".into(), json!(valid));
    }
    let observed_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| unavailable())?
        .as_millis() as u64;
    sys["observedAtMs"] = json!(observed_at);
    if let Some(operator) = radio["networkOperator"].as_object_mut() {
        operator.insert("stale".into(), radio_stale.clone());
        operator.insert("observedAtMs".into(), radio_sample.clone());
    }
    if let Some(temperature) = radio["temperature"].as_object_mut() {
        temperature.insert("stale".into(), radio_stale);
        temperature.insert("observedAtMs".into(), radio_sample);
    }
    let id = radio["modemId"].as_str().filter(|s| !s.is_empty());
    let modems = if id.is_some() {
        json!([{"id":id,"model":radio["model"]}])
    } else {
        json!([])
    };
    let has = |key: &str| id.is_some() && data["panel"][key] == true;
    let value = json!({"protocol":PROTOCOL,"version":VERSION,"selectedModem":id,"modems":modems,"system":sys,
      "capabilities":{"sms":has("sms"),"smsForward":has("smsForward"),"smsSend":has("smsSend"),"battery":sys["battery"]["available"]==true && sys["battery"]["stale"]==false,"smsDelete":has("smsDelete") && has("sms"),"at":has("at"),"atWrite":has("at") && has("atWrite"),
      "networkMode":has("networkMode"),"smsReceivingConfigure":has("smsReceivingConfigure"),
      "smsReadState":has("sms"),"lockBand":has("bandLock"),"lockCell":has("cellLock"),
      "wifi":data["panel"]["wifi"]==true,"deviceBlock":data["panel"]["deviceBlock"]==true,
      "trafficLimit":data["panel"]["trafficLimit"]==true,"deviceList":sys["lan"]["deviceListSupported"]==true,
      "signal":id.is_some()&&radio["serving"].is_array(),"carrierAggregation":id.is_some()&&radio["carriers"].is_array(),
      "bandLock":has("bandLock"),"cellLock":has("cellLock"),"neighbors":radio["neighborsSupported"]==true},"radio":radio,"smsMode":"sios"});
    Ok(value)
}

fn luci_status() -> Result<Value> {
    // rpcd passes the caller's session. Sios applies the same read ACL as its panel.
    let input: Value =
        serde_json::from_reader(std::io::stdin().lock()).map_err(|_| unavailable())?;
    let sid = input["ubus_rpc_session"]
        .as_str()
        .filter(|sid| {
            sid.len() == 32
                && sid.bytes().all(|b| b.is_ascii_hexdigit())
                && sid.bytes().any(|b| b != b'0')
        })
        .ok_or_else(unavailable)?;
    let bus = NativeBus::default();
    let overview = sios_rpc(&bus, sid, "overview", json!({}), RPC_TIMEOUT)?;
    project_status(overview, || {
        sios_rpc(&bus, sid, "wireless", json!({}), RPC_TIMEOUT)
    })
}

fn invalid() -> PanelError {
    PanelError::new("INVALID_REQUEST", 400)
}
fn denied() -> PanelError {
    PanelError::new("UNSUPPORTED", 422)
}
fn expired() -> PanelError {
    PanelError::new("CONFIRMATION_INVALID", 409)
}
fn text_field(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        .ok_or_else(invalid)
}
fn binding(action: &str, payload: &Value) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    Sha256::digest(json!([action, payload]).to_string().as_bytes()).to_vec()
}
fn resolve(bus: &dyn Bus, sid: &str, method: &str, reply: Value) -> Result<Value> {
    if !reply.is_object() {
        return Err(unavailable());
    }
    let Some(job) = reply.get("job") else {
        return Ok(reply);
    };
    let id = text_field(job)?;
    if !matches!(id.len(), 32 | 48) || !id.bytes().all(|c| c.is_ascii_hexdigit()) {
        return Err(unavailable());
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(49) {
        let v = sios_rpc(
            bus,
            sid,
            "panel_read",
            json!({"method":"control_result","job":id}),
            RPC_TIMEOUT,
        )?;
        match v["state"].as_str() {
            Some("pending") => thread::sleep(Duration::from_millis(400)),
            Some("done") if v["result"].is_object() => return Ok(v["result"].clone()),
            Some("error") => return Err(sios_error(&v["error"], method)),
            _ => return Err(unavailable()),
        }
    }
    Err(PanelError::new("CONTROL_UNKNOWN", 503))
}
impl Panel {
    fn new(bus: Arc<dyn Bus>, marks: Arc<dyn ReadStore>) -> Self {
        Self {
            bus,
            marks,
            approvals: Default::default(),
            events: Default::default(),
            sessions: Mutex::default(),
            born: Instant::now(),
            jobs: Default::default(),
            inbox: Arc::default(),
            reader: Mutex::default(),
            operators: Mutex::default(),
            cache: Arc::default(),
        }
    }
    fn extension(
        &self,
        owner: &str,
        path: &str,
        body: Value,
        caps: &Value,
        modem: &str,
    ) -> Result<Value> {
        let method = path.strip_prefix("/api/").ok_or_else(denied)?.to_owned();
        let (family, phase) = method.rsplit_once('_').unwrap_or((&method, ""));
        let mut payload = json!({"modem":modem});
        match family {
            "host" => {
                let op = match body["operation"].as_str() {
                    Some(s) => wlmb_server::boundary::decode_json(s.as_bytes())?,
                    None => body["operation"].clone(),
                };
                let flag = match op["kind"].as_str() {
                    Some("wifi_edit" | "wifi_unify") => "wifi",
                    Some("device_block") => "deviceBlock",
                    Some("traffic_limit") => "trafficLimit",
                    _ => return Err(denied()),
                };
                if caps[flag] != true {
                    return Err(denied());
                }
                payload = json!({"operation":op});
                if phase == "execute" {
                    payload["revision"] = json!(text_field(&body["revision"])?);
                }
            }
            "at" if caps["at"] == true => {
                let command = text_field(&body["command"])?;
                wlmb_server::security::validate_at(command)?;
                if !wlmb_server::security::read_only(command)
                    && (caps["atWrite"] != true
                        || sios_rpc(
                            self.bus.as_ref(),
                            &self.operator(owner)?,
                            "panel_read",
                            json!({"method":"settings"}),
                            RPC_TIMEOUT,
                        )?["allowUnsafeAt"]
                            != true)
                {
                    return Err(PanelError::new("AT_WRITE_DISABLED", 403));
                }
                payload["command"] = json!(command);
            }
            "lock" if caps["bandLock"] == true || caps["cellLock"] == true => {
                if phase == "status" {
                    payload["force"] = json!(body["force"] == true);
                } else {
                    payload["operation"] = match body["operation"].as_str() {
                        Some(s) => wlmb_server::boundary::decode_json(s.as_bytes())?,
                        None if body["operation"].is_object() => body["operation"].clone(),
                        _ => return Err(invalid()),
                    };
                    if phase == "execute" {
                        payload["revision"] = json!(text_field(&body["revision"])?);
                    }
                }
            }
            "network_mode" if caps["networkMode"] == true => {
                if phase != "status" {
                    payload["mode"] = json!(text_field(&body["mode"])?);
                    payload["revision"] = json!(text_field(&body["revision"])?);
                }
            }
            "sms_settings" if caps["smsReceivingConfigure"] == true => {
                payload["enabled"] = json!(body["enabled"].as_bool().ok_or_else(invalid)?);
            }
            "sms" if caps["smsDelete"] == true && body["operation"]["type"] == "delete" => {
                let id = text_field(&body["operation"]["id"])?;
                let inbox = self.inbox.lock().map_err(|_| unavailable())?;
                let (_, d) = inbox
                    .as_ref()
                    .filter(|(at, d)| {
                        at.elapsed() < Duration::from_secs(180) && d["modem"] == modem
                    })
                    .ok_or_else(|| PanelError::new("SMS_CHANGED", 409))?;
                if !d["messages"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|m| m["id"] == id)
                {
                    return Err(PanelError::new("SMS_CHANGED", 409));
                }
                payload["operation"] = json!({"type":"delete","id":id});
            }
            "refresh" => (),
            _ => return Err(denied()),
        }
        let sid = self.operator(owner)?;
        let owner = owner.to_string();
        let principal = owner.clone();
        let approvals = self.approvals.clone();
        let cache = self.cache.clone();
        let bus = self.bus.clone();
        let events = self.events.clone();
        let direct = method == "at_prepare";
        let inbox = self.inbox.clone();
        let action = move || {
            let (family, phase) = method.rsplit_once('_').unwrap_or((&method, ""));
            if phase == "execute" {
                let nonce = text_field(&body["confirmation"])?;
                let (created, expected) = approvals
                    .lock()
                    .map_err(|_| unavailable())?
                    .remove(&(principal.clone(), nonce.to_string()))
                    .ok_or_else(expired)?;
                if created.elapsed() >= Duration::from_secs(30)
                    || expected != binding(family, &payload)
                {
                    return Err(expired());
                }
                payload["confirmation"] = json!(nonce);
            }
            let (rpc, args) = if phase == "status" {
                ("panel_read", {
                    payload["method"] = json!(method);
                    payload.clone()
                })
            } else {
                (
                    "panel_control",
                    json!({"method":method,"payload":payload.to_string()}),
                )
            };
            let response = sios_rpc(bus.as_ref(), &sid, rpc, args, RPC_TIMEOUT)
                .and_then(|v| resolve(bus.as_ref(), &sid, &method, v));
            if method == "sms_execute" {
                *inbox.lock().map_err(|_| unavailable())? = None;
            }
            if phase == "execute" || family == "refresh" {
                *cache.lock().map_err(|_| unavailable())? = None;
            }
            let mut result = response.inspect_err(|e| events.record("local", e.code))?;
            if method == "lock_status" {
                if !result["bandGroups"].is_object() {
                    return Err(unavailable());
                }
                return Ok(lock_presets(result));
            }
            if method == "lock_prepare" {
                result["operation"] = payload["operation"].clone();
            }
            if phase == "prepare" {
                let nonce = text_field(&result["confirmation"])?;
                if matches!(family, "host" | "lock") {
                    payload["revision"] = json!(text_field(&result["revision"])?);
                }
                if family == "network_mode" && result["revision"] != payload["revision"] {
                    return Err(expired());
                }
                let mut map = approvals.lock().map_err(|_| unavailable())?;
                map.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(30));
                if map.len() >= 32 || map.contains_key(&(principal.clone(), nonce.into())) {
                    return Err(PanelError::new("CONTROL_BUSY", 409));
                }
                map.insert(
                    (principal, nonce.into()),
                    (Instant::now(), binding(family, &payload)),
                );
                if family == "at" {
                    result["readOnly"] = json!(wlmb_server::security::read_only(text_field(
                        &payload["command"]
                    )?));
                }
            }
            Ok(result)
        };
        if direct {
            action()
        } else {
            self.jobs.submit(&owner, action)
        }
    }
}

impl Handler for Panel {
    fn handle(
        &self,
        path: &str,
        body: Value,
        headers: &[(String, String)],
        peer: Ipv4Addr,
    ) -> Result<Value> {
        if path == "/health" {
            return Ok(json!({"backend":"rust","protocol":PROTOCOL,"version":VERSION}));
        }
        let mut sessions = self.sessions.lock().map_err(|_| unavailable())?;
        let now = self.born.elapsed();
        if path == "/api/login" {
            return sessions.login(
                &mut Auth(self.bus.as_ref()),
                body["username"].as_str().unwrap_or(""),
                body["password"].as_str().unwrap_or(""),
                peer,
                now,
            );
        }
        let mut auth = headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        let token = auth
            .next()
            .and_then(|(_, v)| v.strip_prefix("Bearer "))
            .filter(|_| auth.next().is_none())
            .ok_or_else(|| PanelError::new("SESSION_EXPIRED", 401))?;
        let owner = sessions.authenticate(token, peer, now)?;
        if path == "/api/logout" {
            sessions.logout(token);
            self.approvals
                .lock()
                .map_err(|_| unavailable())?
                .retain(|(o, _), _| o != &owner);
            if let Some((_, sid)) = self
                .operators
                .lock()
                .map_err(|_| unavailable())?
                .remove(&owner)
            {
                let _ = self.bus.call(
                    "session",
                    "destroy",
                    json!({"ubus_rpc_session":sid}),
                    RPC_TIMEOUT,
                );
            }
            return Ok(json!({"loggedOut":true}));
        }
        drop(sessions);
        if path == "/api/status" {
            let value = self.status()?;
            if body
                .get("modem")
                .is_some_and(|m| !m.is_null() && m != "" && m != &value["selectedModem"])
            {
                return Err(PanelError::new("MODEM_NOT_FOUND", 404));
            }
            return Ok(value);
        }
        if path == "/api/control_result" {
            return self.jobs.result(&owner, body["job"].as_str().unwrap_or(""));
        }
        match path {
            "/api/settings" => {
                let caps = self.status()?;
                let settings = if caps["capabilities"]["at"] == true {
                    sios_rpc(
                        self.bus.as_ref(),
                        &self.operator(&owner)?,
                        "panel_read",
                        json!({"method":"settings"}),
                        RPC_TIMEOUT,
                    )?
                } else {
                    json!({})
                };
                return Ok(json!({"version":1,"interval":3,"configureSupported":false,
                    "allowUnsafeAt":settings["allowUnsafeAt"]==true && caps["capabilities"]["atWrite"]==true,
                    "connection":{"mode":"sios"}}));
            }
            "/api/diagnostics" => {
                return Ok(
                    json!({"service":"wlmb-server","backend":"rust","version":VERSION,
                "uptimeSeconds":self.born.elapsed().as_secs(),"recentErrors":self.events.recent()}),
                );
            }
            _ => (),
        }
        let status = self.status()?;
        if matches!(path, "/api/host_prepare" | "/api/host_execute") {
            return self.extension(&owner, path, body, &status["capabilities"], "");
        }
        let modem = status["selectedModem"]
            .as_str()
            .ok_or_else(|| PanelError::new("MODEM_NOT_FOUND", 404))?;
        if body
            .get("modem")
            .is_some_and(|m| !m.is_null() && m != "" && m != modem)
        {
            return Err(PanelError::new("MODEM_NOT_FOUND", 404));
        }
        let caps = &status["capabilities"];
        match path {
            "/api/sms_prepare" | "/api/sms_execute" if body["operation"]["type"] == "delete" => {
                return self.extension(&owner, path, body, caps, modem);
            }
            "/api/sms_read_state" if caps["smsReadState"] == true => {
                let mut cache = self.inbox.lock().map_err(|_| unavailable())?;
                let unread = body["unread"].as_bool().ok_or_else(invalid)?;
                let (_, data) = cache
                    .as_mut()
                    .filter(|(at, d)| {
                        at.elapsed() < Duration::from_secs(180) && d["modem"] == modem
                    })
                    .ok_or_else(|| PanelError::new("SMS_CHANGED", 409))?;
                if data
                    .get("mailboxId")
                    .is_some_and(|id| !id.as_str().is_some_and(|v| !v.is_empty() && v.len() <= 128))
                {
                    return Err(unavailable());
                }
                let scope = data["mailboxId"].clone();
                let msg = data["messages"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                    .find(|m| m["id"] == body["id"] && body["id"].is_string())
                    .ok_or_else(|| PanelError::new("SMS_CHANGED", 409))?;
                marks::save(self.marks.as_ref(), modem, &scope, msg, unread)?;
                msg["unread"] = json!(unread);
                msg["readStateSource"] = json!("plugin");
                data["readStateAvailable"] = json!(true);
                return Ok(
                    json!({"id":body["id"],"unread":unread,"saved":true,"readStateSource":"plugin","persistent":true}),
                );
            }
            "/api/refresh"
            | "/api/at_prepare"
            | "/api/at_execute"
            | "/api/network_mode_status"
            | "/api/network_mode_prepare"
            | "/api/network_mode_execute"
            | "/api/sms_settings_prepare"
            | "/api/sms_settings_execute" => {
                return self.extension(&owner, path, body, caps, modem);
            }
            _ => (),
        }
        let enabled = match path {
            "/api/lock_status" | "/api/lock_prepare" | "/api/lock_execute" => {
                caps["bandLock"] == true || caps["cellLock"] == true
            }
            "/api/sms_prepare" | "/api/sms_execute" => caps["smsSend"] == true,
            "/api/sms_list" | "/api/sms_refresh" => caps["sms"] == true,
            "/api/sms_forward_settings" | "/api/sms_forward_configure" => {
                caps["smsForward"] == true
            }
            _ => false,
        };
        if !enabled {
            return Err(PanelError::new("UNSUPPORTED", 422));
        }
        match path {
            "/api/lock_status" | "/api/lock_prepare" | "/api/lock_execute" => {
                self.extension(&owner, path, body, caps, modem)
            }
            "/api/sms_list" => self.inbox(modem),
            "/api/sms_refresh" => self.refresh_sms(modem.to_owned(), &owner),
            "/api/sms_forward_settings" => sios_rpc(
                self.bus.as_ref(),
                &self.reader()?,
                "sms_forward_settings",
                json!({}),
                RPC_TIMEOUT,
            ),
            "/api/sms_forward_configure" => {
                let sid = self.operator(&owner)?;
                let bus = self.bus.clone();
                let mut args = json!({"enabled":body["enabled"].as_bool().ok_or_else(invalid)?,
                    "token":body["token"].as_str().unwrap_or(""),
                    "clearToken":body["clearToken"]==true,
                    "interval":body["pollSeconds"].as_u64().unwrap_or(10).to_string()});
                if let Some(v) = body.get("receiveEnabled") {
                    args["receiveEnabled"] = json!(v.as_bool().ok_or_else(invalid)?);
                }
                if body.get("pollSeconds").is_some_and(|v| !v.is_u64())
                    || body.get("clearToken").is_some_and(|v| !v.is_boolean())
                    || body.get("token").is_some_and(|v| !v.is_string())
                {
                    return Err(invalid());
                }
                self.jobs.submit(&owner, move || {
                    sios_rpc(
                        bus.as_ref(),
                        &sid,
                        "sms_forward_configure",
                        args,
                        Duration::from_secs(25),
                    )
                })
            }
            "/api/sms_prepare" | "/api/sms_execute" => {
                let (number, content, challenge) = sms_operation(&body["operation"])?;
                let mut sessions = self.sessions.lock().map_err(|_| unavailable())?;
                sessions.authenticate(token, peer, self.born.elapsed())?;
                if path == "/api/sms_prepare" {
                    let mut confirmation =
                        sessions.prepare(&owner, modem, &challenge, self.born.elapsed())?;
                    confirmation["warning"] =
                        json!("将通过 Sios 内置模组发送短信，运营商可能按分段计费。");
                    return Ok(confirmation);
                }
                let nonce = body["confirmation"]
                    .as_str()
                    .ok_or_else(|| PanelError::new("CONFIRMATION_INVALID", 409))?;
                sessions
                    .consume(nonce, &owner, modem, &challenge, self.born.elapsed())
                    .map_err(|_| PanelError::new("CONFIRMATION_INVALID", 409))?;
                let sid = self.operator(&owner)?;
                let bus = Arc::clone(&self.bus);
                let args = json!({"section":modem,"recipient":number,"content":content});
                self.jobs.submit(&owner, move || {
                    sios_rpc(
                        bus.as_ref(),
                        &sid,
                        "sms_send",
                        args,
                        Duration::from_secs(26),
                    )
                })
            }

            _ => Err(PanelError::new("UNSUPPORTED", 422)),
        }
    }
}
fn run() -> Result<()> {
    let bus = NativeBus::default();
    let lan = service::lan(&bus)?;
    let listener = TcpListener::bind((lan.address, API_PORT))
        .map_err(|_| PanelError::new("PORT_BUSY", 503))?;
    http::serve(
        listener,
        lan,
        Arc::new(Panel::new(
            Arc::new(bus),
            Arc::new(marks::Disk("/etc/sios-panel".into())),
        )),
        Arc::new(AtomicBool::new(false)),
    )
}
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--luci-status") {
        let reply = match luci_status() {
            Ok(data) => json!({"ok":true,"data":data}),
            Err(error) => json!({"ok":false,"error":{"code":error.code}}),
        };
        println!("{reply}");
        return;
    }
    if let Err(e) = run() {
        eprintln!("Sios network panel: {}", e.code);
        std::process::exit(1);
    }
}

fn message_id(id: &Value) -> Result<String> {
    use sha2::{Digest, Sha256};
    if let Some(n) = id.as_u64() {
        return Ok(format!("{n:064x}"));
    }
    let raw = id
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128)
        .ok_or_else(unavailable)?;
    Ok(format!("{:x}", Sha256::digest(raw.as_bytes())))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn router_without_modem() {
        let d = project_status(json!({"system":{"uptime":42},"lan":{}}), || {
            Err(unavailable())
        })
        .unwrap();
        assert_eq!(d["modems"], json!([]));
        assert_eq!(d["capabilities"]["sms"], false);
    }
    #[test]
    fn modem_provider() {
        assert!(READER_METHODS.contains(&"cellular"));
        assert!(!READER_METHODS.contains(&"sms_send"));
        let d = project_status(
            json!({"system":{},"lan":{},"radio":{"modemId":"slot2"},"panel":{"sms":true}}),
            || Ok(json!([])),
        )
        .unwrap();
        assert_eq!(d["selectedModem"], "slot2");
        assert_eq!(d["capabilities"]["sms"], true);
        assert_eq!(d["capabilities"]["smsSend"], false);
    }
}

#[cfg(test)]
#[path = "sios-panel/bridge_tests.rs"]
mod bridge_tests;
