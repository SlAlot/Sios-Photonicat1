// The QModem broker owns serial access. Plans contain typed operations, never AT strings.
mod archive;
use super::*;
use crate::{
    host_controls::HostIo,
    lock_schedule::{self, Rule},
    transport::Bus,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, thread};

pub(crate) const ENABLED: &str = "/etc/sios/lock-schedule-v1";
pub(crate) const READY: &str = "/var/run/wlmb-server/lock-schedule.ready";
const FILE: &str = "lock-schedule.json";
fn invalid() -> PanelError {
    error("LOCK_PLAN_INVALID", 400)
}
fn storage() -> PanelError {
    error("LOCK_PLAN_STORAGE", 503)
}
fn busy() -> PanelError {
    error("LOCK_BUSY", 409)
}
fn changed() -> PanelError {
    error("MODEM_CHANGED", 409)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    rules: Vec<Rule>,
    // A claim is durable before the first write. A crash is never a reason to retry.
    watermark: String,
    result: Option<Outcome>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Outcome {
    slot: String,
    status: String,
}
type Plans = BTreeMap<String, Plan>;

#[derive(Clone)]
struct Slot {
    label: String,
    day: char,
    time: String,
}
impl Slot {
    fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        if !s.is_ascii()
            || s.len() != 18
            || &s[4..5] != "-"
            || &s[7..8] != "-"
            || &s[10..11] != " "
            || &s[12..13] != " "
            || &s[15..16] != ":"
            || !s
                .bytes()
                .enumerate()
                .all(|(i, c)| matches!(i, 4 | 7 | 10 | 12 | 15) || c.is_ascii_digit())
            || &s[..4] < "2020"
            || !("1"..="7").contains(&&s[11..12])
            || &s[13..15] > "23"
            || &s[16..] > "59"
        {
            return None;
        }
        Some(Self {
            label: s.to_string(),
            day: s.as_bytes()[11] as char,
            time: s[13..].to_string(),
        })
    }
    fn now() -> Option<Self> {
        // BusyBox reads the device timezone on every invocation. No user input.
        Self::parse(
            &crate::transport::process(
                "/bin/date",
                &["+%Y-%m-%d %u %H:%M"],
                None,
                Duration::from_secs(2),
            )
            .ok()?,
        )
    }
}

pub(crate) struct Scheduler {
    radio: Arc<RadioControls>,
    io: Arc<dyn HostIo>,
    bus: Arc<dyn Bus>,
    serial: Mutex<()>,
    clock: fn() -> Option<Slot>,
    shutdown: std::sync::OnceLock<Arc<AtomicBool>>,
    stopped: AtomicBool,
}

