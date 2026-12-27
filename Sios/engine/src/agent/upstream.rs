use super::*;

const MAX_TOOL_ROUNDS: usize = 12;
const COMPACT_THRESHOLD_BYTES: usize = 36 * 1024;
const COMPACT_OLDER_ITEM_BYTES: usize = 1400;

const SYNTHESIS_PROMPT: &str = "【系统汇总指令】工具调用阶段已结束。请基于上方已经获取到的全部真实系统数据，直接用清晰、自然、有条理的中文向用户输出最终排查结论或执行结果。严禁再输出任何 DSML、XML、tool_call 或任何内部函数调用标记。";

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Responses,
    Chat,
    Messages,
}

fn default_thinking() -> String {
    "medium".into()
}

pub fn normalize_thinking(input: &str) -> Result<String> {
    match input.trim().to_ascii_lowercase().as_str() {
        "" => Ok("medium".into()),
        "off" | "none" | "disabled" => Ok("off".into()),
        "low" => Ok("low".into()),
        "medium" | "standard" => Ok("medium".into()),
        "high" | "deep" => Ok("high".into()),
        _ => Err(invalid(
            "思考强度无效，请选择：关闭（off）、低（low）、标准（medium）或深度（high）。",
        )),
    }
}

pub fn thinking_label(level: &str) -> &'static str {
    match level {
        "off" => "关闭思考（极速）",
        "low" => "低强度（快速）",
        "high" => "高强度（深度推理）",
        _ => "标准强度（均衡）",
    }
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
pub struct Provider {
    pub vendor: String,
    pub format: Format,
    pub url: String,
    pub model: String,
    pub key: String,
    #[serde(default = "default_thinking")]
    pub thinking: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Turn {
    pub role: &'static str,
    pub content: String,
}

impl Provider {
    pub fn identity_matches(&self, other: &Self) -> bool {
        self.vendor == other.vendor
            && self.format == other.format
            && self.url == other.url
            && self.model == other.model
    }

    pub fn from_input(args: &Value, require_model: bool) -> Result<Self> {
        let vendor = text(args, "vendor");
        let requested_format = text(args, "format");
        let format = match vendor.as_str() {
            "deepseek" => match requested_format.as_str() {
                "messages" => Format::Messages,
                _ => Format::Chat,
            },
            "openai" => match requested_format.as_str() {
                "chat" => Format::Chat,
                _ => Format::Responses,
            },
            "anthropic" => Format::Messages,
            "custom" if requested_format == "chat" || requested_format == "openai" => Format::Chat,
            "custom" if requested_format == "responses" => Format::Responses,
            "custom" if requested_format == "messages" || requested_format == "anthropic" => {
                Format::Messages
            }
            _ => return Err(invalid("请选择 AI 供应商和接入格式。")),
        };
        let url = text(args, "url")
            .trim_end_matches('/')
            .trim_end_matches("/chat/completions")
            .trim_end_matches("/responses")
            .trim_end_matches("/messages")
            .trim_end_matches('/')
            .to_owned();
        if !https_url(&url) {
            return Err(invalid(
                "请填写 HTTPS 基础地址，例如 https://api.deepseek.com 或 https://api.openai.com/v1。",
            ));
        }
        let model = text(args, "model");
        if (require_model && model.is_empty())
            || model.len() > 200
            || model.chars().any(char::is_control)
        {
            return Err(invalid("请输入有效的模型 ID。"));
        }
        let previous = read::<Self>(CONFIG)?;
        let mut key = text(args, "key");
        if key.is_empty()
            && let Some(ref prev) = previous
            && prev.vendor == vendor
            && prev.url == url
        {
            key = prev.key.clone();
        }
        if key.is_empty() || key.len() > 2048 || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(invalid("请填写此接入地址的 API Key。"));
        }
        let raw_thinking = text(args, "thinking");
        let thinking = if raw_thinking.is_empty() {
            previous
                .map(|p| p.thinking)
                .and_then(|t| normalize_thinking(&t).ok())
                .unwrap_or_else(default_thinking)
        } else {
            normalize_thinking(&raw_thinking)?
        };

