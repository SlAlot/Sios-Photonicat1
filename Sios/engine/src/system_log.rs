use crate::maintenance::permit;
use crate::platform::{Error, Result, call};
use serde_json::{Value, json};

const LIMIT: usize = 100;
// Even when every byte requires JSON escaping, the full reply fits rpcd's 256 KiB limit.
const MAX_BYTES: usize = 1024;

pub fn read(session: &str) -> Result<Value> {
    if !permit(session, "ubus", "log", "read")? {
        return Ok(json!({"allowed":false}));
    }
    snapshot(&call(
        "log",
        "read",
        json!({"lines":LIMIT,"stream":false,"oneshot":true}),
    )?)
}

fn snapshot(raw: &Value) -> Result<Value> {
    let logs = raw["log"]
        .as_array()
        .ok_or_else(|| Error::unavailable("系统日志"))?;
    let mut entries = Vec::with_capacity(logs.len().min(LIMIT));
    for row in logs.iter().rev().take(LIMIT) {
        let text = row["msg"]
            .as_str()
            .ok_or_else(|| Error::unavailable("日志记录格式"))?;
        let mut message = String::with_capacity(text.len().min(MAX_BYTES));
        let mut truncated = false;
        for c in text.chars() {
            let c = if (c.is_control() && c != '\n' && c != '\t')
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            {
                '�'
            } else {
                c
            };
            if message.len() + c.len_utf8() > MAX_BYTES {
                truncated = true;
                break;
            }
            message.push(c);
        }
        let level = row["priority"]
            .as_u64()
            .filter(|v| *v <= 191)
            .map(|v| v % 8);
        entries.push(json!({"time":row["time"].as_u64().filter(|v| (1..=8_640_000_000_000_000).contains(v)),
            "source":match row["source"].as_u64(){Some(0)=>"kernel",Some(1)=>"syslog",Some(2)=>"internal",_=>"unknown"},
            "level":level,"message":message,"truncated":truncated}));
    }
    Ok(json!({"allowed":true,"limit":LIMIT,"entries":entries}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_newest_first_with_true_zero_and_explicit_unknowns() {
        let mut rows: Vec<_> = (0..110)
            .map(|i| json!({"msg":i.to_string(),"time":i,"priority":24,"source":0}))
            .collect();
        rows.push(json!({"msg":"未知\u{202e}","time":0,"priority":-1,"source":9}));
        let snap = snapshot(&json!({"log":rows})).unwrap();
        let rows = snap["entries"].as_array().unwrap();
        assert_eq!(rows.len(), LIMIT);
        assert_eq!(rows[0]["message"], "未知�");
        assert!(rows[0]["time"].is_null() && rows[0]["level"].is_null());
        assert_eq!(rows[0]["source"], "unknown");
        assert_eq!(rows[1]["level"], 0);
        assert_eq!(rows[1]["source"], "kernel");
        assert_eq!(rows.last().unwrap()["message"], "11");
    }
    #[test]
    fn empty_and_unsupported_are_distinct_and_unicode_is_not_split() {
        assert!(snapshot(&json!({})).is_err());
        assert!(snapshot(&json!({"log":[{}]})).is_err());
        assert_eq!(snapshot(&json!({"log":[]})).unwrap()["entries"], json!([]));
        let msg = "蜂".repeat(MAX_BYTES / 3);
        let result = snapshot(&json!({"log":[{"msg":msg},{"msg":format!("{msg}端")}]})).unwrap();
        assert_eq!(result["entries"][0]["message"], msg);
        assert_eq!(result["entries"][0]["truncated"], true);
        assert_eq!(result["entries"][1]["truncated"], false);
        let full = vec![
            json!({"msg":"\"".repeat(MAX_BYTES),"priority":191,"source":1,"time":1_777_777_777_777u64});
            LIMIT
        ];
        assert!(
            serde_json::to_vec(&snapshot(&json!({"log":full})).unwrap())
                .unwrap()
                .len()
                < 240 * 1024
        );
    }
}
