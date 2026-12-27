//! Protocol guard, embedded tool-call recovery (DSML / XML), and leak-proof output sanitizer.
use super::*;

#[derive(Clone, Debug, PartialEq)]
pub struct EmbeddedToolCall {
    pub name: String,
    pub arguments: Value,
}

#[derive(Clone, Debug)]
struct DsmlTag {
    start: usize,
    end: usize,
    closing: bool,
    tag_name: String,
    attrs: String,
}

fn is_bar_or_space(ch: char) -> bool {
    matches!(ch, '|' | '｜' | ' ' | '\t')
}

fn has_bar(s: &str) -> bool {
    s.chars().any(|c| c == '|' || c == '｜')
}

/// Scans `text` starting at byte `from` for any DSML tag variant:
/// - `<｜DSML｜function_calls>`, `<｜DSML｜invoke name="...">`
/// - `< | | DSML | | calls>`, `< | | DSML | | parameter name="command" string="true">`
/// - `</ | | DSML | | parameter>`, `</｜DSML｜invoke>`
fn next_dsml_tag(text: &str, from: usize) -> Option<DsmlTag> {
    let bytes = text.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        let Some(rel_lt) = text[i..].find('<') else {
            return None;
        };
        let lt = i + rel_lt;
        let after_lt = &text[lt + 1..];
        let trimmed_slash = after_lt.trim_start_matches([' ', '\t']);
        let (closing, rest1) = if let Some(r) = trimmed_slash.strip_prefix('/') {
            (true, r)
        } else {
            (false, trimmed_slash)
        };
        let bar1_len: usize = rest1
            .chars()
            .take_while(|&c| is_bar_or_space(c))
            .map(char::len_utf8)
            .sum();
        let bar1 = &rest1[..bar1_len];
        if !has_bar(bar1) {
            i = lt + 1;
            continue;
        }
        let after_bar1 = &rest1[bar1_len..];
        if after_bar1.len() < 4 || !after_bar1[..4].eq_ignore_ascii_case("dsml") {
            i = lt + 1;
            continue;
        }
        let after_dsml = &after_bar1[4..];
        let bar2_len: usize = after_dsml
            .chars()
            .take_while(|&c| is_bar_or_space(c))
            .map(char::len_utf8)
            .sum();
        let bar2 = &after_dsml[..bar2_len];
        if !has_bar(bar2) {
            i = lt + 1;
            continue;
        }
        let inside = &after_dsml[bar2_len..];
        let Some(rel_gt) = inside.find('>') else {
            // Unclosed trailing DSML tag at end of stream
            let raw_head = inside.trim();
            let (tname, tattrs) = split_tag_head(raw_head);
            return Some(DsmlTag {
                start: lt,
                end: text.len(),
                closing,
                tag_name: tname,
                attrs: tattrs,
            });
        };
        let raw_head = inside[..rel_gt].trim();
        let end = (text.len() - inside.len()) + rel_gt + 1;
        let (tname, tattrs) = split_tag_head(raw_head);
        return Some(DsmlTag {
            start: lt,
            end,
            closing,
            tag_name: tname,
            attrs: tattrs,
        });
    }
    None
}

fn split_tag_head(head: &str) -> (String, String) {
    let clean = head.trim_end_matches('/').trim();
    let mut split_idx = clean.len();
    for (idx, ch) in clean.char_indices() {
        if ch.is_whitespace() {
            split_idx = idx;
            break;
        }
    }
    (
        clean[..split_idx].to_ascii_lowercase(),
        clean[split_idx..].trim().to_owned(),
    )
}

fn parse_attr(attrs: &str, key: &str) -> Option<String> {
    let mut rest = attrs.trim();
    while !rest.is_empty() {
        let eq = rest.find('=')?;
        let k = rest[..eq].trim();
        let after_eq = rest[eq + 1..].trim_start();
        let (val, next_rest) = if let Some(stripped) = after_eq.strip_prefix('"') {
            let close = stripped.find('"')?;
            (&stripped[..close], &stripped[close + 1..])
        } else if let Some(stripped) = after_eq.strip_prefix('\'') {
            let close = stripped.find('\'')?;
            (&stripped[..close], &stripped[close + 1..])
        } else {
            let end = after_eq.find(char::is_whitespace).unwrap_or(after_eq.len());
            (&after_eq[..end], &after_eq[end..])
        };
        if k.eq_ignore_ascii_case(key) {
            return Some(val.to_owned());
        }
        rest = next_rest.trim_start();
    }
    None
}

