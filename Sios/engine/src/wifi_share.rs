//! A scan code grants access to a saved AP. Request it explicitly, with the native wireless ACL.
use crate::{
    config,
    maintenance::permit,
    platform::{Error, Result, call, valid_section},
    routing, wireless,
};
use qrcodegen::{QrCode, QrCodeEcc};
use serde_json::{Value, json};

fn unsupported() -> Error {
    Error::new("unsupported", "这个无线网络当前无法生成入网码。")
}
fn conflict() -> Error {
    Error::new("conflict", "无线设置已变化，请刷新后重新打开入网码。")
}
fn escape(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        if matches!(c, '\\' | ';' | ':' | ',' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
fn payload(db: &Value, id: &str) -> Result<String> {
    if !valid_section(id) {
        return Err(unsupported());
    }
    let row = &db[id];
    let guest = matches!(id, "sios_guest_2g" | "sios_guest_5g")
        && routing::guest_saved_password(row).is_some();
    if !(guest || wireless::aps(db)?.contains(&id)) || wireless::enabled(db, row) != Some(true) {
        return Err(unsupported());
    }
    let hidden = !wireless::broadcast(row).ok_or_else(unsupported)?;
    let ssid = row["ssid"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 32 && !s.chars().any(char::is_control))
        .ok_or_else(unsupported)?;
    let mode = row["encryption"].as_str().ok_or_else(unsupported)?;
    let auth = match mode {
        "none" | "owe" => "nopass",
        "psk2" | "sae-mixed" => "WPA",
        "sae" => "SAE",
        _ => return Err(unsupported()),
    };
    let mut text = format!("WIFI:T:{auth};S:{};", escape(ssid));
    if !matches!(mode, "none" | "owe") {
        let key = row["key"]
            .as_str()
            .filter(|s| (8..=63).contains(&s.len()) && !s.chars().any(char::is_control))
            .ok_or_else(unsupported)?;
        if mode == "sae" {
            text.push_str("R:1;");
        }
        text.push_str(&format!("P:{};", escape(key)));
    }
    if hidden {
        text.push_str("H:true;");
    }
    text.push(';');
    Ok(text)
}
fn rows(text: &str) -> Result<Vec<String>> {
    let code = QrCode::encode_text(text, QrCodeEcc::Medium).map_err(|_| unsupported())?;
    Ok((0..code.size())
        .map(|y| {
            (0..code.size())
                .map(|x| if code.get_module(x, y) { '1' } else { '0' })
                .collect()
        })
        .collect())
}
pub fn read(session: &str, id: &str, revision: &str) -> Result<Value> {
    if !permit(session, "uci", "wireless", "read")? {
        return Err(Error::new(
            "permission_denied",
            "此账号没有分享无线凭据的权限。",
        ));
    }
    if config::revision()? != revision {
        return Err(conflict());
    }
    let db = call("uci", "get", json!({"config":"wireless"}))?;
    let text = payload(&db["values"], id)?;
    let encoded = rows(&text)?;
    if config::revision()? != revision {
        return Err(conflict());
    }
    Ok(json!({"ssid":db["values"][id]["ssid"],"rows":encoded}))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Value {
        json!({"radio":{".type":"wifi-device","band":"5g"},"ap":{".type":"wifi-iface","mode":"ap","network":"lan","device":"radio","ssid":"临时;网","encryption":"psk2","key":"a:b,c;d\\e\"","hidden":"1"}})
    }
    #[test]
    fn encoding_and_provenance() {
        let mut db = fixture();
        assert_eq!(
            payload(&db, "ap").unwrap(),
            r#"WIFI:T:WPA;S:临时\;网;P:a\:b\,c\;d\\e\";H:true;;"#
        );
        db["ap"]["encryption"] = json!("none");
        assert!(!payload(&db, "ap").unwrap().contains("P:"));
        db["ap"]["encryption"] = json!("sae");
        assert!(payload(&db, "ap").unwrap().contains("R:1;"));
        db["ap"]["network"] = json!("wan");
        assert!(payload(&db, "ap").is_err());
        db["ap"]["network"] = json!("sios_guest");
        db["ap"]["encryption"] = json!("psk2");
        db["sios_guest_5g"] = db["ap"].clone();
        assert!(payload(&db, "sios_guest_5g").is_err());
        db["sios_guest_5g"]["sios_managed"] = json!("1");
        assert!(payload(&db, "sios_guest_5g").is_ok());
        db["radio"]["disabled"] = json!("1");
        assert!(payload(&db, "sios_guest_5g").is_err());
    }

    #[test]
    fn synthetic_scan_codes() {
        let mut db = fixture();
        let mut samples = Vec::new();
        for mode in ["none", "psk2", "sae-mixed", "sae"] {
            db["ap"]["encryption"] = json!(mode);
            let text = payload(&db, "ap").unwrap();
            assert_eq!(text.contains("R:1;"), mode == "sae");
            assert_eq!(text.contains(";P:"), mode != "none");
            samples.push(json!({"ssid":db["ap"]["ssid"],"rows":rows(&text).unwrap(),"text":text}));
        }
        for (band, key) in [("2g", "guest two"), ("5g", "guest five")] {
            let id = format!("sios_guest_{band}");
            db[&id] = db["ap"].clone();
            for (option, value) in [
                ("encryption", "psk2"),
                ("sios_managed", "1"),
                ("network", "sios_guest"),
                ("key", key),
                ("hidden", "0"),
            ] {
                db[&id][option] = json!(value);
            }
            let text = payload(&db, &id).unwrap();
            assert!(text.contains(key) && !text.contains("H:true"));
            samples.push(json!({"ssid":db[&id]["ssid"],"rows":rows(&text).unwrap(),"text":text}));
        }
        if std::env::var_os("SIOS_SYNTHETIC_QR").is_some() {
            println!("QR_FIXTURES={}", json!(samples));
        }
    }
}
