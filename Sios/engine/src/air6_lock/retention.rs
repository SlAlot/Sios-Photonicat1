use super::*;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
const POLICY: &str = "/etc/modem5g-lock.state";
const ONCE: &str = "/var/run/sios-lock-boot";
const FALLBACK: &str = "/var/run/sios-lock-fallback";

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Default)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    pub enabled: bool,
    target: Option<Target>,
    reset: bool,
    #[serde(default)]
    explicit_release: bool,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Target {
    Cell {
        rat: Rat,
        arfcn: u32,
        pci: u16,
        band: u16,
    },
    Bands {
        lte: BTreeSet<u16>,
        nr: BTreeSet<u16>,
    },
}
impl Target {
    fn command(&self, state: &State) -> Result<Vec<String>> {
        match self {
            Self::Cell {
                rat,
                arfcn,
                pci,
                band,
            } => {
                let op = operation(
                    &json!({"rat":rat,"mode":"cell","entries":[{"arfcn":arfcn,"pci":pci,"band":band}]}),
                )?;
                state.command(&op)
            }
            Self::Bands { lte, nr } => {
                if lte.is_empty()
                    || nr.is_empty()
                    || !lte.is_subset(&state.lte_supported)
                    || !nr.is_subset(&state.nr_supported)
                {
                    return Err(invalid());
                }
                let csv =
                    |b: &BTreeSet<u16>| b.iter().map(u16::to_string).collect::<Vec<_>>().join(",");
                Ok(vec!["apply-bands".into(), csv(lte), csv(nr)])
            }
        }
    }
}
fn storage() -> Error {
    Error::new(
        "lock_storage",
        "无法保存重启锁定设置，请检查存储空间并重新读取。",
    )
}
fn parse(data: &str) -> Policy {
    // Legacy helper status and invalid settings never authorize radio writes.
    let Ok(policy) = serde_json::from_str::<Policy>(data) else {
        return Policy::default();
    };
    match (policy.enabled, policy.reset, policy.target.as_ref(), policy.explicit_release) {
        (true, false, Some(_), false) | (false, true, None, true) => policy,
        _ => Policy::default(),
    }
}
pub(super) fn load_policy() -> Result<Policy> {
    match fs::read_to_string(POLICY) {
        Ok(data) => Ok(parse(&data)),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData) => {
            Ok(Policy::default())
        }
        Err(_) => Err(storage()),
    }
}
impl Policy {
    pub(super) fn save(&self) -> Result<()> {
        if self == &Policy::default() {
            return match fs::remove_file(POLICY) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(storage()),
            };
        }
        let data = serde_json::to_vec(self).map_err(|_| storage())?;
        if fs::read(POLICY).ok().as_ref() == Some(&data) {
            return Ok(());
        }
        let tmp = format!("{POLICY}.next");
        let mut f = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .map_err(|_| storage())?;
        f.write_all(&data)
            .and_then(|_| f.sync_all())
            .and_then(|_| fs::rename(tmp, POLICY))
            .map_err(|_| storage())
    }
    fn chosen(enabled: bool, target: Option<Target>) -> Self {
        Self {
            enabled,
            reset: !enabled && target.is_some(),
            explicit_release: !enabled && target.is_some(),
            target: if enabled { target } else { None },
        }
    }
    pub(super) fn current(enabled: bool, state: &State) -> Result<Self> {
        if !state.stale && state.saved.get("MODE").is_some_and(|v| v == "cell") {
            if !enabled {
                return Ok(Self {
                    reset: true,
                    explicit_release: true,
                    ..Self::default()
                });
            }
            if state.saved.get("STATUS").is_none_or(|s| s != "verified") {
                return Err(Error::new(
                    "unverified",
                    "小区尚未验证，请重新锁定后再勾选。",
                ));
            }
            let (rat, e, _) = state.cell().ok_or_else(invalid)?;
            let target = Target::Cell {
                rat,
                arfcn: e["arfcn"].as_u64().ok_or_else(invalid)? as u32,
                pci: e["pci"].as_u64().ok_or_else(invalid)? as u16,
                band: e["band"].as_u64().unwrap_or_default() as u16,
            };
            target.command(state)?;
            return Ok(Self::chosen(true, Some(target)));
        }
        Ok(Self::bands(
            enabled,
            state,
            state.lte.clone(),
            state.nr.clone(),
        ))
    }
    fn bands(enabled: bool, s: &State, lte: BTreeSet<u16>, nr: BTreeSet<u16>) -> Self {
        let restricted = lte != s.lte_supported || nr != s.nr_supported;
        Self::chosen(enabled, restricted.then_some(Target::Bands { lte, nr }))
    }
    pub(super) fn kind(&self) -> Option<&'static str> {
        match &self.target {
            Some(Target::Cell { .. }) if self.enabled => Some("cell"),
            Some(Target::Bands { .. }) if self.enabled => Some("band"),
            _ => None,
        }
    }
    pub(super) fn confirmed(&self, state: &State, op: &Operation, keep: Option<bool>) -> Self {
        let mut next = self.after(state, op);
        if let Some(enabled) = keep {
            next = Self {
                enabled,
                ..Self::default()
            }
            .after(state, op);
        }
        if next.target.is_none() {
            next.enabled = false;
        }
        next
    }
    pub(super) fn after(&self, state: &State, op: &Operation) -> Self {
        match op {
            Operation::ClearCell { .. } => Self::chosen(self.enabled, None),
            Operation::Cell {
                rat,
                arfcn,
                pci,
                band,
            } => Self::chosen(
                self.enabled,
                Some(Target::Cell {
                    rat: *rat,
                    arfcn: *arfcn,
                    pci: *pci,
                    band: *band,
                }),
            ),
            Operation::Bands { rat, bands } => {
                let selected = if bands.is_empty() {
                    state.setting(*rat).1
                } else {
                    bands
                };
                let (lte, nr) = match rat {
                    Rat::Lte => (selected, &state.nr),
                    Rat::Nr => (&state.lte, selected),
                };
                Self::bands(self.enabled, state, lte.clone(), nr.clone())
            }
        }
    }
    pub(super) fn disarm(&self) -> Result<()> {
        // An interrupted request must not replay the old selection or schedule a reset.
        Self::default().save()
    }
}
pub(super) fn manual() {
    let _ = fs::write(ONCE, b"manual");
    let _ = fs::remove_file(FALLBACK);
}
pub(super) fn failed() -> bool {
    Path::new(FALLBACK).exists()
}