fn coerce_param_value(raw: &str, force_string: Option<&str>) -> Value {
    if matches!(force_string, Some(s) if s.eq_ignore_ascii_case("true")) {
        return Value::String(raw.to_owned());
    }
    let trimmed = raw.trim();
    if matches!(force_string, Some(s) if s.eq_ignore_ascii_case("false"))
        && let Ok(v) = serde_json::from_str::<Value>(trimmed)
    {
        return v;
    }
    if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || trimmed == "true"
        || trimmed == "false"
        || trimmed.parse::<i64>().is_ok()
        || trimmed.parse::<f64>().is_ok()
    {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            return v;
        }
    }
    Value::String(raw.to_owned())
}

fn is_known_tool(name: &str) -> bool {
    tools::specs().iter().any(|spec| spec.name == name)
}

/// Extracts embedded DSML or `<tool_call>` invocations when an upstream model emits
/// tool markup inside assistant text instead of structured `tool_calls`.
pub fn extract_embedded_tool_calls(text: &str) -> Vec<EmbeddedToolCall> {
    let mut calls = Vec::new();

    // 1. Parse DSML <...DSML...invoke name="..."> blocks
    let mut cursor = 0;
    while let Some(tag) = next_dsml_tag(text, cursor) {
        cursor = tag.end;
        if tag.closing || tag.tag_name != "invoke" {
            continue;
        }
        let Some(tool_name) = parse_attr(&tag.attrs, "name") else {
            continue;
        };
        if !is_known_tool(&tool_name) {
            continue;
        }
        // Scan parameters until closing </...DSML...invoke>
        let mut params = serde_json::Map::new();
        let mut inner_pos = tag.end;
        while let Some(ptag) = next_dsml_tag(text, inner_pos) {
            if ptag.closing && ptag.tag_name == "invoke" {
                cursor = ptag.end;
                break;
            }
            if !ptag.closing && ptag.tag_name == "parameter" {
                let pname = parse_attr(&ptag.attrs, "name");
                let pstr = parse_attr(&ptag.attrs, "string");
                let val_start = ptag.end;
                // Find matching closing parameter tag
                let mut search_close = val_start;
                let mut val_end = text.len();
                let mut after_close = text.len();
                while let Some(ctag) = next_dsml_tag(text, search_close) {
                    if ctag.closing && ctag.tag_name == "parameter" {
                        val_end = ctag.start;
                        after_close = ctag.end;
                        break;
                    }
                    if ctag.closing && ctag.tag_name == "invoke" {
                        val_end = ctag.start;
                        after_close = ctag.start;
                        break;
                    }
                    search_close = ctag.end;
                }
                if let Some(key) = pname {
                    let raw_val = &text[val_start..val_end];
                    params.insert(key, coerce_param_value(raw_val, pstr.as_deref()));
                }
                inner_pos = after_close;
            } else {
                inner_pos = ptag.end;
            }
        }
        calls.push(EmbeddedToolCall {
            name: tool_name,
            arguments: Value::Object(params),
        });
    }

    // 2. Parse XML <tool_call>{...}</tool_call> fallback blocks if no DSML calls were found
    if calls.is_empty() {
        let mut pos = 0;
        while let Some(rel_open) = text[pos..].find("<tool_call>") {
            let start = pos + rel_open + "<tool_call>".len();
            let end = text[start..]
                .find("</tool_call>")
                .map(|rel| start + rel)
                .unwrap_or(text.len());
            let body = text[start..end].trim();
            if let Ok(parsed) = serde_json::from_str::<Value>(body)
                && let Some(name) = parsed["name"].as_str()
                && is_known_tool(name)
            {
                let args = if parsed["arguments"].is_object() {
                    parsed["arguments"].clone()
                } else if let Some(s) = parsed["arguments"].as_str() {
                    serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({}))
                } else if parsed["parameters"].is_object() {
                    parsed["parameters"].clone()
                } else {
                    json!({})
                };
                calls.push(EmbeddedToolCall {
                    name: name.to_owned(),
                    arguments: args,
                });
            }
            pos = (end + "</tool_call>".len()).min(text.len());
        }
    }

    calls
}

fn strip_paired_block(mut input: String, open_pat: &str, close_pat: &str) -> String {
    loop {
        let Some(start) = input.find(open_pat) else {
            break;
        };
        let after_open = start + open_pat.len();
        if let Some(rel_close) = input[after_open..].find(close_pat) {
            let end = after_open + rel_close + close_pat.len();
            input.replace_range(start..end, "");
        } else {
            input.truncate(start);
            break;
        }
    }
    input
}

