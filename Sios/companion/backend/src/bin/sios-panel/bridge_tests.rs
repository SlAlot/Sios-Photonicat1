use super::*;
struct Device(bool);
impl Bus for Device {
    fn call(&self, object: &str, method: &str, a: Value, _: Duration) -> Result<Value> {
        if object == "session" {
            return Ok(match method {
                "create" | "login" => json!({"ubus_rpc_session":"a".repeat(32)}),
                "access" => json!({"access":true}),
                "destroy" | "grant" => json!({}),
                _ => panic!("unexpected session method"),
            });
        }
        assert_eq!(object, "sios");
        let data = match method {
            "overview" => {
                json!({"system":{},"lan":{},"radio":if self.0{json!({"modemId":"slot"})}else{json!({})},
                "panel":{"sms":true,"smsDelete":true,"smsSend":true,"smsForward":true,"at":true,"networkMode":true,"bandLock":true,"wifi":true,"smsReceivingConfigure":true}})
            }
            "wireless" => json!([]),
            "sms_list" => {
                json!({"loaded":true,"mailboxId":"mock-mailbox","messages":[{"id":7,"content":"example"}]})
            }
            "sms_forward_settings" => json!({"enabled":false}),
            "sms_forward_configure" => json!({"saved":a["receiveEnabled"]==false}),
            "sms_send" => json!({"sent":true}),
            "panel_read" => match a["method"].as_str().unwrap() {
                "settings" => json!({"allowUnsafeAt":false}),
                "lock_status" => json!({"job":"a".repeat(32)}),
                "network_mode_status" => json!({"revision":"r1","options":["auto"]}),
                "control_result" => {
                    json!({"state":"done","result":{"revision":"r1","confirmation":"example","bandGroups":{}}})
                }
                _ => panic!("unexpected read"),
            },
            "panel_control" => {
                let b: Value = serde_json::from_str(a["payload"].as_str().unwrap()).unwrap();
                match a["method"].as_str().unwrap() {
                    "refresh" => json!({"queued":true}),
                    "lock_prepare" | "lock_execute" => json!({"job":"a".repeat(32)}),
                    "network_mode_prepare" if b["revision"] != "r1" => {
                        return Ok(json!({"ok":false,"error":{"code":"conflict"}}));
                    }
                    "host_prepare"
                    | "at_prepare"
                    | "network_mode_prepare"
                    | "sms_settings_prepare"
                    | "sms_prepare" => json!({"confirmation":"example","revision":"r1"}),
                    "host_execute"
                    | "at_execute"
                    | "network_mode_execute"
                    | "sms_settings_execute"
                    | "sms_execute" => {
                        assert_eq!(b["confirmation"], "example");
                        json!({"applied":true})
                    }
                    _ => panic!("unexpected control"),
                }
            }
            _ => panic!("unexpected rpc"),
        };
        Ok(json!({"ok":true,"data":data}))
    }
}
fn call(p: &Panel, t: &str, path: &str, b: Value) -> Result<Value> {
    p.handle(
        path,
        b,
        &[("Authorization".into(), format!("Bearer {t}"))],
        Ipv4Addr::LOCALHOST,
    )
}
fn login(p: &Panel) -> String {
    call(
        p,
        "",
        "/api/login",
        json!({"username":"root","password":"fixture"}),
    )
    .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned()
}
fn finish(p: &Panel, t: &str, r: Value) -> Value {
    if !r["job"].is_string() {
        return r;
    }
    for _ in 0..200 {
        let d = call(p, t, "/api/control_result", json!({"job":r["job"]})).unwrap();
        if d["state"] == "error" {
            return d;
        }
        if d["state"] == "done" {
            return d["result"].clone();
        }
        thread::sleep(Duration::from_millis(5))
    }
    panic!("job timeout")
}
#[test]
fn protocol_and_auth() {
    let spec: Value =
        serde_json::from_str(include_str!("../../../../docs/api-contract.json")).unwrap();
    let routes = spec["endpoints"].as_object().unwrap();
    assert_eq!(routes.len(), wlmb_server::boundary::POST_ROUTES.len() + 1);
    let p = Panel::new(Arc::new(Device(true)), Arc::new(Memory::default()));
    for route in routes.values() {
        let path = route["path"].as_str().unwrap();
        if path == "/health" {
            assert!(call(&p, "", path, json!({})).is_ok());
            continue;
        }
        assert!(wlmb_server::boundary::POST_ROUTES.contains(&path));
        assert_eq!(route["verb"], "POST");
        if route["auth"] == true {
            assert_eq!(call(&p, "", path, json!({})).unwrap_err().status, 401)
        }
    }
}
#[test]
fn roundtrip() {
    let p = Panel::new(Arc::new(Device(true)), Arc::new(Memory::default()));
    let t = login(&p);
    let request =
        |s: &str, b: Value| finish(&p, &t, call(&p, &t, &format!("/api/{s}"), b).unwrap());
    assert_eq!(
        request("status", json!({}))["capabilities"]["networkMode"],
        true
    );
    assert_eq!(request("diagnostics", json!({}))["backend"], "rust");
    assert_eq!(request("settings", json!({}))["allowUnsafeAt"], false);
    assert_eq!(request("refresh", json!({}))["queued"], true);
    assert_eq!(request("network_mode_status", json!({}))["revision"], "r1");
    assert_eq!(request("sms_refresh", json!({}))["refreshed"], true);
    let id = request("sms_list", json!({}))["messages"][0]["id"].clone();
    assert_eq!(
        request("sms_read_state", json!({"id":id,"unread":false}))["saved"],
        true
    );
    assert_eq!(
        request("sms_list", json!({}))["messages"][0]["unread"],
        false
    );
    assert_eq!(request("sms_forward_settings", json!({}))["enabled"], false);
    assert_eq!(
        request(
            "sms_forward_configure",
            json!({"enabled":false,"receiveEnabled":false})
        )["saved"],
        true
    );
    assert_eq!(request("lock_status", json!({}))["revision"], "r1");
    for (family, mut b) in [
        ("at", json!({"command":"AT+CSQ"})),
        (
            "host",
            json!({"operation":{"kind":"wifi_unify","enabled":true}}),
        ),
        ("network_mode", json!({"mode":"auto","revision":"r1"})),
        ("sms_settings", json!({"enabled":false})),
        ("lock", json!({"operation":{}})),
        (
            "sms",
            json!({"operation":{"type":"send","number":"123","content":"demo"}}),
        ),
        ("sms", json!({"operation":{"type":"delete","id":id}})),
    ] {
        let prepared = request(&format!("{family}_prepare"), b.clone());
        assert!(prepared["confirmation"].is_string(), "{family} {prepared}");
        if family == "host" || family == "lock" {
            b["revision"] = prepared["revision"].clone();
        }
        b["confirmation"] = prepared["confirmation"].clone();
        let result = request(&format!("{family}_execute"), b);
        assert!(
            result["applied"] == true || result["sent"] == true || result["revision"] == "r1",
            "{family} {result}"
        );
    }
    assert_eq!(request("logout", json!({}))["loggedOut"], true);
    assert!(call(&p, &t, "/api/status", json!({})).is_err());
}
#[test]
fn isolation_and_replay() {
    let p = Panel::new(Arc::new(Device(true)), Arc::new(Memory::default()));
    let a = login(&p);
    let b = login(&p);
    let job = call(&p, &a, "/api/refresh", json!({})).unwrap();
    assert!(call(&p, &b, "/api/control_result", job).is_err());
    for cmd in ["AT+CFUN=0", "AT;AT"] {
        assert!(call(&p, &a, "/api/at_prepare", json!({"command":cmd})).is_err());
    }
    let ready = call(&p, &a, "/api/at_prepare", json!({"command":"AT"})).unwrap();
    let execute = |t, cmd| {
        finish(
            &p,
            t,
            call(
                &p,
                t,
                "/api/at_execute",
                json!({"command":cmd,"confirmation":ready["confirmation"]}),
            )
            .unwrap(),
        )
    };
    assert_eq!(execute(&b, "AT")["state"], "error");
    assert_eq!(execute(&a, "ATI")["state"], "error");
    assert_eq!(execute(&a, "AT")["state"], "error");
    let stale = call(
        &p,
        &a,
        "/api/network_mode_prepare",
        json!({"revision":"old","mode":"auto"}),
    )
    .unwrap();
    assert_eq!(finish(&p, &a, stale)["error"]["code"], "CONTROL_CHANGED");
    assert!(
        call(
            &p,
            &a,
            "/api/host_prepare",
            json!({"operation":{"kind":"device_block"}})
        )
        .is_err()
    );
    assert!(
        call(
            &p,
            &a,
            "/api/sms_read_state",
            json!({"id":"unknown","unread":true})
        )
        .is_err()
    );
    assert!(call(&p, &a, "/api/refresh", json!({"modem":"other"})).is_err());
}
#[test]
fn host_without_modem() {
    let p = Panel::new(Arc::new(Device(false)), Arc::new(Memory::default()));
    let t = login(&p);
    assert!(call(&p, &t, "/api/at_prepare", json!({"command":"AT"})).is_err());
    let r = call(
        &p,
        &t,
        "/api/host_prepare",
        json!({"operation":{"kind":"wifi_unify","enabled":false}}),
    )
    .unwrap();
    assert_eq!(finish(&p, &t, r)["revision"], "r1");
}
#[test]
fn approvals_expire_and_cannot_be_replayed() {
    let p = Panel::new(Arc::new(Device(true)), Arc::new(Memory::default()));
    let t = login(&p);
    for expired in [false, true] {
        let v = call(&p, &t, "/api/at_prepare", json!({"command":"AT"})).unwrap();
        if expired {
            for (at, _) in p.approvals.lock().unwrap().values_mut() {
                *at -= Duration::from_secs(31)
            }
        }
        let execute = || {
            finish(
                &p,
                &t,
                call(
                    &p,
                    &t,
                    "/api/at_execute",
                    json!({"command":"AT","confirmation":v["confirmation"]}),
                )
                .unwrap(),
            )
        };
        if expired {
            assert_eq!(execute()["state"], "error")
        } else {
            assert_eq!(execute()["applied"], true)
        }
        assert_eq!(execute()["error"]["code"], "CONFIRMATION_INVALID");
    }
}