fn restore(policy: &Policy, call: impl Fn(&[String]) -> Result<String>) -> Result<bool> {
    if policy.explicit_release && policy.reset && !policy.enabled && policy.target.is_none() {
        call(&["boot-auto".into()])?;
        return Ok(true);
    }
    let Some(target) = policy.target.as_ref().filter(|_| policy.kind().is_some()) else {
        return Ok(true);
    };
    // A query or validation failure has not touched the modem. Do not set
    // default bands in that case. Only a failed write may need recovery.
    let command = match call(&["get".into()])
        .and_then(|output| State::parse(&output))
        .and_then(|state| target.command(&state))
    {
        Ok(command) => command,
        Err(_) => return Ok(false),
    };
    let verified = call(&command).is_ok_and(|output| match target {
        Target::Cell { arfcn, pci, .. } => {
            output.lines().any(|l| l == format!("VERIFIED_SERVING_ARFCN={arfcn}"))
                && output.lines().any(|l| l == format!("VERIFIED_SERVING_PCI={pci}"))
        }
        Target::Bands { .. } => {
            output.contains("VERIFIED_LTE_MASK=") && output.contains("VERIFIED_NR_MASK=")
        }
    });
    if verified {
        return Ok(true);
    }
    call(&["boot-auto".into()])?;
    Ok(false)
}