/// Sanitizes assistant text before delivering to WeChat or Sios Web UI.
/// Guarantees zero leakage of `<...DSML...>`, `<think>...</think>`, `<tool_call>`, or special tokens.
pub fn sanitize_output(raw: &str) -> String {
    let mut out = raw.to_owned();

    // 1. Strip reasoning blocks
    out = strip_paired_block(out, "<think>", "</think>");
    out = strip_paired_block(out, "<｜begin▁of▁thinking｜>", "<｜end▁of▁thinking｜>");
    out = strip_paired_block(out, "<|begin_of_thinking|>", "<|end_of_thinking|>");

    // 2. Strip <tool_call>...</tool_call> blocks
    out = strip_paired_block(out, "<tool_call>", "</tool_call>");

    // 3. Strip all DSML blocks (from top-level calls/function_calls/invoke to closing DSML tag)
    loop {
        let Some(first) = next_dsml_tag(&out, 0) else {
            break;
        };
        if !first.closing && matches!(first.tag_name.as_str(), "calls" | "function_calls" | "invoke") {
            // Find matching closing tag of the same name, or last DSML tag if unclosed
            let target_name = first.tag_name.clone();
            let mut search = first.end;
            let mut cut_end = None;
            while let Some(next) = next_dsml_tag(&out, search) {
                search = next.end;
                if next.closing && next.tag_name == target_name {
                    cut_end = Some(next.end);
                    break;
                }
            }
            let end = cut_end.unwrap_or(out.len());
            out.replace_range(first.start..end, "");
        } else {
            // Stray standalone DSML tag
            out.replace_range(first.start..first.end, "");
        }
    }

    // 4. Strip residual tokenizer markers
    for token in [
        "<｜end▁of▁sentence｜>",
        "<|end_of_sentence|>",
        "<|im_end|>",
        "<|eot_id|>",
    ] {
        if out.contains(token) {
            out = out.replace(token, "");
        }
    }

    // Collapse 3+ consecutive blank lines into 2
    let mut cleaned = String::with_capacity(out.len());
    let mut blank_run = 0usize;
    for line in out.lines() {
        if line.trim().is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !cleaned.is_empty() {
                cleaned.push('\n');
            }
        } else {
            blank_run = 0;
            if !cleaned.is_empty() {
                cleaned.push('\n');
            }
            cleaned.push_str(line.trim_end());
        }
    }
    cleaned.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_spaced_ascii_dsml_from_live_wechat_bug_and_strips_cleanly() {
        let sample = r#"我先帮你只读检查一下通知与模组状态：
< | | DSML | | calls>
< | | DSML | | invoke name="system_exec">
< | | DSML | | parameter name="command" string="true">cat /tmp/air6-modem-chain-status.state | grep -E "UPTIME|WAN|SESSION"</ | | DSML | | parameter>
</ | | DSML | | invoke>
</ | | DSML | | calls>"#;

        let extracted = extract_embedded_tool_calls(sample);
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].name, "system_exec");
        assert_eq!(
            extracted[0].arguments["command"],
            r#"cat /tmp/air6-modem-chain-status.state | grep -E "UPTIME|WAN|SESSION""#
        );

        let sanitized = sanitize_output(sample);
        assert_eq!(sanitized, "我先帮你只读检查一下通知与模组状态：");
        assert!(!sanitized.contains("DSML"));
    }

    #[test]
    fn recovers_fullwidth_deepseek_dsml_and_typed_parameters() {
        let sample = "<｜DSML｜function_calls><｜DSML｜invoke name=\"modem_sms_and_at\"><｜DSML｜parameter name=\"action\" string=\"true\">list_sms</｜DSML｜parameter><｜DSML｜parameter name=\"limit\" string=\"false\">10</｜DSML｜parameter></｜DSML｜invoke></｜DSML｜function_calls>";
        let extracted = extract_embedded_tool_calls(sample);
        assert_eq!(extracted.len(), 1);
        assert_eq!(extracted[0].name, "modem_sms_and_at");
        assert_eq!(extracted[0].arguments["action"], "list_sms");
        assert_eq!(extracted[0].arguments["limit"], 10);
        assert_eq!(sanitize_output(sample), "");
    }

    #[test]
    fn strips_think_tags_xml_tool_calls_and_truncated_dsml() {
        let sample = "<think>先推理原因，不直接改配置</think>\n排查结论：IPv6 PD 前缀重协商期间 DNS 超时。\n< | | DSML | | calls>< | | DSML | | invoke name=\"system_exec\">";
        let sanitized = sanitize_output(sample);
        assert_eq!(sanitized, "排查结论：IPv6 PD 前缀重协商期间 DNS 超时。");
    }
}
