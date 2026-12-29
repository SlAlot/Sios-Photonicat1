mod audit;
mod measure;
mod observe;
mod stage;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read},
    path::Path,
    process::Command,
};
type R<T> = Result<T, Box<dyn std::error::Error>>;
fn read(p: &Path) -> R<Vec<u8>> {
    if !p.is_file() {
        return Err("metadata must be a regular file".into());
    }
    let mut b = vec![];
    fs::File::open(p)?.take(65537).read_to_end(&mut b)?;
    if b.len() > 65536 {
        return Err("metadata exceeds 64 KiB".into());
    }
    Ok(b)
}
fn probe(r: &Path) -> R<Value> {
    let root = r.canonicalize()?;
    let r = root.as_path();
    if !r.is_dir() {
        return Err("not a root directory".into());
    }
    let has = |p: &str| audit::inside(r, p).is_some_and(|v| v.is_file());
    let entries = |rel: &str| fs::read_dir(audit::inside(r, rel)?).ok();
    let count = |p: &str| entries(p).map(|d| d.take(256).count());
    let mut devices = vec![];
    let mut radios = vec![];
    // Export driver names only, never interface names, device paths or addresses.
    let driver = |path: &Path| {
        let path = path.join("device/driver");
        let p = audit::inside(r, path.to_str()?)?;
        let name = p.file_name()?.to_str()?;
        (name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)))
        .then(|| name.to_owned())
    };
    if let Some(entries) = entries("sys/class/ieee80211") {
        for e in entries.take(32) {
            radios.push(driver(&e?.path()));
        }
    }
    if let Some(entries) = entries("sys/class/net") {
        for e in entries.take(128) {
            let path = e?.path();
            let child = |name: &str| audit::inside(r, path.join(name).to_str()?);

            let kind = if child("phy80211").is_some() {
                "wifi"
            } else if child("bridge").is_some() {
                "bridge"
            } else if child("device").is_some() {
                "physical"
            } else {
                "other"
            };
            devices.push(json!({"kind":kind,"driver":driver(&path),"tx_queues":child("queues").and_then(|p|fs::read_dir(p).ok()).map(|q|q.take(128).flatten().filter(|e|e.file_name().to_string_lossy().starts_with("tx-")).count())}));
        }
    }
    let board = audit::inside(r, "tmp/sysinfo/board_name")
        .and_then(|p| read(&p).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .map(|s| s.trim().to_owned());
    Ok(
        json!({"board":board,"radio_drivers":radios,"runtime_verified":false,"interfaces":devices,"radios":count("sys/class/ieee80211"),"leds":count("sys/class/leds"),"power_supplies":count("sys/class/power_supply"),"qmodem":has("etc/init.d/qmodem_network"),"multiwan":has("etc/init.d/sios-multiwan") || has("etc/init.d/sios-air6-multiwan"),"legacy_mwan3":has("etc/init.d/mwan3"),"ufp":has("usr/sbin/ufpd"),"umdns":has("etc/init.d/umdns"),"feedback":has("sys/module/nft_flow_offload/parameters/sios_feedback"),"qdma":has("sys/module/mtk_eth/parameters/sios_qos")}),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    arch: String,
    #[serde(default)]
    split_engine: bool,
    #[serde(default)]
    swrt: bool,
    board: String,
    layout: String,
    repository: String,
    version: String,
    qmodem: bool,
    clients: bool,
    multiwan: bool,
    #[serde(default)]
    native_air6_service: bool,
    scheduling: String,
    external_usb: bool,
}
impl Profile {
    fn load(p: &str) -> R<Self> {
        let v: Self = serde_json::from_slice(&read(Path::new(p))?)?;
        if [&v.board, &v.layout, &v.repository, &v.version]
            .iter()
            .any(|s| s.trim().is_empty())
            || !matches!(v.scheduling.as_str(), "observe" | "off" | "hardware")
            || v.version.split('.').count() != 3
            || !v
                .version
                .split('.')
                .all(|x| x.parse::<u32>().is_ok_and(|n| n.to_string() == x))
        {
            return Err("invalid profile".into());
        }
        Ok(v)
    }
}
fn audit(r: &Path, p: &Profile) -> R<()> {
    let root = r.canonicalize()?;
    let r = root.as_path();
    let facts = probe(r)?;
    let mut failures = vec![];
    if p.multiwan
        && r.join("etc/init.d/sios-multiwan").exists()
        && r.join("etc/init.d/sios-air6-multiwan").exists()
    {
        failures.push("duplicate multiwan owners".into());
    }
    let mut need = |s: &str| {
        if let Err(e) = audit::check(r, s, p) {
            failures.push(format!("{s}: {e}"))
        }
    };
    for s in ["usr/libexec/rpcd/sios", "www-sios/index.html"] {
        need(s)
    }
    need("usr/share/rpcd/acl.d/sios.json");
    if p.swrt {
        need("etc/init.d/sios-ports");
        need("etc/init.d/sios-agent");
    }
    if p.split_engine {
        need("usr/libexec/sios-engine")
    }
    if p.clients {
        need("usr/bin/ucode");
        need("usr/sbin/umdns");
        for path in [
            "usr/sbin/unetmsgd",
            "usr/sbin/udhcpsnoop",
            "usr/lib/ucode/uht.so",
            "usr/lib/ucode/struct.so",
            "usr/lib/ucode/socket.so",
            "usr/share/ufp/devices.bin",
            "usr/share/ufp/plugin_dhcp.uc",
            "usr/share/ufp/plugin_wifi.uc",
            "usr/share/ufp/plugin_mdns.uc",
        ] {
            need(path)
        }
        for s in [
            "usr/sbin/ufpd",
            "etc/init.d/ufp",
            "etc/init.d/dhcpsnoop",
            "etc/init.d/unetmsg",
            "etc/init.d/umdns",
            "etc/hotplug.d/dhcp/95-sios-client-platform",
        ] {
            need(s)
        }
    }
    if p.multiwan {
        for s in [
            if p.native_air6_service {
                "etc/init.d/sios-air6-multiwan"
            } else {
                "etc/init.d/sios-multiwan"
            },
            "usr/sbin/nft",
        ] {
            need(s)
        }
    }
    if p.qmodem {
        need("etc/init.d/qmodem_network")
    }
    if p.scheduling == "hardware" {
        need("usr/libexec/sios/hnat-qos")
    }
    if p.multiwan && facts["legacy_mwan3"] == true {
        failures.push("legacy mwan3 service present".into())
    }
    if !p.external_usb {
        for path in ["usr/libexec/sios-usb-output", "usr/libexec/sios-usb-lan"] {
            if r.join(path).exists() {
                failures.push(format!("unexpected {path}"))
            }
        }
    }
    if facts["board"].is_string() && facts["board"] != p.board {
        failures.push("board mismatch".into())
    }
    println!(
        "{}",
        json!({"scope":"files_only","missing_or_conflicting":failures,"runtime_verified":false})
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err("audit failed".into())
    }
}
fn verify(p: &Profile, d: &Path, key: &str) -> R<()> {
    for name in ["ota.json", "ota.json.sig"] {
        if d.join(name).is_symlink() {
            return Err("metadata link rejected".into());
        }
    }
    let data = read(&d.join("ota.json"))?;
    let sig = read(&d.join("ota.json.sig"))?;
    if sig.len() != 64 {
        return Err("signature length".into());
    }
    let status = Command::new("openssl")
        .args([
            "pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", key, "-in",
        ])
        .arg(d.join("ota.json"))
        .arg("-sigfile")
        .arg(d.join("ota.json.sig"))
        .status()?;
    if !status.success() || read(&d.join("ota.json"))? != data {
        return Err("invalid signature or changed manifest".into());
    }
    let m: Value = serde_json::from_slice(&data)?;
    for (k, v) in [
        ("board", &p.board),
        ("layout", &p.layout),
        ("version", &p.version),
        ("repository", &p.repository),
    ] {
        if m[k].as_str() != Some(v) {
            return Err(format!("wrong {k}").into());
        }
    }
    let n = m["name"].as_str().ok_or("name")?;
    if n.is_empty()
        || n.starts_with('.')
        || !n
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("bad asset name".into());
    }
    let path = d.join(n);
    let st = fs::symlink_metadata(&path)?;
    if !st.is_file() || st.len() == 0 || Some(st.len()) != m["size"].as_u64() {
        return Err("size mismatch".into());
    }
    let mut h = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut h)?;
    if m["sha256"] != format!("{:x}", h.finalize()) {
        return Err("digest mismatch".into());
    }
    println!("Verified signed manifest and image bytes only");
    Ok(())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delta {
    down: bool,
    now_ms: u64,
    elapsed_ms: u64,
    bytes: u64,
    packets: u64,
    known: bool,
}
fn replay(path: &str) -> R<()> {
    let samples: Vec<Delta> = serde_json::from_slice(&read(Path::new(path))?)?;
    if samples.is_empty() || samples.len() > 512 {
        return Err("expected 1 to 512 UDP deltas".into());
    }
    let mut flow = sios_portctl::GameWindow::default();
    let mut last = 0;
    for d in samples {
        if d.now_ms < last {
            return Err("non-monotonic samples".into());
        }
        last = d.now_ms;
        flow.sample(d.down, last, d.elapsed_ms, d.bytes, d.packets, d.known);
    }
    println!(
        "{}",
        json!({"suspected":flow.suspected(last),"hardware_verified":false})
    );
    Ok(())
}
fn main() -> R<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [op,a,b] if op=="match-stage"=>stage::compare(Path::new(a),Path::new(b))?,
        [op,pid,iface,secs] if op=="measure"=>measure::run(pid,iface,secs)?,
        [op, cidr] if op == "observe-games" => observe::run(cidr)?,
        [op, f] if op=="analyze-flow"=>replay(f)?,
        [op, r] if op == "probe-device" => println!("{}", probe(Path::new(r))?),
        [op, p, r] if op == "audit-port" => audit(Path::new(r), &Profile::load(p)?)?,
        [op, p, d, key] if op == "verify-release" => verify(&Profile::load(p)?, Path::new(d), key)?,
        _ => return Err(
            "measure PID IFACE SECONDS | match-stage OVERLAY ROOT | observe-games LAN_CIDR | analyze-flow FILE | probe-device ROOT | audit-port PROFILE ROOT | verify-release PROFILE DIR PUBLIC_KEY"
                .into(),
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn references_are_explicit() {
        for (file, mode) in [
            ("photonicat", "observe"),
            ("air6", "hardware"),
            ("c8", "hardware"),
        ] {
            let p = Profile::load(&format!("profiles/{file}.json")).unwrap();
            assert_eq!(p.scheduling, mode);
            assert!(p.multiwan && p.clients);
            assert_eq!(p.external_usb, file != "c8");
            assert_eq!(p.qmodem, file != "air6");
        }
    }
    #[test]
    fn incomplete_root_fails() {
        let p = Profile::load("profiles/photonicat.json").unwrap();
        assert!(audit(Path::new("profiles"), &p).is_err());
    }
}
