// Sampling lifetime only. Never change the SMS/command channel's quarantine key.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

#[derive(Debug, PartialEq)]
pub(crate) enum Epoch {
    Legacy,
    Changing,
    Bound(String),
}

fn small(p: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(p).ok()?;
    if !meta.is_file() || meta.len() > 4096 {
        return None;
    }
    super::transport::bounded_read(p, 4096).ok()
}

pub(crate) fn epoch(root: &Path, id: &str) -> Epoch {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'_' | b'-'))
    {
        return Epoch::Changing;
    }
    if !root.join("etc/sios/qmodem-sample-v1").is_file() {
        return Epoch::Legacy;
    }
    let dir = root.join("var/run/qmodem").join(format!("{id}_dir"));
    let marker = dir.join("generation");
    let info = dir.join("backend.json");
    if root.join("var/run/sios-flight-resume").exists() {
        return Epoch::Changing;
    }
    // Upstream QModem variants need not implement the SWRT markers.
    if matches!(marker.try_exists(), Ok(false)) && matches!(info.try_exists(), Ok(false)) {
        return Epoch::Legacy;
    }
    let Some(g) = small(&marker) else {
        return Epoch::Changing;
    };
    let generation = g.trim();
    if generation.is_empty() || generation.len() > 128 {
        return Epoch::Changing;
    }
    let Some(meta) = small(&info).and_then(|s| serde_json::from_str::<Value>(&s).ok()) else {
        return Epoch::Changing;
    };
    if meta["generation"] != generation {
        return Epoch::Changing;
    }
    let mut hash = Sha256::new();
    hash.update(generation);
    if let Some(device) = meta.get("data_device") {
        let Some(name) = device.as_str().filter(|v| {
            !v.is_empty()
                && v.len() <= 15
                && !v.starts_with('.')
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        }) else {
            return Epoch::Changing;
        };
        let Some(index) = small(&root.join("sys/class/net").join(name).join("ifindex"))
            .and_then(|s| s.trim().parse::<u32>().ok())
            .filter(|i| *i > 0)
        else {
            return Epoch::Changing;
        };
        hash.update([0]);
        hash.update(name);
        hash.update(index.to_le_bytes());
    }
    if small(&marker).as_deref() != Some(g.as_str()) {
        return Epoch::Changing;
    }
    Epoch::Bound(format!("{:x}", hash.finalize()))
}

