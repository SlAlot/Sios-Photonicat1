use crate::platform::{Error, Result, call};
use serde_json::{Value, json};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    process::{Command, Stdio},
    time::Instant,
};

pub(crate) fn permit(session: &str, scope: &str, object: &str, function: &str) -> Result<bool> {
    let reply = call(
        "session",
        "access",
        json!({"ubus_rpc_session":session,"scope":scope,"object":object,"function":function}),
    )?;
    reply["access"]
        .as_bool()
        .ok_or_else(|| Error::unavailable("权限检查"))
}

fn lock(path: &str) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = opts
        .open(path)
        .map_err(|_| Error::unavailable("诊断任务锁"))?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(Error::new("busy", "设备上已有同类任务，请稍后再试。"));
        }
    }
    Ok(file)
}

struct Probe {
    binary: &'static str,
    args: &'static [&'static str],
    dns: bool,
}
fn probe(id: &str) -> Result<Probe> {
    let (binary, args, dns): (_, &[_], _) = match id {
        "local" => (
            "/bin/ping",
            &["-4", "-n", "-c", "1", "-W", "2", "127.0.0.1"],
            false,
        ),
        "dns" => ("/usr/bin/nslookup", &["-type=A", "openwrt.org"], true),
        "https" => (
            "/usr/bin/curl",
            &[
                "-q",
                "-sS",
                "--max-time",
                "4",
                "--connect-timeout",
                "3",
                "--output",
                "/dev/null",
                "--write-out",
                "%{http_code}",
                "https://www.baidu.com/",
            ],
            false,
        ),
        "alternate" => (
            "/usr/bin/ping",
            &[
                "-4",
                "-n",
                "-c",
                "5",
                "-i",
                "0.3",
                "-W",
                "1",
                "119.29.29.29",
            ],
            false,
        ),
        "ipv4" => (
            "/usr/bin/ping",
            &["-4", "-n", "-c", "5", "-i", "0.3", "-W", "1", "223.5.5.5"],
            false,
        ),
        "ipv6" => (
            "/usr/bin/ping",
            &[
                "-6",
                "-n",
                "-c",
                "5",
                "-i",
                "0.3",
                "-W",
                "1",
                "2400:3200::1",
            ],
            false,
        ),
        _ => return Err(Error::new("invalid_input", "未知的网络检测项目。")),
    };
    Ok(Probe { binary, args, dns })
}
fn dns_answer(text: &str) -> bool {
    let mut answer = false;
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("Name:") {
            answer = v
                .trim()
                .trim_end_matches('.')
                .eq_ignore_ascii_case("openwrt.org");
        } else if answer
            && line
                .strip_prefix("Address:")
                .or_else(|| {
                    let (n, ip) = line.strip_prefix("Address ")?.split_once(':')?;
                    n.parse::<u32>().ok()?;
                    Some(ip)
                })
                .is_some_and(|v| v.trim().parse::<std::net::Ipv4Addr>().is_ok())
        {
            return true;
        }
    }
    false
}
fn latency(text: &str) -> Option<f64> {
    text.split_whitespace().find_map(|v| {
        v.strip_prefix("time=")?
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0)
    })
}
pub fn diagnostics_info(session: &str) -> Result<Value> {
    let available = |id| {
        probe(id).is_ok_and(|p| Path::new(p.binary).is_file())
            && Path::new("/usr/bin/timeout").is_file()
    };
    Ok(
        json!({"allowed":permit(session,"ubus","sios","diagnostic_run")?,
        "https":available("https"),"local":available("local"),
        "ping":available("ipv4"),"dns":available("dns")}),
    )
}
fn probe_outcome(code: Option<i32>, dns: bool, text: &str) -> &'static str {
    match code {
        Some(124) => "timeout",
        Some(0) if !dns || dns_answer(text) => "passed",
        Some(0 | 1) if dns => "no_answer",
        Some(1) => "no_reply",
        _ => "tool_error",
    }
}
pub fn diagnostic_run(id: &str) -> Result<Value> {
    let p = probe(id)?;
    let _guard = lock("/var/lock/sios-diagnostic.lock")?;
    if !Path::new(p.binary).is_file() {
        return Err(Error::unavailable("检测工具"));
    }
    let start = Instant::now();
    let result = Command::new("/usr/bin/timeout")
        .arg("5")
        .arg(p.binary)
        .args(p.args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|_| Error::unavailable("检测工具"))?;
    let text = String::from_utf8_lossy(&result.stdout);
    let code = result.status.code();
    let outcome = if id == "https" {
        match code {
            Some(0) if matches!(text.trim().parse::<u16>(), Ok(200..=399)) => "passed",
            Some(28 | 124) => "timeout",
            Some(6) => "no_answer",
            Some(60 | 35) => "tls_error",
            Some(7) => "no_reply",
            Some(0) => "http_error",
            _ => "tool_error",
        }
    } else if !p.dns
        && code == Some(2)
        && String::from_utf8_lossy(&result.stderr).contains("Network is unreachable")
    {
        "unreachable"
    } else {
        probe_outcome(code, p.dns, &text)
    };
    let mut report = json!({"id":id,"passed":outcome=="passed","outcome":outcome,"elapsed_ms":start.elapsed().as_millis() as u64});
    if id == "https" && code == Some(0) {
        report["http_status"] = json!(text.trim());
    }
    if !p.dns && id != "https" && matches!(code, Some(0 | 1)) {
        ping_report(&mut report, &text);
        if code == Some(0) && !report["received"].as_u64().is_some_and(|n| n > 0) {
            report["passed"] = json!(false);
            report["outcome"] = json!("tool_error");
        }
    }
    Ok(report)
}
fn ping_report(report: &mut Value, text: &str) {
    // Count packets from the summary, independently of RTT formatting,
    // missing timings and duplicate replies. Supports iputils and BusyBox.
    let counts = text.lines().find_map(|line| {
        let (tx, tail) = line.trim().split_once(" packets transmitted,")?;
        let sent = tx.parse::<usize>().ok()?;
        let field = tail.split(',').next()?.trim();
        let received = field
            .strip_suffix(" packets received")
            .or_else(|| field.strip_suffix(" received"))?
            .parse::<usize>()
            .ok()?;
        (sent > 0 && received <= sent).then_some((sent, received))
    });
    if let Some((sent, received)) = counts {
        report["sent"] = json!(sent);
        report["received"] = json!(received);
        report["loss_pct"] = json!((sent - received) as u128 * 100 / sent as u128);
    }
    let times: Vec<_> = text
        .lines()
        .filter(|line| !line.contains("(DUP!)"))
        .filter_map(latency)
        .collect();
    if !times.is_empty() {
        report["rtt_ms"] = json!(times.iter().sum::<f64>() / times.len() as f64);
        report["max_ms"] = json!(times.iter().copied().fold(0.0, f64::max));
        if times.len() > 1 {
            report["variation_ms"] = json!(
                times.windows(2).map(|w| (w[1] - w[0]).abs()).sum::<f64>()
                    / (times.len() - 1) as f64
            );
        }
    }
}
#[test]
fn counts_are_independent_of_timing() {
    let mut report = json!({});
    ping_report(
        &mut report,
        "time<1 ms
time=3.0 ms
time=6 ms (DUP!)
2 packets transmitted, 2 packets received, 0% packet loss",
    );
    assert_eq!(report["loss_pct"], 0);
    assert_eq!(report["received"], 2);
    assert_eq!(report["rtt_ms"], 3.0);
    let mut report = json!({});
    ping_report(&mut report, "5 packets transmitted, 6 received");
    assert!(report["loss_pct"].is_null());
    assert!(dns_answer(
        "Name: openwrt.org.
Address 1: 192.0.2.1"
    ));
}
#[test]
fn partial_loss() {
    let mut v = json!({});
    ping_report(
        &mut v,
        "time=10 ms\ntime=30 ms\n5 packets transmitted, 2 received",
    );
    assert_eq!(v["loss_pct"], 60);
    assert_eq!(v["rtt_ms"], 20.0);
    assert_eq!(v["variation_ms"], 20.0);
    let mut v = json!({});
    ping_report(&mut v, "5 packets transmitted, 0 received");
    assert_eq!(v["loss_pct"], 100);
    assert!(v["rtt_ms"].is_null());
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn probes_are_fixed_and_readings_are_not_invented() {
        assert!(probe("127.0.0.1").is_err());
        assert_eq!(probe("local").unwrap().args.last(), Some(&"127.0.0.1"));
        assert_eq!(latency("64 bytes ttl=64 time=0.123 ms"), Some(0.123));
        assert_eq!(latency("100% packet loss"), None);
        assert_eq!(latency("time=NaN"), None);
    }
    #[test]
    fn dns_server_address_is_not_an_answer() {
        assert!(!dns_answer(
            "Server: 127.0.0.1\nAddress: 127.0.0.1\n** NXDOMAIN"
        ));
        assert!(dns_answer("Name: openwrt.org\nAddress: 192.0.2.2\n"));
        assert!(!dns_answer("Name: openwrt.org\nAddress: ::1"));
    }
    #[test]
    fn timeout_tool_failure_and_missing_answer_are_not_connectivity_verdicts() {
        assert_eq!(probe_outcome(Some(124), false, ""), "timeout");
        assert_eq!(probe_outcome(None, false, ""), "tool_error");
        assert_eq!(probe_outcome(Some(127), true, ""), "tool_error");
        assert_eq!(probe_outcome(Some(1), false, ""), "no_reply");
        assert_eq!(
            probe_outcome(Some(0), true, "Server: 127.0.0.1"),
            "no_answer"
        );
        assert_eq!(probe_outcome(Some(0), false, ""), "passed");
    }
}
