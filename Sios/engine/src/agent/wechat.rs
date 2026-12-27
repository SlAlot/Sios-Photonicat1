use super::*;
use schedule::{ScheduleItem, ScheduleMode};
use std::collections::VecDeque;
use upstream::{Provider, Turn};

const HOST: &str = "https://ilinkai.weixin.qq.com";
const CHANNEL_VERSION: &str = "2.4.10";
const PAIR_SECONDS: u64 = 300;
const MAX_PENDING_PUSH: usize = 24;
const TEXT_CHUNK_BYTES: usize = 1800;

#[derive(Clone, Deserialize, Serialize)]
pub struct Pair {
    id: String,
    expires: u64,
    status: String,
    code: String,
    image: String,
    host: String,
    pin: String,
}

impl Pair {
    pub fn new() -> Result<Self> {
        Ok(Self {
            id: uuid()?,
            expires: now() + PAIR_SECONDS,
            status: "starting".into(),
            code: String::new(),
            image: String::new(),
            host: HOST.into(),
            pin: String::new(),
        })
    }

    pub fn summary(&self) -> Value {
        let active = self.expires > now();
        let svg = if active && !self.image.is_empty() {
            qrcodegen::QrCode::encode_text(&self.image, qrcodegen::QrCodeEcc::Medium)
                .ok()
                .map(|qr| {
                    let mut path = String::new();
                    use std::fmt::Write;
                    for y in 0..qr.size() {
                        for x in 0..qr.size() {
                            if qr.get_module(x, y) {
                                let _ = write!(path, "M{} {}h1v1h-1z", x + 4, y + 4);
                            }
                        }
                    }
                    json!({"size":qr.size()+8,"path":path})
                })
        } else {
            None
        };
        json!({"status":if active {self.status.as_str()} else {"expired"},"qr":svg})
    }

    pub fn pin(&mut self, digits: &str) -> Result<()> {
        if self.expires <= now()
            || self.status != "pin"
            || !self.pin.is_empty()
            || !(4..=8).contains(&digits.len())
            || !digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Err(invalid("请按微信页面提示输入数字验证码。"));
        }
        self.pin = digits.into();
        Ok(())
    }

    fn pending(&self) -> bool {
        self.expires > now()
            && match self.status.as_str() {
                "pin" => !self.pin.is_empty(),
                "starting" | "waiting" | "scanned" => true,
                _ => false,
            }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Binding {
    token: String,
    owner: String,
    host: String,
    id: String,
}

#[derive(Clone, Default, Deserialize, Serialize)]
struct WechatContext {
    binding_id: String,
    owner: String,
    context_token: String,
}

fn wechat_host(value: &str) -> Option<String> {
    let host = value.trim_end_matches('/').trim_start_matches("https://");
    (host.ends_with(".weixin.qq.com")
        && host.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b".-".contains(&byte)
        }))
    .then(|| format!("https://{host}"))
}

fn escaped(value: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

fn app_headers() -> Vec<(&'static str, String)> {
    vec![
        ("iLink-App-Id", "bot".into()),
        ("iLink-App-ClientVersion", "132106".into()),
    ]
}

fn post_headers(token: Option<&str>) -> Result<Vec<(&'static str, String)>> {
    let mut data = [0u8; 4];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut data))
        .map_err(local)?;
    let decimal = u32::from_ne_bytes(data).to_string();
    const BASE64: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::new();
    for chunk in decimal.as_bytes().chunks(3) {
        let bits = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            encoded.push(if i > chunk.len() {
                '='
            } else {
                BASE64[((bits >> (18 - 6 * i)) & 63) as usize] as char
            });
        }
    }
    let mut headers = app_headers();
    headers.push(("AuthorizationType", "ilink_bot_token".into()));
    headers.push(("X-WECHAT-UIN", encoded));
    if let Some(token) = token {
        headers.push(("Authorization", format!("Bearer {token}")));
    }
    Ok(headers)
}

fn post(
    binding: &Binding,
    method: &str,
    mut payload: Value,
    timeout: u32,
    limit: usize,
) -> Result<Value> {
    payload["base_info"] = json!({"channel_version":CHANNEL_VERSION,"bot_agent":"Sios-AI"});
    request(
        &format!("{}/ilink/bot/{method}", binding.host),
        &post_headers(Some(&binding.token))?,
        Some(payload),
        timeout,
        limit,
    )
}

