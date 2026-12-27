use crate::platform::{Error, Result};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{DirBuilderExt, OpenOptionsExt},
    },
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub mod knowledge;
pub mod memory;
pub mod protocol;
pub mod schedule;
pub mod tools;
pub mod upstream;
pub mod wechat;

const CONFIG: &str = "/etc/sios-ai/provider.json";
const BINDING: &str = "/etc/sios-ai/wechat.json";
const WECHAT_CTX: &str = "/etc/sios-ai/wechat_context.json";
const CURSOR: &str = "/tmp/sios-ai/cursor.json";
const PAIR: &str = "/tmp/sios-ai/pair.json";
const HEALTH: &str = "/tmp/sios-ai/health.json";
const PID_FILE: &str = "/tmp/sios-ai/worker.pid";
const PENDING_PUSH: &str = "/tmp/sios-ai/pending_push.json";
const CHAT_JOB: &str = "/tmp/sios-ai/chat_job.json";

fn local(error: std::io::Error) -> Error {
    if error.kind() == ErrorKind::WouldBlock {
        return Error::new("busy", "智能助手正在处理其他操作，请稍后重试。");
    }
    Error::new("storage", "无法读写智能助手设置。")
}

fn read<T: DeserializeOwned>(path: &str) -> Result<Option<T>> {
    match File::open(path) {
        Ok(file) => serde_json::from_reader(file.take(128 * 1024))
            .map(Some)
            .map_err(|_| Error::new("storage", "智能助手设置无法读取。")),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(local(error)),
    }
}

fn directory(path: &Path) -> Result<()> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(path)
        .map_err(local)
}

fn write<T: Serialize>(path: &str, data: &T) -> Result<()> {
    directory(Path::new(path).parent().expect("state directory"))?;
    let temp = format!("{path}.new.{}", std::process::id());
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temp)
        .map_err(local)?;
    if let Err(err) = serde_json::to_writer(&mut file, data) {
        let _ = fs::remove_file(&temp);
        let _ = err;
        return Err(Error::new("storage", "无法保存智能助手设置。"));
    }
    if path.starts_with("/etc/") {
        file.sync_all().map_err(local)?;
    }
    drop(file);
    fs::rename(&temp, path).map_err(local)?;
    if path.starts_with("/etc/") {
        let _ = File::open("/etc/sios-ai").and_then(|dir| dir.sync_all());
    }
    Ok(())
}

fn remove(path: &str) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(local(error)),
    }
}

fn lock_nonblocking(name: &str) -> std::io::Result<File> {
    fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create("/tmp/sios-ai")?;
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(format!("/tmp/sios-ai/{name}.lock"))?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(file)
}

fn lock(name: &str) -> Result<File> {
    // Brief bounded retry for short state/model locks so concurrent rpcd + daemon access never flakes.
    let retries = if name == "worker" { 0 } else { 15 };
    for attempt in 0..=retries {
        match lock_nonblocking(name) {
            Ok(file) => return Ok(file),
            Err(err) if attempt < retries && err.kind() == ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(35));
            }
            Err(err) => return Err(local(err)),
        }
    }
    Err(Error::new("busy", "智能助手正在处理其他操作，请稍后重试。"))
}