        Ok(Self {
            vendor,
            format,
            url,
            model,
            key,
            thinking,
        })
    }

    pub fn summary(&self) -> Value {
        json!({
            "vendor": self.vendor,
            "format": self.format,
            "url": self.url,
            "model": self.model,
            "thinking": self.thinking,
        })
    }

    fn is_deepseek(&self) -> bool {
        self.vendor == "deepseek" || self.url.contains("deepseek.com")
    }

    fn headers(&self) -> Vec<(&str, String)> {
        match self.format {
            Format::Messages => {
                vec![
                    ("x-api-key", self.key.clone()),
                    ("anthropic-version", "2023-06-01".into()),
                ]
            }
            Format::Chat | Format::Responses => {
                vec![("Authorization", format!("Bearer {}", self.key))]
            }
        }
    }

    fn endpoint(&self, suffix: &str) -> String {
        let base = self.url.trim_end_matches('/');
        let has_version = ["/v1", "/v2", "/v3", "/v4"]
            .iter()
            .any(|v| base.ends_with(v));
        if has_version || base.contains("api.deepseek.com") && !base.ends_with("/anthropic") {
            format!("{base}{suffix}")
        } else {
            format!("{base}/v1{suffix}")
        }
    }

    pub fn models(&self) -> Result<Value> {
        let primary = self.endpoint("/models");
        let data = match request(&primary, &self.headers(), None, 10, 512 * 1024) {
            Ok(d) => d,
            Err(first_err) => {
                let fallback = format!("{}/models", self.url.trim_end_matches('/'));
                if fallback != primary {
                    request(&fallback, &self.headers(), None, 10, 512 * 1024)
                        .map_err(|_| first_err)?
                } else {
                    return Err(first_err);
                }
            }
        };
        let rows = data["data"]
            .as_array()
            .or_else(|| data["models"].as_array())
            .ok_or_else(|| Error::new("models", "上游没有返回模型列表，可以手动输入模型 ID。"))?;
        let mut models = rows
            .iter()
            .filter_map(|row| row["id"].as_str().or_else(|| row["name"].as_str()))
            .map(|id| id.strip_prefix("models/").unwrap_or(id))
            .filter(|id| !id.is_empty() && id.len() <= 200 && !id.chars().any(char::is_control))
            .take(500)
            .collect::<Vec<_>>();
        models.sort_unstable();
        models.dedup();
        Ok(json!({"models":models,"partial":data["has_more"] == true}))
    }

    fn apply_chat_thinking(&self, payload: &mut Value) -> bool {
        if self.is_deepseek() {
            match self.thinking.as_str() {
                "off" => {
                    payload["thinking"] = json!({"type": "disabled"});
                    payload["max_tokens"] = json!(2048);
                    true
                }
                "low" => {
                    payload["thinking"] = json!({"type": "disabled"});
                    payload["max_tokens"] = json!(3072);
                    true
                }
                "high" => {
                    payload["thinking"] = json!({"type": "enabled"});
                    payload["max_tokens"] = json!(8192);
                    true
                }
                _ => {
                    payload["thinking"] = json!({"type": "enabled"});
                    payload["max_tokens"] = json!(4096);
                    true
                }
            }
        } else {
            match self.thinking.as_str() {
                "low" | "medium" | "high" => {
                    payload["reasoning_effort"] = json!(self.thinking);
                    true
                }
                _ => false,
            }
        }
    }

    fn apply_responses_thinking(&self, payload: &mut Value) -> bool {
        match self.thinking.as_str() {
            "low" | "medium" | "high" => {
                payload["reasoning"] = json!({"effort": self.thinking});
                true
            }
            _ => false,
        }
    }

    fn apply_messages_thinking(&self, payload: &mut Value) -> bool {
        match self.thinking.as_str() {
            "low" => {
                payload["thinking"] = json!({"type": "enabled", "budget_tokens": 1024});
                payload["max_tokens"] = json!(3072);
                true
            }
            "medium" => {
                payload["thinking"] = json!({"type": "enabled", "budget_tokens": 2560});
                payload["max_tokens"] = json!(5120);
                true
            }
            "high" => {
                payload["thinking"] = json!({"type": "enabled", "budget_tokens": 6144});
                payload["max_tokens"] = json!(8192);
                true
            }
            _ => {
                payload["max_tokens"] = json!(2048);
                false
            }
        }
    }

