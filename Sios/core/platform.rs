use serde::Serialize;
use serde_json::{Value, json};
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
