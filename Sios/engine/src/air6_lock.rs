//! AIR6 adapter for the original Sios panel lock protocol.
use crate::platform::{Error, Result, access};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet, hash_map::DefaultHasher},
    fs::{self, DirBuilder, OpenOptions},
    hash::{Hash, Hasher},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, MetadataExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

mod retention;
pub use retention::boot;

pub(crate) fn has_boot_target() -> bool {
    retention::load_policy().is_ok_and(|policy| policy.kind().is_some())
}

const HELPER: &str = "/usr/bin/air6-modem-chain-lock";
const JOBS: &str = "/tmp/sios-air6-locks";
const JOB_AGE: u64 = 900;
const CONFIRM_AGE: u64 = 180;
const LTE_BANDS: &[u16] = &[1, 3, 5, 7, 8, 20, 28, 38, 40, 41, 42, 43];
const NR_BANDS: &[u16] = &[1, 3, 5, 7, 8, 20, 28, 38, 40, 41, 77, 78, 79];

pub fn available() -> bool {
    [HELPER, "/usr/bin/sample_nw"]
        .into_iter()
        .all(|p| Path::new(p).is_file())
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Rat {
    #[serde(rename = "LTE")]
    Lte,
    #[serde(rename = "NR")]
    Nr,
}

impl Rat {
    fn key(self) -> &'static str {
        match self {
            Self::Lte => "LTE",
            Self::Nr => "NR",
        }
    }
    fn bands(self) -> &'static [u16] {
        match self {
            Self::Lte => LTE_BANDS,
            Self::Nr => NR_BANDS,
        }
    }
    fn channel_valid(self, channel: u32) -> bool {
        match self {
            Self::Lte => channel <= 262_143,
            Self::Nr => (1..=3_279_165).contains(&channel),
        }
    }
    fn pci_valid(self, pci: u16) -> bool {
        pci <= match self {
            Self::Lte => 503,
            Self::Nr => 1007,
        }
    }
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Operation {
    Bands {
        rat: Rat,
        bands: BTreeSet<u16>,
    },
    Cell {
        rat: Rat,
        arfcn: u32,
        pci: u16,
        band: u16,
    },
    ClearCell {
        rat: Rat,
    },
}

fn invalid() -> Error {
    Error::new(
        "invalid_input",
        "锁定参数无效，请核对制式、频段、信道和 PCI。",
    )
}

fn operation(input: &Value) -> Result<Operation> {
    let rat: Rat = serde_json::from_value(input["rat"].clone()).map_err(|_| invalid())?;
    let entries = input["entries"].as_array().ok_or_else(invalid)?;
    let number = |entry: &Value, name: &str| entry[name].as_u64().ok_or_else(invalid);
    match (input["target"].as_str(), input["mode"].as_str()) {
        (Some("band"), Some("auto")) if entries.is_empty() => Ok(Operation::Bands {
            rat,
            bands: BTreeSet::new(),
        }),
        (Some("band"), Some("band")) if (1..=16).contains(&entries.len()) => {
            let bands = entries
                .iter()
                .map(|entry| {
                    let band = u16::try_from(number(entry, "band")?).map_err(|_| invalid())?;
                    rat.bands()
                        .contains(&band)
                        .then_some(band)
                        .ok_or_else(invalid)
                })
                .collect::<Result<BTreeSet<_>>>()?;
            Ok(Operation::Bands { rat, bands })
        }
        (None, Some("auto")) if entries.is_empty() => Ok(Operation::ClearCell { rat }),
        (None, Some("cell")) if entries.len() == 1 => {
            let entry = &entries[0];
            let arfcn = u32::try_from(number(entry, "arfcn")?).map_err(|_| invalid())?;
            let pci = u16::try_from(number(entry, "pci")?).map_err(|_| invalid())?;
            let band = match rat {
                Rat::Lte => 0,
                Rat::Nr => u16::try_from(number(entry, "band")?)
                    .ok()
                    .filter(|band| rat.bands().contains(band))
                    .ok_or_else(invalid)?,
            };
            if !rat.channel_valid(arfcn) || !rat.pci_valid(pci) {
                return Err(invalid());
            }
            if rat == Rat::Nr && !crate::air6::nr_band_matches(band, arfcn) {
                return Err(invalid());
            }
            Ok(Operation::Cell {
                rat,
                arfcn,
                pci,
                band,
            })
        }
        _ => Err(invalid()),
    }
}