    fn call_upstream_with_fallback(
        &self,
        url: &str,
        mut payload: Value,
        thinking_applied: bool,
        thinking_supported: &mut bool,
    ) -> Result<Value> {
        let headers = self.headers();
        match request(url, &headers, Some(payload.clone()), 110, 768 * 1024) {
            Ok(ans) => Ok(ans),
            Err(err)
                if thinking_applied
                    && *thinking_supported
                    && is_thinking_param_rejected(err.message()) =>
            {
                *thinking_supported = false;
                if let Some(obj) = payload.as_object_mut() {
                    obj.remove("thinking");
                    obj.remove("reasoning_effort");
                    obj.remove("reasoning");
                    if self.format == Format::Messages {
                        obj.insert("max_tokens".into(), json!(2048));
                    }
                }
                request(url, &headers, Some(payload), 110, 768 * 1024)
            }
            Err(err) => Err(err),
        }
    }

    /// Execute a full-permission agent turn with Sios knowledge + memory + thinking policy,
    /// DSML/XML embedded tool-call recovery, leak-proof sanitization, and final synthesis pass.
    pub fn reply(&self, turns: &[Turn]) -> Result<String> {
        let system_prompt = knowledge::build_system_prompt_with_thinking(&self.thinking);
        match self.format {
            Format::Chat => self.reply_chat(&system_prompt, turns),
            Format::Responses => self.reply_responses(&system_prompt, turns),
            Format::Messages => self.reply_messages(&system_prompt, turns),
        }
    }