fn qr_step(pair: &mut Pair) -> Result<Option<Binding>> {
    if pair.status == "starting" {
        let response = request(
            &format!("{HOST}/ilink/bot/get_bot_qrcode?bot_type=3"),
            &post_headers(None)?,
            Some(json!({"local_token_list":[]})),
            10,
            32 * 1024,
        )?;
        let code = text(&response, "qrcode");
        let image = text(&response, "qrcode_img_content");
        if code.is_empty() || code.len() > 1024 || image.is_empty() || image.len() > 1200 {
            return Err(Error::unavailable("微信二维码"));
        }
        pair.code = code;
        pair.image = image;
        pair.status = "waiting".into();
        return Ok(None);
    }
    let mut url = format!(
        "{}/ilink/bot/get_qrcode_status?qrcode={}",
        pair.host,
        escaped(&pair.code)
    );
    if !pair.pin.is_empty() {
        url.push_str(&format!("&verify_code={}", escaped(&pair.pin)));
    }
    let result = request(&url, &app_headers(), None, 35, 32 * 1024)?;
    pair.pin.clear();
    let status = text(&result, "status");
    pair.status = match status.as_str() {
        "confirmed" => {
            let token = text(&result, "bot_token");
            let owner = text(&result, "ilink_user_id");
            let base = text(&result, "baseurl");
            let host = wechat_host(if base.is_empty() { &pair.host } else { &base })
                .ok_or_else(|| invalid("微信返回的服务地址有误。"))?;
            if token.is_empty()
                || token.len() > 4096
                || !token.bytes().all(|b| b.is_ascii_graphic())
                || owner.is_empty()
                || owner.len() > 256
            {
                return Err(invalid("微信返回的绑定凭证不完整。"));
            }
            return Ok(Some(Binding {
                token,
                owner,
                host,
                id: pair.id.clone(),
            }));
        }
        "scaned" => "scanned",
        "scaned_but_redirect" => {
            pair.host = wechat_host(&text(&result, "redirect_host"))
                .ok_or_else(|| invalid("微信返回的扫码地址有误。"))?;
            "scanned"
        }
        "expired" | "verify_code_blocked" => "expired",
        "binded_redirect" => "already_bound",
        other if other.contains("need_verifycode") => "pin",
        _ if pair.status == "scanned" => "scanned",
        _ => "waiting",
    }
    .into();
    Ok(None)
}

fn binding_matches(binding: &Binding) -> bool {
    read::<Binding>(BINDING)
        .ok()
        .flatten()
        .is_some_and(|current| current.id == binding.id)
}

fn error_code(value: &Value) -> i64 {
    [value["errcode"].as_i64(), value["ret"].as_i64()]
        .into_iter()
        .flatten()
        .find(|code| *code != 0)
        .unwrap_or(0)
}

fn health(binding: &Binding, status: &str) {
    if let Ok(_guard) = lock("state")
        && binding_matches(binding)
        && read::<String>(HEALTH).ok().flatten().as_deref() != Some(status)
    {
        let _ = write(HEALTH, &status);
    }
}

fn save_context_token(binding: &Binding, context_token: &str) {
    let existing = read::<WechatContext>(WECHAT_CTX).ok().flatten();
    if existing.as_ref().is_some_and(|c| {
        c.binding_id == binding.id && c.owner == binding.owner && c.context_token == context_token
    }) {
        return;
    }
    if let Ok(_guard) = lock("state") {
        let _ = write(
            WECHAT_CTX,
            &WechatContext {
                binding_id: binding.id.clone(),
                owner: binding.owner.clone(),
                context_token: context_token.to_owned(),
            },
        );
    }
}

fn load_context_token(binding: &Binding) -> Option<String> {
    read::<WechatContext>(WECHAT_CTX)
        .ok()
        .flatten()
        .filter(|c| {
            c.binding_id == binding.id && c.owner == binding.owner && !c.context_token.is_empty()
        })
        .map(|c| c.context_token)
}

