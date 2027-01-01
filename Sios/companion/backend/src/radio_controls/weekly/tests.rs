#![allow(clippy::unwrap_used)]
use super::*;
use std::cell::Cell;
use std::collections::BTreeSet;

thread_local! {static CLOCK:Cell<&'static str>=const{Cell::new("2026-12-27 7 20:10")};}
fn clock() -> Option<Slot> {
    CLOCK.with(|c| Slot::parse(c.get()))
}
const START: &str = "2026-12-27 7 22:00";
const CLEAR: &str = "2026-12-28 1 07:00";
#[derive(Default)]
struct Lab {
    db: Mutex<Option<Vec<u8>>>,
    row: Mutex<Value>,
    bands: Mutex<BTreeMap<String, String>>,
    cell: Mutex<String>,
    writes: Mutex<Vec<String>>,
    forbid_query: AtomicBool,
    pending: AtomicBool,
    offline: AtomicBool,
    uci: Mutex<Option<Value>>,
    unknown: AtomicBool,
    fail_store: AtomicBool,
}
impl HostIo for Lab {
    fn load(&self, name: &str) -> Result<Option<Vec<u8>>> {
        assert_eq!(name, FILE);
        Ok(self.db.lock().unwrap().clone())
    }
    fn save(&self, name: &str, raw: &[u8]) -> Result<()> {
        assert_eq!(name, FILE);
        if self.fail_store.load(Ordering::Acquire) {
            return Err(storage());
        }
        *self.db.lock().unwrap() = Some(raw.into());
        Ok(())
    }
    fn wifi(&self, _: &Value, _: &[Value]) -> Result<()> {
        panic!()
    }
    fn guard(&self, _: &Value, _: &BTreeSet<String>, _: bool) -> Result<()> {
        panic!()
    }
    fn clear_guard(&self) -> Result<()> {
        panic!()
    }
    fn snapshot(&self) -> Result<Value> {
        panic!()
    }
}
impl Bus for Lab {
    fn call(&self, obj: &str, method: &str, _: Value, _: Duration) -> Result<Value> {
        match (obj, method) {
            ("uci", "get") => Ok(self.uci.lock().unwrap().clone().unwrap_or_else(
                || json!({"values":{"cell":{"modem_config":"slot","proto":"dhcp"}}}),
            )),
            ("network.interface", "dump") => Ok(
                json!({"interface":[{"interface":"cell","up":!self.offline.load(Ordering::Acquire),"pending":self.pending.load(Ordering::Acquire)}]}),
            ),
            _ => panic!("unexpected network control {obj} {method}"),
        }
    }
}
impl Source for Lab {
    fn modems(&self) -> Result<Vec<Value>> {
        Ok(vec![self.row.lock().unwrap().clone()])
    }
    fn query(&self, _: &str, cmd: &str, _: &str, model: &str) -> Result<String> {
        assert!(
            !self.forbid_query.load(Ordering::Acquire),
            "backup must not send AT"
        );
        if model == "mt5700m-cn" {
            let mut cell = self.cell.lock().unwrap();
            match cmd {
                "AT^LTEFREQLOCK?" => return Ok("^LTEFREQLOCK: 0\nOK".into()),
                "AT^NRFREQLOCK?" => {
                    return Ok(format!(
                        "^NRFREQLOCK: {}\nOK",
                        if cell.is_empty() { "0" } else { cell.as_str() }
                    ));
                }
                "AT^NRFREQLOCK=0" => cell.clear(),
                "AT^NRFREQLOCK=3,1,1,\"78\"" => *cell = "3\n1,1\n78".into(),
                "AT^NRFREQLOCK=2,0,1,\"78\",\"633984\",\"1\",\"0\"" => {
                    *cell = "2\n0,1\n78,633984,1,0".into()
                }
                _ => panic!("unexpected radio write: {cmd}"),
            }
            self.writes.lock().unwrap().push(cmd.into());
            return Ok("OK".into());
        }
        for rat in ["NR", "LTE"] {
            let q = crate::lock_protocol::query(model, rat);
            if cmd == q {
                let key = q.split_once('=').unwrap().1;
                let cell = self.cell.lock().unwrap();
                let value = if rat == "NR" && !cell.is_empty() {
                    cell.as_str()
                } else {
                    "0"
                };
                return Ok(format!("+QNWLOCK: {key},{value}\nOK"));
            }
            if let Some(s) = cmd.strip_prefix(&(q + ",")) {
                self.writes.lock().unwrap().push(cmd.into());
                if self.unknown.load(Ordering::Acquire) {
                    return Err(busy());
                }
                *self.cell.lock().unwrap() = s.to_string();
                return Ok("OK".into());
            }
        }
        for (q, values) in self.bands.lock().unwrap().iter_mut() {
            if cmd == q {
                let key = q.split_once('=').unwrap().1;
                return Ok(format!("+QNWPREFCFG: {key},{values}\nOK"));
            }
            if let Some(new) = cmd.strip_prefix(&(q.clone() + ",")) {
                self.writes.lock().unwrap().push(cmd.into());
                *values = new.to_string();
                return Ok("OK".into());
            }
        }
        panic!("unexpected modem command")
    }
}
fn worker(dev: &Arc<Lab>) -> Scheduler {
    let radio = Arc::new(RadioControls::new(
        dev.clone(),
        Arc::new(Mutex::new(Security::default())),
        Arc::new(AtomicBool::new(true)),
        Instant::now(),
    ));
    let mut worker = Scheduler::new(radio, dev.clone(), dev.clone());
    Arc::get_mut(&mut worker).unwrap().clock = clock;
    Arc::try_unwrap(worker).ok().unwrap()
}
fn lab(model: &str) -> (Arc<Lab>, Scheduler) {
    CLOCK.set("2026-12-27 7 20:10");
    let dev = Arc::new(Lab::default());
    *dev.row.lock().unwrap() = json!({"id":"slot","model":model,"instance":"first","shared":true,"port":"/dev/testmodem","discoveredBy":"qmodem-config"});
    let presets = controls::presets(model);
    for (rat, q) in crate::band_locks::planes(model)
        .iter()
        .zip(crate::band_locks::queries(model))
    {
        let bands = presets[if *rat == "NR_NSA" { "NRNSA" } else { rat }]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(":");
        dev.bands.lock().unwrap().insert(q, bands);
    }
    let w = worker(&dev);
    (dev, w)
}
fn payload(op: Value) -> Value {
    json!({"modem":"slot","previous":[],"rules":[{"days":"67","enabled":true,"time":"22:00","operation":op},
        {"days":"17","enabled":true,"time":"07:00","operation":{"mode":"automatic"}}]})
}
fn band() -> Value {
    json!({"mode":"band","target":"band","rat":"NR","entries":[{"band":78}]})
}
fn cell() -> Value {
    json!({"mode":"cell","rat":"NR","entries":[{"band":78,"arfcn":633984,"pci":0,"scsType":1}]})
}

#[test]
fn verified_band_and_cell_then_automatic_across_midnight() {
    for model in ["rm520n-gl", "rm550v-gl", "mt5700m-cn"] {
        for op in [band(), cell()] {
            let (dev, w) = lab(model);
            let req = payload(op.clone());
            assert_eq!(w.read("slot", true).unwrap()["lockSchedule"], json!([]));
            w.save(&req).unwrap();
            assert!(dev.writes.lock().unwrap().is_empty());
            assert_eq!(w.save(&req).unwrap_err().code, "LOCK_PLAN_CHANGED");
            let w = worker(&dev);
            assert_eq!(w.read("slot", false).unwrap()["lockSchedule"], req["rules"]);
            CLOCK.set(START);
            w.tick().unwrap();
            w.tick().unwrap();
            let state = w.read("slot", true).unwrap();
            assert_eq!(
                state["lockScheduleResult"]["status"], "配置回读一致",
                "{model} {op}"
            );
            assert_eq!(dev.writes.lock().unwrap().len(), 1);
            worker(&dev).tick().unwrap();
            assert_eq!(dev.writes.lock().unwrap().len(), 1);
            dev.offline.store(true, Ordering::Release);
            CLOCK.set(CLEAR);
            w.tick().unwrap();
            let after = w.read("slot", true).unwrap();
            assert_eq!(after["lockScheduleResult"]["status"], "配置回读一致");
            assert_eq!(after["groups"]["NR"]["mode"], 0);
            assert_eq!(after["bandGroups"]["NR"]["mode"], 0);
            assert_eq!(dev.writes.lock().unwrap().len(), 2);
        }
    }
}
#[test]
fn invalid_conflict_disabled_and_missed_never_write() {
    let (d, w) = lab("rm520n-gl");
    let mut req = payload(cell());
    req["rules"][1] = req["rules"][0].clone();
    assert!(w.save(&req).is_err());
    for (k, v) in [("pci", 1008), ("arfcn", 1), ("scsType", 11), ("band", 1)] {
        let mut req = payload(cell());
        req["rules"][0]["operation"]["entries"][0][k] = json!(v);
        assert!(w.save(&req).is_err());
    }
    let mut req = payload(band());
    req["rules"][0]["enabled"] = json!(false);
    w.save(&req).unwrap();
    CLOCK.set(START);
    w.tick().unwrap();
    let next = payload(cell());
    w.save(&json!({"modem":"slot","previous":req["rules"],"rules":next["rules"]}))
        .unwrap();
    w.tick().unwrap();
    CLOCK.set("2026-12-27 7 22:01");
    w.tick().unwrap();
    w.save(&json!({"modem":"slot","previous":next["rules"],"rules":[]}))
        .unwrap();
    assert_eq!(w.read("slot", true).unwrap()["lockSchedule"], json!([]));
    assert!(d.writes.lock().unwrap().is_empty());
}
#[test]
fn pending_redial_unknown_write_failed_storage_and_replacement() {
    for case in [
        "pending",
        "down",
        "busy",
        "other",
        "changing",
        "read_only",
        "store",
        "timeout",
    ] {
        let (d, w) = lab("rm520n-gl");
        w.save(&payload(cell())).unwrap();
        let _manual = if case == "busy" {
            Some(w.radio.gate.lock().unwrap())
        } else {
            None
        };
        match case {
            "pending" => d.pending.store(true, Ordering::Release),
            "down" => d.offline.store(true, Ordering::Release),
            "other" => d.row.lock().unwrap()["model"] = json!("rm550v-gl"),
            "changing" => d.row.lock().unwrap()["sampleChanging"] = json!(true),
            "read_only" => d.row.lock().unwrap()["controlReadOnly"] = json!(true),
            "store" => d.fail_store.store(true, Ordering::Release),
            "timeout" => d.unknown.store(true, Ordering::Release),
            _ => {}
        }
        CLOCK.set(START);
        for _ in 0..2 {
            assert_eq!(w.tick().is_err(), case == "store");
        }
        assert_eq!(
            d.writes.lock().unwrap().len(),
            usize::from(case == "timeout"),
            "{case}"
        );
    }
}

#[test]
fn grants_job_ownership_and_readback() {
    struct Permit(&'static str);
    impl Bus for Permit {
        fn call(&self, o: &str, m: &str, a: Value, _: Duration) -> Result<Value> {
            assert_eq!((o, m), ("session", "access"));
            Ok(json!({"access":a["function"]!=self.0}))
        }
    }
    let token = "a".repeat(32);
    let req = payload(band());
    let args = json!({"ubus_rpc_session":token,"payload":req.to_string()});
    let method = "lock_schedule_save";
    for missing in [
        "cellular",
        "panel_read",
        "panel_control",
        "lock_status",
        "lock_execute",
        "control_result",
        method,
    ] {
        assert_eq!(
            crate::rpc::authorize(&Permit(missing), method, &args)
                .unwrap_err()
                .code,
            "METHOD_DENIED"
        );
    }
    crate::rpc::authorize(&Permit(""), method, &args).unwrap();
    let (dev, w) = lab("rm520n-gl");
    let svc = crate::service::NativeService::integrated(
        dev.clone(),
        crate::sampler::Sampler::new(dev.clone()),
        dev.clone(),
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        svc.local(method, args.clone()).unwrap_err().code,
        "FEATURE_NOT_READY"
    );
    assert!(svc.weekly.set(Arc::new(w)).is_ok());
    let poll = |job: Value| {
        assert!(job["job"].is_string());
        assert!(
            svc.local(
                "control_result",
                json!({"ubus_rpc_session":"b".repeat(32),"job":job["job"]})
            )
            .is_err()
        );
        for _ in 0..200 {
            let r = svc
                .local(
                    "control_result",
                    json!({"ubus_rpc_session":token,"job":job["job"]}),
                )
                .unwrap();
            if r["state"] != "pending" {
                assert_eq!(r["state"], "done", "{r}");
                return r["result"].clone();
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("job did not complete")
    };
    assert_eq!(poll(svc.local(method, args).unwrap())["saved"], true);
    let status = svc
        .local(
            "lock_status",
            json!({"ubus_rpc_session":token,"includeSchedule":true,"modem":"slot"}),
        )
        .unwrap();
    assert_eq!(poll(status)["lockSchedule"], req["rules"]);
    assert!(dev.writes.lock().unwrap().is_empty());
}

#[test]
fn identical_observed_target_does_not_rewrite() {
    for op in [band(), cell()] {
        let (dev, w) = lab("rm520n-gl");
        w.save(&payload(op)).unwrap();
        CLOCK.set(START);
        w.tick().unwrap();
        CLOCK.set("2027-01-03 7 22:00");
        w.tick().unwrap();
        assert_eq!(dev.writes.lock().unwrap().len(), 1);
        assert_eq!(
            w.read("slot", true).unwrap()["lockScheduleResult"]["status"],
            "配置回读一致"
        );
    }
}

#[test]
fn require_unambiguous_qmodem_owned_data_interface() {
    let (dev, w) = lab("rm520n-gl");
    let row = dev.row.lock().unwrap().clone();
    for (config, ok) in [
        (
            json!({"cell":{"modem_config":"slot","proto":"dhcpv6"}}),
            true,
        ),
        (
            json!({"cell":{"modem_config":"slot","proto":"qmodem_runtime"},"extra":{"modem_config":"slot","proto":"dhcpv6"}}),
            true,
        ),
        (
            json!({"cell":{"modem_config":"slot","proto":"static","defaultroute":"1"}}),
            true,
        ),
        (
            json!({"cell":{"modem_config":"slot","proto":"static","defaultroute":"0"}}),
            false,
        ),
        (
            json!({"cell":{"modem_config":"foreign","proto":"dhcp"}}),
            false,
        ),
        (
            json!({"cell":{"modem_config":"slot","proto":"none"}}),
            false,
        ),
        (
            json!({"cell":{"modem_config":"slot","proto":"dhcp"},"extra":{"modem_config":"slot","proto":"dhcp"}}),
            false,
        ),
    ] {
        *dev.uci.lock().unwrap() = Some(json!({"values":config}));
        assert_eq!(w.idle(&row, false).is_ok(), ok);
    }
}

// Run under unshare -Ur. Only temporary test files and a fake modem are used.
#[test]
#[ignore = "requires isolated UID 0 for NativeHost private file permissions"]
fn weekly_private_backup_roundtrip() {
    use crate::private_store::PrivateStore;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    let (dev, mut w) = lab("rm520n-gl");
    let root = std::env::temp_dir().join(format!("weekly-backup-{}", std::process::id()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let path = root.join(FILE);
    let store =
        || crate::native_host::NativeHost::new(dev.clone(), PrivateStore::open(&root).unwrap());
    w.io = store();
    let req = payload(cell());
    w.save(&req).unwrap();
    CLOCK.set(START);
    w.tick().unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let copy = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(w.read("slot", true).unwrap()["lockSchedule"], json!([]));
    let mut restored = worker(&dev);
    restored.io = store();
    restored.io.save(FILE, &copy).unwrap();
    restored.tick().unwrap();
    assert_eq!(dev.writes.lock().unwrap().len(), 1);
    assert_eq!(
        restored.read("slot", true).unwrap()["lockSchedule"],
        req["rules"]
    );
    // Repeat via the settings API, without copying the native private file.
    dev.forbid_query.store(true, Ordering::Release);
    let snapshot = json!({"action":"snapshot"});
    let rules = restored.archive(&snapshot).unwrap();
    fs::remove_file(&path).unwrap();
    let import = json!({"action":"restore","rules":rules,"previous":{}});
    assert_eq!(restored.archive(&import).unwrap(), rules);
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut restarted = worker(&dev);
    restarted.io = store();
    assert_eq!(restarted.archive(&snapshot).unwrap(), rules);
    restarted.tick().unwrap();
    assert_eq!(dev.writes.lock().unwrap().len(), 1);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(restored.load().is_err());
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&root).unwrap();
}

#[test]
fn settings_archive_roundtrip_is_passive_and_skips_current_minute() {
    assert!(crate::rpc::methods().get("weekly_archive").is_none());
    for model in ["rm550v-gl", "rm520n-gl", "mt5700m-cn"] {
        for op in [band(), cell()] {
            let (dev, w) = lab(model);
            let mut req = payload(op);
            req["rules"][1]["enabled"] = json!(false);
            w.save(&req).unwrap();
            let id = target(&dev.row.lock().unwrap()).unwrap();
            let snapshot = json!({"action":"snapshot"});
            dev.forbid_query.store(true, Ordering::Release);
            let saved = w.archive(&snapshot).unwrap();
            assert_eq!(saved, json!({id.clone():req["rules"]}));
            let archive = serde_json::to_string(&saved).unwrap();
            for private in ["watermark", "status", "result", "testmodem", "slot", model] {
                assert!(!archive.contains(private));
            }
            // Restore an exported configuration over a new, empty store.
            *dev.db.lock().unwrap() = None;
            CLOCK.set(START);
            let check = json!({"action":"check","rules":saved});
            assert_eq!(w.archive(&check).unwrap(), saved);
            assert!(dev.db.lock().unwrap().is_none());
            let restore = json!({"action":"restore","rules":saved,"previous":{}});
            assert_eq!(w.archive(&restore).unwrap(), saved);
            assert_eq!(w.archive(&restore).unwrap_err().code, "LOCK_PLAN_CHANGED");
            let w = worker(&dev);
            assert_eq!(w.archive(&snapshot).unwrap(), saved);
            w.tick().unwrap();
            assert!(dev.writes.lock().unwrap().is_empty());
            assert_eq!(w.load().unwrap()[&id].watermark, START);
            dev.forbid_query.store(false, Ordering::Release);
            CLOCK.set("2027-01-03 7 22:00");
            w.tick().unwrap();
            assert_eq!(dev.writes.lock().unwrap().len(), 1);
            assert_eq!(w.archive(&snapshot).unwrap(), saved);
            CLOCK.set("2027-01-04 1 07:00");
            w.tick().unwrap();
            assert_eq!(dev.writes.lock().unwrap().len(), 1);
        }
    }
}

#[test]
fn settings_archive_rejects_invalid_foreign_and_busy_without_partial_changes() {
    let (dev, w) = lab("rm520n-gl");
    let id = target(&dev.row.lock().unwrap()).unwrap();
    w.save(&payload(cell())).unwrap();
    dev.forbid_query.store(true, Ordering::Release);
    let before = dev.db.lock().unwrap().clone();
    let previous = w.archive(&json!({"action":"snapshot"})).unwrap();
    let mut request = json!({"action":"restore","previous":previous,"rules":{id.clone():payload(band())["rules"]}});
    for bad in [
        "target",
        "empty",
        "foreign",
        "conflict",
        "extra",
        "unsupported",
        "limit",
        "store",
        "busy",
        "changed",
        "stale",
        "off",
    ] {
        let mut req = request.clone();
        let mut guard = None;
        match bad {
            "empty" => req["rules"][&id] = json!([]),
            "foreign" => req["rules"]["f".repeat(64)] = payload(band())["rules"].clone(),
            "target" => {
                req["rules"][&id][0]["operation"] = json!({"mode":"cell","rat":"NR","entries":[{"band":28,"arfcn":633984,"pci":0,"scsType":1}]})
            }
            "conflict" => req["rules"][&id][1] = req["rules"][&id][0].clone(),
            "extra" => req["rules"][&id][0]["result"] = json!("forged"),
            "unsupported" => req["rules"][&id][0]["operation"]["entries"][0]["band"] = json!(999),
            "limit" => req["rules"][&id] = json!(vec![req["rules"][&id][0].clone(); 17]),
            "store" => dev.fail_store.store(true, Ordering::Release),
            "busy" => guard = Some(w.radio.gate.lock().unwrap()),
            "changed" => dev.row.lock().unwrap()["port"] = json!("/dev/other"),
            "stale" => req["previous"] = json!({}),
            "off" => dev.row.lock().unwrap()["controlReadOnly"] = json!(true),
            _ => unreachable!(),
        }
        assert!(w.archive(&req).is_err(), "{bad}");
        drop(guard);
        dev.fail_store.store(false, Ordering::Release);
        dev.row.lock().unwrap()["port"] = json!("/dev/testmodem");
        dev.row.lock().unwrap()["controlReadOnly"] = json!(false);
        assert_eq!(*dev.db.lock().unwrap(), before);
    }
    // A plan for a different modem, not in the import, remains unchanged.
    let other = "b".repeat(64);
    let mut plans = w.load().unwrap();
    let plan = serde_json::from_value(json!(plans[&id])).unwrap();
    plans.insert(other.clone(), plan);
    w.store(&plans).unwrap();
    request["previous"] = w.archive(&json!({"action":"snapshot"})).unwrap();
    let saved = w.archive(&request).unwrap();
    assert_eq!(saved[&other], previous[&id]);
    assert_eq!(saved[&id], payload(band())["rules"]);
    assert!(dev.writes.lock().unwrap().is_empty());
}
