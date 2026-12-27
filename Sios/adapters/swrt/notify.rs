// Extends the existing Sios notification store using only SWRT observations.
// Do not start the vendor-specific radio monitor or its firmware updater.
pub(super) fn swrt_watch() {
    let mut health = SystemHealthWatch::default();
    let mut storage = StorageWatch::default();
    let mut old = std::collections::BTreeMap::new();
    loop {
        let settings = read_settings();
        if settings.allows("system") {
            health.scan()
        }
        if settings.allows("usb") {
            storage.scan()
        }
        if let Ok(ports) = crate::pcat::uplink() {
            for (key, title) in [("carrier", "WAN"), ("lan_carrier", "LAN")] {
                if let Some(up) = ports[key].as_bool() {
                    if old.insert(title, up) == Some(!up) && settings.allows("wired") {
                        let body = if up {
                            "网线已连接"
                        } else {
                            "网线已断开"
                        };
                        publish(item(
                            "wired",
                            "port",
                            title,
                            body.to_owned(),
                            "#internet/ports",
                        ));
                    }
                }
            }
        }
        thread::sleep(SAMPLE_INTERVAL);
    }
}