    fn reply_chat(&self, system_prompt: &str, turns: &[Turn]) -> Result<String> {
        let tool_defs: Vec<Value> = tools::specs()
            .into_iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters
                    }
                })
            })
            .collect();

        let mut messages = Vec::with_capacity(turns.len() + 12);
        messages.push(json!({"role": "system", "content": system_prompt}));
        for turn in turns {
            messages.push(json!({"role": turn.role, "content": turn.content}));
        }

        let url = self.endpoint("/chat/completions");
        let mut thinking_supported = true;

        for round in 0..MAX_TOOL_ROUNDS {
            compact_chat_tool_history(&mut messages);
            let mut payload = json!({
                "model": self.model,
                "messages": messages,
                "tools": tool_defs,
            });
            let applied = thinking_supported && self.apply_chat_thinking(&mut payload);
            let answer =
                self.call_upstream_with_fallback(&url, payload, applied, &mut thinking_supported)?;
            let msg = &answer["choices"][0]["message"];

            // 1. Standard structured tool_calls
            if let Some(calls) = msg["tool_calls"].as_array()
                && !calls.is_empty()
            {
                let mut assistant_msg = json!({
                    "role": "assistant",
                    "content": msg.get("content").cloned().unwrap_or(Value::Null),
                    "tool_calls": calls,
                });
                if let Some(rc) = msg.get("reasoning_content").filter(|v| !v.is_null()) {
                    assistant_msg["reasoning_content"] = rc.clone();
                }
                messages.push(assistant_msg);
                for call in calls.iter().take(8) {
                    let call_id = call["id"].as_str().unwrap_or("call_0");
                    let fn_name = call["function"]["name"].as_str().unwrap_or("");
                    let raw_args = call["function"]["arguments"].as_str().unwrap_or("{}");
                    let parsed_args: Value =
                        serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}));
                    let output = tools::execute(fn_name, &parsed_args);
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": output
                    }));
                }
                continue;
            }

            let raw_reply = extract_chat_text(msg);

            // 2. Embedded DSML / <tool_call> recovery (prevents raw DSML leaks!)
            let embedded = protocol::extract_embedded_tool_calls(&raw_reply);
            if !embedded.is_empty() {
                let clean_prefix = protocol::sanitize_output(&raw_reply);
                let synth_calls: Vec<Value> = embedded
                    .iter()
                    .take(8)
                    .enumerate()
                    .map(|(idx, call)| {
                        json!({
                            "id": format!("call_dsml_{round}_{idx}"),
                            "type": "function",
                            "function": {
                                "name": call.name,
                                "arguments": call.arguments.to_string()
                            }
                        })
                    })
                    .collect();
                let mut assistant_msg = json!({
                    "role": "assistant",
                    "content": if clean_prefix.is_empty() { Value::Null } else { json!(clean_prefix) },
                    "tool_calls": synth_calls,
                });
                if let Some(rc) = msg.get("reasoning_content").filter(|v| !v.is_null()) {
                    assistant_msg["reasoning_content"] = rc.clone();
                }
                messages.push(assistant_msg);
                for (idx, call) in embedded.iter().take(8).enumerate() {
                    let output = tools::execute(&call.name, &call.arguments);
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": format!("call_dsml_{round}_{idx}"),
                        "content": output
                    }));
                }
                continue;
            }

            // 3. Final text reply (strictly sanitized)
            let clean = protocol::sanitize_output(&raw_reply);
            if !clean.is_empty() {
                return Ok(complete_text(clean, chat_limited(&answer)));
            }
            // Empty after sanitization -> break into clean tool-free synthesis pass
            break;
        }

        // Guaranteed Final Synthesis Pass (no tools attached, clean human conclusion)
        compact_chat_tool_history(&mut messages);
        messages.push(json!({"role": "user", "content": SYNTHESIS_PROMPT}));
        let mut synth_payload = json!({
            "model": self.model,
            "messages": messages,
        });
        let applied = thinking_supported && self.apply_chat_thinking(&mut synth_payload);
        let answer = self.call_upstream_with_fallback(
            &url,
            synth_payload,
            applied,
            &mut thinking_supported,
        )?;
        let raw_final = extract_chat_text(&answer["choices"][0]["message"]);
        let clean_final = protocol::sanitize_output(&raw_final);
        if !clean_final.is_empty() {
            return Ok(complete_text(clean_final, chat_limited(&answer)));
        }
        Err(Error::new(
            "model",
            "模型未能生成有效的文本回复，请检查模型配置或调整思考强度后重试。",
        ))
    }

    fn reply_responses(&self, system_prompt: &str, turns: &[Turn]) -> Result<String> {
        let tool_defs: Vec<Value> = tools::specs()
            .into_iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters
                })
            })
            .collect();

        let mut input: Vec<Value> = turns
            .iter()
            .map(|turn| json!({"role": turn.role, "content": turn.content}))
            .collect();

        let url = self.endpoint("/responses");
        let mut thinking_supported = true;

        for round in 0..MAX_TOOL_ROUNDS {
            let mut payload = json!({
                "model": self.model,
                "instructions": system_prompt,
                "input": input,
                "tools": tool_defs,
            });
            let applied = thinking_supported && self.apply_responses_thinking(&mut payload);
            let answer =
                self.call_upstream_with_fallback(&url, payload, applied, &mut thinking_supported)?;
            let outputs = answer["output"].as_array().cloned().unwrap_or_default();
            let fn_calls: Vec<&Value> = outputs
                .iter()
                .filter(|item| item["type"] == "function_call")
                .collect();

            if !fn_calls.is_empty() {
                for item in &outputs {
                    if matches!(item["type"].as_str(), Some("function_call" | "reasoning")) {
                        input.push(item.clone());
                    }
                }
                for call in fn_calls.into_iter().take(8) {
                    let call_id = call["call_id"].as_str().unwrap_or("call_0");
                    let fn_name = call["name"].as_str().unwrap_or("");
                    let raw_args = call["arguments"].as_str().unwrap_or("{}");
                    let parsed_args: Value =
                        serde_json::from_str(raw_args).unwrap_or_else(|_| json!({}));
                    let output = tools::execute(fn_name, &parsed_args);
                    input.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": output
                    }));
                }
                continue;
            }

            let raw_reply = extract_responses_text(&outputs);
            let embedded = protocol::extract_embedded_tool_calls(&raw_reply);
            if !embedded.is_empty() {
                let mut results_summary = Vec::new();
                for (idx, call) in embedded.iter().take(8).enumerate() {
                    let output = tools::execute(&call.name, &call.arguments);
                    results_summary.push(format!(
                        "[工具 #{} {} 执行结果]: {}",
                        idx + 1,
                        call.name,
                        output
                    ));
                }
                let _ = round;
                input.push(json!({
                    "role": "user",
                    "content": format!("以下是你刚才请求的工具执行结果，请继续分析或直接给出中文结论（不要输出 DSML/XML 标签）：\n{}", results_summary.join("\n"))
                }));
                continue;
            }

            let clean = protocol::sanitize_output(&raw_reply);
            if !clean.is_empty() {
                return Ok(complete_text(clean, responses_limited(&answer)));
            }
            break;
        }

        input.push(json!({"role": "user", "content": SYNTHESIS_PROMPT}));
        let mut synth_payload = json!({
            "model": self.model,
            "instructions": system_prompt,
            "input": input,
        });
        let applied = thinking_supported && self.apply_responses_thinking(&mut synth_payload);
        let answer = self.call_upstream_with_fallback(
            &url,
            synth_payload,
            applied,
            &mut thinking_supported,
        )?;
        let outputs = answer["output"].as_array().cloned().unwrap_or_default();
        let clean_final = protocol::sanitize_output(&extract_responses_text(&outputs));
        if !clean_final.is_empty() {
            return Ok(complete_text(clean_final, responses_limited(&answer)));
        }
        Err(Error::new(
            "model",
            "模型未能生成有效的文本回复，请确认所选模型支持对话。",
        ))
    }

    fn reply_messages(&self, system_prompt: &str, turns: &[Turn]) -> Result<String> {
        let tool_defs: Vec<Value> = tools::specs()
            .into_iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters
                })
            })
            .collect();

        let mut messages: Vec<Value> = turns
            .iter()
            .map(|turn| json!({"role": turn.role, "content": turn.content}))
            .collect();

        let url = self.endpoint("/messages");
        let mut thinking_supported = true;

        for _round in 0..MAX_TOOL_ROUNDS {
            let mut payload = json!({
                "model": self.model,
                "system": system_prompt,
                "messages": messages,
                "max_tokens": 2048,
                "tools": tool_defs,
            });
            let applied = thinking_supported && self.apply_messages_thinking(&mut payload);
            let answer =
                self.call_upstream_with_fallback(&url, payload, applied, &mut thinking_supported)?;
            let blocks = answer["content"].as_array().cloned().unwrap_or_default();
            let tool_uses: Vec<&Value> = blocks
                .iter()
                .filter(|block| block["type"] == "tool_use")
                .collect();

            if !tool_uses.is_empty() {
                messages.push(json!({
                    "role": "assistant",
                    "content": blocks
                }));
                let mut results = Vec::new();
                for tu in tool_uses.into_iter().take(8) {
                    let tool_id = tu["id"].as_str().unwrap_or("toolu_0");
                    let fn_name = tu["name"].as_str().unwrap_or("");
                    let input_obj = if tu["input"].is_object() {
                        tu["input"].clone()
                    } else {
                        json!({})
                    };
                    let output = tools::execute(fn_name, &input_obj);
                    results.push(json!({
                        "type": "tool_result",
                        "tool_use_id": tool_id,
                        "content": output
                    }));
                }
                messages.push(json!({
                    "role": "user",
                    "content": results
                }));
                continue;
            }

            let raw_reply = extract_messages_text(&blocks);
            let embedded = protocol::extract_embedded_tool_calls(&raw_reply);
            if !embedded.is_empty() {
                let mut results_summary = Vec::new();
                for (idx, call) in embedded.iter().take(8).enumerate() {
                    let output = tools::execute(&call.name, &call.arguments);
                    results_summary.push(format!(
                        "[工具 #{} {} 执行结果]: {}",
                        idx + 1,
                        call.name,
                        output
                    ));
                }
                messages.push(json!({"role": "assistant", "content": blocks}));
                messages.push(json!({
                    "role": "user",
                    "content": format!("以下是工具执行结果，请继续排查或直接用中文给出结论（严禁输出 DSML/XML 标签）：\n{}", results_summary.join("\n"))
                }));
                continue;
            }

            let clean = protocol::sanitize_output(&raw_reply);
            if !clean.is_empty() {
                return Ok(complete_text(clean, messages_limited(&answer)));
            }
            break;
        }

        messages.push(json!({"role": "user", "content": SYNTHESIS_PROMPT}));
        let mut synth_payload = json!({
            "model": self.model,
            "system": system_prompt,
            "messages": messages,
            "max_tokens": 2048,
        });
        let applied = thinking_supported && self.apply_messages_thinking(&mut synth_payload);
        let answer = self.call_upstream_with_fallback(
            &url,
            synth_payload,
            applied,
            &mut thinking_supported,
        )?;
        let blocks = answer["content"].as_array().cloned().unwrap_or_default();
        let clean_final = protocol::sanitize_output(&extract_messages_text(&blocks));
        if !clean_final.is_empty() {
            return Ok(complete_text(clean_final, messages_limited(&answer)));
        }
        Err(Error::new(
            "model",
            "模型未能生成有效的文本回复，请确认所选模型支持文字对话。",
        ))
    }
}

