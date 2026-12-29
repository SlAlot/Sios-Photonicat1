//! Allocation-free decisions for adapters. No AT, queue or routing writes.
#[derive(Default, Clone, Copy)]
struct Side {
    first: u64,
    last: u64,
    rate: u64,
    mean: u64,
    score: u8,
}
#[derive(Default)]
pub struct GameWindow([Side; 2]);
impl GameWindow {
    // Per-flow UDP deltas, monotonic milliseconds. Caller excludes DNS, RTC, QUIC and NTP.
    pub fn sample(
        &mut self,
        down: bool,
        now: u64,
        elapsed: u64,
        bytes: u64,
        packets: u64,
        known: bool,
    ) {
        let s = &mut self.0[down as usize];
        if elapsed < 500 {
            return;
        }
        let rate = packets.saturating_mul(1000) / elapsed;
        if elapsed >= 10000
            || now < elapsed
            || now <= s.last
            || packets < 3
            || rate < (if known { 4 } else { 10 })
            || rate > 160
            || bytes < packets * 32
            || bytes > packets * (if known { 512 } else { 352 })
        {
            *s = Side::default();
            return;
        }
        if s.score == 0 || now - s.last >= 10000 || rate > 3 * s.rate || rate * 3 < s.rate {
            s.first = now - elapsed;
            s.score = 0
        }
        s.score = (s.score + 1).min(3);
        s.mean = bytes / packets;
        s.last = now;
        s.rate = rate
    }
    pub fn suspected(&self, now: u64) -> bool {
        let [u, d] = self.0;
        if (45..=55).contains(&u.rate)
            && (45..=55).contains(&d.rate)
            && u.mean.abs_diff(d.mean) < 24
        {
            return false;
        }
        self.0
            .iter()
            .all(|s| s.score >= 2 && now >= s.last && now - s.last < 10000 && now - s.first >= 3000)
    }
}
#[derive(PartialEq, Debug)]
pub enum Decision {
    Unavailable,
    Observe,
    Eligible,
    Hit,
}
pub fn scheduling(
    sample_fresh: bool,
    path_verified: bool,
    readback: bool,
    matched_packets: Option<(u64, u64)>,
) -> Decision {
    if !sample_fresh {
        return Decision::Unavailable;
    }
    if !path_verified || !readback {
        return Decision::Observe;
    }
    match matched_packets {
        Some((a, b)) if b > a => Decision::Hit,
        _ => Decision::Eligible,
    }
}
#[derive(Clone, PartialEq, Debug)]
pub struct Modem<'a> {
    pub instance: &'a str,
    pub bus: &'a str,
    pub generation: u64,
    pub data_ifindex: u32,
    pub control: &'a str,
    pub model: &'a str,
}
impl Modem<'_> {
    pub fn can_query(&self, current: &Self, dial_ready: bool, allowed: &[&str]) -> bool {
        dial_ready
            && self == current
            && self.generation != 0
            && self.data_ifindex != 0
            && [self.instance, self.bus, self.control, self.model]
                .iter()
                .all(|v| !v.trim().is_empty())
            && allowed.contains(&self.model)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bidirectional_and_expires() {
        let mut w = GameWindow::default();
        for t in [1000, 2000, 3000] {
            w.sample(false, t, 1000, 4000, 40, false);
            assert!(!w.suspected(t));
        }
        for t in [1000, 2000, 3000] {
            w.sample(true, t, 1000, 8000, 40, false);
        }
        assert!(w.suspected(3000));
        assert!(!w.suspected(13000));
        for t in [4000, 5000] {
            for dir in [true, false] {
                w.sample(dir, t, 1000, 5000, 50, false)
            }
        }
        assert!(!w.suspected(5000))
    }
    #[test]
    fn no_false_hits() {
        assert_eq!(
            scheduling(true, false, true, Some((0, 100))),
            Decision::Observe
        );
        assert_eq!(
            scheduling(true, true, true, Some((9, 1))),
            Decision::Eligible
        );
        assert_eq!(
            scheduling(false, true, true, Some((0, 1))),
            Decision::Unavailable
        )
    }
    #[test]
    fn same_port_new_owner() {
        let old = Modem {
            instance: "a",
            bus: "usb",
            generation: 1,
            data_ifindex: 3,
            control: "tty",
            model: "a",
        };
        let mut new = old.clone();
        new.generation += 1;
        assert!(!old.can_query(&new, true, &["a"]));
        assert!(!old.can_query(&old, true, &["b"]));
        assert!(!old.can_query(&old, false, &["a"]))
    }
}
