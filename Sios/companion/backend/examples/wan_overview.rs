// Synthetic input for the offline provider exercise. No probing or device writes.
use serde_json::json;
use std::time::Duration;
use wlmb_server::{
    traffic::{Date, MultiWan},
    wan_meter::{Counters, Sample},
};

fn snapshot(step: u64) -> Sample {
    let mut sample = Sample::default();
    for (name, ifindex, down, up, cell) in [
        ("wan", 1, 600_000, 100_000, false),
        ("mobile", 2, 400_000, 150_000, true),
        ("mobile", 2, 400_000, 150_000, true), // same device via v6
    ] {
        sample.insert(
            Counters {
                device: name.into(),
                ifindex,
                rx: 500 + down * step,
                tx: 100 + up * step,
            },
            cell,
        );
    }
    sample
}

fn main() {
    let mut meter = MultiWan::default();
    let day = Some(Date::parse("2026-12-12").unwrap());
    meter.sample(day, snapshot(0)).unwrap();
    let delta = meter.sample(day, snapshot(2)).unwrap();
    assert_eq!(delta.cellular, Some((800_000, 300_000)));
    let (all, cell) = meter.checkpoint().unwrap();
    let mut restored = MultiWan::restore(&all, &cell).unwrap();
    restored.sample(day, snapshot(2)).unwrap();
    let delta = restored.sample(day, snapshot(4)).unwrap();
    assert_eq!(restored.cellular().public()["monthBytes"], 2_200_000);
    println!(
        "{}",
        json!({"traffic":restored.public(),"rates":delta.rates(Duration::from_secs(2))})
    );
}
