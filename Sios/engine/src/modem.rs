use crate::{
    config::{self, Plan, Scope, Snapshot},
    platform::{Error, Result, call, checked, uci, valid_section},
    string,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    net::{Ipv4Addr, Ipv6Addr},
};

fn option(section: &str, name: &str) -> Option<String> {
    uci("qmodem", section, Some(name))
}

fn instance(args: &Value) -> Result<&str> {
    let section = string(args, "section")?;
    if !valid_section(section)
        || uci("qmodem", section, None).as_deref() != Some("modem-device")
        || option(section, "state").as_deref() == Some("disabled")
    {
        return Err(Error::new(
            "modem_unavailable",
            "模组实例不可用，请刷新后重试。",
        ));
    }
    Ok(section)
}

pub fn list() -> Result<Value> {
    let revision = config::revision_for(Scope::ModemProfile)?;
    let snapshot = config::snapshot_for(Scope::ModemProfile, None)?;
    let entries: Vec<_> = rows(&snapshot)
        .map(|(id, row)| {
            json!({
                "section":id,"name":row["name"],"vendor":row["manufacturer"],
                "apn":row["apn"],"pdp":row["pdp_type"],"revision":revision,
            })
        })
        .collect();
    if config::revision_for(Scope::ModemProfile)? != revision {
        return Err(Error::new(
            "conflict",
            "读取期间拨号配置已变化，请重新读取。",
        ));
    }
    Ok(json!(entries))
}

fn rows(s: &Snapshot) -> impl Iterator<Item = (&str, &Value)> {
    s.get("qmodem")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(id, row)| {
            (valid_section(id) && row[".type"] == "modem-device" && row["state"] != "disabled")
                .then_some((id.as_str(), row))
        })
}

pub fn action(args: &Value) -> Result<Value> {
    let _guard = config::lock()?;
    config::idle(Scope::ModemProfile)?;
    let section = instance(args)?;
    let method = match string(args, "action")? {
        "connect" => "modem_dial",
        "redial" => "modem_redial",
        "disconnect" => "modem_hang",
        _ => return Err(Error::new("invalid_input", "无效的拨号操作。")),
    };
    dial_action(section, method)?;
    Ok(json!({"accepted":true}))
}

