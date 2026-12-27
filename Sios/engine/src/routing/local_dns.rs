//! One A record per Sios-managed section, in the primary LAN's local DNS zone.
use super::*;
use std::collections::BTreeMap;

const PREFIX: &str = "sios_dns_";

fn label(name: &str) -> bool {
    (1..=63).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !name.starts_with('-')
        && !name.ends_with('-')
}

fn zone<'a>(s: &'a Snapshot, id: &str) -> Result<(&'a str, Subnet)> {
    let row = &s["dhcp"][id];
    let suffix = option(row, "domain");
    if suffix.len() > 189
        || !suffix.split('.').all(label)
        || option(row, "local") != format!("/{suffix}/")
        || [
            "addnhosts",
            "hostsdir",
            "address",
            "hostrecord",
            "cname",
            "addnmount",
            "interface_name",
        ]
        .iter()
        .any(|key| row.get(key).is_some())
        || row["filter_a"] == "1"
        || rows(s, "dhcp", "cname").next().is_some()
        || !default_lease_source(s)
    {
        return Err(unsupported("本地 DNS 域或主机数据源由其他配置管理。"));
    }
    Ok((suffix, lan_subnet(s)?))
}

fn records(s: &Snapshot) -> impl Iterator<Item = (&String, &Value)> {
    rows(s, "dhcp", "domain").chain(rows(s, "dhcp", "dnsrr"))
}

fn record_name(row: &Value) -> &str {
    option(row, if row[".type"] == "dnsrr" { "rrname" } else { "name" })
}

fn record_ip(row: &Value) -> Option<Ipv4Addr> {
    if row[".type"] != "dnsrr" {
        return option(row, "ip").parse().ok();
    }
    let hex = option(row, "hexdata");
    if row["rrnumber"] != "1" || hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(Ipv4Addr::from)
}

fn owned(id: &str, row: &Value, suffix: &str) -> bool {
    let permitted = match row[".type"].as_str() {
        Some("domain") => &["name", "ip", "sios_managed"][..],
        Some("dnsrr") => &["rrname", "rrnumber", "hexdata", "sios_managed"][..],
        _ => return false,
    };
    id.starts_with(PREFIX)
        && valid_section(id)
        && managed(row)
        && row.as_object().is_some_and(|fields| {
            fields.keys().all(|k| k.starts_with('.') || permitted.contains(&k.as_str()))
        })
        && record_name(row).strip_suffix(&format!(".{suffix}")).is_some_and(label)
        && record_ip(row).is_some()
}

pub(super) fn read(s: &Snapshot, id: &str) -> Value {
    let (suffix, lan) = match zone(s, id) {
        Ok(v) => v,
        Err(e) => return json!({"supported":false,"reason":e.message()}),
    };
    let records: Vec<_> = records(s).filter_map(|(key,row)| {
        let managed = owned(key, row, suffix);
        match row[".type"].as_str() {
            Some("dnsrr") => Some(json!({"id":key,"name":record_name(row),"ip":record_ip(row)?,"managed":managed})),
            _ => Some(json!({"id":key,"name":row["name"],"ip":row["ip"],"managed":managed})),
        }
    }).collect();
    json!({"supported":true,"zone":suffix,"records":records,"gateway":Ipv4Addr::from(lan.address),"netmask":Ipv4Addr::from(lan.mask)})
}

fn same_name(value: &str, short: &str, fqdn: &str) -> bool {
    let value = value.trim_end_matches('.');
    value.eq_ignore_ascii_case(short) || value.eq_ignore_ascii_case(fqdn)
}

fn unique_name(s: &Snapshot, id: &str, short: &str, fqdn: &str) -> Result<()> {
    let values = |v: &Value| -> Vec<String> {
        match v {
            Value::String(v) => v.split_ascii_whitespace().map(str::to_owned).collect(),
            Value::Array(list) => list
                .iter()
                .filter_map(Value::as_str)
                .flat_map(str::split_ascii_whitespace)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        }
    };
    for (other, row) in records(s).chain(rows(s, "dhcp", "host")) {
        if other != id
            && values(&row[if row[".type"] == "dnsrr" { "rrname" } else { "name" }])
                .iter()
                .any(|name| same_name(name, short, fqdn))
        {
            return Err(invalid("名称已被本地记录或 DHCP 绑定使用。"));
        }
    }
    Ok(())
}

