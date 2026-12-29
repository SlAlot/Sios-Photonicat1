//! A board may narrow the adapter, never grant a method or start a service.
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::LazyLock;

#[cfg(feature = "swrt")]
const SOURCE: &str = include_str!("../adapters/swrt/device.json");
#[cfg(not(feature = "swrt"))]
const SOURCE: &str = include_str!("../adapters/device.json");

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Battery {
    Off,
    Read,
    Auto,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Usb {
    Off,
    Host,
    Uplink,
    Auto,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Policy {
    version: u8,
    wireless: bool,
    wired: bool,
    modem: bool,
    battery: Battery,
    usb: Usb,
}
pub static BOARD: LazyLock<Policy> =
    LazyLock::new(|| parse(SOURCE).expect("invalid adapters device.json"));
fn parse(raw: &str) -> Option<Policy> {
    let p: Policy = serde_json::from_str(raw).ok()?;
    (p.version == 1).then_some(p)
}
impl Policy {
    pub fn power_write(&self) -> bool {
        self.battery == Battery::Auto
    }
    pub fn power(&self) -> bool {
        self.battery != Battery::Off
    }
    pub fn host(&self) -> bool {
        self.usb != Usb::Off
    }
    pub fn method(&self, m: &str) -> bool {
        match m {
            "wired" | "port_set" | "wan_save" | "iptv" => self.wired,
            "wireless" | "guest" | "repeater" | "repeater_scan" | "setup_status"
            | "setup_progress" => self.wireless,
            "cellular" | "cellular_quota_save" | "modems" | "panel_read" | "panel_control" => {
                self.modem
            }
            "usb_tether" => matches!(self.usb, Usb::Uplink | Usb::Auto),
            "usb_output" => self.usb == Usb::Auto,
            m if m.starts_with("wifi_") => self.wireless,
            m if ["modem_", "mobile_network_", "sms_", "signaling_"]
                .iter()
                .any(|p| m.starts_with(p)) =>
            {
                self.modem
            }
            _ => true,
        }
    }
    fn kind(&self, k: &str) -> bool {
        match k {
            "wifi" => self.wireless,
            "wan" | "port" => self.wired,
            _ => self.method(k),
        }
    }
    pub fn request(&self, m: &str, v: &Value) -> bool {
        match m {
            "config_submit" => v["kind"].as_str().is_some_and(|k| self.kind(k)),
            "hardware_save" => match v["section"].as_str() {
                Some("power") => self.power_write(),
                Some("disk" | "disk_keepalive") => self.host(),
                Some("usb") => self.usb == Usb::Auto,
                Some("buttons" | "lights") => true,
                _ => false,
            },
            _ => self.method(m),
        }
    }
    pub fn restrict(&self, v: &mut Value) {
        if let Some(flags) = v.get_mut("features").and_then(Value::as_array_mut) {
            if matches!(self.usb, Usb::Host | Usb::Uplink)
                && flags.iter().any(|f| f == "usb")
                && !flags.iter().any(|f| f == "swrt")
            {
                flags.push(json!("usb_mode_readonly"));
            }
            flags.retain(|f| match f.as_str() {
                Some("battery" | "photonicat") => self.power(),
                Some("battery_policy") => self.battery == Battery::Auto,
                Some("usb") => self.host(),
                Some("ports") => self.wired,
                Some("modem_upload" | "signaling_export") => self.modem,
                _ => true,
            });
        }
        if let Some(kinds) = v.get_mut("kinds").and_then(Value::as_array_mut) {
            kinds.retain(|k| k.as_str().is_some_and(|k| self.kind(k)));
        }
        if !self.wireless {
            v["bands"] = json!([]);
        }
    }
    pub fn filter(&self, m: &str, v: &mut Value) {
        let Some(obj) = v.as_object_mut() else { return };
        if !self.power() {
            obj.remove("power");
        }
        if !self.host() && matches!(m, "hardware_status" | "hardware_save") {
            obj.retain(|key, _| !key.starts_with("usb_"));
            for key in [
                "usb",
                "usb_mode",
                "usb_output",
                "usb_profile",
                "disk",
                "disk_keepalive",
                "devices",
            ] {
                obj.remove(key);
            }
        }
        if m == "overview" {
            if !self.modem {
                obj.remove("radio");
            }
            if !self.wired {
                obj.remove("wan");
                obj.remove("uplink");
                obj.remove("ports");
            }
            if !self.wireless {
                obj.remove("wifi_bands");
                obj.remove("wireless");
            }
            if let Some(lan) = obj.get_mut("lan").and_then(Value::as_object_mut) {
                if !self.wireless {
                    lan.remove("wireless");
                }
                if !self.wired {
                    lan.remove("ports");
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_board() {
        assert!(parse(SOURCE).is_some());
        for bad in [
            {
                let mut obj: Value = serde_json::from_str(SOURCE).unwrap();
                obj["version"] = json!(2);
                obj.to_string()
            },
            SOURCE.replacen('{', "{\"extra\":1,", 1),
            SOURCE.replacen('{', "{\"usb\":\"auto\",", 1),
            "{}".into(),
        ] {
            assert!(parse(&bad).is_none());
        }
    }
    #[test]
    fn disabled() {
        let p=parse(r#"{"version":1,"wireless":false,"wired":false,"modem":false,"usb":"off","battery":"off"}"#).unwrap();
        for m in [
            "wifi_save",
            "wired",
            "port_set",
            "panel_control",
            "sms_list",
            "usb_tether",
            "usb_output",
            "modem_at",
            "cellular",
            "wireless",
        ] {
            assert!(!p.method(m));
        }
        for m in ["overview", "capabilities", "logout", "config_status"] {
            assert!(p.method(m));
        }
        for k in [
            "wifi",
            "wifi_radio",
            "usb_tether",
            "usb_output",
            "port",
            "modem_profile",
        ] {
            assert!(!p.request("config_submit", &json!({"kind":k})));
        }
        for section in ["disk", "power", "usb"] {
            assert!(!p.request("hardware_save", &json!({"section":section})));
        }
        let mut caps = json!({"features":["ports","usb","battery","photonicat","battery_policy","traffic"],"kinds":["wifi","usb_tether","dns"],"bands":["5g"]});
        p.restrict(&mut caps);
        assert_eq!(
            caps,
            json!({"features":["traffic"],"kinds":["dns"],"bands":[]})
        );
        let mut overview = json!({"lan":{"ports":[],"wireless":[]},"power":{},"radio":{},"wan":{}});
        p.filter("overview", &mut overview);
        assert_eq!(overview, json!({"lan":{}}));
    }
    #[test]
    fn read_and_host() {
        let p=parse(r#"{"version":1,"wireless":true,"wired":true,"modem":true,"usb":"host","battery":"read"}"#).unwrap();
        assert!(p.power() && p.host() && !p.method("usb_tether"));
        assert!(!p.request("hardware_save", &json!({"section":"power"})));
        let mut caps = json!({"features":["battery","battery_policy"],"kinds":[]});
        p.restrict(&mut caps);
        assert_eq!(caps["features"], json!(["battery"]));
    }
}
