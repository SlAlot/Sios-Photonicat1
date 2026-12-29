// Short, read-only measurements. The operator supplies the process and load.
// Never print process names, network addresses or command lines.
use super::{R, read};
use serde_json::json;
use std::{
    path::Path,
    thread,
    time::{Duration, Instant},
};
struct Point {
    total: u64,
    idle: u64,
    started: u64,
    ticks: u64,
    rss: Option<u64>,
    switches: Option<u64>,
    net: [u64; 4],
    index: u64,
}
fn content(path: impl AsRef<Path>) -> R<String> {
    Ok(String::from_utf8(read(path.as_ref())?)?)
}
fn cpu(s: &str) -> R<(u64, u64)> {
    let mut cols = s
        .lines()
        .next()
        .ok_or("no CPU counters")?
        .split_ascii_whitespace();
    if cols.next() != Some("cpu") {
        return Err("missing cpu".into());
    }
    let fields = cols
        .take(8)
        .map(str::parse::<u64>)
        .collect::<Result<Vec<_>, _>>()?;
    if fields.len() < 5 {
        return Err("short cpu row".into());
    }
    let total = fields
        .iter()
        .try_fold(0u64, |a, &n| a.checked_add(n))
        .ok_or("counter overflow")?;
    Ok((total, fields[3] + fields[4]))
}
fn process(s: &str) -> R<(u64, u64)> {
    let mut fields = s
        .rsplit_once(')')
        .ok_or("invalid pid stat")?
        .1
        .split_ascii_whitespace();
    let user = fields.nth(11).ok_or("missing user ticks")?.parse::<u64>()?;
    let sys = fields
        .next()
        .ok_or("missing system ticks")?
        .parse::<u64>()?;
    let start = fields.nth(6).ok_or("missing start")?.parse()?;
    Ok((start, user.checked_add(sys).ok_or("counter overflow")?))
}
fn point(pid: u32, iface: &str) -> R<Point> {
    let proc = Path::new("/proc").join(pid.to_string());
    let net = Path::new("/sys/class/net").join(iface);
    let counter = |p: &str| -> R<u64> { Ok(content(net.join(p))?.trim().parse()?) };
    let index = counter("ifindex")?;
    let (total, idle) = cpu(&content("/proc/stat")?)?;
    let (started, ticks) = process(&content(proc.join("stat"))?)?;
    let status = content(proc.join("status"))?;
    let value = |key: &str| -> Option<u64> {
        status
            .lines()
            .find_map(|l| l.strip_prefix(key))?
            .split_ascii_whitespace()
            .next()?
            .parse()
            .ok()
    };
    let switches = value("voluntary_ctxt_switches:")
        .and_then(|a| a.checked_add(value("nonvoluntary_ctxt_switches:")?));
    let rss = value("VmRSS:");
    let counts = [
        counter("statistics/rx_bytes")?,
        counter("statistics/tx_bytes")?,
        counter("statistics/rx_dropped")?,
        counter("statistics/tx_dropped")?,
    ];
    if index != counter("ifindex")? || process(&content(proc.join("stat"))?)?.0 != started {
        return Err("measurement target changed".into());
    }
    Ok(Point {
        total,
        idle,
        started,
        ticks,
        rss,
        switches,
        net: counts,
        index,
    })
}
fn report(a: Point, b: Point, ms: u64) -> R<serde_json::Value> {
    if a.index != b.index || a.started != b.started || ms == 0 {
        return Err("measurement target changed".into());
    }
    let delta = |x: u64, y: u64| y.checked_sub(x).ok_or("counter reset");
    let total = delta(a.total, b.total)?;
    let idle = delta(a.idle, b.idle)?;
    if total == 0 || idle > total {
        return Err("unusable cpu counters".into());
    }
    let rate = |i: usize| -> R<f64> { Ok(delta(a.net[i], b.net[i])? as f64 * 8000.0 / ms as f64) };
    Ok(json!({"scope":"passive_interval","duration_ms":ms,
        "cpu_busy_pct":(total-idle) as f64*100.0/total as f64,
        "process_machine_pct":delta(a.ticks,b.ticks)? as f64*100.0/total as f64,
        "rss_kib_start":a.rss,"rss_kib_end":b.rss,
        "main_thread_switches":b.switches.zip(a.switches).and_then(|(y,x)|y.checked_sub(x)),
        "rx_bps":rate(0)?,"tx_bps":rate(1)?,"rx_drops":delta(a.net[2],b.net[2])?,
        "tx_drops":delta(a.net[3],b.net[3])?,"hardware_verified":false}))
}
pub fn run(pid: &str, iface: &str, secs: &str) -> R<()> {
    let t = secs.parse::<u64>()?;
    let pid = pid.parse::<u32>()?;
    if !(1..=60).contains(&t)
        || pid == 0
        || iface.is_empty()
        || iface.starts_with('.')
        || iface.len() > 15
        || !iface
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return Err("expected PID, interface and 1..60 seconds".into());
    }
    let a = point(pid, iface)?;
    let start = Instant::now();
    thread::sleep(Duration::from_secs(t));
    let b = point(pid, iface)?;
    println!("{}", report(a, b, start.elapsed().as_millis() as u64)?);
    Ok(())
}
#[test]
fn counters() {
    assert_eq!(cpu("cpu  5 1 4 89 1 0 0 0 8 9").unwrap(), (100, 90));
    assert_eq!(
        process("1 (a) b) S 0 0 0 0 0 0 0 0 0 0 5 7 0 0 0 0 0 0 44").unwrap(),
        (44, 12)
    );
    let p = |n: u64| Point {
        total: n * 10,
        idle: n * 8,
        ticks: n,
        rss: None,
        switches: None,
        started: 4,
        index: 3,
        net: [n * 100, 0, 0, 0],
    };
    let v = report(p(1), p(2), 1000).unwrap();
    assert_eq!(v["rx_bps"], 800.0);
    assert_eq!(v["process_machine_pct"], 10.0);
    assert!(v["rss_kib_end"].is_null());
    assert!(report(p(2), p(1), 1000).is_err());
    assert!(report(p(1), Point { index: 4, ..p(2) }, 1000).is_err());
    assert!(report(p(1), Point { started: 5, ..p(2) }, 1000).is_err());
}