fn mask_bands(mask: &str, rat: Rat) -> Option<BTreeSet<u16>> {
    if mask.len() < if rat == Rat::Lte { 16 } else { 24 }
        || !mask.len().is_multiple_of(8)
        || !mask.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let chunks = (0..mask.len())
        .step_by(8)
        .map(|index| u32::from_str_radix(&mask[index..index + 8], 16).unwrap())
        .collect::<Vec<_>>();
    Some(
        rat.bands()
            .iter()
            .copied()
            .filter(|&band| {
                let bit = usize::from(band - 1);
                chunks[bit / 32] & (1 << (bit % 32)) != 0
            })
            .collect(),
    )
}

struct State {
    lte: BTreeSet<u16>,
    nr: BTreeSet<u16>,
    lte_supported: BTreeSet<u16>,
    nr_supported: BTreeSet<u16>,
    saved: BTreeMap<String, String>,
    revision: String,
    stale: bool,
}

impl State {
    fn parse(output: &str) -> Result<Self> {
        let masks = |prefix| {
            output
                .lines()
                .filter_map(|line| {
                    let (key, val) = line.trim().split_once('=')?;
                    (key.trim_end() == prefix).then_some(val.trim())
                })
                .take(2)
                .collect::<Vec<_>>()
        };
        let lte_masks = masks("lte band info");
        let nr_masks = masks("nr band info");
        let (Some(lte), Some(nr), Some(lte_supported), Some(nr_supported)) = (
            lte_masks.first().and_then(|m| mask_bands(m, Rat::Lte)),
            nr_masks.first().and_then(|m| mask_bands(m, Rat::Nr)),
            lte_masks.get(1).and_then(|m| mask_bands(m, Rat::Lte)),
            nr_masks.get(1).and_then(|m| mask_bands(m, Rat::Nr)),
        ) else {
            return Err(Error::unavailable("模组频段状态"));
        };
        if lte.is_empty()
            || nr.is_empty()
            || !lte.is_subset(&lte_supported)
            || !nr.is_subset(&nr_supported)
        {
            return Err(Error::unavailable("模组频段状态"));
        }
        let mut saved = BTreeMap::new();
        let mut stale = false;
        if let Some((header, rest)) = output.lines().find_map(|line| {
            matches!(line, "SAVED_LOCK_STATE" | "STALE_REQUEST_STATE")
                .then(|| (line, output.split_once(line).unwrap().1))
        }) {
            stale = header == "STALE_REQUEST_STATE";
            for (key, value) in rest.lines().filter_map(|line| line.split_once('=')) {
                if matches!(key, "MODE" | "STATUS" | "RAT" | "ARFCN" | "PCI" | "BAND") {
                    saved.insert(key.into(), value.into());
                }
            }
        }
        let mut revision = DefaultHasher::new();
        (&lte_masks, &nr_masks, &saved, stale).hash(&mut revision);
        Ok(Self {
            lte,
            nr,
            lte_supported,
            nr_supported,
            saved,
            stale,
            revision: format!("{:016x}", revision.finish()),
        })
    }

    fn setting(&self, rat: Rat) -> (&BTreeSet<u16>, &BTreeSet<u16>) {
        match rat {
            Rat::Lte => (&self.lte, &self.lte_supported),
            Rat::Nr => (&self.nr, &self.nr_supported),
        }
    }

    fn cell(&self) -> Option<(Rat, Value, u8)> {
        let value = |key| self.saved.get(key).map(String::as_str);
        if value("MODE") != Some("cell") {
            return None;
        }
        let rat = match value("RAT")? {
            "lte" => Rat::Lte,
            "nr" => Rat::Nr,
            _ => return None,
        };
        let arfcn = value("ARFCN")?
            .parse()
            .ok()
            .filter(|&v| rat.channel_valid(v))?;
        let pci: u16 = value("PCI")?.parse().ok()?;
        let band: u16 = value("BAND")?.parse().ok()?;
        let mut entry = json!({"arfcn":arfcn,"band":band});
        if rat.pci_valid(pci) {
            entry["pci"] = json!(pci);
        } else if pci != 65535 {
            return None;
        }
        Some((rat, entry, if pci == 65535 { 1 } else { 2 }))
    }