fn text_chunks(mut text: &str) -> Vec<&str> {
    let mut chunks = Vec::new();
    while text.len() > TEXT_CHUNK_BYTES {
        let end = text.floor_char_boundary(TEXT_CHUNK_BYTES);
        let window = &text[..end];
        let cut = window
            .rfind("\n\n")
            .map(|n| n + 2)
            .filter(|n| *n >= 1400)
            .or_else(|| window.rfind('\n').map(|n| n + 1).filter(|n| *n >= 1400))
            .or_else(|| {
                window.char_indices().rev().find_map(|(i, ch)| {
                    (i >= 1400 && matches!(ch, '。' | '！' | '？' | '；' | ' '))
                        .then_some(i + ch.len_utf8())
                })
            })
            .unwrap_or(end);
        let (chunk, next) = text.split_at(cut);
        chunks.push(chunk);
        text = next;
    }
    if !text.is_empty() {
        chunks.push(text);
    }
    chunks
}

fn send_chunk(binding: &Binding, context_token: &str, chunk: &str) -> bool {
    if !binding_matches(binding) || context_token.is_empty() {
        return false;
    }
    let Ok(id) = uuid() else { return false };
    post(
        binding,
        "sendmessage",
        json!({"msg": {
            "from_user_id": "", "to_user_id": binding.owner, "context_token": context_token,
            "client_id": format!("sios-{id}"), "message_type": 2, "message_state": 2,
            "item_list": [{"type": 1, "text_item": {"text": chunk}}]
        }}),
        12,
        32 * 1024,
    )
    .is_ok_and(|value| value.is_object() && error_code(&value) == 0)
}

fn unsent_chunks(binding: &Binding, context_token: &str, text: &str) -> Vec<String> {
    let chunks = text_chunks(text.trim());
    let total = chunks.len();
    let mut rest = Vec::new();
    let mut failed = false;
    for (index, chunk) in chunks.into_iter().enumerate() {
        let message = if total > 1 {
            format!("（{}/{total}）\n{chunk}", index + 1)
        } else {
            chunk.to_owned()
        };
        if failed || !send_chunk(binding, context_token, &message) {
            failed = true;
            rest.push(message);
        }
    }
    rest
}