fn is_thinking_param_rejected(err_msg: &str) -> bool {
    let lower = err_msg.to_ascii_lowercase();
    (lower.contains("http 400") || lower.contains("http 422"))
        && (lower.contains("thinking")
            || lower.contains("reasoning")
            || lower.contains("budget_tokens")
            || lower.contains("unrecognized")
            || lower.contains("unknown")
            || lower.contains("unsupported")
            || lower.contains("invalid")
            || lower.contains("extra_forbidden"))
}

fn compact_chat_tool_history(messages: &mut [Value]) {
    let total_tool_bytes: usize = messages
        .iter()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["content"].as_str())
        .map(str::len)
        .sum();
    if total_tool_bytes <= COMPACT_THRESHOLD_BYTES {
        return;
    }
    let keep_recent = 4usize;
    let tool_indices: Vec<usize> = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| m["role"] == "tool")
        .map(|(i, _)| i)
        .collect();
    let cutoff = tool_indices.len().saturating_sub(keep_recent);
    for &idx in &tool_indices[..cutoff] {
        if let Some(s) = messages[idx]["content"].as_str()
            && s.len() > COMPACT_OLDER_ITEM_BYTES
        {
            let clipped = truncate(s, COMPACT_OLDER_ITEM_BYTES);
            messages[idx]["content"] = json!(format!("{clipped}...[早期轮次工具输出已摘要压缩]"));
        }
    }
}