#[test]
fn same_slot_reused_and_transient_dial() {
    let root = std::env::temp_dir().join(format!("sios-sample-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let dir = root.join("var/run/qmodem/m_dir");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(root.join("etc/sios")).unwrap();
    let flag = root.join("etc/sios/qmodem-sample-v1");
    fs::write(&flag, "1").unwrap();
    let read = || epoch(&root, "m");
    assert_eq!(read(), Epoch::Legacy);
    fs::write(dir.join("generation"), "10-123\n").unwrap();
    assert_eq!(read(), Epoch::Changing);
    fs::write(
        dir.join("backend.json"),
        r#"{"generation":"10-123","data_device":"link"}"#,
    )
    .unwrap();
    assert_eq!(read(), Epoch::Changing);
    let dev = root.join("sys/class/net/link");
    fs::create_dir_all(&dev).unwrap();
    fs::write(dev.join("ifindex"), "4").unwrap();
    let first = read();
    assert!(matches!(first, Epoch::Bound(_)));
    fs::write(dev.join("ifindex"), "5").unwrap();
    assert_ne!(read(), first);
    fs::write(dir.join("generation"), "11-124").unwrap();
    assert_eq!(read(), Epoch::Changing);
    fs::write(dir.join("backend.json"), r#"{"generation":"11-124"}"#).unwrap();
    assert!(matches!(read(), Epoch::Bound(_)));
    fs::write(root.join("var/run/sios-flight-resume"), "").unwrap();
    assert_eq!(read(), Epoch::Changing);
    fs::remove_file(flag).unwrap();
    assert_eq!(read(), Epoch::Legacy);
    fs::remove_dir_all(root).unwrap();
}

// A stock QModem installation may not implement the worker protocol. Use only
// the kernel's identity of the configured AT endpoint. No serial numbers,
// recursive sysfs walks, UCI commands, or speculative network ownership.
pub(crate) fn current(root: &Path, id: &str, port: &str) -> Epoch {
    let worker = epoch(root, id);
    if worker != Epoch::Legacy {
        return worker;
    }
    let Some(tty) = port.strip_prefix("/dev/").filter(|t| {
        !t.is_empty()
            && t.len() <= 64
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }) else {
        return Epoch::Legacy;
    };
    let sys = root.join("sys/devices");
    let Ok(dev) = root
        .join("sys/class/tty")
        .join(tty)
        .join("device")
        .canonicalize()
    else {
        return Epoch::Legacy;
    };
    if !dev.starts_with(&sys) {
        return Epoch::Legacy;
    }
    let mut hash = Sha256::new();
    hash.update(dev.as_os_str().as_encoded_bytes());
    for parent in dev
        .ancestors()
        .take(6)
        .take_while(|p| p.starts_with(&sys) && *p != sys)
    {
        let Some(raw) = small(&parent.join("devnum")) else {
            continue;
        };
        let Ok(number) = raw.trim().parse::<u32>() else {
            return Epoch::Changing;
        };
        if number == 0 {
            return Epoch::Changing;
        }
        hash.update(number.to_le_bytes());
        // Network and AT functions commonly occupy different USB interfaces.
        // Hash the complete bounded set, never choose a sibling for dialing.
        let mut indexes = Vec::new();
        if let Ok(entries) = fs::read_dir(parent) {
            for e in entries.flatten().take(65) {
                if !e.file_name().as_encoded_bytes().contains(&b':')
                    || !e.file_type().is_ok_and(|x| x.is_dir())
                {
                    continue;
                }
                let net = e.path().join("net");
                if !net.is_dir() || net.is_symlink() {
                    continue;
                }
                if let Ok(rows) = fs::read_dir(net) {
                    for iface in rows.flatten().take(16) {
                        if iface.path().is_symlink() {
                            continue;
                        }
                        if let Some(i) = small(&iface.path().join("ifindex"))
                            .and_then(|s| s.trim().parse::<u32>().ok())
                            .filter(|i| *i > 0)
                        {
                            indexes.push(i)
                        }
                    }
                }
            }
        }
        indexes.sort_unstable();
        for i in indexes {
            hash.update(i.to_le_bytes())
        }
        break;
    }
    Epoch::Bound(format!("sys-{:x}", hash.finalize()))
}

#[test]
fn stock_modem_reenumeration_without_worker_protocol() {
    use std::os::unix::fs::symlink;
    let root = std::env::temp_dir().join(format!("sios-stock-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let read = || current(&root, "m", "/dev/ttyUSB2");
    assert_eq!(read(), Epoch::Legacy);
    let dir = root.join("sys/class/tty/ttyUSB2");
    let bus = root.join("sys/devices/usb1/1-1");
    let at = bus.join("1-1:1.2/ttyUSB2");
    let net = bus.join("1-1:1.4/net/wwan0");
    for path in [&dir, &net, &at] {
        fs::create_dir_all(path).unwrap()
    }
    symlink(at, dir.join("device")).unwrap();
    fs::write(bus.join("devnum"), "3").unwrap();
    fs::write(net.join("ifindex"), "17").unwrap();
    let first = read();
    assert!(matches!(first, Epoch::Bound(_)));
    assert_eq!(first, read());
    fs::write(net.join("ifindex"), "18").unwrap();
    let second = read();
    assert_ne!(first, second);
    fs::write(bus.join("devnum"), "4").unwrap();
    assert_ne!(second, read());
    assert_eq!(current(&root, "m", "/dev/../tmp"), Epoch::Legacy);
    fs::remove_dir_all(root).unwrap();
}
