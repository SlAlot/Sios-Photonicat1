use serde::Serialize;
use serde_json::{Value, json};
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Serialize)]
pub struct Error {
    code: &'static str,
    message: String,
}

impl Error {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn unavailable(service: &str) -> Self {
        Self::new("unavailable", format!("{service}暂时无法访问。"))
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn session() -> Self {
        Self::new("session", "请重新登录后再操作。")
    }
}

pub fn call(object: &str, method: &str, params: Value) -> Result<Value> {
    let raw = run(
        "ubus",
        &["-t", "4", "call", object, method, &params.to_string()],
    )
    .map_err(|_| Error::unavailable(object))?;
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&raw).map_err(|_| Error::unavailable(object))
}

pub fn access(session: &str, method: &str) -> Result<()> {
    if session.len() != 32
        || session == "00000000000000000000000000000000"
        || !session.bytes().all(|c| c.is_ascii_hexdigit())
    {
        return Err(Error::session());
    }
    let data = call(
        "session",
        "access",
        json!({
            "ubus_rpc_session":session,"scope":"ubus","object":"sios","function":method
        }),
    )
    .map_err(|_| Error::session())?;
    if data["access"] == true {
        Ok(())
    } else {
        Err(Error::session())
    }
}

pub fn checked(value: Value) -> Result<Value> {
    if value["ok"] == false
        || value["success"] == false
        || value
            .get("error")
            .is_some_and(|e| !e.is_null() && e != false && e != "")
    {
        let message = value["message"]
            .as_str()
            .or(value["error"].as_str())
            .unwrap_or("设备没有接受这项操作。");
        return Err(Error::new(
            "rejected",
            message.chars().take(200).collect::<String>(),
        ));
    }
    Ok(value)
}

pub fn run(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| Error::unavailable(program))?;
    if !output.status.success() || output.stdout.len() > 2 * 1024 * 1024 {
        return Err(Error::unavailable(program));
    }
    String::from_utf8(output.stdout).map_err(|_| Error::unavailable(program))
}

pub fn uci(package: &str, section: &str, option: Option<&str>) -> Option<String> {
    let key = match option {
        Some(option) => format!("{package}.{section}.{option}"),
        None => format!("{package}.{section}"),
    };
    run("uci", &["-q", "get", &key])
        .ok()
        .map(|s| s.trim_end_matches('\n').into())
}

pub fn uci_sections(package: &str, kind: &str) -> Result<Vec<String>> {
    let dump = run("uci", &["-q", "-X", "show", package])?;
    let prefix = format!("{package}.");
    Ok(dump
        .lines()
        .filter_map(|line| {
            let (lhs, rhs) = line.split_once('=')?;
            let section = lhs.strip_prefix(&prefix)?;
            (rhs == kind && valid_section(section)).then(|| section.to_owned())
        })
        .collect())
}

pub fn valid_section(section: &str) -> bool {
    !section.is_empty()
        && section.len() <= 64
        && section
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

pub(crate) fn valid_ifname(name: &str) -> bool {
    !name.is_empty() && name.len() < libc::IFNAMSIZ
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && !matches!(name, "." | "..")
}

pub struct ConfigTransaction {
    package: &'static str,
    temp: PathBuf,
    _guard: File,
}

impl ConfigTransaction {
    pub fn new(package: &'static str) -> Result<Self> {
        let path = format!("/var/lock/sios-{package}.lock");
        let guard = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(|_| Error::unavailable("配置锁"))?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            // The descriptor keeps the per-package lock held until this request finishes.
            if unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(Error::new("busy", "配置正在应用，请稍后重试。"));
            }
        }
        if run("uci", &["-q", "changes", package])?
            .lines()
            .any(|line| !line.is_empty())
        {
            return Err(Error::new(
                "busy",
                "该配置还有待提交的系统修改，请先在原页面处理。",
            ));
        }
        let temp = PathBuf::from(run("mktemp", &["-d", "/tmp/sios-uci.XXXXXX"])?.trim());
        Ok(Self {
            package,
            temp,
            _guard: guard,
        })
    }

    pub fn set(&self, section: &str, option: &str, value: &str) -> Result<()> {
        let assignment = format!("{}.{section}.{option}={value}", self.package);
        self.command(&["set", &assignment])
    }

    pub fn commit(&self) -> Result<()> {
        self.command(&["commit", self.package])
    }

    fn command(&self, action: &[&str]) -> Result<()> {
        let dir = self
            .temp
            .to_str()
            .ok_or_else(|| Error::unavailable("配置"))?;
        let mut args = vec!["-q", "-t", dir];
        args.extend_from_slice(action);
        run("uci", &args).map(|_| ())
    }
}

impl Drop for ConfigTransaction {
    fn drop(&mut self) {
        if let Err(err) = fs::remove_file(self.temp.join(self.package))
            && err.kind() != ErrorKind::NotFound
        {
            eprintln!("sios: could not clear temporary configuration");
        }
        let _ = fs::remove_dir(&self.temp);
    }
}
