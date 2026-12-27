//! Manage the existing rpcd login backed by the Unix root password.
use crate::maintenance::permit;
use crate::platform::{ConfigTransaction, Error, Result, call, uci, uci_sections};
use serde_json::{Value, json};

fn logins() -> Result<Vec<(String, String, bool)>> {
    uci_sections("rpcd", "login")?
        .into_iter()
        .map(|section| {
            let name = uci("rpcd", &section, Some("username"))
                .ok_or_else(|| Error::unavailable("管理账号配置"))?;
            let root_backed = uci("rpcd", &section, Some("password")).as_deref() == Some("$p$root");
            Ok((section, name, root_backed))
        })
        .collect()
}

fn current(session: &str) -> Result<String> {
    let owner = call(
        "session",
        "get",
        json!({"ubus_rpc_session":session,"keys":["username"]}),
    )?;
    owner["values"]["username"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(Error::session)
}

fn manager<'a>(entries: &'a [(String, String, bool)], owner: &str) -> Option<&'a str> {
    let mut all = entries.iter().filter(|(_, name, _)| name == owner);
    let first = all.next()?;
    (first.2 && all.next().is_none()).then_some(first.0.as_str())
}

pub fn info(session: &str) -> Result<Value> {
    let owner = current(session)?;
    let editable =
        permit(session, "ubus", "sios", "admin_change")? && manager(&logins()?, &owner).is_some();
    let password_state = editable.then(|| credentials::state().ok()).flatten();
    Ok(json!({"username":owner,"editable":editable,"password_state":password_state}))
}

#[cfg(unix)]
pub fn password_state(session: &str) -> Result<&'static str> {
    if manager(&logins()?, &current(session)?).is_none() {
        return Err(Error::new("denied", "请使用本机管理员账号完成首次设置。"));
    }
    credentials::state()
}

#[cfg(target_os = "linux")]
mod credentials {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::io::Write;
    use std::process::{Command, Stdio};
    unsafe extern "C" {
        fn crypt(key: *const libc::c_char, salt: *const libc::c_char) -> *mut libc::c_char;
    }

    fn root_hash(shadow: &str) -> Result<&str> {
        shadow
            .lines()
            .find_map(|s| s.strip_prefix("root:")?.split(':').next())
            .ok_or_else(|| Error::unavailable("本机账号"))
    }

    pub fn state() -> Result<&'static str> {
        let shadow =
            std::fs::read_to_string("/etc/shadow").map_err(|_| Error::unavailable("本机账号"))?;
        let hash = root_hash(&shadow)?;
        if hash.starts_with(['!', '*']) {
            return Err(Error::unavailable("本机密码状态"));
        }
        Ok(if hash.is_empty() {
            "blank"
        } else {
            "configured"
        })
    }

    pub fn matches(secret: &str) -> Result<bool> {
        let shadow =
            std::fs::read_to_string("/etc/shadow").map_err(|_| Error::unavailable("本机账号"))?;
        let hash = root_hash(&shadow)?;
        if hash.is_empty() {
            return Ok(secret.is_empty());
        }
        if hash.starts_with(['!', '*']) {
            return Ok(false);
        }
        let value =
            CString::new(secret).map_err(|_| Error::new("invalid_input", "密码含有无效字符。"))?;
        let salt = CString::new(hash).map_err(|_| Error::unavailable("本机账号"))?;
        // RPC processes are single-request. Copy the libc result before the next invocation.
        let result = unsafe { crypt(value.as_ptr(), salt.as_ptr()) };
        if result.is_null() {
            return Err(Error::unavailable("密码核对"));
        }
        let bytes = unsafe { CStr::from_ptr(result) }.to_bytes();
        Ok(bytes.len() == hash.len()
            && bytes
                .iter()
                .zip(hash.bytes())
                .fold(0u8, |diff, (a, b)| diff | (a ^ b))
                == 0)
    }

    pub fn replace(secret: &str) -> Result<()> {
        let mut child = Command::new("/bin/passwd")
            .args(["-a", "sha512", "root"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::unavailable("密码设置"))?;
        let write = child
            .stdin
            .take()
            .ok_or_else(|| Error::unavailable("密码设置"))
            .and_then(|mut input| {
                writeln!(input, "{secret}\n{secret}").map_err(|_| Error::unavailable("密码设置"))
            });
        let status = child.wait().map_err(|_| Error::unavailable("密码设置"))?;
        write?;
        if status.success() && matches(secret)? {
            Ok(())
        } else {
            Err(Error::new(
                "unconfirmed",
                "未能确认密码已更新，请保留当前会话并核对登录。",
            ))
        }
    }
}
#[cfg(not(target_os = "linux"))]
mod credentials {
    use super::*;
    pub fn state() -> Result<&'static str> {
        Err(Error::unavailable("本机密码状态"))
    }
    pub fn matches(_: &str) -> Result<bool> {
        Err(Error::unavailable("本机账号"))
    }
    pub fn replace(_: &str) -> Result<()> {
        Err(Error::unavailable("本机账号"))
    }
}

// Match the optional LuCI policy only when the administrator enables it.
fn check_password_policy(value: &str) -> Result<()> {
    let option = |key| uci("rpcd", "policy", Some(key));
    if option("enabled").as_deref() == Some("1") {
        let enabled = |key| option(key).as_deref() == Some("1");
        let min = option("pw_length")
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(0);
        if value.encode_utf16().count() < min
            || enabled("digits") && !value.bytes().any(|c| c.is_ascii_digit())
            || enabled("uc_lc")
                && !(value.bytes().any(|c| c.is_ascii_lowercase())
                    && value.bytes().any(|c| c.is_ascii_uppercase()))
            || enabled("special_characters") && value.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(Error::new(
                "invalid_input",
                "新密码不符合 LuCI 中已启用的密码策略。",
            ));
        }
    }
    Ok(())
}

pub fn change(session: &str, args: &Value) -> Result<Value> {
    if args["action"].as_str() != Some("password") {
        return Err(Error::new("invalid_input", "此页面仅支持修改管理员密码。"));
    }
    let _guard = ConfigTransaction::new("rpcd")?;
    if manager(&logins()?, &current(session)?).is_none() {
        return Err(Error::new("denied", "此账号由其他身份源管理。"));
    }
    let secret = args["current"]
        .as_str()
        .filter(|s| s.len() <= 512)
        .ok_or_else(|| Error::new("invalid_input", "请填写当前密码。"))?;
    if !credentials::matches(secret)? {
        return Err(Error::new("incorrect", "当前密码不正确。"));
    }
    let value = args["value"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::new("invalid_input", "请输入新密码。"))?;
    // musl SHA-512 crypt limits the key to 256 bytes. passwd reads a line.
    if value.len() > 256 || value.chars().any(char::is_control) {
        return Err(Error::new(
            "invalid_input",
            "密码超过 256 字节或含有控制字符。",
        ));
    }
    check_password_policy(value)?;
    credentials::replace(value)?;
    Ok(json!({"changed":true}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identity_checks_preserve_other_rpcd_accounts() {
        let mut users = vec![
            ("main".into(), "alice".into(), true),
            ("guest".into(), "bob".into(), false),
        ];
        assert_eq!(manager(&users, "alice"), Some("main"));
        assert_eq!(manager(&users, "bob"), None);
        users.push(("duplicate".into(), "alice".into(), false));
        assert_eq!(manager(&users, "alice"), None);
    }
}
