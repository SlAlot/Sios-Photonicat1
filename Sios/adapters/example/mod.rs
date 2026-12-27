// An isolated test fixture. It is linked only into cargo test.
use crate::platform::{Error, Result};
use serde_json::{Value, json};

pub const METHODS: &[&str] = &["overview", "wireless"];
pub fn discover(methods: &[&str]) -> Value {
    json!({"methods":methods,"bands":["5g"],"features":[],"kinds":[]})
}
pub fn handle(method: &str, _args: &Value, can: impl Fn(&str) -> bool) -> Result<Value> {
    let networks =
        json!([{"section":"main","ssid":"Demo","band":"5g","active":true,"editable":false}]);
    match method {
        "overview" => Ok(json!({"version":"1.1.5","board":{"model":"Example"},
            "system":{"uptime":60},"lan":{"wireless":if can("wireless"){networks}else{json!([])}}})),
        "wireless" => Ok(networks),
        _ => Err(Error::new("unsupported", "Unsupported method")),
    }
}