fn pending_pushes() -> Vec<String> {
    read::<Vec<String>>(PENDING_PUSH)
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn enqueue_pending_pushes(binding: &Binding, messages: Vec<String>) {
    if !messages.is_empty()
        && let Ok(_guard) = lock("state")
        && binding_matches(binding)
    {
        let mut queue = pending_pushes();
        queue.extend(messages);
        // The reader is bounded to 64 KiB even when JSON escapes content.
        while queue.len() > MAX_PENDING_PUSH
            || serde_json::to_vec(&queue).is_ok_and(|data| data.len() > 60 * 1024)
        {
            queue.remove(0);
        }
        let _ = write(PENDING_PUSH, &queue);
    }
}

fn flush_pending_pushes(binding: &Binding, context_token: &str) -> bool {
    let mut remainder = pending_pushes();
    if remainder.is_empty() {
        return true;
    }
    let mut delivered = 0;
    for message in &remainder {
        // The previous release stored entire notifications in the queue.
        if message.len() > TEXT_CHUNK_BYTES + 24 {
            break;
        }
        if !send_chunk(binding, context_token, message) {
            break;
        }
        delivered += 1;
    }
    remainder.drain(..delivered);
    if remainder
        .first()
        .is_some_and(|message| message.len() > TEXT_CHUNK_BYTES + 24)
    {
        let old = remainder.remove(0);
        let chunks = unsent_chunks(binding, context_token, &old);
        remainder.splice(..0, chunks);
    }
    if let Ok(_guard) = lock("state")
        && binding_matches(binding)
    {
        let _ = if remainder.is_empty() {
            remove(PENDING_PUSH)
        } else {
            write(PENDING_PUSH, &remainder)
        };
    }
    remainder.is_empty()
}

fn deliver_scheduled_push(binding: Option<&Binding>, text: &str) {
    if let Some(binding) = binding {
        let context = load_context_token(binding).unwrap_or_default();
        let rest = unsent_chunks(binding, &context, text);
        enqueue_pending_pushes(binding, rest);
    }
}

#[cfg(test)]
mod transport_tests {
    use super::*;

    #[test]
    fn chunks_preserve_unicode_and_full_text() {
        let text = format!(
            "{}\n\n{}\n{}",
            "一段内容😀。".repeat(240),
            "a".repeat(4096),
            "最后一段"
        );
        let parts = text_chunks(&text);
        assert!(parts.len() > 4);
        assert!(parts.iter().all(|part| part.len() <= TEXT_CHUNK_BYTES));
        assert_eq!(parts.concat(), text);
        assert!(parts.last().unwrap().ends_with("最后一段"));
    }
}

fn send_typing_hint(binding: &Binding, context_token: &str, cached_ticket: &mut Option<String>) {
    if cached_ticket.is_none()
        && let Ok(cfg) = post(
            binding,
            "getconfig",
            json!({
                "ilink_user_id": binding.owner,
                "context_token": context_token,
            }),
            3,
            16 * 1024,
        )
    {
        let ticket = text(&cfg, "typing_ticket");
        if !ticket.is_empty() && ticket.len() <= 2048 {
            *cached_ticket = Some(ticket);
        }
    }
    if let Some(ref ticket) = *cached_ticket {
        let _ = post(
            binding,
            "sendtyping",
            json!({
                "ilink_user_id": binding.owner,
                "typing_ticket": ticket,
                "status": 1
            }),
            3,
            8 * 1024,
        );
    }
}

fn extract_inbound_text(message: &Value) -> String {
    let mut parts = Vec::new();
    for item in message["item_list"]
        .as_array()
        .into_iter()
        .flatten()
        .take(12)
    {
        if let Some(ref_title) = item["ref_msg"]["title"]
            .as_str()
            .or_else(|| item["ref_msg"]["message_item"]["text_item"]["text"].as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            parts.push(format!("【引用消息：{}】", truncate(ref_title, 400)));
        }
        match item["type"].as_i64().unwrap_or(0) {
            1 => {
                if let Some(t) = item["text_item"]["text"].as_str().map(str::trim)
                    && !t.is_empty()
                {
                    parts.push(t.to_owned());
                }
            }
            3 => {
                if let Some(vt) = item["voice_item"]["text"].as_str().map(str::trim)
                    && !vt.is_empty()
                {
                    parts.push(format!("（语音消息转文字）{vt}"));
                }
            }
            _ => {}
        }
    }
    parts.join("\n")
}

fn message_dedup_key(message: &Value) -> Option<String> {
    if let Some(id) = message["message_id"].as_i64().filter(|id| *id > 0) {
        return Some(id.to_string());
    }
    message["message_id"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn chat(
    binding: &Binding,
    message: &Value,
    turns: &mut Vec<Turn>,
    provider: &Provider,
    typing_ticket: &mut Option<String>,
) {
    if message["message_type"] != 1
        || message["from_user_id"] != binding.owner
        || message["group_id"]
            .as_str()
            .is_some_and(|group| !group.is_empty())
    {
        return;
    }
    let Some(context) = message["context_token"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096)
    else {
        return;
    };
    save_context_token(binding, context);
    flush_pending_pushes(binding, context);

    let input = extract_inbound_text(message);
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return;
    }

    let reply = match trimmed {
        "/reset" | "清空对话" => {
            turns.clear();
            "已清空当前对话上下文（独立持久记忆库与定时提醒仍完整保留）。".into()
        }
        "/memory" | "查看记忆" => {
            format!("📚 当前独立持久记忆库：\n{}", memory::prompt_block())
        }
        "/tasks" | "查看定时" => {
            format!("⏰ 当前启用中的定时任务：\n{}", schedule::prompt_block())
        }
        cmd if cmd == "/think" || cmd.starts_with("/think ") => {
            let arg = cmd.strip_prefix("/think").unwrap_or("").trim();
            if arg.is_empty() {
                format!(
                    "🧠 当前思考强度：{}\n可在 Sios「系统 → Sios-AI智能助手」页面调节，或发送：\n/think off（关闭思考）\n/think low（低强度）\n/think medium（标准）\n/think high（深度推理）",
                    upstream::thinking_label(&provider.thinking)
                )
            } else {
                match upstream::normalize_thinking(arg) {
                    Ok(level) => {
                        if let Ok(_guard) = lock("state")
                            && let Ok(Some(mut saved)) = read::<Provider>(CONFIG)
                        {
                            saved.thinking = level.clone();
                            let _ = write(CONFIG, &saved);
                        }
                        format!("🧠 思考强度已切换为：{}", upstream::thinking_label(&level))
                    }
                    Err(err) => err.message().to_owned(),
                }
            }
        }
        _ => {
            send_typing_hint(binding, context, typing_ticket);
            if turns.len() >= 16 {
                turns.drain(..2);
            }
            turns.push(Turn {
                role: "user",
                content: truncate(trimmed, 4000),
            });
            match provider.reply(turns) {
                Ok(reply) => {
                    let clean = reply;
                    let final_reply = if clean.is_empty() {
                        "已完成检查，未发现异常输出。".to_owned()
                    } else {
                        clean
                    };
                    turns.push(Turn {
                        role: "assistant",
                        content: if final_reply.len() > 6000 {
                            let start = final_reply.ceil_char_boundary(final_reply.len() - 6000);
                            format!("（上一条长回复末尾）\n{}", &final_reply[start..])
                        } else {
                            final_reply.clone()
                        },
                    });
                    final_reply
                }
                Err(error) => {
                    turns.pop();
                    format!("Sios-AI智能助手暂时无法回复：{}", error.message())
                }
            }
        }
    };

    let rest = unsent_chunks(binding, context, &reply);
    if !rest.is_empty() && binding_matches(binding) {
        enqueue_pending_pushes(binding, rest);
        health(binding, "reply_failed");
    }
}

fn execute_due_item(item: &ScheduleItem, binding: Option<&Binding>) {
    match item.mode {
        ScheduleMode::Notify => {
            let notify_title = format!("定时提醒：{}", item.title);
            let _ = crate::air6_notify::agent_notice(
                &notify_title,
                &item.content,
                Some("#system/agent"),
            );
            let wechat_msg = format!("⏰ 定时提醒：{}\n{}", item.title, item.content);
            deliver_scheduled_push(binding, &wechat_msg);
            if let Ok(_guard) = lock("state") {
                schedule::record_outcome(&item.id, "已按时推送提醒");
            }
        }
        ScheduleMode::AgentTask => {
            let outcome = match read::<Provider>(CONFIG).ok().flatten() {
                Some(provider) => {
                    let task_prompt = format!(
                        "【系统定时任务触发】\n任务标题：{}\n执行指令：{}\n\
                        请立即调用你的完整 Sios 与 root 工具权限执行上述任务，完成后直接输出给用户的简洁汇报。",
                        item.title, item.content
                    );
                    let turns = vec![Turn {
                        role: "user",
                        content: task_prompt,
                    }];
                    match provider.reply(&turns) {
                        Ok(report) => {
                            let _ = crate::air6_notify::agent_notice(
                                &format!("定时任务已完成：{}", item.title),
                                &truncate(&report, 240),
                                Some("#system/agent"),
                            );
                            let wechat_msg =
                                format!("🤖 定时任务汇报：{}\n\n{}", item.title, report);
                            deliver_scheduled_push(binding, &wechat_msg);
                            format!("执行成功：{}", truncate(&report, 180))
                        }
                        Err(err) => {
                            let msg = format!("执行失败：{}", err.message());
                            let _ = crate::air6_notify::agent_notice(
                                &format!("定时任务失败：{}", item.title),
                                &msg,
                                Some("#system/agent"),
                            );
                            deliver_scheduled_push(
                                binding,
                                &format!("⚠️ 定时任务「{}」{}", item.title, msg),
                            );
                            msg
                        }
                    }
                }
                None => "未配置 AI 供应商，无法执行定时智能体任务。".into(),
            };
            if let Ok(_guard) = lock("state") {
                schedule::record_outcome(&item.id, &outcome);
            }
        }
    }
}

fn process_due_schedules(binding: Option<&Binding>) {
    let due = if let Ok(_guard) = lock("state") {
        schedule::take_due_items(now()).unwrap_or_default()
    } else {
        Vec::new()
    };
    for item in &due {
        execute_due_item(item, binding);
    }
}

pub fn run() -> Result<()> {
    let mut turns = Vec::new();
    let mut last_provider: Option<Provider> = None;
    let mut last_binding = String::new();
    let mut typing_ticket: Option<String> = None;
    let mut pause_until = 0;
    let mut delay = 1;
    let mut cursor = String::new();
    let mut seen = VecDeque::<String>::new();

    loop {
        let active_binding = read::<Binding>(BINDING)?.filter(|_| Path::new(CONFIG).is_file());
        process_due_schedules(active_binding.as_ref());

        if let Some(mut pair) = read::<Pair>(PAIR)?.filter(Pair::pending) {
            let prior = pair.clone();
            let result = qr_step(&mut pair);
            if let Ok(_guard) = lock("state") {
                let unchanged = read::<Pair>(PAIR)?.is_some_and(|p| {
                    p.id == prior.id
                        && p.pin == prior.pin
                        && p.status == prior.status
                        && p.expires > now()
                });
                if unchanged {
                    match result {
                        Ok(Some(binding)) => {
                            remove(CURSOR)?;
                            remove(HEALTH)?;
                            remove(WECHAT_CTX)?;
                            if !read::<Binding>(BINDING)?
                                .is_some_and(|prior| prior.owner == binding.owner)
                            {
                                remove(PENDING_PUSH)?;
                            }
                            write(BINDING, &binding)?;
                            remove(PAIR)?;
                        }
                        Err(_) if prior.status == "starting" => {
                            pair.status = "failed".into();
                            write(PAIR, &pair)?;
                        }
                        Ok(None)
                            if pair.status != prior.status
                                || pair.pin != prior.pin
                                || pair.host != prior.host =>
                        {
                            write(PAIR, &pair)?;
                        }
                        _ => {}
                    }
                }
            }
            thread::sleep(Duration::from_secs(1));
            continue;
        }

        let Some(binding) = active_binding else {
            turns.clear();
            last_provider = None;
            last_binding.clear();
            typing_ticket = None;
            let wait = schedule::seconds_until_next_due(now())
                .unwrap_or(3)
                .clamp(1, 3);
            thread::sleep(Duration::from_secs(wait));
            continue;
        };

        if last_binding != binding.id {
            last_binding.clone_from(&binding.id);
            cursor = read::<(String, String)>(CURSOR)?
                .filter(|(id, _)| id == &binding.id)
                .map(|(_, cursor)| cursor)
                .unwrap_or_default();
            typing_ticket = None;
            pause_until = 0;
            delay = 1;
            seen.clear();
            turns.clear();
        }
        if pause_until > now() {
            thread::sleep(Duration::from_secs(3));
            continue;
        }

        // If a scheduled task is due within 2 seconds, sleep briefly to fire it cleanly on time
        // before entering a blocking long-poll request.
        if let Some(secs) = schedule::seconds_until_next_due(now())
            && secs <= 2
        {
            if secs > 0 {
                thread::sleep(Duration::from_secs(secs));
            }
            continue;
        }
        let poll_timeout = schedule::seconds_until_next_due(now())
            .map_or(35, |secs| secs.saturating_sub(1).clamp(4, 35) as u32);

        let result = post(
            &binding,
            "getupdates",
            json!({"get_updates_buf": cursor}),
            poll_timeout,
            256 * 1024,
        );
        let Ok(data) = result else {
            health(&binding, "reconnecting");
            thread::sleep(Duration::from_secs(delay));
            delay = (delay * 2).min(30);
            continue;
        };
        match error_code(&data) {
            -14 => {
                health(&binding, "session_lost");
                pause_until = now() + 3600;
                continue;
            }
            0 => {}
            _ => {
                health(&binding, "reconnecting");
                thread::sleep(Duration::from_secs(delay));
                delay = (delay * 2).min(30);
                continue;
            }
        }
        delay = 1;
        if !binding_matches(&binding) {
            continue;
        }
        health(
            &binding,
            if pending_pushes().is_empty() {
                "online"
            } else {
                "reply_failed"
            },
        );
        let Some(provider) = read::<Provider>(CONFIG)? else {
            continue;
        };
        if last_provider
            .as_ref()
            .is_none_or(|prev| !prev.identity_matches(&provider))
        {
            turns.clear();
        }
        last_provider = Some(provider);
        let provider = last_provider.as_ref().expect("active provider");
        for message in data["msgs"].as_array().into_iter().flatten() {
            if !binding_matches(&binding) {
                break;
            }
            if let Some(key) = message_dedup_key(message) {
                if seen.contains(&key) {
                    continue;
                }
                if seen.len() >= 96 {
                    seen.pop_front();
                }
                seen.push_back(key);
            }
            chat(&binding, message, &mut turns, provider, &mut typing_ticket);
        }
        if let Some(next) = data["get_updates_buf"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 8192 && *s != cursor)
            && let Ok(_guard) = lock("state")
            && binding_matches(&binding)
        {
            cursor = next.into();
            write(CURSOR, &(&binding.id, &cursor))?;
        }
        // Prevent a fast empty upstream response from creating a busy polling loop.
        thread::sleep(Duration::from_secs(1));
    }
}