fn extract_chat_text(msg: &Value) -> String {
    if let Some(s) = msg["content"].as_str() {
        return s.to_owned();
    }
    if let Some(arr) = msg["content"].as_array() {
        return arr
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
    }
    String::new()
}

const MAX_REPLY_BYTES: usize = 24 * 1024;

fn complete_text(mut text: String, limited: bool) -> String {
    if text.len() > MAX_REPLY_BYTES {
        text.truncate(text.floor_char_boundary(MAX_REPLY_BYTES));
        text.push_str("\n\n回复已达到单次发送上限，可发送「继续」获取后续内容。");
    } else if limited {
        text.push_str("\n\n模型已达到本次输出上限，可发送「继续」获取后续内容。");
    }
    text
}

fn chat_limited(response: &Value) -> bool {
    response["choices"][0]["finish_reason"] == "length"
}

fn responses_limited(response: &Value) -> bool {
    response["status"] == "incomplete"
        && response["incomplete_details"]["reason"] == "max_output_tokens"
}

fn messages_limited(response: &Value) -> bool {
    response["stop_reason"] == "max_tokens"
}

fn extract_responses_text(outputs: &[Value]) -> String {
    outputs
        .iter()
        .filter(|item| item["type"] == "message")
        .flat_map(|item| item["content"].as_array().into_iter().flatten())
        .filter_map(|block| match block["type"].as_str() {
            Some("output_text" | "text") => block["text"].as_str(),
            Some("refusal") => block["refusal"].as_str(),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_messages_text(blocks: &[Value]) -> String {
    blocks
        .iter()
        .filter(|block| block["type"] == "text")
        .filter_map(|block| block["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}