pub fn boot() -> Result<()> {
    if !crate::air6::firmware() || !available() || !Path::new(POLICY).exists() {
        return Ok(());
    }
    let _gate = exclusive()?;
    let policy = load_policy()?;
    if policy == Policy::default() {
        return Ok(());
    }
    let _once = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(ONCE)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(_) => return Err(storage()),
    };
    let result = restore(&policy, |args| invoke_mode(args, true));
    if !matches!(result, Ok(true)) {
        let _ = fs::write(FALLBACK, b"1");
    }
    if policy.explicit_release && matches!(result, Ok(true)) {
        Policy::default().save()?;
    }
    result.map(|_| ())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    const MASKS: &str = "lte band info = 0808000500000000\nnr band info = 080800d5000001a000007000\nlte band info = 080800d5000007a0\nnr band info = 080800d5000001a000007000\n";
    #[test]
    fn legacy_or_invalid_settings_leave_modem_untouched() {
        for data in [
            "MODE=bands\nSTATUS=verified\nLTE=1,3\nNR=78\n",
            "MODE=cell\nSTATUS=verified\nRAT=nr\nARFCN=633984\nPCI=0\nBAND=78\n",
            "invalid",
            r#"{"enabled":false,"target":null,"reset":true}"#,
            r#"{"enabled":true,"target":null,"reset":true}"#,
            r#"{"enabled":false,"target":{"Bands":{"lte":[1],"nr":[78]}},"reset":false}"#,
        ] {
            assert_eq!(parse(data), Policy::default());
            assert!(simulate(&parse(data), "").1.is_empty());
        }
    }
    #[test]
    fn checkbox_only_changes_confirmed_target() {
        let state = State::parse(MASKS).unwrap();
        let saved = Policy::default().confirmed(&state, &target(), Some(true));
        assert_eq!(saved.kind(), Some("cell"));
        assert_eq!(saved.confirmed(&state, &target(), Some(false)).kind(), None);
        assert_eq!(saved.kind(), Some("cell"));
    }
    fn target() -> Operation {
        Operation::Cell {
            rat: Rat::Nr,
            arfcn: 633984,
            pci: 0,
            band: 78,
        }
    }
    fn simulate(p: &Policy, response: &str) -> (bool, Vec<Vec<String>>) {
        let log = RefCell::new(vec![]);
        let ok = restore(p, |args| {
            log.borrow_mut().push(args.to_vec());
            Ok(match args[0].as_str() {
                "get" => MASKS,
                "boot-auto" => "",
                _ => response,
            }
            .into())
        })
        .unwrap();
        (ok, log.into_inner())
    }
    #[test]
    fn no_opt_in_never_restores_a_target() {
        let state = State::parse(MASKS).unwrap();
        assert!(simulate(&Policy::default(), "").1.is_empty());
        let off = Policy::default().after(&state, &target());
        assert!(!off.enabled && off.reset && off.target.is_none());
        assert!(!serde_json::to_string(&off).unwrap().contains("633984"));
        assert!(off.explicit_release);
        assert_eq!(simulate(&off, "").1, vec![vec!["boot-auto"]]);
        assert_eq!(parse(&serde_json::to_string(&off).unwrap()), off);
    }
    #[test]
    fn verified_cell_and_fallback() {
        let state = State::parse(MASKS).unwrap();
        let p = Policy::chosen(true, None).after(&state, &target());
        let roundtrip = parse(
            r#"{"enabled":true,"target":{"Cell":{"rat":"NR","arfcn":633984,"pci":0,"band":78}},"reset":false}"#,
        );
        assert_eq!(roundtrip, p);
        let (ok, log) = simulate(
            &roundtrip,
            "VERIFIED_SERVING_ARFCN=633984\nVERIFIED_SERVING_PCI=0",
        );
        assert!(ok);
        assert_eq!(log[1], ["set-cell", "633984", "0", "nr", "78"]);
        let (ok, log) = simulate(&p, "VERIFIED_SERVING_ARFCN=630000\nVERIFIED_SERVING_PCI=1");
        assert!(!ok);
        assert_eq!(log.last().unwrap(), &["boot-auto"]);
        let clear = p.after(&state, &Operation::ClearCell { rat: Rat::Nr });
        assert!(clear.enabled && simulate(&clear, "").1.is_empty());
    }
    #[test]
    fn preserve_other_rat_and_clear_final_band() {
        let state = State::parse(MASKS).unwrap();
        let enabled = Policy::current(true, &state).unwrap();
        let p = enabled.after(
            &state,
            &Operation::Bands {
                rat: Rat::Nr,
                bands: BTreeSet::from([78]),
            },
        );
        let (ok, log) = simulate(&p, "VERIFIED_LTE_MASK=test\nVERIFIED_NR_MASK=test");
        assert!(ok);
        assert_eq!(log[1][0], "apply-bands");
        assert_eq!(log[1][2], "78");
        assert_eq!(
            log[1][1],
            state
                .lte
                .iter()
                .map(u16::to_string)
                .collect::<Vec<_>>()
                .join(",")
        );
        let clear = enabled.after(
            &state,
            &Operation::Bands {
                rat: Rat::Lte,
                bands: BTreeSet::new(),
            },
        );
        assert!(clear.target.is_none());
        let invalid = enabled.after(
            &state,
            &Operation::Bands {
                rat: Rat::Nr,
                bands: BTreeSet::from([999]),
            },
        );
        assert_eq!(
            simulate(&invalid, "").1,
            vec![vec!["get"]]
        );

        let n1 = enabled.after(
            &state,
            &Operation::Bands { rat: Rat::Nr, bands: BTreeSet::from([1]) },
        );
        let (ok, log) = simulate(&n1, "VERIFIED_LTE_MASK=test\nVERIFIED_NR_MASK=test");
        assert!(ok);
        assert_eq!(log.len(), 2);
        assert_eq!(log[1][2], "1");
    }
    #[test]
    fn unreadable_modem_state_never_causes_a_reset() {
        let state = State::parse(MASKS).unwrap();
        let policy = Policy::default().confirmed(&state, &target(), Some(true));
        let log = RefCell::new(Vec::new());
        let result = restore(&policy, |args| {
            log.borrow_mut().push(args.to_vec());
            Err(invalid())
        });
        assert!(!result.unwrap());
        assert_eq!(log.into_inner(), vec![vec!["get"]]);
    }
    #[test]
    fn accepted_only_cell_cannot_be_enabled() {
        let state=State::parse(&format!("{MASKS}SAVED_LOCK_STATE\nMODE=cell\nSTATUS=accepted\nRAT=nr\nARFCN=633984\nPCI=0\nBAND=78")).unwrap();
        assert!(Policy::current(true, &state).is_err());
        assert!(Policy::current(false, &state).unwrap().reset);
    }
}