fn uuid() -> Result<String> {
    Ok(fs::read_to_string("/proc/sys/kernel/random/uuid")
        .map_err(local)?
        .trim()
        .into())
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn invalid(message: &str) -> Error {
    Error::new("invalid", message)
}

fn text(value: &Value, field: &str) -> String {
    value[field].as_str().unwrap_or_default().trim().into()
}

fn truncate(value: &str, limit: usize) -> String {
    if value.len() <= limit {
        return value.to_owned();
    }
    value[..value.floor_char_boundary(limit)].into()
}

fn https_url(input: &str) -> bool {
    let Some(rest) = input.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    !authority.is_empty()
        && input.len() <= 512
        && !input.contains(['?', '#', '\\'])
        && !authority.contains(['@', '%'])
        && input.bytes().all(|byte| byte.is_ascii_graphic())
}

fn extract_upstream_error(http_code: u16, payload: Option<&Value>) -> String {
    if let Some(json_body) = payload {
        let detail = json_body["error"]["message"]
            .as_str()
            .or_else(|| json_body["message"].as_str())
            .or_else(|| json_body["error"].as_str())
            .unwrap_or_default()
            .trim();
        if !detail.is_empty() {
            let clean: String = detail.chars().filter(|c| !c.is_control()).collect();
            let short = truncate(&clean, 180);
            return format!("上游返回 HTTP {http_code}：{short}");
        }
    }
    match http_code {
        401 | 403 => format!("上游拒绝鉴权（HTTP {http_code}），请检查 API Key 是否有效。"),
        402 => "上游账户余额不足（HTTP 402），请检查对应平台余额。".into(),
        404 => "上游接口或模型不存在（HTTP 404），请检查基础 URL 与模型 ID。".into(),
        429 => "上游请求过于频繁或额度受限（HTTP 429），请稍后重试。".into(),
        500..=599 => format!("上游服务暂时异常（HTTP {http_code}），请稍后重试。"),
        _ => format!("上游拒绝了请求（HTTP {http_code}），请核对接入地址、API Key 与模型 ID。"),
    }
}

// Curl reads auth headers from stdin so tokens stay out of process listings.
fn request(
    url: &str,
    headers: &[(&str, String)],
    body: Option<Value>,
    timeout: u32,
    limit: usize,
) -> Result<Value> {
    if !https_url(url.split('?').next().unwrap_or_default()) {
        return Err(invalid("请填写有效的 HTTPS 接入地址。"));
    }
    let mut child = Command::new("curl")
        .args([
            "-q",
            "--silent",
            "--globoff",
            "--proto",
            "=https",
            "--noproxy",
            "*",
            "--connect-timeout",
            "6",
            "--max-time",
            &timeout.to_string(),
            "--max-filesize",
            &limit.to_string(),
            "-w",
            "\n%{http_code}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Error::unavailable("HTTPS 客户端"))?;
    let send = (|| -> std::io::Result<()> {
        let mut stdin = child.stdin.take().expect("curl config stream");
        writeln!(stdin, "url = {}", json!(url))?;
        for (key, value) in headers {
            writeln!(stdin, "header = {}", json!(format!("{key}: {value}")))?;
        }
        if let Some(body) = body {
            writeln!(stdin, "header = \"Content-Type: application/json\"")?;
            writeln!(stdin, "data-binary = {}", json!(body.to_string()))?;
        }
        Ok(())
    })();
    let mut output = Vec::new();
    let cap = limit + 64;
    let read_res = child
        .stdout
        .take()
        .expect("curl response stream")
        .take(cap as u64 + 1)
        .read_to_end(&mut output);
    if send.is_err() || read_res.is_err() || output.len() > cap {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Error::new("upstream", "上游响应无法读取或超过长度限制。"));
    }
    let status = child.wait().map_err(local)?;
    if !status.success() {
        return Err(Error::new(
            "upstream",
            match status.code() {
                Some(28) => "连接上游超时，请稍后重试。",
                Some(60) => "上游 HTTPS 证书验证失败，请检查路由器时间和证书。",
                Some(63) => "上游响应体积超出安全限制。",
                _ => "暂时无法连接上游，请检查路由器网络和接入地址。",
            },
        ));
    }
    let split_pos = output
        .iter()
        .rposition(|&b| b == b'\n')
        .unwrap_or(output.len());
    let (body_bytes, code_bytes) = if split_pos < output.len() {
        (&output[..split_pos], &output[split_pos + 1..])
    } else {
        (output.as_slice(), &[][..])
    };
    let http_code = std::str::from_utf8(code_bytes)
        .ok()
        .and_then(|s| s.trim().parse::<u16>().ok())
        .unwrap_or(200);
    let parsed: Option<Value> = serde_json::from_slice(body_bytes).ok();
    if !(200..300).contains(&http_code) {
        return Err(Error::new(
            "upstream",
            extract_upstream_error(http_code, parsed.as_ref()),
        ));
    }
    parsed.ok_or_else(|| Error::new("upstream", "上游返回了无法识别的数据。"))
}

fn runtime_info() -> Value {
    let pid = fs::read_to_string(PID_FILE)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok());
    let mut running = false;
    let mut rss_kb: Option<u64> = None;
    if let Some(p) = pid
        && let Ok(status_text) = fs::read_to_string(format!("/proc/{p}/status"))
        && status_text
            .lines()
            .any(|l| l.starts_with("Name:") && l.contains("sios"))
    {
        running = true;
        for line in status_text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                rss_kb = rest
                    .split_whitespace()
                    .next()
                    .and_then(|n| n.parse::<u64>().ok());
                break;
            }
        }
    }
    json!({
        "running": running,
        "pid": running.then_some(pid).flatten(),
        "rss_kb": rss_kb,
        "permissions": "full_root_sios",
        "tool_count": tools::specs().len(),
    })
}