    fn view(&self) -> Value {
        let mut band_groups = json!({});
        let mut cells = json!({});
        let cell = self.cell();
        for rat in [Rat::Lte, Rat::Nr] {
            let (active, supported) = self.setting(rat);
            band_groups[rat.key()] = json!({"mode":if active == supported {0} else {3},
                "availableBands":supported, "entries":active.iter().map(|band| json!({"band":band})).collect::<Vec<_>>()});
            cells[rat.key()] = match &cell {
                Some((locked_rat, entry, mode)) if *locked_rat == rat => {
                    json!({"mode":mode,"entries":[entry]})
                }
                _ => json!({"mode":0,"entries":[]}),
            };
        }
        let note = match (
            cell.is_some(),
            self.stale,
            self.saved.get("STATUS").map(String::as_str),
        ) {
            (true, true, _) => "显示的是上次保存的小区配置，重启后尚未验证。可在此解除锁定。",
            (true, false, Some("verified")) => "锁小区显示上次保存并验证的目标。",
            (true, false, _) => "模组已接受锁小区请求，尚未确认驻留。",
            _ => "已读取模组频段配置。小区状态以设备保存的配置为准。",
        };
        json!({"groups":cells,"bandGroups":band_groups,"bandCellExclusive":true,"maxCells":1,"note":note,
        "cellFields":{"LTE":{"bandRequired":false,"scsRequired":false},"NR":{"bandRequired":true,"scsRequired":false}},
        "presets":{"cellRanges":{"NR":crate::air6::nr_channel_presets()}}})
    }

    fn command(&self, op: &Operation) -> Result<Vec<String>> {
        let args = match op {
            Operation::Bands { rat, bands } => {
                let (_, supported) = self.setting(*rat);
                if !bands.is_subset(supported) {
                    return Err(invalid());
                }
                let chosen = if bands.is_empty() { supported } else { bands };
                let (lte, nr) = match rat {
                    Rat::Lte => (chosen, &self.nr),
                    Rat::Nr => (&self.lte, chosen),
                };
                let csv = |bands: &BTreeSet<u16>| {
                    bands
                        .iter()
                        .map(u16::to_string)
                        .collect::<Vec<_>>()
                        .join(",")
                };
                vec!["apply-bands".into(), csv(lte), csv(nr)]
            }
            Operation::Cell {
                rat,
                arfcn,
                pci,
                band,
            } => {
                if *rat == Rat::Nr && !self.nr_supported.contains(band) {
                    return Err(invalid());
                }
                vec![
                    "set-cell".into(),
                    arfcn.to_string(),
                    pci.to_string(),
                    rat.key().to_ascii_lowercase(),
                    band.to_string(),
                ]
            }
            Operation::ClearCell { rat } => {
                if !self.cell().is_some_and(|(current, _, _)| current == *rat) {
                    return Err(changed());
                }
                vec!["clear-cell".into()]
            }
        };
        Ok(args)
    }
}

fn changed() -> Error {
    Error::new("conflict", "模组锁定配置已变化，请刷新后重新确认。")
}

fn busy() -> Error {
    Error::new("LOCK_BUSY", "模组正在处理另一项锁定操作，请稍后重试。")
}

fn invoke(args: &[String]) -> Result<String> {
    invoke_mode(args, false)
}

