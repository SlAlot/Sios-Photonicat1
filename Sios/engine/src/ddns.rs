//! A single, named HTTPS profile. Never expose the raw service configuration.
use crate::{
    config::{Plan, Snapshot},
    platform::{Error, Result, valid_section},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{fs, path::Path};

const SECTION: &str = "sios_duckdns_v4";
const CA: &str = "/etc/ssl/certs/ca-certificates.crt";
const LEGACY_URL: &str = "http://www.duckdns.org/update?domains=[DOMAIN]&token=[PASSWORD]&ip=[IP]";
const URL: &str = "https://www.duckdns.org/update?domains=[DOMAIN]&token=[PASSWORD]&ip=[IP]";
fn reject(msg: &str) -> Error {
    Error::new("unsupported", msg)
}
pub fn installed() -> bool {
    Path::new("/etc/init.d/ddns").is_file()
        && Path::new("/usr/lib/ddns/dynamic_dns_updater.sh").is_file()
}
fn provider_ok(provider: &Value) -> bool {
    provider["name"] == "duckdns.org"
        && [URL, LEGACY_URL]
            .iter()
            .any(|url| provider["ipv4"] == json!({"url":url,"answer":"OK"}))
}
pub fn ready() -> Result<()> {
    if !installed() {
        return Err(reject("未安装 ddns-scripts。Sios 不会自动安装软件包。"));
    }
    let provider = fs::read("/usr/share/ddns/default/duckdns.org.json")
        .ok()
        .and_then(|v| serde_json::from_slice(&v).ok())
        .unwrap_or_default();
    if Path::new("/usr/share/ddns/custom/duckdns.org.json").exists()
        || !provider_ok(&provider)
        || !Path::new(CA).is_file()
    {
        return Err(reject(
            "缺少受支持的 DuckDNS 定义或 CA 证书，或服务商定义已被覆盖。",
        ));
    }
    Ok(())
}
fn valid_label(s: &str) -> bool {
    (1..=63).contains(&s.len())
        && !s.starts_with('-')
        && !s.ends_with('-')
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}
fn valid_token(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}
fn sources(s: &Snapshot) -> Vec<String> {
    s.get("network")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(id, n)| {
            valid_section(id)
                && n[".type"] == "interface"
                && (id.as_str() == "wan" || id.as_str() == "modem5g" && n["proto"] == "ql_datacall" || n["modem_config"].as_str().is_some_and(valid_section))
                && n["proto"] != "dhcpv6"
        })
        .map(|(id, _)| id.clone())
        .collect()
}
fn settings(label: &str, interface: &str, key: &str, enabled: bool) -> Value {
    json!({"service_name":"duckdns.org","domain":label,"lookup_host":format!("{label}.duckdns.org"),"password":key,"enabled":if enabled{"1"}else{"0"},"use_https":"1","cacert":CA,"ip_source":"network","ip_network":interface,"interface":interface,"use_ipv6":"0"})
}
fn inspect(s: &Snapshot) -> Result<Value> {
    let config = s
        .get("ddns")
        .and_then(Value::as_object)
        .ok_or_else(|| reject("设备没有 DDNS 配置文件。"))?;
    let interfaces = sources(s);
    if interfaces.is_empty() {
        return Err(reject("没有受支持的 IPv4 上联接口。"));
    }
    if config
        .values()
        .any(|r| r[".type"] == "ddns" && r.get("upd_privateip").is_some_and(|v| v != "0"))
    {
        return Err(reject("当前全局设置允许发布私网地址，未接管此配置。"));
    }
    let mut data =
        json!({"supported":true,"interfaces":interfaces,"configured":false,"enabled":false});
    if let Some(row) = config.get(SECTION) {
        let label = row["domain"].as_str().unwrap_or("");
        let interface = row["interface"].as_str().unwrap_or("");
        let key = row["password"].as_str().unwrap_or("");
        let enabled = row["enabled"] == "1";
        let mut expected = settings(label, interface, key, enabled);
        expected[".type"] = json!("service");
        if !valid_label(label)
            || !interfaces.iter().any(|i| i == interface)
            || !valid_token(key)
            || *row != expected
        {
            return Err(reject("同名配置已存在且与 Sios 模板不同，未覆盖。"));
        }
        data["configured"] = json!(true);
        data["label"] = json!(label);
        data["interface"] = json!(interface);
        data["enabled"] = json!(enabled);
    }
    Ok(data)
}
pub fn read(s: &Snapshot) -> Value {
    ready()
        .and_then(|_| inspect(s))
        .unwrap_or_else(|e| json!({"supported":false,"reason":e.message()}))
}
pub fn plan(args: &Value, s: &Snapshot) -> Result<Plan> {
    ready()?;
    make_plan(args, s)
}
fn make_plan(a: &Value, s: &Snapshot) -> Result<Plan> {
    let data = inspect(s)?;
    if a.as_object().is_none_or(|o| {
        o.keys()
            .any(|k| !matches!(k.as_str(), "label" | "interface" | "token" | "enabled"))
    }) {
        return Err(Error::new("invalid_input", "未知 DDNS 参数。"));
    }
    let label = crate::string(a, "label")?.trim().to_ascii_lowercase();
    let interface = crate::string(a, "interface")?;
    let enabled = a["enabled"]
        .as_bool()
        .ok_or_else(|| Error::new("invalid_input", "更新状态无效。"))?;
    if !valid_label(&label) || !sources(s).iter().any(|id| id == interface) {
        return Err(Error::new(
            "invalid_input",
            "域名前缀或 IPv4 上联接口无效。",
        ));
    }
    let fqdn = format!("{label}.duckdns.org");
    if s["ddns"].as_object().unwrap().iter().any(|(id, v)| {
        id != SECTION
            && v[".type"] == "service"
            && (v["lookup_host"]
                .as_str()
                .is_some_and(|h| h.trim_end_matches('.').eq_ignore_ascii_case(&fqdn))
                || v["service_name"] == "duckdns.org"
                    && v["domain"].as_str().is_some_and(|d| {
                        d.split(',')
                            .any(|part| part.trim().eq_ignore_ascii_case(&label))
                    }))
    }) {
        return Err(reject("该域名已由其他 DDNS 配置管理。"));
    }
    let old = &s["ddns"][SECTION];
    let token = crate::string(a, "token")?;
    let key = if token.is_empty() {
        old["password"].as_str().unwrap_or("")
    } else {
        token
    };
    if !valid_token(key) {
        return Err(Error::new("invalid_input", "请输入有效的 DuckDNS 令牌。"));
    }
    let mut plan = Plan::default();
    let mut values = settings(&label, interface, key, enabled);
    if data["configured"] == true {
        values
            .as_object_mut()
            .unwrap()
            .retain(|k, v| old.get(k) != Some(v));
        if values.as_object().is_some_and(|o| !o.is_empty()) {
            plan.set("ddns", SECTION, values)
        }
    } else {
        plan.add("ddns", SECTION, "service", values)
    }
    plan.summary.push(if enabled {format!("允许 DDNS 将 {interface} 的 IPv4 更新到 {fqdn}。应用后可能立即发布；已有外部记录不会由 Sios 撤回。") } else {format!("保存 {fqdn}，不启用自动更新；已有 DNS 记录不会删除。")});
    Ok(plan)
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Uplink {
    Wired,
    Cellular,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    label: String,
    uplink: Uplink,
    token: String,
    enabled: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Backup {
    profile: Option<Profile>,
}

fn resolve_uplink(s: &Snapshot, uplink: Uplink) -> Result<String> {
    let mut candidates = sources(s).into_iter().filter(|id| match uplink {
        Uplink::Wired => id == "wan",
        Uplink::Cellular => id != "wan",
    });
    match (candidates.next(), candidates.next()) {
        (Some(id), None) => Ok(id),
        _ => Err(reject("无法在当前配置中唯一匹配 DDNS 上联。")),
    }
}

fn project(s: &Snapshot) -> Result<Backup> {
    let data = inspect(s)?;
    let profile = if data["configured"] == true {
        let row = &s["ddns"][SECTION];
        let uplink = if row["interface"] == "wan" {
            Uplink::Wired
        } else {
            Uplink::Cellular
        };
        if row["interface"] != resolve_uplink(s, uplink)? {
            return Err(reject("DDNS 上联无法用唯一线路角色表示。"));
        }
        Some(Profile {
            label: crate::string(row, "domain")?.into(),
            uplink,
            token: crate::string(row, "password")?.into(),
            enabled: row["enabled"] == "1",
        })
    } else {
        None
    };
    Ok(Backup { profile })
}

pub(crate) fn backup(s: &Snapshot) -> Option<Backup> {
    ready().and_then(|_| project(s)).ok()
}

fn restore_profile(s: &Snapshot, backup: Backup) -> Result<Plan> {
    let mut plan = if let Some(profile) = backup.profile {
        if !valid_token(&profile.token) {
            return Err(Error::new("invalid_input", "备份中的 DuckDNS 令牌无效。"));
        }
        let interface = resolve_uplink(s, profile.uplink)?;
        make_plan(
            &json!({"label":profile.label,"interface":interface,"token":profile.token,"enabled":profile.enabled}),
            s,
        )?
    } else {
        let mut plan = Plan::default();
        if inspect(s)?["configured"] == true {
            plan.delete("ddns", SECTION, None);
            plan.summary
                .push("移除 Sios 的 DuckDNS 更新任务；已有外部 DNS 记录不变。".into());
        }
        plan
    };
    if plan.summary.is_empty() {
        plan.summary.push("Sios 动态 DNS 更新任务".into());
    }
    Ok(plan)
}

pub(crate) fn restore(s: &Snapshot, backup: Backup) -> Result<Plan> {
    ready()?;
    restore_profile(s, backup)
}

pub(crate) fn before_restore(after: &Snapshot, restores_power: bool) -> Result<()> {
    ready()?;
    inspect(after)?;
    if restores_power {
        Ok(())
    } else {
        crate::service_power::allow_profile("ddns")
    }
}

fn worker_pid(instance: &Value) -> Option<u64> {
    (instance["running"] == true)
        .then(|| instance["pid"].as_u64().filter(|pid| *pid > 1))
        .flatten()
}

fn worker_matches(services: &Value, enabled: bool, previous_pid: Option<u64>) -> bool {
    if !services.is_object() {
        return false;
    }
    let instances = &services["ddns"]["instances"];
    if !instances.is_null() && !instances.is_object() {
        return false;
    }
    match instances.get(SECTION) {
        None => !enabled,
        Some(instance) if enabled => {
            worker_pid(instance).is_some_and(|pid| Some(pid) != previous_pid)
        }
        Some(instance) => instance["running"] == false,
    }
}

fn processes() -> Result<Value> {
    crate::platform::call("service", "list", json!({"name":"ddns"}))
}

pub(crate) fn previous_worker(before: &Snapshot, after: &Snapshot) -> Result<Option<u64>> {
    let old = &before["ddns"][SECTION];
    let next = &after["ddns"][SECTION];
    if old == next || old["enabled"] != "1" || next["enabled"] != "1" {
        return Ok(None);
    }
    let instances = processes()?;
    let instance = &instances["ddns"]["instances"][SECTION];
    match instance["running"].as_bool() {
        Some(true) => worker_pid(instance)
            .map(Some)
            .ok_or_else(|| Error::unavailable("动态 DNS 进程")),
        Some(false) => Ok(None),
        None if instances.is_object() && instance.is_null() => Ok(None),
        _ => Err(Error::unavailable("动态 DNS 进程")),
    }
}

pub(crate) fn reload_worker(previous_pid: u64) -> Result<()> {
    if worker_pid(&processes()?["ddns"]["instances"][SECTION]) == Some(previous_pid) {
        crate::platform::call(
            "service",
            "signal",
            json!({"name":"ddns","instance":SECTION,"signal":15}),
        )?;
    }
    Ok(())
}

pub(crate) fn verify(s: &Snapshot, previous_pid: Option<u64>) -> Result<()> {
    let enabled = inspect(s)?["enabled"] == true;
    if worker_matches(&processes()?, enabled, previous_pid) {
        Ok(())
    } else {
        Err(Error::new(
            "ddns_not_ready",
            "DuckDNS 更新进程尚未达到配置状态。",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TEST_TOKEN: &str = "00000000-0000-4000-a000-000000000000";
    fn fixture() -> Snapshot {
        serde_json::from_value(json!({"network":{"wan":{".type":"interface"},"lan":{".type":"interface"}},"ddns":{"foreign":{".type":"service","password":"private-other"}}})).unwrap()
    }
    fn args() -> Value {
        json!({"enabled":false,"label":"sios-test","interface":"wan","token":TEST_TOKEN})
    }
    #[test]
    fn protects_foreign_records_and_keeps_tokens_private() {
        let s = fixture();
        let plan = make_plan(&args(), &s).unwrap();
        let after = plan.expected(&s).unwrap();
        assert_eq!(s["ddns"]["foreign"], after["ddns"]["foreign"]);
        assert_eq!(after["ddns"][SECTION]["enabled"], "0");
        let public = inspect(&after).unwrap().to_string();
        assert!(!public.contains(TEST_TOKEN) && !public.contains("private-other"));
        let mut a = args();
        a["token"] = json!("");
        assert!(make_plan(&a, &after).unwrap().changes.is_empty());
        a["enabled"] = json!(true);
        let edit = make_plan(&a, &after).unwrap();
        assert!(!serde_json::to_string(&edit).unwrap().contains(TEST_TOKEN));
        assert_eq!(
            edit.expected(&after).unwrap()["ddns"][SECTION]["password"],
            TEST_TOKEN
        );
    }
    #[test]
    fn rejects_commands_collisions_scripts_and_unsuitable_inputs() {
        let s = fixture();
        for (k, v) in [
            ("label", "a.example"),
            ("label", "x/y"),
            ("interface", "lan"),
            ("token", "bad"),
            ("update_script", "unused"),
        ] {
            let mut a = args();
            a[k] = json!(v);
            assert!(make_plan(&a, &s).is_err())
        }
        let mut bad = s.clone();
        bad.get_mut("ddns").unwrap()["foreign"]["lookup_host"] = json!("SIOS-TEST.duckdns.org.");
        assert!(make_plan(&args(), &bad).is_err());
        let mut after = make_plan(&args(), &s).unwrap().expected(&s).unwrap();
        after.get_mut("ddns").unwrap()[SECTION]["update_script"] = json!("custom");
        assert!(inspect(&after).is_err());
        for url in [URL, LEGACY_URL] {
            assert!(provider_ok(&json!({"name":"duckdns.org","ipv4":{"url":url,"answer":"OK"}})));
        }
        assert!(!provider_ok(
            &json!({"name":"duckdns.org","ipv4":{"url":URL,"answer":"OK","script":"custom"}})
        ));
    }

    #[test]
    fn backup_remaps_cellular_and_clears_only_the_managed_profile() {
        let mut source = fixture();
        source.get_mut("network").unwrap()["cell_old"] =
            json!({".type":"interface","modem_config":"modem0"});
        let mut input = args();
        input["interface"] = json!("cell_old");
        let source = make_plan(&input, &source)
            .unwrap()
            .expected(&source)
            .unwrap();
        let archived = serde_json::to_string(&project(&source).unwrap()).unwrap();
        assert!(!archived.contains("cell_old") && !archived.contains("private-other"));
        let mut target = fixture();
        assert!(restore_profile(&target, serde_json::from_str(&archived).unwrap()).is_err());
        target.get_mut("network").unwrap()["cell_new"] =
            json!({".type":"interface","modem_config":"modem1"});
        let plan = restore_profile(&target, serde_json::from_str(&archived).unwrap()).unwrap();
        assert!(!plan.summary.join(" ").contains(TEST_TOKEN));
        let restored = plan.expected(&target).unwrap();
        assert_eq!(restored["ddns"][SECTION]["interface"], "cell_new");
        assert_eq!(restored["ddns"][SECTION]["password"], TEST_TOKEN);
        assert_eq!(restored["ddns"]["foreign"], target["ddns"]["foreign"]);
        let cleared = restore_profile(&restored, project(&target).unwrap()).unwrap();
        assert_eq!(cleared.expected(&restored).unwrap(), target);
        target.get_mut("network").unwrap()["cell_extra"] =
            json!({".type":"interface","modem_config":"modem2"});
        assert!(restore_profile(&target, serde_json::from_str(&archived).unwrap()).is_err());
    }

    #[test]
    fn verifies_the_managed_worker_without_counting_foreign_workers() {
        let foreign = json!({"ddns":{"instances":{"other":{"running":true}}}});
        assert!(worker_matches(&foreign, false, None));
        assert!(!worker_matches(&foreign, true, None));
        let mut active = foreign;
        active["ddns"]["instances"][SECTION] = json!({"running":true,"pid":123});
        assert!(worker_matches(&active, true, None));
        assert!(worker_matches(&active, true, Some(122)));
        assert!(!worker_matches(&active, true, Some(123)));
        assert!(!worker_matches(&active, false, None));
        active["ddns"]["instances"][SECTION] = json!({"running":false});
        assert!(worker_matches(&active, false, None));
        assert!(!worker_matches(&active, true, None));
        assert!(!worker_matches(&json!(null), false, None));
    }
}