fn target(row: &Value) -> Result<String> {
    if row["shared"] != true
        || row["discoveredBy"] != "qmodem-config"
        || !RadioControls::supported(row)
        || row["instance"].as_str().is_none_or(str::is_empty)
        || row["sampleChanging"] == true
    {
        return Err(changed());
    }
    let id = row["id"]
        .as_str()
        .filter(|s| crate::transport::identifier(s))
        .ok_or_else(changed)?;
    let model = row["model"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(changed)?;
    let port = row["port"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(changed)?;
    // A tty inode is transient. Persist only a digest of stable binding fields.
    let mut hash = Sha256::new();
    hash.update(json!([id, model, port]).to_string());
    if let Some(tty) = port
        .strip_prefix("/dev/")
        .filter(|s| s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        if let Ok(path) = fs::canonicalize(
            std::path::Path::new("/sys/class/tty")
                .join(tty)
                .join("device"),
        ) {
            hash.update(path.as_os_str().as_encoded_bytes());
            if let Some(serial) = path
                .ancestors()
                .take(5)
                .find_map(|p| fs::read(p.join("serial")).ok())
            {
                hash.update(serial);
            }
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn good(state: &Value) -> bool {
    state["errors"].as_array().is_some_and(Vec::is_empty)
        && state["stale"] != true
        && ["groups", "bandGroups"]
            .iter()
            .any(|k| state[k].as_object().is_some_and(|g| !g.is_empty()))
}

impl RadioControls {
    fn plan_row(&self, key: &str) -> Result<Value> {
        self.writable()?;
        let rows = self.source.modems()?;
        let row = rows.iter().find(|r| r["id"] == key).ok_or_else(changed)?;
        Self::unique(&rows, row)?;
        target(row)?;
        Ok(row.clone())
    }
    fn unique(rows: &[Value], row: &Value) -> Result<()> {
        if rows.len() > 64
            || rows
                .iter()
                .filter(|r| r["id"] == row["id"] || r["port"] == row["port"])
                .count()
                != 1
        {
            return Err(changed());
        }
        Ok(())
    }
    fn validate_step(row: &Value, state: &Value, op: &Value) -> Result<()> {
        let model = row["model"].as_str().ok_or_else(changed)?;
        let rat = op["rat"].as_str().ok_or_else(invalid)?;
        let band = crate::band_locks::operation(op);
        let group = &state[if band { "bandGroups" } else { "groups" }][rat];
        if group["mode"].as_u64().is_none()
            || (band && !crate::lock_protocol::band_supported(model))
            || (!band && !crate::lock_protocol::cell_supported(model))
        {
            return Err(invalid());
        }
        controls::validate_preset(model, op)?;
        Self::validate_live(row, op, state)?;
        if op["mode"] == "band" {
            let available = group["availableBands"]
                .as_array()
                .or_else(|| state["presets"][rat].as_array())
                .ok_or_else(invalid)?;
            if op["entries"]
                .as_array()
                .is_none_or(|items| items.iter().any(|e| !available.contains(&e["band"])))
            {
                return Err(invalid());
            }
        }
        Self::check_channels(rat, op)?;
        if Self::commands(row, op, state)?.is_empty() {
            return Err(invalid());
        }
        Ok(())
    }

    fn check_channels(rat: &str, op: &Value) -> Result<()> {
        if op["mode"] == "cell" {
            for entry in op["entries"].as_array().ok_or_else(invalid)? {
                if let Some(b) = entry["band"].as_u64() {
                    if !crate::radio::band_candidates(
                        rat,
                        entry["arfcn"].as_u64().ok_or_else(invalid)? as f64,
                    )
                    .iter()
                    .any(|name| name[1..].parse::<u64>() == Ok(b))
                    {
                        return Err(invalid());
                    }
                }
            }
        }
        Ok(())
    }

    // The unified "automatic" action releases cells and bands. Recompute after
    // each verified step because some protocols reset more than one group.
    fn reset_steps(row: &Value, state: &Value) -> Result<Vec<Value>> {
        let mut steps = vec![];
        for (field, band) in [("groups", false), ("bandGroups", true)] {
            let model = row["model"].as_str().ok_or_else(changed)?;
            if !(if band {
                crate::lock_protocol::band_supported(model)
            } else {
                crate::lock_protocol::cell_supported(model)
            }) {
                continue;
            }
            let groups = state[field]
                .as_object()
                .filter(|g| !g.is_empty())
                .ok_or_else(invalid)?;
            for (rat, group) in groups {
                match (band, group["mode"].as_u64()) {
                    (_, Some(0)) => continue,
                    (true, Some(3)) | (false, Some(1 | 2)) => (),
                    (_, Some(1..=3)) if state["bandCellExclusive"] == true => continue,
                    _ => return Err(invalid()),
                }
                let mut op = json!({"rat":rat,"mode":"auto","entries":[]});
                if band {
                    op["target"] = json!("band")
                }
                Self::validate_step(row, state, &op)?;
                steps.push(op)
            }
        }
        Ok(steps)
    }
}

impl Scheduler {
    pub(crate) fn new(
        radio: Arc<RadioControls>,
        io: Arc<dyn HostIo>,
        bus: Arc<dyn Bus>,
    ) -> Arc<Self> {
        Arc::new(Self {
            radio,
            io,
            bus,
            serial: Mutex::new(()),
            clock: Slot::now,
            shutdown: Default::default(),
            stopped: AtomicBool::new(false),
        })
    }
    fn load(&self) -> Result<Plans> {
        if self.stopped.load(Ordering::Acquire)
            || self
                .shutdown
                .get()
                .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return Err(busy());
        }
        let Some(raw) = self.io.load(FILE)? else {
            return Ok(Plans::default());
        };
        let plans: Plans = serde_json::from_slice(&raw).map_err(|_| storage())?;
        for (key, plan) in &plans {
            if key.len() != 64
                || !key.bytes().all(|c| c.is_ascii_hexdigit())
                || Slot::parse(&plan.watermark).is_none()
                || !lock_schedule::valid_request(
                    &json!({"modem":key,"previous":[],"rules":plan.rules}),
                )
            {
                return Err(storage());
            }
        }
        Ok(plans)
    }
    fn store(&self, plans: &Plans) -> Result<()> {
        let raw = serde_json::to_vec(plans).map_err(|_| storage())?;
        if raw.len() > 16384 {
            return Err(storage());
        }
        self.io.save(FILE, &raw)?;
        if self.io.load(FILE)?.as_deref() != Some(raw.as_slice()) {
            return Err(storage());
        }
        Ok(())
    }
    pub(crate) fn read(&self, key: &str, force: bool) -> Result<Value> {
        let row = self.radio.plan_row(key);
        let mut state = self.radio.read(key, force)?;
        if good(&state) {
            if let Ok(_guard) = self.serial.try_lock() {
                if let (Ok(row), Ok(plans)) = (row, self.load()) {
                    self.same(&row)?;
                    let id = target(&row)?;
                    state["lockSchedule"] = json!([]);
                    if let Some(plan) = plans.get(&id) {
                        state["lockSchedule"] = json!(plan.rules);
                        state["lockScheduleResult"] = json!(plan.result);
                    }
                }
            }
        }
        Ok(state)
    }
    pub(crate) fn save(&self, payload: &Value) -> Result<Value> {
        if !lock_schedule::valid_request(payload) {
            return Err(invalid());
        }
        let key = payload["modem"].as_str().ok_or_else(invalid)?;
        let _guard = self.serial.try_lock().map_err(|_| busy())?;
        let _radio = self.radio.gate.try_lock().map_err(|_| busy())?;
        let row = self.radio.plan_row(key)?;
        let id = target(&row)?;
        let mut plans = self.load()?;
        let plan = plans.entry(id.clone()).or_default();
        if json!(plan.rules) != payload["previous"] {
            return Err(error("LOCK_PLAN_CHANGED", 409));
        }
        let state = self.radio.read_locked(&row)?;
        if !good(&state) {
            return Err(busy());
        }
        let rules = lock_schedule::parse(&payload["rules"], |_| true).ok_or_else(invalid)?;
        for r in &rules {
            if r.operation["mode"] == "automatic" {
                RadioControls::reset_steps(&row, &state)?;
            } else {
                RadioControls::validate_step(&row, &state, &r.operation)?;
            }
        }
        self.same(&row)?;
        if json!(plan.rules) != payload["rules"] {
            plan.result = None;
        }
        plan.rules = rules;
        if plan.rules.is_empty() {
            plans.remove(&id);
        } else {
            let now = (self.clock)().ok_or_else(busy)?;
            if plan.watermark < now.label {
                plan.watermark = now.label;
            }
        }
        self.store(&plans)?;
        Ok(json!({"saved":true}))
    }
    fn same(&self, row: &Value) -> Result<()> {
        let current = self
            .radio
            .plan_row(row["id"].as_str().ok_or_else(changed)?)?;
        if signature(&current)? != signature(row)?
            || current["sampleEpoch"] != row["sampleEpoch"]
            || target(&current)? != target(row)?
        {
            return Err(changed());
        }
        Ok(())
    }
    fn idle(&self, row: &Value, release: bool) -> Result<()> {
        // Require a known QModem-owned netifd interface and leave acquisition
        // and redial alone. An idle, disconnected link may still need unlock.
        let config = self.bus.call(
            "uci",
            "get",
            json!({"config":"network","type":"interface"}),
            Duration::from_secs(2),
        )?;
        let dump = self.bus.call(
            "network.interface",
            "dump",
            json!({}),
            Duration::from_secs(2),
        )?;
        let entries = config["values"].as_object().ok_or_else(busy)?;
        // Prefer the primary owner, never the static bridge management
        // interface. A dual-stack v6 child is not a second modem. An IPv6-only
        // PDP context has no v4 interface at all. Respect QModem aliases.
        let mut v4 = None;
        let mut v6 = None;
        for (name, cfg) in entries {
            if cfg["modem_config"] != row["id"] {
                continue;
            }
            let dest = match cfg["proto"].as_str() {
                Some("dhcp" | "qmodem_runtime") => &mut v4,
                Some("static") if cfg["defaultroute"] == "1" => &mut v4,
                Some("dhcpv6") => &mut v6,
                _ => continue,
            };
            if dest.replace(name.as_str()).is_some() {
                return Err(busy());
            }
        }
        let owner = v4.or(v6).ok_or_else(busy)?;
        let mut matches = dump["interface"]
            .as_array()
            .ok_or_else(busy)?
            .iter()
            .filter(|l| l["interface"] == owner);
        let link = matches.next().ok_or_else(busy)?;
        if matches.next().is_some()
            || link["pending"] != false
            || !link["up"].is_boolean()
            || (!release && link["up"] != true)
        {
            return Err(busy());
        }
        Ok(())
    }
    fn execute(&self, row: &Value, op: &Value, slot: &Slot) -> Result<()> {
        let _held = self.radio.gate.try_lock().map_err(|_| busy())?;
        self.same(row)?;
        let release = op["mode"] == "automatic";
        self.idle(row, release)?;
        let mut state = self.radio.read_locked(row)?;
        let baseline = state.clone();
        let mut seen = Vec::new();
        loop {
            if !good(&state)
                || ["groups", "bandGroups"].iter().any(|&k| {
                    baseline[k]
                        .as_object()
                        .is_some_and(|old| old.keys().any(|rat| state[k].get(rat).is_none()))
                })
            {
                return Err(busy());
            }
            let next = if release {
                let Some(next) = RadioControls::reset_steps(row, &state)?.into_iter().next() else {
                    return Ok(());
                };
                next
            } else {
                op.clone()
            };
            if seen.contains(&next) || seen.len() >= 5 {
                return Err(invalid());
            }
            RadioControls::validate_step(row, &state, &next)?;
            let model = row["model"].as_str().ok_or_else(changed)?;
            let rat = next["rat"].as_str().ok_or_else(invalid)?;
            if (next["mode"] == "band"
                && crate::band_locks::supported(model)
                && crate::band_locks::matched(
                    model,
                    &json!({"groups":state["bandGroups"],"wire":state["bandWire"]}),
                    &next,
                ))
                || (next["mode"] == "cell"
                    && crate::lock_protocol::immediate(model)
                    && crate::lock_protocol::matched(model, &state["groups"][rat], &next))
            {
                return Ok(());
            }
            self.idle(row, release)?;
            self.same(row)?;
            if self.stopped.load(Ordering::Acquire)
                || self
                    .shutdown
                    .get()
                    .is_some_and(|flag| flag.load(Ordering::Acquire))
                || !(self.clock)().is_some_and(|now| now.label == slot.label)
            {
                return Err(busy());
            }
            let reply = self.radio.apply_locked(row, &next, &state)?;
            if reply["savedVerified"] != true {
                return Err(error("LOCK_RESULT_UNKNOWN", 409));
            }
            if !release {
                return Ok(());
            }
            seen.push(next);
            state = self
                .radio
                .state(
                    row["id"].as_str().ok_or_else(changed)?,
                    std::slice::from_ref(row),
                )
                .ok_or_else(busy)?;
        }
    }
    fn tick(&self) -> Result<()> {
        let _guard = self.serial.try_lock().map_err(|_| busy())?;
        let mut plans = self.load()?;
        if !plans.values().any(|p| p.rules.iter().any(|r| r.enabled)) {
            return Ok(());
        }
        let slot = (self.clock)().ok_or_else(busy)?;
        let due: Vec<_> = plans
            .iter()
            .filter(|(_, p)| p.watermark < slot.label)
            .filter_map(|(k, p)| {
                lock_schedule::due(&p.rules, slot.day, &slot.time).map(|op| (k.clone(), op.clone()))
            })
            .collect();
        if due.is_empty() {
            return Ok(());
        }
        let rows = self.radio.source.modems()?;
        for (id, op) in due {
            let row = rows.iter().find(|r| target(r).ok().as_ref() == Some(&id));
            let plan = plans.get_mut(&id).ok_or_else(storage)?;
            plan.watermark = slot.label.clone();
            plan.result = Some(Outcome {
                slot: slot.label.clone(),
                status: "未确认，未重试".into(),
            });
            self.store(&plans)?;
            let outcome = row
                .ok_or_else(changed)
                .and_then(|r| self.execute(r, &op, &slot));
            let result = plans
                .get_mut(&id)
                .and_then(|p| p.result.as_mut())
                .ok_or_else(storage)?;
            result.status = match outcome {
                Ok(()) => "配置回读一致",
                Err(e)
                    if matches!(
                        e.code,
                        "LOCK_BUSY" | "AT_BUSY" | "AT_COOLDOWN" | "MODEM_CHANGED"
                    ) =>
                {
                    "通道忙或状态变化，未确认"
                }
                Err(_) => "执行未确认，请检查当前锁定",
            }
            .into();
            self.store(&plans)?;
        }
        Ok(())
    }
    pub(crate) fn start(
        self: &Arc<Self>,
        stop: Arc<AtomicBool>,
    ) -> std::io::Result<thread::JoinHandle<()>> {
        self.shutdown
            .set(stop.clone())
            .map_err(|_| std::io::Error::other("already running"))?;
        let this = self.clone();
        thread::Builder::new()
            .name("weekly-lock".into())
            .spawn(move || {
                struct Ready;
                impl Drop for Ready {
                    fn drop(&mut self) {
                        let _ = fs::remove_file(READY);
                    }
                }
                if this.load().is_err() || fs::write(READY, b"1\n").is_err() {
                    this.stopped.store(true, Ordering::Release);
                    return;
                }
                let _ready = Ready;
                let mut previous = crate::events::wall_ms() / 60000;
                while !stop.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_secs(1));
                    if !std::path::Path::new(ENABLED).is_file() {
                        break;
                    }
                    let minute = crate::events::wall_ms() / 60000;
                    if minute != previous && !stop.load(Ordering::Relaxed) {
                        previous = minute;
                        if let Err(e) = this.tick() {
                            eprintln!("weekly-lock: {}", e.code);
                        }
                    }
                }
                this.stopped.store(true, Ordering::Release);
            })
    }
}

#[cfg(test)]
mod tests;