#[derive(Default)]
struct Memory(Mutex<Option<Vec<u8>>>, AtomicBool);
impl ReadStore for Memory {
    fn load(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, v: &[u8]) -> Result<()> {
        if self.1.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(unavailable());
        }
        *self.0.lock().unwrap() = Some(v.to_vec());
        Ok(())
    }
}
fn reopen(store: Arc<dyn ReadStore>) -> (Panel, String, Value) {
    let p = Panel::new(Arc::new(Device(true)), store);
    let t = login(&p);
    let job = call(&p, &t, "/api/sms_refresh", json!({})).unwrap();
    assert_eq!(finish(&p, &t, job)["refreshed"], true);
    let d = call(&p, &t, "/api/sms_list", json!({})).unwrap();
    assert!(d.get("mailboxId").is_none());
    (p, t, d["messages"][0].clone())
}
fn roundtrip_marks(store: Arc<dyn ReadStore>) {
    for unread in [false, true] {
        let (p, t, m) = reopen(store.clone());
        let reply = call(
            &p,
            &t,
            "/api/sms_read_state",
            json!({"id":m["id"],"unread":unread}),
        )
        .unwrap();
        assert_eq!(reply["persistent"], true);
        drop(p);
        assert_eq!(reopen(store.clone()).2["unread"], unread);
    }
    let raw = String::from_utf8(store.load().unwrap().unwrap()).unwrap();
    assert!(!raw.contains("example") && !raw.contains("slot") && !raw.contains("mock-mailbox"));
}
#[test]
fn read_state_restarts_and_write_failures() {
    let store = Arc::new(Memory::default());
    roundtrip_marks(store.clone());
    let (p, t, m) = reopen(store.clone());
    store.1.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(
        call(
            &p,
            &t,
            "/api/sms_read_state",
            json!({"id":m["id"],"unread":false})
        )
        .is_err()
    );
    assert_eq!(p.inbox("slot").unwrap()["messages"][0]["unread"], true);
    *store.0.lock().unwrap() = Some(vec![0]);
    let (p, t, m) = reopen(store.clone());
    assert_eq!(p.inbox("slot").unwrap()["readStateAvailable"], false);
    assert!(
        call(
            &p,
            &t,
            "/api/sms_read_state",
            json!({"id":m["id"],"unread":false})
        )
        .is_err()
    );
    assert_eq!(store.load().unwrap().unwrap(), vec![0]);
}
#[test]
fn marks_isolate_reused_slots() {
    let store = Memory::default();
    let msg = json!({"id":1,"content":"first","phone":"123"});
    marks::save(&store, "slot", &json!("a"), &msg, false).unwrap();
    for (id, scope, text) in [
        ("slot", "b", "first"),
        ("other", "a", "first"),
        ("slot", "a", "second"),
    ] {
        let mut data = [json!({"id":1,"content":text,"phone":"123"})];
        marks::restore(&store, id, &json!(scope), &mut data).unwrap();
        assert!(data[0]["unread"].is_null());
    }
}
#[test]
#[ignore = "run in a private Linux user namespace with unshare -Ur"]
fn disk_restart() {
    use std::os::unix::fs::MetadataExt;
    let dir = std::env::temp_dir().join(format!(
        "sios-test-{}-{}",
        std::process::id(),
        wlmb_server::events::wall_ms()
    ));
    assert!(!dir.exists());
    if let Some(path) = std::env::var_os("SIOS_TEST_MARK_DIR") {
        let store = Arc::new(marks::Disk(path.into()));
        let (p, t, m) = reopen(store);
        match std::env::var("SIOS_TEST_PHASE").unwrap().as_str() {
            "read" => {
                assert!(m["unread"].is_null());
                call(
                    &p,
                    &t,
                    "/api/sms_read_state",
                    json!({"id":m["id"],"unread":false}),
                )
                .unwrap();
            }
            "unread" => {
                assert_eq!(m["unread"], false);
                call(
                    &p,
                    &t,
                    "/api/sms_read_state",
                    json!({"id":m["id"],"unread":true}),
                )
                .unwrap();
            }
            "verify" => assert_eq!(m["unread"], true),
            _ => panic!("unknown test phase"),
        }
        return;
    }
    for phase in ["read", "unread", "verify"] {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "bridge_tests::disk_restart"])
            .env("SIOS_TEST_MARK_DIR", &dir)
            .env("SIOS_TEST_PHASE", phase)
            .status()
            .unwrap();
        assert!(child.success());
    }
    let file = dir.join("sms-read.json");
    assert_eq!(dir.metadata().unwrap().mode() & 0o777, 0o700);
    assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