fn dial_action(section: &str, method: &str) -> Result<()> {
    let response = checked(call("qmodem", method, json!({"config_section":section}))?)?;
    if response["result"]["status"] != "1" {
        return Err(Error::new("rejected", "QModem 未接受拨号操作。"));
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub(crate) struct ProfileAttempt {
    section: String,
    previous_generation: String,
    started_at: u64,
}

fn dial_generation(section: &str) -> Option<String> {
    if !valid_section(section) {
        return None;
    }
    let value = fs::read_to_string(format!("/var/run/qmodem/{section}_dir/generation")).ok()?;
    let value = value.trim();
    if value.len() > 32 {
        return None;
    }
    let (pid, stamp) = value.split_once('-')?;
    (pid.parse::<u32>().ok()? != 0 && stamp.parse::<u64>().ok()? != 0).then(|| value.into())
}

fn dial_record(section: &str, name: &str, generation: &str) -> Option<Value> {
    let bytes = fs::read(format!("/var/run/qmodem/{section}_dir/{name}.json")).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    (value["generation"] == generation).then_some(value)
}

fn qmi_ipv4(section: &str, generation: &str) -> Option<(Value, Ipv4Addr)> {
    let backend = dial_record(section, "backend", generation)?;
    let event = dial_record(section, "ipv4", generation)?;
    let name = backend["network4"].as_str().filter(|n| valid_section(n))?;
    let device = backend["data_device"].as_str().filter(|d| !d.is_empty())?;
    if backend["driver"] != "qmi"
        || backend["ipv4_owner"] != "netifd"
        || backend["usb_routed"] != true
        || event["device"] != device
        || event["action"] != "up"
        || uci("network", name, Some("modem_config")).as_deref() != Some(section)
    {
        return None;
    }
    let address = event["address"].as_str()?.parse::<Ipv4Addr>().ok()?;
    if address.is_unspecified() || address.is_loopback() || address.is_multicast() {
        return None;
    }
    let status = call(&format!("network.interface.{name}"), "status", json!({})).ok()?;
    (status["up"] == true
        && status["proto"] == "qmodem_runtime"
        && status["l3_device"] == device
        && status_addresses(&status, "ipv4-address").any(|a| a.parse::<Ipv4Addr>() == Ok(address)))
    .then_some((backend, address))
}

fn status_addresses<'a>(status: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    status[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item["address"].as_str())
}

fn dual_stack_ready(backend: &Value, section: &str, started_at: u64) -> bool {
    let Some(name) = backend["network6"]
        .as_str()
        .filter(|name| valid_section(name))
    else {
        return false;
    };
    if uci("network", name, Some("modem_config")).as_deref() != Some(section) {
        return false;
    }
    call(&format!("network.interface.{name}"), "status", json!({})).is_ok_and(|status| {
        verified_ipv6(
            &status,
            &backend["data_device"],
            started_at,
            config::uptime(),
        )
    })
}

fn verified_ipv6(status: &Value, device: &Value, started_at: u64, now: u64) -> bool {
    status["up"] == true
        && status["l3_device"] == *device
        && status["uptime"]
            .as_u64()
            .is_some_and(|age| now.saturating_sub(age) >= started_at)
        && status_addresses(status, "ipv6-address").any(|a| {
            // The prefix check excludes link-local and self-assigned ULA.
            a.parse::<Ipv6Addr>()
                .is_ok_and(|ip| ip.segments()[0] & 0xe000 == 0x2000)
        })
}

fn negotiated_apn_matches(response: &str, address: Ipv4Addr, apn: &str) -> bool {
    if response
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .map(str::trim)
        != Some("OK")
    {
        return false;
    }
    let mut matching = response.lines().filter_map(|line| {
        let mut fields = line
            .trim()
            .strip_prefix("+CGCONTRDP:")?
            .split(',')
            .map(str::trim);
        fields.next()?.parse::<u8>().ok()?;
        fields.next()?.parse::<u8>().ok()?;
        let attached = fields.next()?.strip_prefix('"')?.strip_suffix('"')?;
        let local = fields.next()?.strip_prefix('"')?.strip_suffix('"')?;
        let dots = local.matches('.').count();
        let local = if dots == 7 {
            local.rsplitn(5, '.').last()?
        } else {
            local
        };
        (local.parse::<Ipv4Addr>() == Ok(address)).then_some(attached)
    });
    matching.next().is_some_and(|value| {
        !value.is_empty() && (apn.is_empty() || value.eq_ignore_ascii_case(apn))
    }) && matching.next().is_none()
}

impl ProfileAttempt {
    pub(crate) fn prepare(before: &Snapshot, after: &Snapshot) -> Option<Self> {
        let mut changed = rows(after).filter(|(id, row)| before["qmodem"][id] != **row);
        let (section, row) = changed.next()?;
        if changed.next().is_some() {
            return None;
        }
        let apn = row["apn"].as_str()?;
        if row["enable_dial"] != "1"
            || row["manufacturer"] != "quectel"
            || !matches!(row["pdp_type"].as_str(), Some("ip" | "ipv4v6"))
            || row["apn2"]
                .as_str()
                .is_some_and(|secondary| !secondary.is_empty() && secondary != apn)
        {
            return None;
        }
        let previous_generation = dial_generation(section)?;
        qmi_ipv4(section, &previous_generation)?;
        Some(Self {
            section: section.into(),
            previous_generation,
            started_at: config::uptime(),
        })
    }

    pub(crate) fn start(&self) {
        if dial_generation(&self.section).as_deref() == Some(&self.previous_generation) {
            // The RPC can time out after acting. Only status reads follow this call.
            let _ = dial_action(&self.section, "modem_redial");
        }
    }

    pub(crate) fn verify(&self, expected: &Snapshot) -> Result<()> {
        let waiting = |message| Error::new("modem_not_ready", message);
        let generation = dial_generation(&self.section)
            .filter(|generation| *generation != self.previous_generation)
            .ok_or_else(|| waiting("尚未核实新的蜂窝拨号会话。"))?;
        let (backend, address) = qmi_ipv4(&self.section, &generation)
            .ok_or_else(|| waiting("新拨号会话尚未取得可核对的 IPv4 地址。"))?;
        let row = &expected["qmodem"][&self.section];
        if !(row["pdp_type"] == "ip" && backend["network6"] == "-"
            || row["pdp_type"] == "ipv4v6"
                && dual_stack_ready(&backend, &self.section, self.started_at))
        {
            return Err(waiting("新拨号会话的 IP 地址族尚未与设置一致。"));
        }
        let response = at_query(&self.section, "AT+CGCONTRDP")
            .map_err(|_| waiting("暂时无法读取新拨号会话的 APN。"))?;
        if !negotiated_apn_matches(
            response.as_str().unwrap_or(""),
            address,
            row["apn"].as_str().unwrap_or(""),
        ) || dial_generation(&self.section).as_deref() != Some(&generation)
        {
            return Err(waiting("新拨号会话的 APN 尚未与设置匹配。"));
        }
        Ok(())
    }
}

fn valid_apn(apn: &str) -> bool {
    apn.len() <= 100
        && (apn.is_empty()
            || apn.split('.').all(|field| {
                !field.is_empty()
                    && !field.starts_with('-')
                    && !field.ends_with('-')
                    && field
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }))
}

fn valid_pdp(pdp: &str) -> bool {
    matches!(pdp, "ip" | "ipv6" | "ipv4v6")
}

fn set_profile(plan: &mut Plan, section: &str, apn: &str, pdp: &str) {
    plan.set("qmodem", section, json!({"apn":apn,"pdp_type":pdp}));
}

pub(crate) fn profile_plan(args: &Value, s: &Snapshot) -> Result<Plan> {
    let section = string(args, "section")?;
    if !rows(s).any(|(id, _)| id == section) {
        return Err(Error::new(
            "modem_unavailable",
            "模组实例不可用，请刷新后重试。",
        ));
    }
    let apn = string(args, "apn")?;
    let pdp = string(args, "pdp")?;
    if !valid_apn(apn) || !valid_pdp(pdp) {
        return Err(Error::new("invalid_input", "APN 或 IP 类型无效。"));
    }
    let mut plan = Plan::default();
    set_profile(&mut plan, section, apn, pdp);
    Ok(plan)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BackupProfile {
    vendor: String,
    model: String,
    apn: String,
    pdp: String,
}

fn model_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

fn matching_rows<'a>(s: &'a Snapshot, profile: &'a BackupProfile) -> impl Iterator<Item = &'a str> {
    rows(s).filter_map(|(id, row)| {
        (row["manufacturer"]
            .as_str()
            .is_some_and(|v| v.eq_ignore_ascii_case(&profile.vendor))
            && row["name"]
                .as_str()
                .is_some_and(|v| v.eq_ignore_ascii_case(&profile.model)))
        .then_some(id)
    })
}

pub(crate) fn backup(s: &Snapshot) -> Option<Vec<BackupProfile>> {
    let profiles: Vec<_> = rows(s)
        .map(|(_, row)| {
            let vendor = row["manufacturer"].as_str()?;
            let model = row["name"].as_str()?;
            let apn = match &row["apn"] {
                Value::Null => "",
                value => value.as_str()?,
            };
            let pdp = row["pdp_type"].as_str()?;
            let profile = BackupProfile {
                vendor: vendor.to_ascii_lowercase(),
                model: model.to_ascii_lowercase(),
                apn: apn.into(),
                pdp: pdp.into(),
            };
            (model_token(vendor)
                && model_token(model)
                && valid_apn(apn)
                && valid_pdp(pdp)
                && matching_rows(s, &profile).count() == 1)
                .then_some(profile)
        })
        .collect::<Option<Vec<_>>>()?;
    (!profiles.is_empty() && profiles.len() <= 8).then_some(profiles)
}

pub(crate) fn restore_plan(s: &Snapshot, profiles: &[BackupProfile]) -> Result<Plan> {
    let invalid = || Error::new("invalid_backup", "蜂窝拨号备份含无效或重复的设置。");
    if profiles.is_empty() || profiles.len() > 8 {
        return Err(invalid());
    }
    let mut plan = Plan::default();
    let mut seen = std::collections::BTreeSet::new();
    for profile in profiles {
        if !model_token(&profile.vendor)
            || !model_token(&profile.model)
            || !valid_apn(&profile.apn)
            || !valid_pdp(&profile.pdp)
        {
            return Err(invalid());
        }
        let mut found = matching_rows(s, profile);
        let id = found
            .next()
            .filter(|_| found.next().is_none())
            .ok_or_else(|| {
                Error::new(
                    "unsupported",
                    "当前设备未找到唯一匹配的蜂窝模组，未恢复任何设置。",
                )
            })?;
        if !seen.insert(id) {
            return Err(invalid());
        }
        if s["qmodem"][id]["apn"].as_str().unwrap_or("") != profile.apn
            || s["qmodem"][id]["pdp_type"] != profile.pdp
        {
            set_profile(&mut plan, id, &profile.apn, &profile.pdp);
        }
    }
    plan.summary
        .push("蜂窝拨号配置：APN 与 IP 类型。恢复不会主动重拨。".into());
    Ok(plan)
}

pub fn at(args: &Value) -> Result<Value> {
    let section = instance(args)?;
    let command = string(args, "command")?;
    // Query presets use QModem's own AT transport and its modem instance binding.
    if !matches!(
        command,
        "AT" | "ATI" | "AT+CSQ" | "AT+CEREG?" | "AT+COPS?" | "AT+CGDCONT?"
    ) {
        return Err(Error::new("invalid_input", "请选择预设的只读 AT 命令。"));
    }
    Ok(json!({"response":at_query(section, command)?}))
}

fn at_query(section: &str, command: &str) -> Result<Value> {
    let config = checked(call(
        "qmodem",
        "get_at_cfg",
        json!({"config_section":section}),
    )?)?;
    let port = config["at_cfg"]["using_port"]
        .as_str()
        .filter(|p| {
            p.starts_with("/dev/")
                && p[5..]
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
        .ok_or_else(|| Error::new("modem_unavailable", "QModem 未报告可用的 AT 端口。"))?;
    let use_ubus =
        crate::platform::uci("qmodem", section, Some("use_ubus")).is_none_or(|value| value != "0");
    let response = checked(call(
        "qmodem",
        "send_at",
        json!({
            "config_section":section,"params":json!({"at":command,"port":port,"use_ubus_flag":u8::from(use_ubus)}).to_string()
        }),
    )?)?;
    if response["at_cfg"]["status"] != "1" {
        return Err(Error::new("rejected", "AT 查询未完成。"));
    }
    Ok(response["at_cfg"]["res"].clone())
}

pub fn sms_list(args: &Value) -> Result<Value> {
    let section = instance(args)?;
    checked(call(
        "qmodem.sms",
        "list",
        json!({"modem_id":section,"limit":25,"offset":0}),
    )?)
}

pub fn sms_send(args: &Value) -> Result<Value> {
    let section = instance(args)?;
    let recipient = string(args, "recipient")?;
    let content = string(args, "content")?;
    let digits = recipient.strip_prefix('+').unwrap_or(recipient);
    if digits.is_empty()
        || digits.len() > 20
        || !digits.bytes().all(|b| b.is_ascii_digit())
        || content.trim().is_empty()
        || content.chars().count() > 160
        || content.contains('\0')
    {
        return Err(Error::new(
            "invalid_input",
            "请填写有效号码和 1 至 160 字的短信。",
        ));
    }
    checked(call(
        "qmodem.sms",
        "send",
        json!({
            "modem_id":section,"recipient":recipient,"content":content
        }),
    )?)
}

#[test]
fn checks_apn() {
    assert!(valid_apn(""));
    assert!(valid_apn("ims.example-cn"));
    for bad in ["foo..bar", ".a", "a-", "a b", "a;reboot", "中文"] {
        assert!(!valid_apn(bad));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiated_apn_must_belong_to_the_address_used_by_netifd() {
        let ip = Ipv4Addr::new(10, 10, 5, 4);
        let reply = "+CGCONTRDP: 4,0,\"IMS\",\"10.10.5.7\"\r\n+CGCONTRDP: 1,0,\"3GNET\",\"10.10.5.4\"\r\nOK\r\n";
        assert!(negotiated_apn_matches(reply, ip, "3gnet"));
        assert!(negotiated_apn_matches(reply, ip, ""));
        assert!(!negotiated_apn_matches(reply, ip, "ims"));
        assert!(!negotiated_apn_matches(
            reply,
            Ipv4Addr::new(10, 10, 5, 8),
            "3gnet"
        ));
        assert!(negotiated_apn_matches(
            &reply.replace("10.10.5.4", "10.10.5.4.255.255.255.248"),
            ip,
            "3gnet"
        ));
        assert!(!negotiated_apn_matches(
            &reply.replace("10.10.5.7", "10.10.5.4"),
            ip,
            "3gnet"
        ));
        assert!(!negotiated_apn_matches(
            &reply.replace("OK", "ERROR"),
            ip,
            "3gnet"
        ));
    }

    #[test]
    fn dual_stack_rejects_stale_addresses_and_interfaces_owned_by_other_links() {
        let device = json!("wwan0");
        let mut status = json!({"up":true,"l3_device":"wwan0","uptime":5,
            "ipv6-address":[{"address":"2001:db8::2"}]});
        assert!(verified_ipv6(&status, &device, 100, 106));
        assert!(!verified_ipv6(&status, &device, 102, 106));
        assert!(!verified_ipv6(&status, &json!("eth0"), 100, 106));
        status["ipv6-address"][0]["address"] = json!("fe80::1");
        assert!(!verified_ipv6(&status, &device, 100, 106));
    }

    fn fixture(section: &str) -> Snapshot {
        serde_json::from_value(json!({"qmodem":{(section):{
            ".type":"modem-device","manufacturer":"Quectel","name":"rg520n-eb",
            "apn":"test.example","pdp_type":"ipv4v6","apn2":"secondary.example",
            "pincode":"1234","at_port":"/dev/ttyUSB42"
        },"main":{".type":"global","enable_dial":"1"}}}))
        .unwrap()
    }

    #[test]
    fn backup_projects_only_user_settings_and_restores_across_renamed_instances() {
        let archive = serde_json::to_value(backup(&fixture("from_slot")).unwrap()).unwrap();
        assert_eq!(
            archive,
            json!([{"vendor":"quectel","model":"rg520n-eb","apn":"test.example","pdp":"ipv4v6"}])
        );
        let profiles = serde_json::from_value::<Vec<BackupProfile>>(archive).unwrap();
        let mut target = fixture("target_slot");
        target.get_mut("qmodem").unwrap()["target_slot"]["apn"] = json!("old");
        target.get_mut("qmodem").unwrap()["target_slot"]["pdp_type"] = json!("ip");
        let expected = restore_plan(&target, &profiles)
            .unwrap()
            .expected(&target)
            .unwrap();
        assert_eq!(expected, fixture("target_slot"));
        assert!(
            restore_plan(&expected, &profiles)
                .unwrap()
                .changes
                .is_empty()
        );
        // Same board or SSID does not establish modem identity.
        target.get_mut("qmodem").unwrap()["target_slot"]["name"] = json!("different-model");
        assert!(restore_plan(&target, &profiles).is_err());
    }

    #[test]
    fn refuses_ambiguous_and_disabled_modems_and_unknown_backup_fields() {
        let mut s = fixture("selected");
        let archive = backup(&s).unwrap();
        let second = s["qmodem"]["selected"].clone();
        s.get_mut("qmodem").unwrap()["second"] = second;
        assert!(backup(&s).is_none());
        assert!(restore_plan(&s, &archive).is_err());
        s.get_mut("qmodem").unwrap()["second"]["state"] = json!("disabled");
        assert!(restore_plan(&s, &archive).is_ok());
        assert!(profile_plan(&json!({"section":"second","apn":"","pdp":"ip"}), &s).is_err());
        assert!(
            serde_json::from_value::<BackupProfile>(
                json!({"vendor":"q","model":"m","apn":"","pdp":"ip","section":"foreign"})
            )
            .is_err()
        );
    }
}