fn bounded(path: &Path, optional: bool) -> Result<String> {
    use std::io::{ErrorKind, Read};
    let err = || unsupported("无法核对本机的主机名和租约。请刷新后重试。");
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if optional && e.kind() == ErrorKind::NotFound => return Ok(String::new()),
        Err(_) => return Err(err()),
    };
    let mut text = String::new();
    file.take(262145)
        .read_to_string(&mut text)
        .map_err(|_| err())?;
    if text.len() > 262144 {
        return Err(err());
    }
    Ok(text)
}

fn live_name(id: &str, old: &Value, fqdn: &str) -> Result<()> {
    let short = fqdn.split('.').next().unwrap_or("");
    let matches = |n: &str| same_name(n, short, fqdn);
    let conflict = || invalid("此名称已被路由器、主机文件或 DHCP 客户端使用。");
    if matches(bounded(Path::new("/proc/sys/kernel/hostname"), false)?.trim())
        || bounded(Path::new("/tmp/dhcp.leases"), true)?
            .lines()
            .filter_map(|l| l.split_ascii_whitespace().nth(3))
            .any(matches)
    {
        return Err(conflict());
    }
    let generated = format!("/tmp/hosts/dhcp.{id}");
    for path in ["/etc/hosts", generated.as_str()] {
        let text = bounded(Path::new(path), false)?;
        for line in text.lines() {
            let mut parts = line
                .split('#')
                .next()
                .unwrap_or("")
                .split_ascii_whitespace();
            let addr = parts.next();
            for name in parts.filter(|name| matches(name)) {
                if path == generated
                    && old["ip"].as_str() == addr
                    && old["name"].as_str() == Some(name)
                {
                    continue;
                }
                return Err(conflict());
            }
        }
    }
    Ok(())
}

fn plan(a: &Value, s: &Snapshot, instance: &str) -> Result<Plan> {
    let (suffix, subnet) = zone(s, instance)?;
    let key = string(a, "id")?;
    let mut p = Plan::default();
    if !key.is_empty() && !owned(key, &s["dhcp"][key], suffix) {
        return Err(unsupported("此记录已变化，或由其他服务管理。"));
    }
    if let Some(device) = a.get("device") {
        let mac = device
            .as_str()
            .and_then(crate::client_access::mac_address)
            .ok_or_else(|| invalid("设备标识无效。"))?;
        let address = string(a, "ip")?;
        ip(address)?;
        if !key.is_empty() && record_ip(&s["dhcp"][key]) != address.parse::<Ipv4Addr>().ok() {
            return Err(Error::new("conflict", "记录的地址已变化，请返回设备详情。"));
        }
        p.dns_client = Some((mac, address.to_owned()));
    }
    if a["remove"] == true {
        if key.is_empty() {
            return Err(invalid("请选择要移除的本地记录。"));
        }
        p.delete("dhcp", key, None);
        p.summary
            .push(format!("移除本地名称 {}", record_name(&s["dhcp"][key])));
    } else {
        let short = string(a, "name")?.trim().to_ascii_lowercase();
        if !label(&short)
            || short.bytes().all(|b| b.is_ascii_digit())
            || matches!(
                short.as_str(),
                "localhost" | "wpad" | "isatap" | "broadcasthost"
            )
        {
            return Err(invalid("请输入有效的单段设备名，例如 nas。"));
        }
        let ipaddr = ip(string(a, "ip")?.trim())?;
        subnet.host(ipaddr)?;
        if ipaddr == subnet.address {
            return Err(invalid("请使用内网设备地址，而非路由器自身地址。"));
        }
        let fqdn = format!("{short}.{suffix}");
        unique_name(s, key, &short, &fqdn)?;
        let address = Ipv4Addr::from(ipaddr).to_string();
        let raw_record = if key.is_empty() {
            crate::air6::firmware()
        } else {
            s["dhcp"][key][".type"] == "dnsrr"
        };
        // dnsmasq's /etc/hosts-style records can become DHCP hostnames.
        // An exact A RR keeps the local alias independent of the device's lease.
        let (kind, mut fields) = if raw_record {
            ("dnsrr", json!({"rrname":fqdn,"rrnumber":"1","hexdata":format!("{ipaddr:08x}")}))
        } else {
            ("domain", json!({"name":fqdn,"ip":address}))
        };
        if key.is_empty() {
            let new_id = (1..=4096)
                .map(|i| format!("{PREFIX}{i}"))
                .find(|id| s["dhcp"].get(id).is_none())
                .ok_or_else(|| invalid("本地记录已达到上限。"))?;
            fields["sios_managed"] = json!("1");
            p.add("dhcp", &new_id, kind, fields);
        } else {
            p.set("dhcp", key, fields);
        }
        p.summary.push(format!("{fqdn} → {address}"));
    }
    Ok(p)
}

