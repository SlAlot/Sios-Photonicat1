use serde_json::{Value, json};
use std::{fs, path::Path};
fn store(name: &str, bytes: &[u8]) {
    use std::os::unix::fs::MetadataExt;
    let dir = Path::new("/var/run/sios-observe");
    if cfg!(test)
        || !dir
            .symlink_metadata()
            .is_ok_and(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o077 == 0)
    {
        return;
    }
    let tmp = dir.join(format!(".{name}.{:?}", std::thread::current().id()));
    if fs::write(&tmp, bytes).is_ok() {
        let _ = fs::rename(tmp, dir.join(name));
    }
}
pub fn signal() {
    store("sms", b"")
}
pub fn radio(m: &Value, p: &Value, now: u64) {
    if p["stale"] == true || m["discoveredBy"] != "qmodem-config" {
        return;
    }
    let Some(id) = m["id"].as_str() else { return };
    let t = &p["temperature"];
    let serving=p["serving"].as_array().into_iter().flatten().take(8).filter(|v|
        v["stale"]!=true && v["observedAtMs"].as_u64().and_then(|x|now.checked_sub(x)).is_some_and(|age|age<30000)
    ).map(|v|json!({"pci":v["pci"],"band":v["band"],"rsrp":v["rsrp"],"sinr":v["sinr"],"rsrq":v["rsrq"],"observedAtMs":v["observedAtMs"]})).collect::<Vec<_>>();
    let data = json!({"id":id,"model":m["model"],"at":now,"serving":serving,
        "temperature":{"stale":t["stale"],"celsius":t["celsius"],"observedAtMs":t["observedAtMs"]}});
    store("radio", data.to_string().as_bytes());
}
