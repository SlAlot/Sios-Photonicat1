use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UsbTetherBackup {
    enabled: bool,
}

fn inspect(s: &Snapshot) -> Result<UsbTetherBackup> {
    let row = table(s, "network")?.get(USB);
    if let Some(row) = row
        && (!owned(row, "interface")
            || row["proto"] != "dhcp"
            || row["delegate"] != "0"
            || row["metric"] != "5"
            || !row["device"].as_str().is_some_and(valid_dev)
            || !row.as_object().unwrap().keys().all(|key| {
                matches!(
                    key.as_str(),
                    ".type" | "sios_managed" | "proto" | "delegate" | "metric" | "device"
                )
            }))
    {
        return Err(err("现有 USB 上联由其他服务管理或包含无法恢复的选项。"));
    }
    firewall(&mut Plan::default(), s, USB, row.is_some(), row.is_some())?;
    Ok(UsbTetherBackup {
        enabled: row.is_some(),
    })
}

pub(crate) fn backup_usb_tether(s: &Snapshot, board: &str) -> Option<UsbTetherBackup> {
    usb_enabled("usb_tether", board)
        .then(|| inspect(s).ok())
        .flatten()
}

pub(crate) fn usb_tether_membership_changes(s: &Snapshot, data: &UsbTetherBackup) -> bool {
    data.enabled
        != s.get("network")
            .is_some_and(|network| network.get(USB).is_some())
}

pub(crate) fn usb_tether_changed(before: &Snapshot, after: &Snapshot) -> bool {
    before["network"].get(USB) != after["network"].get(USB)
}

fn plan(s: &Snapshot, data: UsbTetherBackup, devices: &[String]) -> Result<Plan> {
    let current = inspect(s)?;
    if !data.enabled {
        return if current.enabled {
            build("usb_tether", &json!({"enabled":false}), s, &[])
        } else {
            Ok(Plan::default())
        };
    }
    let previous = s["network"][USB]["device"].as_str();
    let mut eligible = devices
        .iter()
        .filter(|device| valid_dev(device) && unused(s, device, USB).is_ok());
    if eligible
        .clone()
        .any(|device| Some(device.as_str()) == previous)
    {
        return Ok(Plan::default());
    }
    let device = eligible
        .next()
        .filter(|_| eligible.next().is_none())
        .ok_or_else(|| err("请仅连接一台开启 USB 网络共享的设备，再检查此备份。"))?;
    if current.enabled {
        // Preserve the existing logical uplink and its failover/aggregation assignment.
        let mut p = Plan::default();
        p.set("network", USB, json!({"device":device}));
        Ok(p)
    } else {
        build(
            "usb_tether",
            &json!({"enabled":true,"device":device}),
            s,
            devices,
        )
    }
}

pub(crate) fn restore_usb_tether(s: &Snapshot, data: UsbTetherBackup) -> Result<Plan> {
    gate("usb_tether")?;
    plan(s, data, &usb_devices("usb_tether"))
}

pub(crate) fn verify_usb_tether_restore(s: &Snapshot) -> Result<()> {
    if s["network"].get(USB).is_some() {
        return verify("usb_tether", s);
    }
    let dump = call("network.interface", "dump", json!({}))?;
    if dump["interface"]
        .as_array()
        .is_some_and(|rows| !rows.iter().any(|row| row["interface"] == USB))
    {
        Ok(())
    } else {
        Err(err("等待设备移除 USB 上联。"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Snapshot {
        Snapshot::from([
            (
                "network".into(),
                json!({"wan":{".type":"interface","device":"eth0"}}),
            ),
            (
                "firewall".into(),
                json!({"zone":{".type":"zone","name":"wan","network":["wan"],"masq":"1","input":"REJECT","forward":"REJECT"},"forward":{".type":"forwarding","src":"lan","dest":"wan"},"foreign":{".type":"rule","name":"unrelated"}}),
            ),
        ])
    }

    #[test]
    fn only_logical_settings_are_exported_and_rebound_to_the_target() {
        let base = fixture();
        let source = plan(
            &base,
            UsbTetherBackup { enabled: true },
            &["old_usb".into()],
        )
        .unwrap()
        .expected(&base)
        .unwrap();
        let archive = serde_json::to_value(inspect(&source).unwrap()).unwrap();
        assert_eq!(archive, json!({"enabled":true}));
        assert!(backup_usb_tether(&source, "nradio,wt9106").is_none());
        let staged = plan(
            &source,
            serde_json::from_value(archive).unwrap(),
            &["new_usb".into()],
        )
        .unwrap()
        .expected(&source)
        .unwrap();
        assert_eq!(staged["network"][USB]["device"], "new_usb");
        assert_eq!(staged["firewall"], source["firewall"]);
        assert!(usb_tether_changed(&source, &staged));
        assert!(usb_tether_membership_changes(
            &staged,
            &UsbTetherBackup { enabled: false }
        ));
        let reverted = plan(&staged, UsbTetherBackup { enabled: false }, &[])
            .unwrap()
            .expected(&staged)
            .unwrap();
        assert_eq!(reverted, base);
    }

    #[test]
    fn refuses_missing_ambiguous_or_already_owned_adapters() {
        let mut s = fixture();
        for devices in [vec![], vec!["a".into(), "b".into()], vec!["eth0".into()]] {
            assert!(plan(&s, UsbTetherBackup { enabled: true }, &devices).is_err());
        }
        let before = plan(&s, UsbTetherBackup { enabled: true }, &["a".into()])
            .unwrap()
            .expected(&s)
            .unwrap();
        assert!(
            plan(
                &before,
                UsbTetherBackup { enabled: true },
                &["a".into(), "b".into()]
            )
            .unwrap()
            .changes
            .is_empty()
        );
        s.get_mut("network").unwrap()[USB] = json!({".type":"interface","proto":"dhcp"});
        assert!(plan(&s, UsbTetherBackup { enabled: false }, &[]).is_err());
        assert!(
            serde_json::from_value::<UsbTetherBackup>(json!({"enabled":true,"device":"eth0"}))
                .is_err()
        );
    }
}
