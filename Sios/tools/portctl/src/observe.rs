// One bounded diagnostic on Linux's existing conntrack accounting. Never
// enable accounting, touch rules, persist tuples or infer hardware priority.
use super::R;
use serde_json::json;
use sios_portctl::GameWindow;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read},
    net::IpAddr,
    thread,
    time::{Duration, Instant},
};
const MAX_FLOWS: usize = 256;
const MAX_BYTES: u64 = 512 * 1024;
type Key = (IpAddr, IpAddr, u16, u16);
type Counters = [(u64, u64); 2];
struct Prefix(u128, u32, bool);
impl Prefix {
    fn parse(input: &str) -> R<Self> {
        let (ip, n) = input.split_once('/').ok_or("LAN CIDR required")?;
        let ip = ip.parse::<IpAddr>()?;
        let width = if ip.is_ipv4() { 32 } else { 128 };
        let n = n.parse::<u32>()?;
        if n == 0 || n > width {
            return Err("invalid prefix".into());
        }
        Ok(Self(Self::bits(ip) >> (width - n), width - n, ip.is_ipv4()))
    }
    fn bits(ip: IpAddr) -> u128 {
        match ip {
            IpAddr::V4(a) => u32::from(a) as u128,
            IpAddr::V6(a) => u128::from(a),
        }
    }
    fn contains(&self, ip: IpAddr) -> bool {
        ip.is_ipv4() == self.2 && Self::bits(ip) >> self.1 == self.0
    }
}
fn row(s: &str, lan: &Prefix) -> Option<(Key, Counters)> {
    let mut fields = s.split_ascii_whitespace();
    if fields.nth(2)? != "udp" || !s.contains("[ASSURED]") {
        return None;
    }
    let mut field = |key: &str| fields.find_map(|v| v.strip_prefix(key));
    let src = field("src=")?.parse().ok()?;
    let dst: IpAddr = field("dst=")?.parse().ok()?;
    if !lan.contains(src)
        || lan.contains(dst)
        || dst.is_multicast()
        || dst.is_loopback()
        || dst.is_unspecified()
    {
        return None;
    }
    let sport = field("sport=")?.parse().ok()?;
    let dport = field("dport=")?.parse().ok()?;
    if [sport, dport].iter().any(|x| {
        matches!(
            x,
            0 | 53 | 67 | 68 | 123 | 443 | 853 | 1900 | 3478..=3481 | 5349 | 5353
        )
    }) {
        return None;
    }
    let mut totals = [(0, 0); 2];
    for pair in &mut totals {
        *pair = (
            field("packets=")?.parse().ok()?,
            field("bytes=")?.parse().ok()?,
        );
    }
    Some(((src, dst, sport, dport), totals))
}
#[derive(Default)]
struct Flow {
    window: GameWindow,
    totals: Counters,
    last: u64,
    seen: u8,
}
impl Flow {
    fn update(&mut self, now: u64, round: u8, totals: Counters) {
        if self.seen == round {
            self.window = GameWindow::default();
            self.last = now;
            self.totals = totals;
            return;
        }
        if self.seen > 0 && self.seen + 1 == round {
            for (index, (&(p, b), &(old_p, old_b))) in totals.iter().zip(&self.totals).enumerate() {
                let (Some(packets), Some(bytes)) = (p.checked_sub(old_p), b.checked_sub(old_b))
                else {
                    self.window = GameWindow::default();
                    break;
                };
                self.window
                    .sample(index == 1, now, now - self.last, bytes, packets, false)
            }
        }
        self.totals = totals;
        self.seen = round;
        self.last = now;
    }
}
#[derive(Default)]
struct Sample {
    flows: HashMap<Key, Flow>,
    partial: bool,
}
impl Sample {
    fn tick(&mut self, source: impl Read, lan: &Prefix, now: u64, round: u8) -> R<()> {
        let mut reader = BufReader::new(source.take(MAX_BYTES));
        let mut line = Vec::with_capacity(512);
        loop {
            line.clear();
            if reader.by_ref().take(2048).read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if !line.ends_with(b"\n") {
                self.partial = true;
                break;
            }
            let Some((key, values)) = row(std::str::from_utf8(&line)?, lan) else {
                continue;
            };
            if self.flows.len() == MAX_FLOWS && !self.flows.contains_key(&key) {
                self.partial = true;
                continue;
            }
            self.flows
                .entry(key)
                .or_default()
                .update(now, round, values);
        }
        self.partial |= reader.get_ref().limit() == 0;
        self.flows.retain(|_, flow| flow.seen == round);
        Ok(())
    }
}
pub fn run(cidr: &str) -> R<()> {
    let lan = Prefix::parse(cidr)?;
    let mut sample = Sample::default();
    let start = Instant::now();
    let mut now = 0;
    for round in 1..=5 {
        if round > 1 {
            thread::sleep(Duration::from_secs(1))
        }
        now = start.elapsed().as_millis() as u64;
        sample.tick(File::open("/proc/net/nf_conntrack")?, &lan, now, round)?;
    }
    let n = sample.flows.len();
    let suspected = sample
        .flows
        .values()
        .filter(|f| f.window.suspected(now))
        .count();
    println!(
        "{}",
        json!({"scope":"udp_observation","accounted_flows":n,"partial":sample.partial,"suspected_flows":(n>0).then_some(suspected),"hardware_verified":false})
    );
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn line(p: u64) -> String {
        format!(
            "ipv4 2 udp 17 30 src=192.0.2.5 dst=198.51.100.1 sport=8888 dport=9999 packets={p} bytes={} src=198.51.100.1 dst=192.0.2.5 sport=9999 dport=8888 packets={p} bytes={} [ASSURED]\n",
            p * 90,
            p * 200
        )
    }
    #[test]
    fn deltas_and_reset() {
        let lan = Prefix::parse("192.0.2.0/24").unwrap();
        assert!(row(&line(1).replace("dport=9999", "dport=443"), &lan).is_none());
        assert!(row(&line(1).replace("198.51.100.1", "192.0.2.8"), &lan).is_none());
        let mut sample = Sample::default();
        for n in 1..=4 {
            sample
                .tick(line(n * 30).as_bytes(), &lan, n * 1000, n as u8)
                .unwrap();
        }
        assert!(sample.flows.values().next().unwrap().window.suspected(4000));
        sample.tick(line(2).as_bytes(), &lan, 5000, 5).unwrap();
        assert!(!sample.flows.values().next().unwrap().window.suspected(5000));
        sample.tick(&b""[..], &lan, 6000, 6).unwrap();
        assert!(sample.flows.is_empty());
    }
}