pub(super) fn prepare(a: &Value, s: &Snapshot) -> Result<Plan> {
    let (id, _, _) = dns_settings(s)?;
    let p = plan(a, s, id)?;
    dns_before_apply(s, &p.expected(s)?)?;
    Ok(p)
}

pub(crate) fn backup_local_dns(s: &Snapshot) -> Option<Vec<crate::settings_backup::LocalDns>> {
    let (id, _, _) = dns_settings(s).ok()?;
    dns_external_config(id).ok()?;
    Some(
        owned_records(s)?
            .into_values()
            .map(|record| record.1)
            .collect(),
    )
}

fn owned_records(
    s: &Snapshot,
) -> Option<BTreeMap<String, (String, crate::settings_backup::LocalDns)>> {
    let mut instances = rows(s, "dhcp", "dnsmasq");
    let (id, _) = instances.next()?;
    if instances.next().is_some() {
        return None;
    }
    let (suffix, _) = zone(s, id).ok()?;
    let suffix = format!(".{suffix}");
    let mut records = BTreeMap::new();
    for (id, row) in self::records(s).filter(|(id, r)| owned(id, r, &suffix[1..])) {
        let fqdn = record_name(row);
        let record = crate::settings_backup::LocalDns {
            name: fqdn.strip_suffix(&suffix)?.to_ascii_lowercase(),
            ip: record_ip(row)?,
        };
        if records
            .insert(fqdn.to_ascii_lowercase(), (id.into(), record))
            .is_some()
        {
            return None;
        }
    }
    Some(records)
}

pub(crate) fn restore_local_dns(
    s: &Snapshot,
    records: &[crate::settings_backup::LocalDns],
) -> Result<Plan> {
    let (id, _, _) = dns_settings(s)?;
    let (suffix, _) = zone(s, id)?;
    let old = owned_records(s).ok_or_else(|| unsupported("本地 DNS 记录存在重复名称。"))?;
    let mut seen = BTreeSet::new();
    let mut p = Plan::default();
    for record in records {
        let short = record.name.trim().to_ascii_lowercase();
        let fqdn = format!("{short}.{suffix}");
        if !seen.insert(fqdn.clone()) {
            return Err(invalid("备份的本地 DNS 记录存在重复名称。"));
        }
        let key = old.get(&fqdn).map_or("", |(key, _)| key.as_str());
        let staged = p.expected(s)?;
        let next = plan(&json!({"id":key,"name":short,"ip":record.ip}), &staged, id)?;
        if next.expected(&staged)? != staged {
            p.changes.extend(next.changes);
        }
    }
    for (fqdn, (key, _)) in old {
        if !seen.contains(&fqdn) {
            p.delete("dhcp", &key, None);
        }
    }
    Ok(p)
}

pub(crate) fn local_dns_changed(before: &Snapshot, after: &Snapshot) -> bool {
    records(before).ne(records(after))
}

