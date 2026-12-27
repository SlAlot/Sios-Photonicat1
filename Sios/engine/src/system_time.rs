use crate::config::{self, Plan, Scope, Snapshot};
use crate::maintenance::permit;
use crate::platform::{Error, Result, call, run};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::Path};

type Catalog = BTreeMap<String, String>;

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 96
        && name.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-+".contains(&b))
        })
}
fn zones() -> Result<Catalog> {
    let raw = call("luci", "getTimezones", json!({}))?;
    let rows = raw
        .as_object()
        .filter(|r| r.len() <= 1200)
        .ok_or_else(|| Error::unavailable("时区目录"))?;
    Ok(rows
        .iter()
        .filter_map(|(name, row)| {
            let rule = row["tzstring"].as_str()?;
            (valid_name(name)
                && !rule.is_empty()
                && rule.len() <= 255
                && rule.bytes().all(|b| b.is_ascii_graphic()))
            .then(|| (name.clone(), rule.to_owned()))
        })
        .collect())
}
fn same_rule(name: &str, expected: &str, stored: &str) -> bool {
    expected == stored || (name == "Asia/Shanghai" && expected == "CST-8" && stored == "<+08>-8")
}
fn section(s: &Snapshot) -> Result<(&str, &Value)> {
    let mut rows = s
        .get("system")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter(|(_, row)| row[".type"] == "system");
    match (rows.next(), rows.next()) {
        (Some((id, row)), None) => Ok((id, row)),
        _ => Err(Error::new("unsupported", "设备系统配置结构不受支持。")),
    }
}
fn runtime_matches(name: &str, rule: &str) -> bool {
    if !valid_name(name) || rule.is_empty() {
        return false;
    }
    if let Ok(active) = fs::read_to_string("/etc/TZ") {
        return active.trim_end() == rule;
    }
    let file = Path::new("/usr/share/zoneinfo").join(name);
    fs::canonicalize(file).is_ok_and(|expected| {
        fs::canonicalize("/etc/localtime").is_ok_and(|actual| actual == expected)
    })
}
pub(crate) fn backup_zone(s: &Snapshot) -> Option<String> {
    let name = section(s).ok()?.1["zonename"].as_str()?;
    valid_name(name).then(|| name.into())
}
pub fn verify(s: &Snapshot) -> Result<()> {
    let (_, row) = section(s)?;
    if runtime_matches(
        row["zonename"].as_str().unwrap_or_default(),
        row["timezone"].as_str().unwrap_or_default(),
    ) {
        Ok(())
    } else {
        Err(Error::new(
            "service_failed",
            "系统尚未载入预期时区，请稍后核对。",
        ))
    }
}
pub fn authorize(session: &str) -> Result<()> {
    if permit(session, "uci", "system", "read")? && permit(session, "uci", "system", "write")? {
        Ok(())
    } else {
        Err(Error::new(
            "permission_denied",
            "此账号没有修改系统时区的权限。",
        ))
    }
}
pub fn read(session: &str) -> Result<Value> {
    if !permit(session, "uci", "system", "read")? {
        return Ok(json!({"allowed":false}));
    }
    let revision = config::revision_for(Scope::Timezone)?;
    let s = config::snapshot_for(Scope::Timezone, None)?;
    let (_, row) = section(&s)?;
    let name = row["zonename"].as_str().unwrap_or_default();
    let rule = row["timezone"].as_str().unwrap_or_default();
    let matched = runtime_matches(name, rule);
    let writable = permit(session, "uci", "system", "write")?
        && permit(session, "ubus", "sios", "config_submit")?;
    let catalog = if writable {
        zones().unwrap_or_default()
    } else {
        Catalog::new()
    };
    let reason = if !writable {
        "此账号仅可查看时区。"
    } else if catalog.is_empty() {
        "暂时无法读取设备时区目录。"
    } else if !catalog.get(name).is_some_and(|expected| same_rule(name, expected, rule)) {
        "设备正在使用自定义或未知时区规则。请在 OpenWrt 中管理该规则。"
    } else if !matched {
        "已保存的时区与系统运行状态尚未一致。"
    } else {
        ""
    };
    let stamp = run("date", &["+%Y-%m-%d %H:%M:%S %z"])
        .ok()
        .map(|v| v.trim_end().to_owned());
    if config::revision_for(Scope::Timezone)? != revision {
        return Err(Error::new("conflict", "读取期间系统设置已变化，请刷新。"));
    }
    Ok(
        json!({"allowed":true,"revision":revision,"name":name,"rule":rule,"observed":stamp,"matched":matched,"reason":reason,"zones":if reason.is_empty(){catalog.into_keys().collect::<Vec<_>>()}else{vec![]}}),
    )
}
pub fn plan(args: &Value, s: &Snapshot) -> Result<Plan> {
    build(args, s, &zones()?)
}
fn build(args: &Value, s: &Snapshot, catalog: &Catalog) -> Result<Plan> {
    let (id, row) = section(s)?;
    let old = row["zonename"].as_str().unwrap_or_default();
    if catalog
        .get(old)
        .is_none_or(|rule| !same_rule(old, rule, row["timezone"].as_str().unwrap_or_default()))
    {
        return Err(Error::new("unsupported", "当前时区规则不在设备目录内。"));
    }
    let name = args["zone"]
        .as_str()
        .filter(|n| valid_name(n))
        .ok_or_else(|| Error::new("invalid_input", "请选择设备目录中的时区。"))?;
    let rule = catalog
        .get(name)
        .ok_or_else(|| Error::new("invalid_input", "所选时区已不在设备目录内。"))?;
    let rule = if name == old {
        row["timezone"].as_str().unwrap_or(rule)
    } else if crate::air6::firmware() && name == "Asia/Shanghai" && rule == "CST-8" {
        "<+08>-8"
    } else {
        rule
    };
    let mut plan = Plan::default();
    plan.set("system", id, json!({"zonename":name,"timezone":rule}));
    plan.summary.push(format!(
        "时区由 {old} 更改为 {name}。今日与本月流量将按新时区的午夜划分。"
    ));
    Ok(plan)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_catalog_rules_and_one_system_section_can_change() {
        let mut s = Snapshot::from([(
            "system".into(),
            json!({"cfg1":{".type":"system","zonename":"Asia/Shanghai","timezone":"CST-8","hostname":"router"},"ntp":{".type":"timeserver","enabled":"1"}}),
        )]);
        let mut c = Catalog::from([
            ("Asia/Shanghai".into(), "CST-8".into()),
            ("Europe/Paris".into(), "CET-1CEST".into()),
        ]);
        let args = json!({"zone":"Europe/Paris","timezone":"ignored"});
        let after = build(&args, &s, &c).unwrap().expected(&s).unwrap();
        assert_eq!(after["system"]["cfg1"]["timezone"], "CET-1CEST");
        assert_eq!(after["system"]["ntp"], s["system"]["ntp"]);
        assert_eq!(after["system"]["cfg1"]["hostname"], "router");
        for zone in ["../etc/TZ", "Not/List", "Asia//Shanghai", ""] {
            assert!(build(&json!({"zone":zone}), &s, &c).is_err());
        }
        assert!(build(&args, &s, &Catalog::new()).is_err());
        s.get_mut("system").unwrap()["cfg1"]["timezone"] = json!("<+08>-8");
        assert!(build(&args, &s, &c).is_ok());
        c.insert("Asia/Shanghai".into(), "other".into());
        assert!(build(&args, &s, &c).is_err());
        s.get_mut("system").unwrap()["extra"] = json!({".type":"system"});
        assert!(section(&s).is_err());
    }
}