fn invoke_mode(args: &[String], boot: bool) -> Result<String> {
    let timeout = if args.first().is_some_and(|a| a == "get") {
        "44"
    } else {
        "245"
    };
    let out = Command::new("/usr/bin/timeout")
        .env("SIOS_LOCK_PRE_DIAL", if boot { "1" } else { "0" })
        .args(["-k", "10", timeout, HELPER])
        .args(args)
        .output()
        .map_err(|_| Error::unavailable("模组锁定接口"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if out.status.success() {
        return Ok(stdout.into_owned());
    }
    Err(match out.status.code() {
        Some(75) => busy(),
        Some(70) => Error::new("connection", "蜂窝连接暂未恢复，请检查连接和锁定配置。"),
        Some(124 | 137 | 143) => Error::new("lock_timeout", "模组操作超时，请重新读取锁定配置。"),
        _ if stdout.contains("requested cell not serving") => Error::new(
            "not_serving",
            "模组已接受配置，但尚未驻留目标小区。可刷新状态或解锁。",
        ),
        _ => Error::new("lock_failed", "模组未确认本次配置，请重新读取锁定状态。"),
    })
}

#[derive(Deserialize, Serialize)]
enum Request {
    Status,
    Retain(bool),
    Prepare(Operation),
    Execute {
        op: Operation,
        keep: Option<bool>,
        token: String,
        revision: String,
    },
}

#[derive(Deserialize, Serialize)]
struct Job {
    owner: String,
    timestamp: u64,
    request: Request,
    result: Option<Value>,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn job_path(id: &str) -> Result<PathBuf> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    Ok(Path::new(JOBS).join(id))
}

fn job_error() -> Error {
    Error::unavailable("锁定操作记录")
}

fn load(id: &str) -> Result<Job> {
    let job: Job = serde_json::from_slice(&fs::read(job_path(id)?).map_err(|_| job_error())?)
        .map_err(|_| job_error())?;
    if now().saturating_sub(job.timestamp) > JOB_AGE {
        return Err(job_error());
    }
    Ok(job)
}

fn enqueue(session: &str, request: Request) -> Result<Value> {
    let _ = DirBuilder::new().mode(0o700).create(JOBS);
    let info = fs::symlink_metadata(JOBS).map_err(|_| job_error())?;
    if !info.is_dir() || info.uid() != 0 || info.mode() & 0o777 != 0o700 {
        return Err(job_error());
    }
    let entries = fs::read_dir(JOBS).map_err(|_| job_error())?;
    let mut retained = 0;
    for entry in entries.flatten() {
        if entry.file_name() == "worker.lock" {
            continue;
        }
        if entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age.as_secs() > JOB_AGE)
        {
            let _ = fs::remove_file(entry.path());
        } else {
            retained += 1;
        }
    }
    if retained >= 256 {
        return Err(busy());
    }
    let id: String = crate::air6_cellular::random_bytes::<16>()?
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let path = job_path(&id)?;
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|_| job_error())?;
    serde_json::to_writer(
        file,
        &Job {
            owner: session.into(),
            timestamp: now(),
            request,
            result: None,
        },
    )
    .map_err(|_| job_error())?;
    let child = Command::new(std::env::current_exe().map_err(|_| job_error())?)
        .args(["air6-lock-worker", &id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if child.is_err() {
        let _ = fs::remove_file(path);
        return Err(job_error());
    }
    Ok(json!({"job":id}))
}

pub fn read(session: &str, args: &Value) -> Result<Value> {
    match args["method"].as_str() {
        Some("lock_status") if args["modem"] == "air6" && available() => {
            enqueue(session, Request::Status)
        }
        Some("control_result") => {
            let job = load(crate::string(args, "job")?)?;
            if job.owner != session {
                return Err(Error::session());
            }
            Ok(job.result.unwrap_or_else(|| json!({"state":"pending"})))
        }
        _ => Err(crate::air6::unsupported()),
    }
}

pub fn control(session: &str, args: &Value) -> Result<Value> {
    let input: Value =
        serde_json::from_str(crate::string(args, "payload")?).map_err(|_| invalid())?;
    if input["modem"] != "air6" || !available() {
        return Err(crate::air6::unsupported());
    }
    if args["method"] == "lock_retention" {
        return enqueue(
            session,
            Request::Retain(input["enabled"].as_bool().ok_or_else(invalid)?),
        );
    }
    let op = operation(&input["operation"])?;
    match args["method"].as_str() {
        Some("lock_prepare") => enqueue(session, Request::Prepare(op)),
        Some("lock_execute") => {
            let token = crate::string(&input, "confirmation")?;
            let revision = crate::string(&input, "revision")?;
            job_path(token)?;
            enqueue(
                session,
                Request::Execute {
                    op,
                    keep: match input.get("keepAfterReboot") {
                        Some(v) => Some(v.as_bool().ok_or_else(invalid)?),
                        None => None,
                    },
                    token: token.into(),
                    revision: revision.into(),
                },
            )
        }
        _ => Err(invalid()),
    }
}

fn exclusive() -> Result<fs::File> {
    let gate = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open("/var/run/sios-lock-worker")
        .map_err(|_| job_error())?;
    if unsafe { libc::flock(gate.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(busy());
    }
    Ok(gate)
}

fn run(id: &str, job: &Job) -> Result<Value> {
    let _gate = exclusive()?;
    access(
        &job.owner,
        if matches!(job.request, Request::Status) {
            "panel_read"
        } else {
            "panel_control"
        },
    )?;
    let mut state = State::parse(&invoke(&["get".into()])?)?;
    let policy = retention::load_policy()?;
    state.revision.push(if policy.enabled { '1' } else { '0' });
    match &job.request {
        Request::Status => {
            let mut view = state.view();
            view["restoreTarget"] = json!(policy.kind());
            view["keepAfterReboot"] = json!(policy.enabled);
            view["restoreFailed"] = json!(retention::failed());
            Ok(view)
        }
        Request::Retain(enabled) => {
            let next = retention::Policy::current(*enabled, &state)?;
            next.save()?;
            retention::manual();
            Ok(json!({"keepAfterReboot":next.enabled}))
        }
        Request::Prepare(op) => {
            state.command(op)?;
            let warning = match op {
                Operation::Bands { .. } => "应用时会解除小区锁定，并重新连接蜂窝网络。",
                Operation::Cell { .. } => {
                    "应用时会恢复频段自动选择，并重新连接蜂窝网络。若目标小区不可用，蜂窝网络可能无法连接。"
                }
                Operation::ClearCell { .. } => "解锁会短暂断开蜂窝连接。",
            };
            Ok(json!({"confirmation":id,"revision":state.revision,"warning":warning}))
        }
        Request::Execute {
            op,
            keep,
            token,
            revision,
        } => {
            let prepared = load(token).map_err(|_| changed())?;
            let authorized = prepared.owner == job.owner
                && now().saturating_sub(prepared.timestamp) <= CONFIRM_AGE
                && matches!(&prepared.request, Request::Prepare(previous) if previous == op)
                && prepared
                    .result
                    .as_ref()
                    .is_some_and(|result| result["result"]["revision"] == revision.as_str())
                && *revision == state.revision;
            if !authorized {
                return Err(changed());
            }
            let command = state.command(op)?;
            access(&job.owner, "panel_control")?;
            fs::remove_file(job_path(token)?).map_err(|_| changed())?;
            let next = policy.confirmed(&state, op, *keep);
            retention::manual();
            policy.disarm()?;
            let output = invoke(&command)?;
            let note = match op {
                Operation::Bands { .. }
                    if output.lines().any(|l| l.starts_with("VERIFIED_LTE_MASK="))
                        && output.lines().any(|l| l.starts_with("VERIFIED_NR_MASK=")) =>
                {
                    "频段配置已应用，模组回读一致。"
                }
                Operation::ClearCell { .. }
                    if output.contains("set cell arfcn list lock success!") =>
                {
                    "模组已确认解除小区锁定。"
                }
                Operation::Cell { .. }
                    if output
                        .lines()
                        .any(|l| l.starts_with("VERIFIED_SERVING_ARFCN=")) =>
                {
                    "已确认驻留目标小区。"
                }
                _ => {
                    return Err(Error::new(
                        "verification",
                        "模组未返回可验证的操作结果，请刷新状态。",
                    ));
                }
            };
            next.save()?;
            Ok(json!({"savedVerified":true,"note":note,"keepAfterReboot":next.enabled}))
        }
    }
}

pub fn worker(id: &str) -> Result<()> {
    let mut job = load(id)?;
    if job.result.is_some() {
        return Err(job_error());
    }
    job.result = Some(match run(id, &job) {
        Ok(data) => json!({"state":"done","result":data}),
        Err(err) => json!({"state":"error","error":err}),
    });
    let path = job_path(id)?;
    let pending = path.with_extension("new");
    let data = serde_json::to_vec(&job).map_err(|_| job_error())?;
    fs::write(&pending, data)
        .and_then(|()| fs::rename(pending, path))
        .map_err(|_| job_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    const MASKS: &str = "lte band info = 0808000500000000\nnr band info = 080800d5000001a000007000\n\
        lte band info = 080800d5000007a0\nnr band info = 080800d5000001a000007000\n";

    #[test]
    fn status_uses_live_masks_and_saved_cell_and_keeps_the_other_rat() {
        let state = State::parse(MASKS).unwrap();
        let view = state.view();
        assert_eq!(view["bandGroups"]["LTE"]["mode"], 3);
        assert_eq!(view["bandGroups"]["NR"]["mode"], 0);
        assert_eq!(view["groups"]["NR"]["mode"], 0);
        let op =
            operation(&json!({"rat":"NR","target":"band","mode":"band","entries":[{"band":78}]}))
                .unwrap();
        assert_eq!(
            state.command(&op).unwrap(),
            ["apply-bands", "1,3,20,28", "78"]
        );
        let saved = State::parse(
            &(MASKS.to_owned()
                + "STALE_REQUEST_STATE\nMODE=cell\nRAT=nr\nARFCN=627264\nPCI=488\nBAND=78\n"),
        )
        .unwrap();
        assert_eq!(saved.view()["groups"]["NR"]["entries"][0]["pci"], 488);
        assert_eq!(
            saved
                .command(&Operation::ClearCell { rat: Rat::Nr })
                .unwrap(),
            ["clear-cell"]
        );
    }

    #[test]
    fn rejects_invalid_lock_commands_and_supports_pci_zero() {
        let input = |channel, pci, band| json!({"rat":"NR","mode":"cell","entries":[{"arfcn":channel,"pci":pci,"band":band}]});
        assert!(operation(&input(633984, 0, 78)).is_ok());
        assert!(operation(&input(633984, 1008, 78)).is_err());
        assert!(operation(&input(690000, 505, 78)).is_err());
        assert!(operation(&input(633984, 505, 260)).is_err());
        assert!(State::parse("lte band info = 0000\n").is_err());
    }
}