fn enriched_schedules() -> Result<Vec<Value>> {
    let list = schedule::list()?;
    Ok(list
        .into_iter()
        .map(|item| {
            let next_local = schedule::format_local_time(item.next_run_at);
            let last_local = item.last_run_at.map(schedule::format_local_time);
            let mut v = json!(item);
            v["next_run_local"] = json!(next_local);
            v["last_run_local"] = json!(last_local);
            v
        })
        .collect())
}

fn enriched_memories() -> Result<Vec<Value>> {
    let list = memory::list()?;
    Ok(list
        .into_iter()
        .map(|item| {
            let updated_local = schedule::format_local_time(item.updated_at);
            let mut v = json!(item);
            v["updated_local"] = json!(updated_local);
            v
        })
        .collect())
}

pub fn status_snapshot() -> Result<Value> {
    let config = read::<upstream::Provider>(CONFIG)?;
    let binding = read::<wechat::Binding>(BINDING)?;
    let pairing = read::<wechat::Pair>(PAIR)?;
    Ok(json!({
        "provider": config.as_ref().map(upstream::Provider::summary),
        "wechat": binding.is_some(),
        "health": read::<String>(HEALTH)?,
        "pair": pairing.as_ref().map(wechat::Pair::summary),
        "memories": enriched_memories().unwrap_or_default(),
        "schedules": enriched_schedules().unwrap_or_default(),
        "runtime": runtime_info(),
    }))
}

