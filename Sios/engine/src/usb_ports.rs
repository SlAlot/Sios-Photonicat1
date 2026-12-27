//! Called by the optional net hotplug hook. Names are tied to the physical USB path,
//! so a later host/gadget enumeration cannot exchange the WAN and LAN interfaces.
use crate::platform::{Error, Result};
use serde_json::{Value, json};
#[cfg(feature = "usb-tether")]
use std::path::PathBuf;
use std::{fs, path::Path};

fn board_ok() -> bool {
    fs::read_to_string("/tmp/sysinfo/board_name")
        .is_ok_and(|b| !b.trim().is_empty() && b.trim() != "nradio,wt9106")
}
fn board_name() -> String {
    fs::read_to_string("/tmp/sysinfo/board_name")
        .unwrap_or_default()
        .trim()
        .to_owned()
}
fn role_enabled(role: &str, board: &str) -> bool {
    match role {
        "usb_tether" => crate::extra_links::usb_enabled("usb_tether", board),
        "usb_output" => {
            #[cfg(feature = "usb-output")]
            {
                crate::extra_links::usb_output_profile(board).is_some()
            }
            #[cfg(not(feature = "usb-output"))]
            {
                false
            }
        }
        _ => false,
    }
}
fn netname(s: &str) -> bool {
    (1..16).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && !s.starts_with('.')
}
#[cfg(feature = "usb-tether")]
fn tether_driver(name: &str) -> bool {
    matches!(name, "rndis_host" | "cdc_ether" | "cdc_ncm")
}
#[cfg(feature = "usb-tether")]
fn modem_driver(name: &str) -> bool {
    matches!(
        name,
        "qmi_wwan" | "cdc_mbim" | "option" | "qcserial" | "cdc_acm"
    )
}
#[cfg(feature = "usb-tether")]
fn usb_parent(device: &Path) -> Option<PathBuf> {
    device
        .ancestors()
        .take(9)
        .find(|path| path.join("idVendor").is_file() && path.join("idProduct").is_file())
        .map(Path::to_owned)
}
#[cfg(feature = "usb-tether")]
fn tether(device: &Path, event: &str) -> bool {
    let driver = fs::read_link(device.join("driver")).ok();
    let driver = driver
        .as_deref()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if !tether_driver(driver) || event.lines().any(|l| l == "DEVTYPE=wwan") {
        return false;
    }
    let Some(parent) = usb_parent(device) else {
        return false;
    };
    let Ok(entries) = fs::read_dir(parent) else {
        return false;
    };
    !entries.flatten().any(|e| {
        let p = e.path();
        let d = fs::read_link(p.join("driver")).ok();
        p.join("usbmisc").exists()
            || p.join("wwan").exists()
            || d.as_deref()
                .and_then(Path::file_name)
                .and_then(|s| s.to_str())
                .is_some_and(modem_driver)
    })
}
#[cfg(feature = "usb-output")]
fn gadget(device: &Path, _event: &str) -> bool {
    let root = device.to_string_lossy();
    let Some((udc, _, _)) = crate::extra_links::usb_output_profile(&board_name()) else {
        return false;
    };
    root.contains("/usb_gadget/sios/")
        && fs::read_to_string(format!("/sys/class/udc/{udc}/function"))
            .is_ok_and(|f| f.trim() == "sios")
}
fn identify_at(sys: &Path, name: &str) -> Option<(&'static str, String)> {
    if !netname(name) {
        return None;
    }
    let net = sys.join(name);
    let device = fs::canonicalize(net.join("device")).ok()?;
    let event = fs::read_to_string(net.join("uevent")).ok()?;
    let identity = device.to_str()?.bytes().fold(2166136261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16777619)
    });
    #[cfg(feature = "usb-tether")]
    if tether(&device, &event) {
        return Some(("usb_tether", format!("st{identity:08x}")));
    }
    #[cfg(feature = "usb-output")]
    if gadget(&device, &event) {
        return Some(("usb_output", format!("sg{identity:08x}")));
    }
    None
}
#[cfg(feature = "usb-output")]
pub fn output_available(board: &str) -> bool {
    output_available_at(board, Path::new("/sys/class/udc"))
}
#[cfg(feature = "usb-output")]
fn output_available_at(board: &str, controllers: &Path) -> bool {
    let Some((udc, _, _)) = crate::extra_links::usb_output_profile(board) else {
        return false;
    };
    let controller = controllers.join(udc);
    controller.join("device").exists()
        && match fs::read_to_string(controller.join("function")) {
            Ok(owner) => owner.trim().is_empty() || owner.trim() == "sios",
            Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        }
}
#[cfg(not(feature = "usb-output"))]
pub fn output_available(_board: &str) -> bool {
    false
}
pub fn candidates(kind: &str) -> Vec<String> {
    if kind == "usb_output" {
        return if output_available(&board_name()) {
            vec!["siosg0".to_owned()]
        } else {
            Vec::new()
        };
    }
    if !board_ok() || !crate::extra_links::usb_enabled("usb_tether", &board_name()) {
        return vec![];
    }
    let sys = Path::new("/sys/class/net");
    fs::read_dir(sys)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let (role, alias) = identify_at(sys, &name)?;
            (role == kind && alias == name).then_some(name)
        })
        .collect()
}
pub fn identify(name: &str) -> Result<Value> {
    let sys = Path::new("/sys/class/net");
    let board = board_name();
    if board_ok()
        && let Some((role, alias)) = identify_at(sys, name)
        && role_enabled(role, &board)
        && name != alias
        && !sys.join(&alias).exists()
        && !sys.join(name).join("master").exists()
    {
        return Ok(json!({"ifname":alias}));
    }
    Err(Error::new("unsupported", "USB 接口不适用。"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "usb-output")]
    #[test]
    fn output_needs_the_profiled_controller_and_an_available_function() {
        let board = env!("SIOS_USB_DEVICE_BOARD");
        let root = std::env::temp_dir().join(format!("sios-udc-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let controller = root.join(env!("SIOS_USB_DEVICE_UDC"));
        assert!(!output_available_at(board, &root));
        fs::create_dir_all(controller.join("device")).unwrap();
        assert!(output_available_at(board, &root));
        assert!(!output_available_at("nradio,wt9106", &root));
        for (owner, available) in [("\n", true), ("sios\n", true), ("other\n", false)] {
            fs::write(controller.join("function"), owner).unwrap();
            assert_eq!(output_available_at(board, &root), available);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn usb_hotplug_roles_are_bound_to_the_compiled_board() {
        #[cfg(feature = "usb-tether")]
        {
            let board = env!("SIOS_USB_HOST_BOARD");
            assert!(role_enabled("usb_tether", board));
            assert!(!role_enabled("usb_tether", "another,vendor-board"));
            assert!(!role_enabled("usb_tether", "nradio,wt9106"));
        }
        #[cfg(not(feature = "usb-tether"))]
        assert!(!role_enabled("usb_tether", "vendor,board"));

        #[cfg(feature = "usb-output")]
        {
            let board = env!("SIOS_USB_DEVICE_BOARD");
            assert!(role_enabled("usb_output", board));
            assert!(!role_enabled("usb_output", "another,vendor-board"));
            assert!(!role_enabled("usb_output", "nradio,wt9106"));
        }
        #[cfg(not(feature = "usb-output"))]
        assert!(!role_enabled("usb_output", "vendor,board"));
    }

    #[cfg(all(unix, feature = "usb-tether"))]
    #[test]
    fn only_usb_ethernet_devices_without_modem_functions_are_tether_candidates() {
        use std::os::unix::fs::symlink;

        let root = std::env::temp_dir().join(format!("sios-usb-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let device = root.join("devices/usb1/1-1");
        let ethernet = device.join("1-1:1.0");
        fs::create_dir_all(&ethernet).unwrap();
        fs::write(device.join("idVendor"), "1234").unwrap();
        fs::write(device.join("idProduct"), "5678").unwrap();
        symlink("/sys/bus/usb/drivers/cdc_ether", ethernet.join("driver")).unwrap();

        assert!(tether(&ethernet, "INTERFACE=usb0\n",));
        assert!(!tether(&ethernet, "INTERFACE=wwan0\nDEVTYPE=wwan\n"));

        let modem = device.join("1-1:1.1");
        fs::create_dir_all(&modem).unwrap();
        symlink("/sys/bus/usb/drivers/qmi_wwan", modem.join("driver")).unwrap();
        assert!(!tether(&ethernet, "INTERFACE=usb0\n"));
        fs::remove_dir_all(root).unwrap();
    }
}
