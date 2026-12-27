use super::{Address, mac, normalized_mac, read_bounded};
use crate::platform::run;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::net::Ipv4Addr;
use std::path::Path;

const UFP_CACHE: &str = "/var/run/sios-ufp.json";
const UFP_CACHE_VERSION: u8 = 3;
const DHCP_CACHE: &str = "/var/run/sios-dhcp-platforms.json";
const CAPACITY: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Platform {
    Windows,
    Android,
    Ios,
    Ipados,
    Macos,
    AppleMobile,
}

impl Platform {
    fn name(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Android => "android",
            Self::Ios => "ios",
            Self::Ipados => "ipados",
            Self::Macos => "macos",
            Self::AppleMobile => "apple-mobile",
        }
    }
}

fn read_cache<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&read_bounded(path, 64 * 1024)?).ok()
}

fn private_file(path: &Path, truncate: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(truncate);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

fn lock_cache(path: &Path) -> io::Result<File> {
    let lock = private_file(&path.with_extension("lock"), false)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(lock)
}

fn write_cache(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let temporary = path.with_extension("tmp");
    private_file(&temporary, true)?.write_all(&serde_json::to_vec(value)?)?;
    fs::rename(temporary, path)
}

pub(super) fn sample_cached<T: serde::de::DeserializeOwned + Serialize + Default>(
    path: &Path,
    now: u64,
    interval: u64,
    sample: impl FnOnce() -> T,
) -> T {
    let read = || read_cache::<(u64, T)>(path);
    let recent = |stamp: u64| now.checked_sub(stamp).is_some_and(|age| age < interval);
    let cached = match read() {
        Some((stamp, rows)) if recent(stamp) => return rows,
        other => other,
    };
    let Ok(_lock) = lock_cache(path) else {
        return cached
            .filter(|(stamp, _)| now.checked_sub(*stamp).is_some_and(|age| age < interval * 2))
            .map(|(_, rows)| rows)
            .unwrap_or_default();
    };
    if let Some((_, rows)) = read().filter(|(stamp, _)| recent(*stamp)) {
        return rows;
    }
    let rows = sample();
    let _ = write_cache(path, &(now, &rows));
    rows
}

fn preferred(candidates: &Value) -> Option<(&str, &[Value])> {
    let mut candidates = candidates.as_array()?.iter();
    let first = candidates.next()?.as_array()?;
    let weight = first.get(1)?.as_f64()?;
    if weight <= 0.0 || candidates.any(|other| other[1].as_f64().is_none_or(|next| next >= weight))
    {
        return None;
    }
    Some((first.first()?.as_str()?, first.get(2)?.as_array()?))
}

fn model_evidence(key: &str) -> bool {
    matches!(
        key,
        "apple_model" | "wifi4" | "wifi6" | "mdns_model_string" | "mdns_vendor_model_string"
    )
}

fn apple_family(platform: Platform, evidence: &[Value]) -> Platform {
    if matches!(platform, Platform::Ios | Platform::Ipados)
        && !evidence
            .iter()
            .filter_map(Value::as_str)
            .any(model_evidence)
    {
        Platform::AppleMobile
    } else {
        platform
    }
}

fn direct_evidence(evidence: &[Value]) -> bool {
    evidence
        .iter()
        .filter_map(Value::as_str)
        .any(|key| matches!(key, "dhcp_req" | "dhcp_vendorid") || model_evidence(key))
}

fn named_model(name: &str) -> Option<Platform> {
    use Platform::*;
    let name = name.to_ascii_lowercase();
    if matches!(name.as_str(), "ios device" | "ipados device") {
        Some(AppleMobile)
    } else if name == "android device" || name.starts_with("pixel ") || name.starts_with("galaxy ")
    {
        Some(Android)
    } else if name == "iphone" || name.starts_with("iphone ") {
        Some(Ios)
    } else if name == "ipad" || name.starts_with("ipad ") {
        Some(Ipados)
    } else if [
        "macos device",
        "macbook",
        "imac",
        "mac mini",
        "mac studio",
        "mac pro",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
    {
        Some(Macos)
    } else {
        None
    }
}

fn combine(a: Option<Platform>, b: Option<Platform>) -> Option<Platform> {
    use Platform::*;
    match (a, b) {
        (None, result) | (result, None) => result,
        (Some(a), Some(b)) if a == b => Some(a),
        (Some(AppleMobile), Some(device @ (Ios | Ipados)))
        | (Some(device @ (Ios | Ipados)), Some(AppleMobile)) => Some(device),
        _ => None,
    }
}

fn ufp_platform(report: &Value) -> Option<Platform> {
    use Platform::*;
    let os = preferred(&report["os"]).and_then(|(name, evidence)| {
        if !direct_evidence(evidence) {
            return None;
        }
        let platform = match name.to_ascii_lowercase().split_ascii_whitespace().next()? {
            "windows" => Some(Windows),
            "android" => Some(Android),
            "ios" => Some(Ios),
            "ipados" => Some(Ipados),
            "macos" => Some(Macos),
            _ => None,
        }?;
        Some(apple_family(platform, evidence))
    });
    let model = preferred(&report["device"]).and_then(|(name, evidence)| {
        if !direct_evidence(evidence) {
            return None;
        }
        // iPhone and iPad can share a DHCP parameter request list.
        Some(apple_family(named_model(name)?, evidence))
    });
    combine(os, model)
}

#[derive(Serialize, Deserialize, Default)]
struct UfpCache {
    version: u8,
    sampled: u64,
    platforms: BTreeMap<String, Platform>,
    models: BTreeMap<String, String>,
}

fn ufp_model(row: &Value) -> Option<String> {
    let (name, evidence) = preferred(&row["device"])?;
    let name = super::client_name(name)?;
    if name.len() > 96 || name.to_ascii_lowercase().ends_with(" device")
        || !evidence.iter().filter_map(Value::as_str).any(model_evidence)
    {
        return None;
    }
    Some(name.to_owned())
}

fn read_ufp(now: u64) -> UfpCache {
    let path = Path::new(UFP_CACHE);
    let recent = || {
        read_cache::<UfpCache>(path).filter(|cache| {
            cache.version == UFP_CACHE_VERSION
                && now.checked_sub(cache.sampled).is_some_and(|age| age < 60)
        })
    };
    if let Some(cache) = recent() {
        return cache;
    }
    let Ok(_lock) = lock_cache(path) else {
        return UfpCache::default();
    };
    if let Some(cache) = recent() {
        return cache;
    }
    let report = run(
        "ubus",
        &[
            "-t",
            "1",
            "call",
            "fingerprint",
            "list",
            r#"{"local":true}"#,
        ],
    );
    let report = report
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
    let platforms = report
        .as_ref()
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(raw, row)| Some((normalized_mac(raw)?, ufp_platform(row)?)))
        .take(CAPACITY)
        .collect();
    let models = report.as_ref().and_then(Value::as_object).into_iter().flatten()
        .filter_map(|(raw, row)| Some((normalized_mac(raw)?, ufp_model(row)?)))
        .take(CAPACITY).collect();
    let cache = UfpCache {
        models,
        version: UFP_CACHE_VERSION,
        sampled: now,
        platforms,
    };
    let _ = write_cache(path, &cache);
    cache
}

fn dhcp_platform(requested: &str, vendor: &str) -> Option<Platform> {
    use Platform::*;
    // Ordered option signatures from ufp's apple and google tables and
    // vendor IDs from its microsoft and android tables.
    let vendor_match = match vendor {
        "MSFT 5.0" => Some(Windows),
        name if name.strip_prefix("android-dhcp-").is_some_and(|version| {
            !version.is_empty() && version.len() <= 3 && version.bytes().all(|b| b.is_ascii_digit())
        }) =>
        {
            Some(Android)
        }
        _ => None,
    };
    let request_match = match requested {
        // Apple bootp Embedded-Info.plist and Info.plist (bootp-343 and later).
        "1,121,3,6,15,119,252"
        | "1,121,3,6,15,108,114,119,162,252"
        | "1,121,3,6,15,108,114,119,252" => Some(AppleMobile),
        "1,121,3,6,15,119,252,95,44,46"
        | "1,121,3,6,15,108,114,119,162,252,95,44,46"
        | "1,121,3,6,15,108,114,119,252,95,44,46" => Some(Macos),
        // AOSP DhcpClient.REQUESTED_PARAMS (Android 8.1).
        "1,3,6,15,26,28,51,58,59,43" | "1,3,6,15,26,28,51,58,59,43,114,108" => Some(Android),
        _ => None,
    };
    combine(vendor_match, request_match)
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct DhcpEntry {
    ip: Ipv4Addr,
    platform: Platform,
}

pub(super) fn collect_dhcp() -> io::Result<()> {
    let env = |name| std::env::var(name).unwrap_or_default();
    let Some(mac) = normalized_mac(&env("MACADDR")) else {
        return Ok(());
    };
    let Ok(ip) = env("IPADDR").parse::<Ipv4Addr>() else {
        return Ok(());
    };
    let action = env("ACTION");
    let removed = action == "remove";
    if !removed
        && (!matches!(action.as_str(), "add" | "update")
            || !env("DNSMASQ_DATA_MISSING").is_empty()
            || env("DNSMASQ_INTERFACE").is_empty())
    {
        return Ok(());
    }
    let requested = env("DNSMASQ_REQUESTED_OPTIONS");
    let vendor = env("DNSMASQ_VENDOR_CLASS");
    if action == "update" && requested.is_empty() && vendor.is_empty() {
        return Ok(());
    }
    let path = Path::new(DHCP_CACHE);
    let _lock = lock_cache(path)?;
    let mut entries = read_cache::<BTreeMap<String, DhcpEntry>>(path).unwrap_or_default();
    let matched = if removed {
        None
    } else {
        dhcp_platform(&requested, &vendor)
    };
    let changed = if let Some(platform) = matched {
        let entry = DhcpEntry { ip, platform };
        if entries.get(&mac) == Some(&entry)
            || (entries.len() >= CAPACITY && !entries.contains_key(&mac))
        {
            false
        } else {
            entries.insert(mac, entry);
            true
        }
    } else if !removed || entries.get(&mac).is_some_and(|entry| entry.ip == ip) {
        entries.remove(&mac).is_some()
    } else {
        false
    };
    if changed {
        write_cache(path, &entries)?;
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct Fingerprints {
    ufp: BTreeMap<String, Platform>,
    pub(super) models: BTreeMap<String, String>,
    dhcp: BTreeMap<String, DhcpEntry>,
}

fn apple_hostname_family(hostname: &str) -> Option<Platform> {
    // Apple mobile devices share a DHCP signature. Use the client's reported
    // name only to refine an already confirmed Apple mobile fingerprint.
    let mut iphone = false;
    let mut ipad = false;
    for word in hostname.split(|c: char| !c.is_ascii_alphanumeric()) {
        iphone |= word.eq_ignore_ascii_case("iphone");
        ipad |= word.eq_ignore_ascii_case("ipad");
    }
    match (iphone, ipad) {
        (true, false) => Some(Platform::Ios),
        (false, true) => Some(Platform::Ipados),
        _ => None,
    }
}

impl Fingerprints {
    pub(super) fn read(now: u64) -> Self {
        let cache = read_ufp(now);
        Self {
            ufp: cache.platforms,
            models: cache.models,
            dhcp: read_cache(Path::new(DHCP_CACHE)).unwrap_or_default(),
        }
    }

    pub(super) fn identify(
        &self,
        address: Option<&str>,
        lease: Option<(Address, Option<&str>)>,
        allow_mac: bool,
    ) -> Option<(&'static str, &'static str)> {
        let address = address.and_then(normalized_mac);
        let ufp = address
            .as_ref()
            .and_then(|address| self.ufp.get(address).copied());
        let dhcp = address.as_ref().and_then(|address| {
            let entry = self.dhcp.get(address)?;
            (allow_mac || lease?.0 == (entry.ip.into(), mac(address)?)).then_some(entry.platform)
        });
        let platform = combine(ufp, dhcp)?;
        if platform == Platform::AppleMobile
            && let Some(family) = lease.and_then(|(_, name)| name).and_then(apple_hostname_family)
        {
            return Some((family.name(), "dhcp-hostname"));
        }
        let source = if ufp == Some(platform) {
            "ufp"
        } else {
            "dhcp-fingerprint"
        };
        Some((platform.name(), source))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ufp_requires_specific_evidence_and_resolves_ambiguity() {
        assert_eq!(
            ufp_platform(&json!({"os":[["Windows 10",1,["dhcp_vendorid"]]]})),
            Some(Platform::Windows)
        );
        assert_eq!(
            ufp_platform(&json!({"device":[["iPhone 13",1,["dhcp_req"]]]})),
            Some(Platform::AppleMobile)
        );
        assert_eq!(
            ufp_platform(&json!({"device":[["iPad mini",1,["apple_model"]]]})),
            Some(Platform::Ipados)
        );
        assert_eq!(
            ufp_platform(&json!({"os":[["iOS",1,["dhcp_req","mdns_implicit_device_name"]]]})),
            Some(Platform::AppleMobile)
        );
        assert_eq!(
            ufp_platform(&json!({"device":[["iPad",1,["mdns_device_name"]]]})),
            None
        );
        assert_eq!(
            ufp_platform(&json!({"vendor":[["Apple",3,["mac-oui-001122"]]]})),
            None
        );
        assert_eq!(
            ufp_platform(
                &json!({"os":[["Android 13",1,["dhcp_vendorid"]],["Windows 10",1,["dhcp_vendorid"]]]})
            ),
            None
        );
        assert_eq!(
            ufp_platform(
                &json!({"os":[["Android 13",1,["dhcp_vendorid"]]],"device":[["MacBook Air M2",2,["wifi6"]]]})
            ),
            None
        );
    }

    #[test]
    fn dhcp_signatures_are_exact_and_conflicting_evidence_is_discarded() {
        assert_eq!(
            dhcp_platform("1,3,6,15,26,28,51,58,59,43", ""),
            Some(Platform::Android)
        );
        assert_eq!(
            dhcp_platform("1,121,3,6,15,119,252", ""),
            Some(Platform::AppleMobile)
        );
        assert_eq!(
            dhcp_platform("1,121,3,6,15,108,114,119,162,252,95,44,46", ""),
            Some(Platform::Macos)
        );
        assert_eq!(
            dhcp_platform("1,121,3,6,15,119,252", "android-dhcp-8"),
            None
        );
        assert_eq!(dhcp_platform("", "MSFT 5.0"), Some(Platform::Windows));
        assert_eq!(
            dhcp_platform("", "android-dhcp-16"),
            Some(Platform::Android)
        );
        assert_eq!(dhcp_platform("", "MSFT 5.0 XBOX"), None);
        assert_eq!(
            dhcp_platform("1,121,3,6,15,108,114,119,252", ""),
            Some(Platform::AppleMobile)
        );
        assert_eq!(
            dhcp_platform("1,3,6,15,26,28,51,58,59,43,114,108", "MSFT 5.0"),
            None
        );
        assert_eq!(dhcp_platform("3,1,6", "android-dhcp-other"), None);
    }

    #[test]
    fn dhcp_fingerprint_requires_an_exact_lease_and_keeps_shared_apple_evidence_generic() {
        let addr = "02:00:00:00:00:01";
        let ip = "192.0.2.4".parse::<Ipv4Addr>().unwrap();
        let key = (ip.into(), mac(addr).unwrap());
        let mut readings = Fingerprints::default();
        readings.dhcp.insert(
            addr.into(),
            DhcpEntry {
                ip,
                platform: Platform::AppleMobile,
            },
        );
        assert_eq!(readings.identify(Some(addr), None, false), None);
        assert_eq!(readings.identify(Some(addr), None, true), Some(("apple-mobile", "dhcp-fingerprint")));
        assert_eq!(
            readings.identify(Some(addr), Some((key, None)), false),
            Some(("apple-mobile", "dhcp-fingerprint"))
        );
        assert_eq!(
            readings.identify(Some(addr), Some((key, Some("my-iPhone"))), false),
            Some(("ios", "dhcp-hostname"))
        );
        assert_eq!(
            readings.identify(Some(addr), Some((key, Some("iPad-mini"))), false),
            Some(("ipados", "dhcp-hostname"))
        );
        assert_eq!(
            readings.identify(Some(addr), Some((key, Some("iPhone-iPad"))), false),
            Some(("apple-mobile", "dhcp-fingerprint"))
        );
        let other = ("192.0.2.5".parse().unwrap(), key.1);
        assert_eq!(readings.identify(Some(addr), Some((other, Some("iPhone"))), false), None);
        readings.ufp.insert(addr.into(), Platform::Ipados);
        assert_eq!(
            readings.identify(Some(addr), Some((key, Some("iPhone"))), false),
            Some(("ipados", "ufp"))
        );
        readings.ufp.insert(addr.into(), Platform::Windows);
        assert_eq!(readings.identify(Some(addr), Some((key, None)), false), None);
    }
}

#[test]
fn models_require_unique_direct_evidence() {
    use serde_json::json;
    assert_eq!(ufp_model(&json!({"device":[["iPhone 13",3,["apple_model"]]]})).as_deref(), Some("iPhone 13"));
    assert!(ufp_model(&json!({"device":[["iPhone 13",3,["dhcp_req"]]]})).is_none());
    assert!(ufp_model(&json!({"device":[["A",3,["wifi6"]],["B",3,["wifi6"]]]})).is_none());
}