fn observed_dns(text: &str, status: Option<i32>, name: &str, expected: Option<Ipv4Addr>) -> bool {
    if expected.is_none() {
        return status == Some(1)
            && text.lines().any(|line| {
                line.trim()
                    .strip_prefix("** server can't find ")
                    .and_then(|line| line.strip_suffix(": NXDOMAIN"))
                    .is_some_and(|value| value.trim_end_matches('.').eq_ignore_ascii_case(name))
            });
    }
    if status != Some(0) {
        return false;
    }
    let mut correct_name = false;
    let mut answers = BTreeSet::new();
    for line in text.lines().map(str::trim) {
        if let Some(value) = line.strip_prefix("Name:") {
            correct_name = value
                .trim()
                .trim_end_matches('.')
                .eq_ignore_ascii_case(name);
        } else if correct_name
            && let Some(address) = line.strip_prefix("Address:")
            && let Ok(addr) = address.trim().parse::<Ipv4Addr>()
        {
            answers.insert(addr);
        }
    }
    answers.len() == 1 && answers.first().copied() == expected
}

pub(crate) fn verify_local_dns(before: &Snapshot, after: &Snapshot) -> Result<()> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    let waiting = || Error::new("dns_pending", "正在核对本机 DNS 服务的解析结果。");
    let old = owned_records(before).ok_or_else(waiting)?;
    let new = owned_records(after).ok_or_else(waiting)?;
    let started = Instant::now();
    let added = new.iter().filter_map(|(name, (_, record))| {
        (!old
            .get(name)
            .is_some_and(|(_, previous)| previous.ip == record.ip))
        .then_some((name, Some(record.ip)))
    });
    let removed = old
        .keys()
        .filter(|name| !new.contains_key(*name))
        .map(|name| (name, None));
    for (name, address) in added.chain(removed) {
        if started.elapsed() >= Duration::from_millis(900) {
            return Err(waiting());
        }
        let fqdn = format!("{name}.");
        let result = Command::new("/usr/bin/nslookup")
            .args(["-timeout=1", "-retry=1", "-type=A", &fqdn, "127.0.0.1"])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .map_err(|_| waiting())?;
        let text = [result.stdout, result.stderr].concat();
        if !observed_dns(
            &String::from_utf8_lossy(&text),
            result.status.code(),
            name,
            address,
        ) {
            return Err(waiting());
        }
    }
    Ok(())
}

fn matches_client(lan: &Value, mac: &str, ip: &str) -> bool {
    let Some(rows) = lan["devices"].as_array() else {
        return false;
    };
    let address = |row: &Value| {
        ["ip", "ipv4", "ipAddress"]
            .iter()
            .find_map(|k| row[k].as_str().filter(|s| !s.is_empty()))
            .is_some_and(|v| v == ip)
    };
    let mut matches = rows
        .iter()
        .filter(|row| option(row, "mac").eq_ignore_ascii_case(mac));
    let Some(row) = matches.next() else {
        return false;
    };
    let state = ["online", "active", "connected"]
        .iter()
        .find_map(|key| row.get(key).filter(|v| !v.is_null()));
    let online = state.map_or(row["source"] == "iwinfo-assoclist", |v| v == true);
    online
        && lan["stale"] != true
        && row["stale"] != true
        && matches.next().is_none()
        && address(row)
        && rows.iter().filter(|r| address(r) || r["ips"].as_array().is_some_and(|ips| ips.iter().any(|candidate| candidate == ip))).count() == 1
}

pub(crate) fn verify_dns_client(session: &str, plan: &Plan) -> Result<()> {
    if let Some((mac, ip)) = &plan.dns_client {
        let lan = if crate::air6::firmware() {
            crate::air6::lan_clients()?
        } else {
            let response = call(
                "network-panel",
                "status",
                json!({"ubus_rpc_session":session}),
            )?;
            let mut lan = response["data"]["system"]["lan"].clone();
            if response["ok"] == true && lan.is_object() && !matches_client(&lan, mac, ip) {
                let status = call("network.interface.lan", "status", json!({})).unwrap_or(Value::Null);
                if status["up"] == true {
                    lan["devices"] = crate::clients::observed(&lan, status["l3_device"].as_str());
                }
            }
            if response["ok"] == true { lan } else { Value::Null }
        };
        if !matches_client(&lan, mac, ip) {
            return Err(Error::new(
                "conflict",
                "设备离线、地址已变化或归属不唯一。请返回设备详情刷新。",
            ));
        }
    }
    Ok(())
}