pub fn action(action: &str, args: &Value) -> Result<Value> {
    if !crate::air6::firmware() || !crate::air6::active() {
        return Err(Error::unavailable("Sios-AI智能助手"));
    }
    if action == "status" {
        return status_snapshot();
    }
    if action == "models" {
        let _lock = lock("models")?;
        return upstream::Provider::from_input(args, false)?.models();
    }
    if action == "chat_start" {
        let prompt = text(args, "prompt");
        if prompt.is_empty() {
            return Err(invalid("请输入要测试发送给智能助手的消息。"));
        }
        if read::<upstream::Provider>(CONFIG)?.is_none() {
            return Err(invalid("请先保存 AI 供应商设置后再测试对话。"));
        }
        if let Some(existing) = read::<ChatJob>(CHAT_JOB)?
            && existing.status == "running"
            && now().saturating_sub(existing.started_at) < 150
        {
            return Err(Error::new("busy", "上一条测试消息仍在思考执行中，请稍候…"));
        }
        let job_id = uuid()?;
        let job = ChatJob {
            id: job_id.clone(),
            status: "running".into(),
            prompt: truncate(&prompt, 4000),
            started_at: now(),
            reply: None,
            error: None,
        };
        write(CHAT_JOB, &job)?;
        Command::new("/usr/libexec/rpcd/sios")
            .args(["run-air6-agent-chat", &job_id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| Error::unavailable("智能助手后台测试进程"))?;
        return Ok(json!({ "job": job_id, "status": "running" }));
    }
    if action == "chat_poll" {
        let job_id = text(args, "id");
        let Some(mut job) = read::<ChatJob>(CHAT_JOB)? else {
            return Err(invalid("未找到对应的测试任务。"));
        };
        if !job_id.is_empty() && job.id != job_id {
            return Err(invalid("测试任务已更新，请重新查看。"));
        }
        if job.status == "running" && now().saturating_sub(job.started_at) > 160 {
            job.status = "error".into();
            job.error = Some("测试执行超时，可尝试调低思考强度后重试。".into());
            let _ = write(CHAT_JOB, &job);
        }
        return Ok(json!({
            "job": job.id,
            "status": job.status,
            "reply": job.reply,
            "error": job.error,
        }));
    }
    if action == "chat_test" {
        let _lock = lock("chat")?;
        let prompt = text(args, "prompt");
        if prompt.is_empty() {
            return Err(invalid("请输入要测试发送给智能助手的消息。"));
        }
        let provider = read::<upstream::Provider>(CONFIG)?
            .ok_or_else(|| invalid("请先保存 AI 供应商设置后再测试对话。"))?;
        let turns = vec![upstream::Turn {
            role: "user",
            content: truncate(&prompt, 4000),
        }];
        let reply = provider.reply(&turns)?;
        return Ok(json!({ "reply": reply }));
    }

    let _lock = lock("state")?;
    match action {
        "save" => write(CONFIG, &upstream::Provider::from_input(args, true)?)?,
        "set_thinking" => {
            let mut provider = read::<upstream::Provider>(CONFIG)?
                .ok_or_else(|| invalid("请先完成并保存 AI 供应商设置。"))?;
            provider.thinking = upstream::normalize_thinking(&text(args, "thinking"))?;
            write(CONFIG, &provider)?;
            return Ok(json!({ "thinking": provider.thinking }));
        }
        "pair_start" => {
            if read::<upstream::Provider>(CONFIG)?.is_none() {
                return Err(invalid("请先保存 AI 供应商设置。"));
            }
            write(PAIR, &wechat::Pair::new()?)?;
        }
        "pair_pin" => {
            let mut pair =
                read::<wechat::Pair>(PAIR)?.ok_or_else(|| invalid("请先获取微信二维码。"))?;
            pair.pin(&text(args, "pin"))?;
            write(PAIR, &pair)?;
        }
        "pair_cancel" => remove(PAIR)?,
        "disconnect" => {
            remove(PAIR)?;
            remove(BINDING)?;
            remove(WECHAT_CTX)?;
            remove(CURSOR)?;
            remove(HEALTH)?;
            remove(PENDING_PUSH)?;
        }
        "memory_save" => {
            let saved = memory::upsert(
                &text(args, "id"),
                &text(args, "category"),
                &text(args, "content"),
            )?;
            return Ok(json!({ "saved": saved }));
        }
        "memory_delete" => {
            let removed = memory::delete(&text(args, "id"))?;
            return Ok(json!({ "deleted": removed }));
        }
        "memory_clear" => {
            let cleared = memory::clear()?;
            return Ok(json!({ "cleared": cleared }));
        }
        "schedule_create" => {
            let payload_raw = text(args, "payload");
            let parsed_input = if !payload_raw.is_empty() {
                serde_json::from_str::<Value>(&payload_raw)
                    .map_err(|_| invalid("定时任务参数格式无效。"))?
            } else {
                args.clone()
            };
            let created = schedule::create(&parsed_input)?;
            return Ok(json!({ "created": created }));
        }
        "schedule_delete" => {
            let count = schedule::delete(&text(args, "id"))?;
            return Ok(json!({ "deleted_count": count }));
        }
        "schedule_toggle" => {
            let enabled = match text(args, "enabled").as_str() {
                "true" | "1" => Some(true),
                "false" | "0" => Some(false),
                _ => args["enabled"].as_bool(),
            };
            let updated = schedule::toggle(&text(args, "id"), enabled)?;
            return Ok(json!({ "updated": updated }));
        }
        _ => return Err(invalid("无法识别智能助手操作。")),
    }
    Ok(json!({}))
}

#[derive(Clone, Deserialize, Serialize)]
struct ChatJob {
    id: String,
    status: String,
    prompt: String,
    started_at: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

pub fn run_chat_job() {
    let Some(expected_id) = std::env::args().nth(2) else {
        return;
    };
    let Ok(_guard) = lock("chat") else {
        return;
    };
    let Ok(Some(mut job)) = read::<ChatJob>(CHAT_JOB) else {
        return;
    };
    if job.id != expected_id || job.status != "running" {
        return;
    }
    let outcome = match read::<upstream::Provider>(CONFIG) {
        Ok(Some(provider)) => {
            let turns = vec![upstream::Turn {
                role: "user",
                content: truncate(&job.prompt, 4000),
            }];
            provider.reply(&turns)
        }
        Ok(None) => Err(invalid("请先保存 AI 供应商设置后再测试对话。")),
        Err(e) => Err(e),
    };
    match outcome {
        Ok(reply) => {
            job.status = "done".into();
            job.reply = Some(reply);
            job.error = None;
        }
        Err(err) => {
            job.status = "error".into();
            job.error = Some(err.message().to_owned());
        }
    }
    let _ = write(CHAT_JOB, &job);
}

pub fn run() -> Result<()> {
    let _worker = lock("worker")?;
    directory(Path::new("/tmp/sios-ai"))?;
    let _ = fs::write(PID_FILE, format!("{}\n", std::process::id()));
    let res = wechat::run();
    let _ = remove(PID_FILE);
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_https_urls_and_upstream_errors() {
        assert!(https_url("https://api.deepseek.com"));
        assert!(https_url("https://api.openai.com/v1"));
        assert!(!https_url("http://api.deepseek.com"));
        assert!(!https_url("https://user:pass@api.deepseek.com"));

        let err =
            extract_upstream_error(400, Some(&json!({"error": {"message": "Model Not Exist"}})));
        assert!(err.contains("400"));
        assert!(err.contains("Model Not Exist"));
    }

    #[test]
    fn builds_full_permission_system_prompt_and_tool_specs() {
        let prompt = knowledge::build_system_prompt();
        assert!(prompt.contains("完整的 root 系统权限与全部 Sios 原生控制权限"));
        assert!(prompt.contains("独立持久记忆库（每次对话必读）"));
        assert!(prompt.contains("SoftBank Air 6"));

        let specs = tools::specs();
        assert_eq!(specs.len(), 10);
        let names: Vec<&str> = specs.iter().map(|s| s.name).collect();
        assert!(names.contains(&"sios_overview"));
        assert!(names.contains(&"hardware_control"));
        assert!(names.contains(&"modem_sms_and_at"));
        assert!(names.contains(&"system_exec"));
        assert!(names.contains(&"memory_manage"));
        assert!(names.contains(&"schedule_manage"));
    }

    #[test]
    fn resolves_provider_formats_correctly() {
        let ds = upstream::Provider::from_input(
            &json!({
                "vendor": "deepseek",
                "url": "https://api.deepseek.com/",
                "key": "sk-test",
                "model": "deepseek-chat"
            }),
            true,
        )
        .unwrap();
        assert_eq!(ds.format, upstream::Format::Chat);
        assert_eq!(ds.url, "https://api.deepseek.com");

        let oa = upstream::Provider::from_input(
            &json!({
                "vendor": "openai",
                "url": "https://api.openai.com/v1",
                "key": "sk-test",
                "model": "gpt-5"
            }),
            true,
        )
        .unwrap();
        assert_eq!(oa.format, upstream::Format::Responses);

        let claude = upstream::Provider::from_input(
            &json!({
                "vendor": "anthropic",
                "url": "https://api.anthropic.com/v1",
                "key": "sk-ant-test",
                "model": "claude-sonnet-4-5"
            }),
            true,
        )
        .unwrap();
        assert_eq!(claude.format, upstream::Format::Messages);
    }

    #[test]
    fn normalizes_thinking_levels_and_preserves_provider_identity() {
        assert_eq!(upstream::normalize_thinking("").unwrap(), "medium");
        assert_eq!(upstream::normalize_thinking("off").unwrap(), "off");
        assert_eq!(upstream::normalize_thinking("low").unwrap(), "low");
        assert_eq!(upstream::normalize_thinking("high").unwrap(), "high");
        assert!(upstream::normalize_thinking("invalid_mode").is_err());

        let p1 = upstream::Provider::from_input(
            &json!({
                "vendor": "deepseek",
                "url": "https://api.deepseek.com",
                "key": "sk-test",
                "model": "deepseek-chat",
                "thinking": "low"
            }),
            true,
        )
        .unwrap();
        let mut p2 = p1.clone();
        p2.thinking = "high".into();
        assert!(p1.identity_matches(&p2));
        assert_eq!(p2.summary()["thinking"], "high");

        let prompt_high = knowledge::build_system_prompt_with_thinking("high");
        assert!(prompt_high.contains("Sios-AI智能助手"));
        assert!(prompt_high.contains("高强度（深度推理模式）"));
    }
}

pub(crate) fn provider_guard() -> Result<File> {
    lock("state")
}
pub(crate) fn validate_backup(v: &Value) -> Result<()> {
    if v["key"].as_str().is_none_or(str::is_empty) {
        return Err(invalid("缺少 AI 密钥。"));
    }
    let parsed = upstream::Provider::from_input(v, true)?;
    if json!(parsed) != *v {
        return Err(invalid("AI 设置格式无效。"));
    }
    Ok(())
}
