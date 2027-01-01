// One netifd dump per interval. Count the L3 device, never its lower port,
// a proxy tunnel, a LAN bridge or a second IPv6 alias of the same interface.
fn counters() -> (Sample, bool, bool) {
    let cell = crate::pcat::quota_target().and_then(|(dev, _)| device_counters(&dev));
    let dump = crate::platform::call("network.interface", "dump", json!({})).ok();
    sample_links(cell, dump.as_ref(), device_counters)
}

fn sample_links(
    cell: Option<Counters>,
    dump: Option<&Value>,
    read: impl Fn(&str) -> Option<Counters>,
) -> (Sample, bool, bool) {
    let mut sample = Sample::default();
    let observed = cell.is_some();
    if let Some(c) = cell {
        sample.insert(c, true);
    }
    let Some(links) = dump.and_then(|d| d["interface"].as_array()) else {
        return (sample, observed, true);
    };
    let mut missing = false;
    let mut seen = std::collections::HashSet::new();
    for link in links {
        if !matches!(
            link["interface"].as_str(),
            Some("wan" | "wan6" | "sios_sta" | "sios_usb")
        ) || link["up"] == false
        {
            continue;
        }
        let Some(dev) = link["l3_device"]
            .as_str()
            .filter(|d| crate::platform::valid_ifname(d))
        else {
            missing = true;
            continue;
        };
        if link["up"] != true
            || links.iter().any(|other| {
                other["interface"] == "lan" && (other["l3_device"] == dev || other["device"] == dev)
            })
        {
            missing = true;
            continue;
        }
        // A WAN6 alias can name the lower Ethernet port of a live PPPoE
        // session. Its counters already include the PPPoE frames.
        if link["interface"] == "wan6"
            && links.iter().any(|wan| {
                wan["interface"] == "wan"
                    && wan["up"] == true
                    && wan["proto"] == "pppoe"
                    && wan["device"] == dev
                    && wan["l3_device"]
                        .as_str()
                        .is_some_and(|ppp| ppp != dev && crate::platform::valid_ifname(ppp))
            })
        {
            continue;
        }
        if !seen.insert(dev) {
            continue;
        }
        match read(dev) {
            Some(c) => sample.insert(c, false),
            None => missing = true,
        }
    }
    (sample, observed, missing)
}

#[test]
fn swrt_wan_ledger_isolates_cell_and_preserves_old_totals() {
    let old = Totals {
        date: 20261201,
        today: 31,
        month: 65,
        ..Default::default()
    };
    let saved = serde_json::to_vec(&old).unwrap();
    let mut both = serde_json::from_slice::<Ledgers>(&saved)
        .unwrap()
        .from_legacy();
    assert_eq!(both.all.as_ref(), Some(&old));
    let dump = json!({"interface":[
        {"interface":"wan","up":true,"device":"lower","l3_device":"pppoe-test"},
        {"interface":"wan6","up":true,"l3_device":"pppoe-test"},
        {"interface":"sios_sta","up":true,"l3_device":"sta0"},
        {"interface":"sios_usb","up":true,"l3_device":"usb0"},
        {"interface":"lan","up":true,"l3_device":"bridge"},
        {"interface":"proxy","up":true,"l3_device":"tun0"}
    ]});
    let take = |n, cell| {
        let counter = |ifindex, dev: &str| Counters {
            ifindex,
            device: dev.into(),
            rx: n * ifindex,
            tx: n,
        };
        sample_links(
            if cell { Some(counter(1, "data")) } else { None },
            Some(&dump),
            |dev| {
                Some(counter(
                    match dev {
                        "pppoe-test" => 2,
                        "sta0" => 3,
                        "usb0" => 4,
                        _ => panic!(),
                    },
                    dev,
                ))
            },
        )
    };
    let (first, _, _) = take(100, true);
    let (now, observed, missing) = take(110, true);
    assert!(observed && !missing && now.len() == 4);
    let change = now.delta(&first);
    assert_eq!(change.all, Some((100, 40)));
    assert_eq!(change.cellular, Some((10, 10)));
    let china = ChinaMinute {
        date: old.date,
        minute: 60,
    };
    both.cell.record_split(
        old.date,
        china,
        MonthlyReset::default(),
        true,
        change.cellular,
    );
    both.all.as_mut().unwrap().record_split(
        old.date,
        china,
        MonthlyReset::default(),
        true,
        change.all,
    );
    let saved = serde_json::to_vec(&both).unwrap();
    assert_eq!(serde_json::from_slice::<Totals>(&saved).unwrap().today, 51);
    assert_eq!(
        serde_json::from_slice::<Ledgers>(&saved)
            .unwrap()
            .all
            .unwrap()
            .today,
        171
    );
    let (last, observed, _) = take(120, false);
    let change = last.delta(&now);
    assert!(!observed && change.partial && change.rates(SAMPLE).is_none());
    assert_eq!(change.all, Some((90, 30)));
    assert_eq!(change.cellular, None);
    assert!(sample_links(None, None, |_| panic!()).2);
}

#[test]
fn swrt_skip_pppoe_lower_port_even_when_wan6_appears_first() {
    let mut dump = json!({"interface":[
        {"interface":"wan6","up":true,"l3_device":"lower"},
        {"interface":"wan","up":true,"proto":"pppoe","device":"lower","l3_device":"pppoe-test"}
    ]});
    for (up, expected) in [(true, "pppoe-test"), (false, "lower")] {
        dump["interface"][1]["up"] = json!(up);
        let (sample, _, missing) = sample_links(None, Some(&dump), |dev| {
            assert_eq!(dev, expected);
            Some(Counters {
                ifindex: 7,
                device: dev.into(),
                rx: 1,
                tx: 2,
            })
        });
        assert_eq!(sample.len(), 1);
        assert!(!missing);
    }
}