pub(crate) fn dns_before_apply(before: &Snapshot, after: &Snapshot) -> Result<()> {
    let (id, _, _) = dns_settings(before)?;
    dns_external_config(id)?;
    for (key, row) in records(after) {
        let old = &before["dhcp"][key];
        if old != row {
            live_name(id, old, record_name(row))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create(name: &str, ip: &str) -> Value {
        json!({"id":"", "name":name, "ip":ip})
    }

    #[test]
    fn restore_uses_target_dns_zone_and_preserves_foreign_and_existing_ids() {
        use crate::settings_backup::LocalDns;
        let mut s = super::super::tests::dns_fixture();
        let dhcp = s.get_mut("dhcp").unwrap();
        dhcp["cfg123"]["domain"] = json!("home.arpa");
        dhcp["cfg123"]["local"] = json!("/home.arpa/");
        dhcp["sios_dns_1"] =
            json!({".type":"domain","name":"foreign.home.arpa","ip":"192.168.17.7"});
        dhcp["sios_dns_3"] = json!({".type":"domain","name":"keep.home.arpa","ip":"192.168.17.8","sios_managed":"1"});
        dhcp["sios_dns_4"] =
            json!({".type":"domain","name":"old.home.arpa","ip":"192.168.17.9","sios_managed":"1"});
        let record = |name: &str, end: u8| LocalDns {
            name: name.into(),
            ip: Ipv4Addr::new(192, 168, 17, end),
        };
        let plan = restore_local_dns(&s, &[record("keep", 40), record("NAS", 41)]).unwrap();
        let after = plan.expected(&s).unwrap();
        assert_eq!(after["dhcp"]["sios_dns_1"], s["dhcp"]["sios_dns_1"]);
        assert_eq!(after["dhcp"]["sios_dns_2"]["name"], "nas.home.arpa");
        assert_eq!(after["dhcp"]["sios_dns_3"]["ip"], "192.168.17.40");
        assert!(after["dhcp"].get("sios_dns_4").is_none());
        assert!(
            restore_local_dns(&after, &[record("NAS", 41), record("keep", 40)])
                .unwrap()
                .changes
                .is_empty()
        );
        assert!(restore_local_dns(&s, &[record("nas", 40), record("NAS", 41)]).is_err());
        assert!(restore_local_dns(&s, &[record("foreign", 40)]).is_err());
    }

    #[test]
    fn live_answer_requires_correct_name_exact_address_and_response_code() {
        let address = Some(Ipv4Addr::new(192, 168, 17, 41));
        let header = "Server:\t\t127.0.0.1\nAddress:\t127.0.0.1:53\n";
        let answer = format!("{header}\nName:\tnas.lan\nAddress: 192.168.17.41\n");
        assert!(observed_dns(&answer, Some(0), "nas.lan", address));
        assert!(!observed_dns(&answer, Some(124), "nas.lan", address));
        assert!(!observed_dns(&answer, Some(0), "media.lan", address));
        assert!(!observed_dns(
            &format!("{answer}Address: 192.168.17.1\n"),
            Some(0),
            "nas.lan",
            address
        ));
        let negative = format!("{header}\n** server can't find nas.lan.: NXDOMAIN\n");
        assert!(observed_dns(&negative, Some(1), "nas.lan", None));
        assert!(!observed_dns(
            &negative.replace("NXDOMAIN", "SERVFAIL"),
            Some(1),
            "nas.lan",
            None
        ));
    }

    #[test]
    fn device_name_requires_a_unique_current_owner() {
        let (mac, ip) = ("02:00:00:00:00:ab", "192.168.17.11");
        let row = json!({"mac":mac.to_uppercase(),"ip":ip,"online":true});
        assert!(matches_client(&json!({"devices":[row]}), mac, ip));
        assert!(matches_client(
            &json!({"devices":[{"mac":mac,"ipv4":ip,"source":"iwinfo-assoclist"}]}),
            mac,
            ip
        ));
        for lan in [
            json!({"devices":[]}),
            json!({"devices":[row],"stale":true}),
            json!({"devices":[row,row]}),
            json!({"devices":[row,{"ip":ip}]}),
            json!({"devices":[{"mac":mac,"ip":ip,"stale":true,"online":true}]}),
            json!({"devices":[{"mac":mac,"ip":ip,"online":false}]}),
            json!({"devices":[{"mac":mac,"ip":ip}]}),
            json!({"devices":[{"mac":mac,"ip":"192.168.17.10","online":true}]}),
        ] {
            assert!(!matches_client(&lan, mac, ip));
        }
        let s = super::super::tests::dns_fixture();
        let mut edit = create("media", ip);
        edit["device"] = json!(mac);
        let task = plan(&edit, &s, "cfg123").unwrap();
        assert_eq!(task.dns_client, Some((mac.into(), ip.into())));
        let created = task.expected(&s).unwrap();
        edit["id"] = json!("sios_dns_1");
        edit["ip"] = json!("192.168.17.12");
        edit["remove"] = json!(true);
        assert!(plan(&edit, &created, "cfg123").is_err());
    }

    #[test]
    fn owned_lifecycle_preserves_every_other_section() {
        let mut initial = super::super::tests::dns_fixture();
        initial.get_mut("dhcp").unwrap()["sios_dns_1"] =
            json!({".type":"domain","name":"other.lan","ip":"192.168.17.44"});
        let created = plan(&create(" NAS ", "192.168.17.8"), &initial, "cfg123")
            .unwrap()
            .expected(&initial)
            .unwrap();
        let key = "sios_dns_2";
        assert_eq!(created["dhcp"][key]["name"], "nas.lan");
        let mut edit = create("media", "192.168.17.9");
        edit["id"] = json!(key);
        let updated = plan(&edit, &created, "cfg123")
            .unwrap()
            .expected(&created)
            .unwrap();
        assert_eq!(updated["dhcp"][key]["ip"], "192.168.17.9");
        assert_eq!(
            plan(&json!({"id":key,"remove":true}), &updated, "cfg123")
                .unwrap()
                .expected(&updated)
                .unwrap(),
            initial
        );
        assert!(
            plan(
                &json!({"id":"sios_dns_1","remove":true}),
                &updated,
                "cfg123"
            )
            .is_err()
        );
        let mut extended = updated;
        extended.get_mut("dhcp").unwrap()[key]["instance"] = json!("external");
        assert!(plan(&edit, &extended, "cfg123").is_err());
    }

    #[test]
    fn names_must_be_local_unique_and_point_to_lan_hosts() {
        let mut s = super::super::tests::dns_fixture();
        s.get_mut("dhcp").unwrap()["outside"] =
            json!({".type":"domain","name":["ONE.lan.","two"],"ip":"192.168.17.3"});
        s.get_mut("dhcp").unwrap()["printer"] = json!({".type":"host","name":"Printer"});
        for name in [
            "one",
            "TWO",
            "printer",
            "a.example",
            "bad name",
            "-bad",
            "bad-",
            "wpad",
            "1234",
            "",
        ] {
            assert!(
                plan(&create(name, "192.168.17.9"), &s, "cfg123").is_err(),
                "{name}"
            );
        }
        for ip in [
            "192.168.17.1",
            "192.168.17.0",
            "192.168.17.255",
            "192.168.50.3",
            "::1",
            "224.0.0.1",
        ] {
            assert!(plan(&create("new-name", ip), &s, "cfg123").is_err(), "{ip}");
        }
        s.get_mut("dhcp").unwrap()["cfg123"]["local"] = json!("/other/");
        assert_eq!(read(&s, "cfg123")["supported"], false);
    }
}
