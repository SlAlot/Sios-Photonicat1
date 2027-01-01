// Extends the existing Sios notification store using only SWRT observations.
// Do not start the vendor-specific radio monitor or its firmware updater.
pub(super) fn swrt_watch() {
    let mut health = SystemHealthWatch::default();
    let mut storage = StorageWatch::default();
    let mut links = [LinkNotice::default(), LinkNotice::default()];
    loop {
        let settings = read_settings();
        if settings.allows("system") {
            health.scan()
        }
        if settings.allows("usb") {
            storage.scan()
        }
        let ports = crate::pcat::uplink().unwrap_or_default();
        for (watch, (key, device)) in links
            .iter_mut()
            .zip([("carrier", "wan_device"), ("lan_carrier", "lan_device")])
        {
            let Some(connected) = watch.observe(ports[key].as_bool(), Instant::now()) else {
                continue;
            };
            if !settings.allows("wired") {
                watch.burst = None;
                continue;
            }
            let speed = ports[device].as_str().and_then(|name| {
                if !connected || name.contains('/') || name.is_empty() {
                    return None;
                }
                std::fs::read_to_string(format!("/sys/class/net/{name}/speed"))
                    .ok()?
                    .trim()
                    .parse::<i32>()
                    .ok()
                    .filter(|n| *n > 0)
            });
            let title = if key == "lan_carrier" {
                "LAN 网口"
            } else {
                match (ports["port_mode"].as_str(), ports["role"].as_str()) {
                    (Some("wan"), _) => "可配置网口（当前已设置 WAN）",
                    (Some("lan"), _) => "可配置网口（当前已设置 LAN）",
                    (Some("auto"), Some("lan")) if connected => "可配置网口（自动识别为 LAN）",
                    (Some("auto"), Some("wan"))
                        if connected && ports["detection"] != "detecting" =>
                    {
                        "可配置网口（自动识别为 WAN）"
                    }
                    (Some("auto"), _) => "可配置网口（自动识别）",
                    _ => "可配置网口",
                }
            };
            let text = match (connected, speed) {
                (true, Some(speed)) => format!("物理链路已连通 · 协商速率：{speed}Mbps"),
                (true, None) => "物理链路已连通".into(),
                (false, _) => "物理链路已断开".into(),
            };
            let notice = item("wired", "port", title, text, "#internet/ports");
            let now = Instant::now();
            if let Ok(burst) = mutate_store(false, |store| {
                if let Some((id, last, drops)) = watch.burst
                    && now.duration_since(last) < Duration::from_secs(60)
                    && (connected || drops > 0)
                    && let Some(pos) = store
                        .items
                        .iter()
                        .position(|row| row.id == id && row.category == "wired")
                {
                    let count = drops.saturating_add(u32::from(!connected));
                    let mut next = notice;
                    next.id = id;
                    next.body.push_str(&format!(" · 本轮断开 {count} 次"));
                    store.items.remove(pos);
                    store.items.insert(0, next);
                    store.revision = store.revision.wrapping_add(1);
                    (id, now, count)
                } else {
                    (store.push(notice), now, u32::from(!connected))
                }
            }) {
                watch.burst = Some(burst);
            }
        }
        thread::sleep(SAMPLE_INTERVAL);
    }
}

// Reuse the existing scan. A missing reading breaks confirmation.
#[derive(Default)]
struct LinkNotice {
    stable: Option<bool>,
    pending: Option<Instant>,
    burst: Option<(u64, Instant, u32)>,
}
impl LinkNotice {
    fn observe(&mut self, value: Option<bool>, now: Instant) -> Option<bool> {
        let Some(value) = value else {
            self.pending = None;
            return None;
        };
        if *self.stable.get_or_insert(value) == value {
            self.pending = None;
            return None;
        }
        if now.duration_since(*self.pending.get_or_insert(now)) < Duration::from_secs(4) {
            return None;
        }
        self.stable = Some(value);
        self.pending = None;
        Some(value)
    }
}

#[test]
fn swrt_carrier_requires_stable_evidence() {
    let mut link = LinkNotice::default();
    let start = Instant::now();
    let mut sample = |seconds, value| link.observe(value, start + Duration::from_secs(seconds));
    assert_eq!(sample(0, Some(true)), None);
    assert_eq!(sample(12, Some(false)), None);
    assert_eq!(sample(24, None), None);
    assert_eq!(sample(36, Some(false)), None);
    assert_eq!(sample(48, Some(true)), None);
    assert_eq!(sample(60, Some(false)), None);
    assert_eq!(sample(72, Some(false)), Some(false));
    assert_eq!(sample(84, Some(false)), None);
    assert_eq!(sample(96, Some(true)), None);
    assert_eq!(sample(108, Some(true)), Some(true));
}
