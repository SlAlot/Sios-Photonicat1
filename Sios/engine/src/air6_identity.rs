//! Reads only the labelled device identifiers from the Air 6 factory records.
use serde_json::{Value, json};
use std::{fs, io::Read, os::unix::fs::FileTypeExt, path::Path};

const PARTITION_BYTES: usize = 2 * 1024 * 1024;
const RECORD_OFFSETS: [usize; 2] = [0x80000, 0xc0000];
const RECORD_BYTES: usize = 4096;

#[derive(Default)]
struct Identity<'a> {
    serial: Option<&'a str>,
    lan_mac: Option<String>,
    wan_mac: Option<String>,
}

fn mac(value: &str) -> Option<String> {
    let mut octets = [0u8; 6];
    if value.len() != 17 || value.split(':').count() != octets.len() {
        return None;
    }
    for (octet, pair) in octets.iter_mut().zip(value.split(':')) {
        if pair.len() != 2 || !pair.bytes().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        *octet = u8::from_str_radix(pair, 16).ok()?;
    }
    (octets[0] & 1 == 0 && octets != [0; 6]).then(|| value.to_ascii_lowercase())
}

fn factory_identity(bytes: &[u8]) -> Identity<'_> {
    let mut result = Identity::default();
    for offset in RECORD_OFFSETS {
        let Some(record) = bytes.get(offset..offset + RECORD_BYTES) else {
            continue;
        };
        let end = record
            .iter()
            .position(|&c| c == 0 || c == 0xff)
            .unwrap_or(record.len());
        let Ok(text) = std::str::from_utf8(&record[..end]) else {
            continue;
        };
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match key {
                "sn_customer"
                    if result.serial.is_none()
                        && (4..=40).contains(&value.len())
                        && value
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'-') =>
                {
                    result.serial = Some(value);
                }
                "mac0" if result.lan_mac.is_none() => result.lan_mac = mac(value),
                "mac1" if result.wan_mac.is_none() => result.wan_mac = mac(value),
                _ => {}
            }
        }
    }
    result
}

fn raw1() -> std::io::Result<Option<Vec<u8>>> {
    let mut device = None;
    for entry in fs::read_dir("/sys/class/block")?.flatten() {
        let name = entry.file_name();
        if !name
            .to_str()
            .and_then(|name| name.strip_prefix("mmcblk0p"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        {
            continue;
        }
        if !fs::read_to_string(entry.path().join("uevent"))
            .is_ok_and(|text| text.lines().any(|line| line == "PARTNAME=raw1"))
        {
            continue;
        }
        if device.is_some() || fs::read_to_string(entry.path().join("size"))?.trim() != "4096" {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
        }
        device = Some(Path::new("/dev").join(name));
    }
    let Some(device) = device else {
        return Ok(None);
    };
    let file = fs::File::open(device)?;
    if !file.metadata()?.file_type().is_block_device() {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidData));
    }
    let mut bytes = Vec::with_capacity(PARTITION_BYTES);
    file.take(PARTITION_BYTES as u64).read_to_end(&mut bytes)?;
    if bytes.len() != PARTITION_BYTES {
        return Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof));
    }
    Ok(Some(bytes))
}

fn imei(reply: &str) -> Option<&str> {
    reply
        .lines()
        .map(|line| {
            let value = line.trim();
            value
                .strip_prefix("+CGSN:")
                .unwrap_or(value)
                .trim()
                .trim_matches('"')
        })
        .find(|value| {
            value.len() == 15
                && value.bytes().all(|c| c.is_ascii_digit())
                && value.bytes().any(|c| c != b'0')
        })
}

pub fn read() -> Value {
    let partition = raw1();
    let bytes = partition
        .as_ref()
        .ok()
        .and_then(Option::as_deref)
        .unwrap_or_default();
    let identity = factory_identity(bytes);
    let state = match &partition {
        Err(_) => "unreadable",
        Ok(None) => "missing",
        Ok(Some(bytes)) if bytes.iter().all(|&b| b == 0 || b == 0xff) => "empty",
        Ok(Some(_))
            if identity.serial.is_some()
                || identity.lan_mac.is_some()
                || identity.wan_mac.is_some() =>
        {
            "present"
        }
        Ok(Some(_)) => "no_identity",
    };
    // The modem startup service already reads the IMEI. Reuse its value
    // so opening About never competes for the AT channel.
    let imei = fs::read_to_string("/tmp/imei")
        .ok()
        .and_then(|value| imei(&value).map(str::to_owned))
        .or_else(|| {
            let state = fs::read_to_string("/tmp/air6-modem-chain-status.state").ok()?;
            let value = state.lines().find_map(|line| line.strip_prefix("IMEI="))?;
            imei(value).map(str::to_owned)
        });
    json!({"imei": imei, "serial": identity.serial,
        "lan_mac": identity.lan_mac, "wan_mac": identity.wan_mac, "raw1": state})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_mirror_and_ignores_unrelated_factory_values() {
        let mut image = vec![0xff; PARTITION_BYTES];
        let copy = b"system_mode=site\nsn_customer=TEST-A775-001\nwlan_pwd=hidden\nmac0=b6:11:22:33:44:55\nmac1=ff:ff:ff:ff:ff:ff\n";
        image[RECORD_OFFSETS[1]..RECORD_OFFSETS[1] + copy.len()].copy_from_slice(copy);
        image[0..12].copy_from_slice(b"sn_customer=");
        let data = factory_identity(&image);
        assert_eq!(data.serial, Some("TEST-A775-001"));
        assert_eq!(data.lan_mac.as_deref(), Some("b6:11:22:33:44:55"));
        assert!(data.wan_mac.is_none());
        assert!(factory_identity(&[]).serial.is_none());
        assert_eq!(
            imei("AT+CGSN\r\n+CGSN: \"123456789012345\"\r\nOK"),
            Some("123456789012345")
        );
        assert_eq!(imei("000000000000000\r\nERROR"), None);
    }
}
