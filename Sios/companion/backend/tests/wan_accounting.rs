use wlmb_server::wan_meter::{Counters, Sample};

#[test]
fn separate_ledgers_and_restart() {
    use wlmb_server::traffic::{Date, MultiWan};
    let mut meter = MultiWan::default();
    let date = Some(Date::parse("2026-10-12").unwrap());
    let read = |rx| {
        let mut sample = Sample::default();
        for ifindex in [1, 2, 2] {
            sample.insert(
                Counters {
                    device: format!("wan{ifindex}"),
                    ifindex,
                    rx,
                    tx: 0,
                },
                ifindex == 2,
            );
        }
        sample
    };
    meter.sample(date, read(50)).unwrap();
    meter.sample(date, read(60)).unwrap();
    assert_eq!(meter.public()["todayBytes"], 20);
    assert_eq!(meter.cellular().public()["monthBytes"], 10);
    let (all, cell) = meter.checkpoint().unwrap();
    let mut meter = MultiWan::restore(&all, &cell).unwrap();
    meter.sample(date, read(500)).unwrap();
    meter.sample(date, read(505)).unwrap();
    assert_eq!(meter.public()["todayBytes"], 30);
    assert_eq!(meter.public()["monthDownBytes"], 30);
    assert_eq!(meter.public()["todayUpBytes"], 0);
    assert_eq!(meter.cellular().public()["monthBytes"], 15);
}

#[test]
fn directional_history_and_partial_intervals() {
    use wlmb_server::traffic::{Date, MultiWan};
    use std::time::Duration;
    let mut meter = MultiWan::default();
    let date = Some(Date::parse("2026-10-12").unwrap());
    let read = |n| {
        let mut s = Sample::default();
        s.insert(
            Counters {
                device: "a".into(),
                ifindex: 1,
                rx: n,
                tx: n * 3,
            },
            false,
        );
        s
    };
    let seconds = Duration::from_secs(2);
    assert!(
        meter
            .sample(date, read(10))
            .unwrap()
            .rates(seconds)
            .is_none()
    );
    let change = meter.sample(date, read(30)).unwrap();
    assert_eq!(change.rates(seconds).unwrap()["uploadBytesPerSecond"], 30.0);
    assert!(change.rates(Duration::ZERO).is_none());
    let (all, cell) = meter.checkpoint().unwrap();
    let mut old: serde_json::Value = serde_json::from_slice(&all).unwrap();
    old.as_object_mut()
        .unwrap()
        .retain(|k, _| !k.ends_with("UpBytes") && !k.ends_with("DownBytes"));
    let mut meter = MultiWan::restore(&serde_json::to_vec(&old).unwrap(), &cell).unwrap();
    meter.sample(date, read(100)).unwrap();
    meter.sample(date, read(110)).unwrap();
    assert_eq!(meter.public()["todayPartial"], true);
    assert_eq!(meter.public()["todayBytes"], 120);
    assert_eq!(meter.public()["todayUpBytes"], 30);
    meter
        .sample(Some(Date::parse("2026-10-13").unwrap()), read(111))
        .unwrap();
    assert_eq!(meter.public()["todayPartial"], false);
    assert_eq!(meter.public()["todayDownBytes"], 1);
    assert_eq!(meter.public()["monthPartial"], true);
    assert!(
        meter
            .sample(date, read(2))
            .unwrap()
            .rates(seconds)
            .is_none()
    );
}
