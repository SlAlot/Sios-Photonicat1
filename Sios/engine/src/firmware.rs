use crate::platform::{Error, Result};
use serde_json::{Value, json};

/// An omitted policy must never turn into a request to discard the configuration.
pub(crate) fn install_payload(args: &Value) -> Result<Value> {
    let hash = args["sha256"].as_str().filter(|value| {
        value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    });
    let hash = hash.ok_or_else(|| Error::new("invalid_input", "固件校验值无效。"))?;
    let keep = args["keep"]
        .as_bool()
        .ok_or_else(|| Error::new("invalid_input", "请选择保留现有配置或恢复默认设置。"))?;
    Ok(json!({"sha256":hash,"keep":u8::from(keep)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_requires_an_image_and_an_explicit_boolean_policy() {
        let hash = "a1".repeat(32);
        assert!(install_payload(&json!({"sha256":hash})).is_err());
        for invalid in [Value::Null, json!(0), json!("false")] {
            assert!(install_payload(&json!({"sha256":hash,"keep":invalid})).is_err());
        }
        for invalid in [String::new(), "F".repeat(64), "g".repeat(64)] {
            assert!(install_payload(&json!({"sha256":invalid,"keep":true})).is_err());
        }
        for keep in [false, true] {
            assert_eq!(
                install_payload(&json!({"sha256":hash,"keep":keep})).unwrap(),
                json!({"sha256":hash,"keep":u8::from(keep)})
            );
        }
    }
}
