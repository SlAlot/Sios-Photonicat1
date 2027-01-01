//! One snapshot per accounting boundary. Never add raw hardware counters to
//! netdev totals if the driver has already reconciled those counters.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Counters {
    pub device: String,
    pub ifindex: u64,
    pub rx: u64,
    pub tx: u64,
}
impl Counters {
    pub fn split_delta(&self, old: &Self) -> Option<(u64, u64)> {
        if self.device != old.device || self.ifindex != old.ifindex {
            return None;
        }
        Some((self.rx.checked_sub(old.rx)?, self.tx.checked_sub(old.tx)?))
    }
}
#[derive(Clone, Debug, Default)]
pub struct Sample(Vec<(Counters, bool)>, bool);
#[derive(Debug, Default, PartialEq)]
pub struct Change {
    pub all: Option<(u64, u64)>,
    pub cellular: Option<(u64, u64)>,
    pub partial: bool,
}
impl Change {
    /// Pass the elapsed monotonic interval between these two samples.
    pub fn rates(&self, elapsed: std::time::Duration) -> Option<serde_json::Value> {
        let seconds = elapsed.as_secs_f64();
        if self.partial || !(0.2..=30.).contains(&seconds) {
            return None;
        }
        let (down, up) = self.all?;
        Some(
            serde_json::json!({"downloadBytesPerSecond":down as f64/seconds,"uploadBytesPerSecond":up as f64/seconds}),
        )
    }
}
fn add(dst: &mut Option<(u64, u64)>, (rx, tx): (u64, u64)) {
    let (down, up) = dst.get_or_insert((0, 0));
    *down = down.saturating_add(rx);
    *up = up.saturating_add(tx);
}
impl Sample {
    pub fn insert(&mut self, c: Counters, cellular: bool) {
        if c.ifindex == 0 || c.device.is_empty() {
            self.1 = true;
            return;
        }
        if let Some((_, cell)) = self.0.iter_mut().find(|(v, _)| v.ifindex == c.ifindex) {
            *cell |= cellular;
        } else {
            self.0.push((c, cellular))
        }
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn delta(&self, old: &Self) -> Change {
        let mut out = Change {
            partial: self.1 || old.1 || self.len() != old.len(),
            ..Change::default()
        };
        for (now, cell) in &self.0 {
            let Some((before, was_cell)) = old.0.iter().find(|(v, _)| v.ifindex == now.ifindex)
            else {
                out.partial = true;
                continue;
            };
            if let Some(d) = now.split_delta(before) {
                out.partial |= cell != was_cell;
                add(&mut out.all, d);
                if *cell && *was_cell {
                    add(&mut out.cellular, d)
                }
            } else {
                out.partial = true
            }
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample(data: &[(u64, u64, bool)]) -> Sample {
        let mut s = Sample::default();
        for &(i, n, c) in data {
            s.insert(
                Counters {
                    device: format!("wan{i}"),
                    ifindex: i,
                    rx: n,
                    tx: n * 2,
                },
                c,
            )
        }
        s
    }
    #[test]
    fn aliases_and_backup_sessions() {
        let a = sample(&[(1, 100, false), (2, 30, true), (2, 30, true)]);
        let b = sample(&[(2, 40, true), (1, 120, false)]);
        assert_eq!(
            b.delta(&a),
            Change {
                all: Some((30, 60)),
                cellular: Some((10, 20)),
                partial: false
            }
        );
        assert_eq!(b.delta(&b).all, Some((0, 0)));
    }
    #[test]
    fn new_link_or_reset_does_not_erase_other_deltas() {
        let a = sample(&[(1, 100, false), (2, 30, true)]);
        for b in [
            sample(&[(1, 2, false), (2, 40, true)]),
            sample(&[(3, 900, false), (2, 40, true)]),
            sample(&[(2, 40, true)]),
        ] {
            assert_eq!(b.delta(&a).all, Some((10, 20)));
            assert!(b.delta(&a).partial);
        }
        assert_eq!(a.delta(&Sample::default()).all, None);
    }
}
