//! 采集结果归并与字段有效期；忙碌保留有效快照，过期和身份变更失效。
use crate::{MAX_AT_RESPONSE, PanelError, Result, radio};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Instant};
#[derive(Clone)]
pub struct Sample {
    pub raw: String,
    pub wall_ms: u64,
    pub mono: Instant,
}
// 核对已知查询标签及回显，避免共享通道串线；未知厂商格式仍交给原解析器，不借此声称完整归属证明。
pub fn reply_matches_query(command: &str, raw: &str) -> bool {
    let upper = command.to_ascii_uppercase();
    let expected = upper
        .strip_prefix("AT")
        .unwrap_or("")
        .split(['?', '=', ','])
        .next()
        .unwrap_or("");
    let known = [
        "+CSQ",
        "+CESQ",
        "+COPS",
        "^MONSC",
        "^MONNC",
        "^HFREQINFO",
        "^CSERSSI",
        "^CHIPTEMP",
        "^DSAMBR",
        "+CGEQOSRDP",
        "+C5GQOSRDP",
        "+CGCONTRDP",
        "^IMSSWITCH",
        "+QENG",
        "+QCAINFO",
        "+QRSSI",
        "+QNWCFG",
        "+QTEMP",
        "+GTCCINFO",
        "+GTCAINFO",
        "^CELLINFO",
        "+DEBUG",
        "^DEBUG",
        "+NETDMSGEX",
        "!GSTATUS",
        "!LTEINFO",
        "!NRINFO",
        "#CAINFOEXT",
        "+CPSI",
        "+ZCELLINFO",
        "+CCED",
        "+MTSM",
        "+GTLADC",
        "+GTSENRDTEMP",
        "+TEMP",
        "^TEMP",
        "!PCTEMP",
        "+CPMUTEMP",
        "#TEMPSENS",
    ];
    let (mut matched, mut other) = (false, false);
    for line in raw
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        let line = line.to_ascii_uppercase();
        if line.starts_with("AT") && crate::security::read_only(&line) && line != upper {
            return false;
        }
        if let Some((tag, _)) = line.split_once(':') {
            let tag = tag.trim();
            if tag == "+QNWCFG" && expected == tag {
                let key = upper.split('"').nth(1);
                if key.is_none() || key != line.split('"').nth(1) { return false; }
            }
            matched |= tag == expected;
            other |= known.contains(&tag) && tag != expected;
        }
    }
    matched || !other
}
pub fn primary_query<'a>(
    modem: &Value,
    commands: &'a [String],
    samples: &BTreeMap<String, Sample>,
    now: u64,
) -> Option<&'a str> {
    let parser = modem["profile"]["parser"].as_str().unwrap_or("generic");
    if matches!(parser, "sierra-em91" | "sierra-em92") {
        return commands
            .iter()
            .take(2)
            .find(|command| {
                samples.get(*command).is_some_and(|sample| {
                    sample.wall_ms <= now
                        && now - sample.wall_ms < 30000
                        && radio::parse(parser, &sample.raw).ok().is_some_and(|value| {
                            value["serving"]
                                .as_array()
                                .is_some_and(|rows| !rows.is_empty())
                        })
                })
            })
            .map(String::as_str);
    }
    commands.first().map(String::as_str)
}
pub fn age_temperature(snapshot: &mut Value, now: u64) {
    if let Some(sensor) = snapshot.get_mut("temperature").filter(|v| v.is_object()) {
        sensor["stale"] = json!(
            sensor["stale"] == true
                || sensor["observedAtMs"]
                    .as_u64()
                    .is_none_or(|at| now < at || now - at > 90000)
        );
    }
}
pub fn age_metrics(row: &mut Value, now: u64) {
    if let Some(stamps) = row
        .get("metricObservedAtMs")
        .and_then(Value::as_object)
        .cloned()
    {
        for (metric, stamp) in stamps {
            if stamp.as_u64().is_none_or(|at| at > now || now - at > 15000) {
                row[&metric] = Value::Null;
                if let Some(intervals) = row
                    .get_mut("metricIntervals")
                    .and_then(Value::as_object_mut)
                {
                    intervals.remove(&metric);
                }
            }
        }
    }
}
pub fn publish(
    modem: &Value,
    commands: &[String],
    samples: &BTreeMap<String, Sample>,
    errors: &[Value],
    now: u64,
) -> Result<Value> {
    if commands.is_empty()
        || commands.len() > crate::MAX_SAMPLE_QUERIES
        || samples.len() > crate::MAX_SAMPLE_QUERIES
        || samples.values().any(|s| s.raw.len() > MAX_AT_RESPONSE)
    {
        return Err(PanelError::new("AT_FAILED", 503));
    }
    let mut kept = samples
        .iter()
        .filter(|(command, sample)| {
            sample.wall_ms <= now
                && now.saturating_sub(sample.wall_ms)
                    < if crate::temperature::slow_query(command) {
                        90000
                    } else {
                        30000
                    }
        })
        .map(|(command, sample)| (command.clone(), sample))
        .collect::<BTreeMap<_, _>>();
    let primary_key = primary_query(modem, commands, samples, now);
    let primary = primary_key.and_then(|key| kept.get(key).copied());
    if modem["profile"]["parser"] == "fibocom-fm350"
        && kept
            .get("AT+CESQ")
            .is_some_and(|v| primary.is_none_or(|p| v.wall_ms < p.wall_ms))
    {
        kept.remove("AT+CESQ");
    }
    let raw = commands
        .iter()
        .filter_map(|key| kept.get(key).map(|s| s.raw.as_str()))
        .collect::<Vec<_>>()
        .join("\n");
    let parser = modem["profile"]["parser"].as_str().unwrap_or("generic");
    let model = modem["profile"]["model"].as_str().unwrap_or("");
    let mut parsed = radio::parse_snapshot(if parser=="quectel" && matches!(model,"rm550v-gl"|"rm551e-gl") {
        "quectel-rm55x"
    } else {parser}, &raw)?;
    if !crate::temperature::queries(model).is_empty() {
        parsed["temperature"] = crate::temperature::queries(model)
            .iter()
            .filter_map(|query| {
                let sample = kept.get(*query)?;
                let mut value = crate::temperature::response(model, query, &sample.raw)?;
                value["observedAtMs"] = json!(sample.wall_ms);
                Some((sample.wall_ms, value))
            })
            .max_by_key(|(stamp, _)| *stamp)
            .map(|(_, value)| value)
            .unwrap_or(Value::Null);
    }
    for group in ["serving", "carriers", "neighbors"] {
        if let Some(rows) = parsed[group].as_array_mut() {
            for row in rows {
                let source = row["source"].as_str().unwrap_or("").replace('"', "");
                let sample = kept
                    .iter()
                    .find(|(command, _)| command.replace('"', "") == source)
                    .map(|(_, s)| *s)
                    .or(primary);
                row["observedAtMs"] = json!(sample.map(|s| s.wall_ms));
                row["stale"] = json!(sample.is_none_or(|s| now.saturating_sub(s.wall_ms) > 15000));
                if let Some(sources) = row
                    .get("metricSources")
                    .and_then(Value::as_object)
                    .filter(|m| !m.is_empty())
                    .cloned()
                {
                    row["metricObservedAtMs"] = json!({});
                    for (metric, source) in sources {
                        row["metricObservedAtMs"][metric] =
                            json!(source.as_str().and_then(|s| kept.get(s).map(|s| s.wall_ms)));
                    }
                    age_metrics(row, now);
                }
            }
        }
    }
    if let Some(row) = parsed
        .get_mut("secondaryMeasurement")
        .filter(|row| row.is_object())
    {
        let sample = row["source"].as_str().and_then(|source| kept.get(source));
        row["observedAtMs"] = json!(sample.map(|sample| sample.wall_ms));
        row["stale"] =
            json!(sample.is_none_or(|sample| now.saturating_sub(sample.wall_ms) > 15000));
    }
    let primary_errors: Vec<_> = errors
        .iter()
        .filter(|e| primary_key.is_some_and(|cmd| e["command"] == cmd))
        .collect();
    let deferred = !primary_errors.is_empty()
        && primary_errors.iter().all(|e| {
            matches!(
                e["code"].as_str(),
                Some(
                    "AT_BUSY"
                        | "SYSTEM_BUSY"
                        | "AT_COOLDOWN"
                        | "AT_PORT_CONFLICT"
                        | "AT_OWNERSHIP_UNKNOWN"
                        | "AT_RESPONSE_MISMATCH"
                )
            )
        });
    let primary_failed = !primary_errors.is_empty() && !deferred;
    let primary_stale = primary.is_none_or(|s| now < s.wall_ms || now - s.wall_ms > 15000);
    parsed["modem"] = modem.clone();
    parsed["observations"] = json!(
        kept.iter()
            .map(|(key, s)| json!({"command":key,"observedAtMs":s.wall_ms}))
            .collect::<Vec<_>>()
    );
    parsed["errors"] = json!(errors);
    parsed["observedAtMs"] = json!(primary.map_or(now, |s| s.wall_ms));
    if matches!(model,"rm550v-gl"|"rm551e-gl") {
        let legacy = "AT+QENG=\"neighbourcell\"";
        let nr = "AT+QNWCFG=\"nr5g_meas_info\"";
        let sa = parsed["serving"][0]["networkMode"]=="5G SA";
        let use_nr = model=="rm550v-gl" && sa;
        let failed = |cmd: &str| errors.iter().any(|e| e["command"]==cmd);
        let rows=parsed["neighbors"].as_array().map(Vec::as_slice).unwrap_or_default();
        let newest=rows.iter().filter_map(|row| row["observedAtMs"].as_u64()).max();
        let sample=kept.get(if use_nr {nr} else {legacy});
        let stamp=newest.or_else(|| sample.map(|s|s.wall_ms));
        let state=if newest.is_some() { "reported" }
            else if failed(if use_nr {nr} else {legacy}) { "error" }
            else if let Some(sample)=sample {
                if use_nr {
                    let fields=radio::records(&sample.raw,"+QNWCFG:");
                    if fields.iter().any(|p|p==&["nr5g_meas_info","0"]) { "disabled" }
                    else if fields.iter().any(|p|p.first().is_none_or(|s|s!="nr5g_meas_info")
                        || p.get(1).is_none_or(|s|s!="1") || !matches!(p.len(),2|6)) { "unparsed" }
                    else { "empty" }
                } else if sample.raw.contains("+QENG:") { "unparsed" }
                else { "empty" }
            } else { "pending" };
        parsed["neighborState"]=json!({"status":state,"observedAtMs":stamp,
            "stale":stamp.is_some_and(|t| now.saturating_sub(t)>15000)});
        if parsed["sessionQos"].is_null() {
            let query=if use_nr {"AT+C5GQOSRDP"} else {"AT+CGEQOSRDP"};
            let state=if parsed["qosContexts"].as_array().is_some_and(|a|!a.is_empty()) {"unbound"}
                else if errors.iter().any(|e|e["command"]==query && e["code"]=="AT_UNSUPPORTED") {"unsupported"}
                else if failed(query) {"error"}
                else if let Some(s)=kept.get(query) {
                    if s.raw.contains(&format!("{}:",&query[2..])) {"unparsed"} else {"empty"}
                } else {"pending"};
            parsed["qosState"]=json!(state);
        }
    }
    parsed["partial"] = json!(!errors.is_empty());
    parsed["pending"] = json!(false);
    // 通道短暂忙碌不撤销仍有效的测量；原时间戳不前移，过期和身份错误仍失效。
    parsed["stale"] = json!(primary_failed || primary_stale);
    parsed["refreshDeferred"] = json!(deferred && !primary_stale);
    for key in [
        "subscription",
        "sessionQos",
        "smsReceiving",
        "networkOperator",
    ] {
        if let Some(item) = parsed.get_mut(key) {
            let sample = item["source"].as_str().and_then(|s| {
                kept.get(s).or_else(|| {
                    (key == "networkOperator")
                        .then(|| {
                            kept.iter()
                                .find(|(command, _)| command.replace('"', "") == s.replace('"', ""))
                                .map(|(_, sample)| sample)
                        })
                        .flatten()
                })
            });
            item["observedAtMs"] = json!(sample.map(|s| s.wall_ms));
            let ttl = if key == "networkOperator" && item["source"] != "AT+COPS?" {
                15000
            } else {
                90000
            };
            item["stale"] = json!(sample.is_none_or(|s| now.saturating_sub(s.wall_ms) > ttl));
        }
    }
    if parsed["networkOperator"]["stale"] == true {
        parsed["operator"] = Value::Null;
    }
    age_temperature(&mut parsed, now);
    Ok(parsed)
}

#[test]
fn x75_live_query_merge_does_not_invent_session_or_neighbors() {
    let profile = crate::catalog::identify("RM550V-GL");
    let commands: Vec<String> = serde_json::from_value(profile["queries"].clone()).unwrap();
    let mut samples = BTreeMap::new();
    for (cmd, raw) in [
        ("AT+QENG=\"servingcell\"", r#"+QENG: "servingcell","NOCONN","NR5G-SA","TDD",001,01,ABC,11,123,640000,78,12,-88,-10,18"#),
        ("AT+QRSSI", "+QRSSI: -79,-72,-32768,-32768,NR5G"),
        ("AT+QTEMP", r#"+QTEMP: "mdmss-1","49""#),
        ("AT+QENG=\"neighbourcell\"", "OK"),
        ("AT+CGEQOSRDP", "OK"),
        ("AT+C5GQOSRDP", "OK"),
    ] {
        assert!(commands.iter().any(|c| c == cmd), "{cmd}");
        assert!(crate::security::read_only(cmd));
        let raw = if raw == "OK" { raw.into() } else { format!("{raw}\nOK") };
        samples.insert(cmd.to_owned(), Sample { raw, wall_ms:1000, mono:Instant::now() });
    }
    let view = publish(&json!({"profile":profile}), &commands, &samples, &[], 1001).unwrap();
    assert_eq!(view["serving"][0]["rssi"].as_f64(), Some(-72.0));
    assert_eq!(view["temperature"]["celsius"].as_f64(), Some(49.0));
    assert_eq!(view["neighborState"]["status"], "pending");
    assert_eq!(view["qosState"], "empty");
}

#[test]
fn rm550_nr_measurements_and_session_binding() {
    let profile = crate::catalog::identify("RM550V-GL");
    let commands: Vec<String> = serde_json::from_value(profile["queries"].clone()).unwrap();
    let modem = json!({"profile":profile});
    let nr = "AT+QNWCFG=\"nr5g_meas_info\"";
    assert!(!crate::security::read_only(&format!("{nr},1")));
    assert!(!reply_matches_query(nr, "+QNWCFG: \"nr5g_ambr\",\"test\",6,300,6,75"));
    let mut samples = BTreeMap::new();
    for (cmd,raw) in [
        ("AT+QENG=\"servingcell\"",r#"+QENG: "servingcell","NOCONN","NR5G-SA","TDD",001,01,ABC,11,123,640000,78,12,-88,-10,18"#),
        ("AT+QCAINFO",r#"+QCAINFO: "SCC",650000,12,"NR5G BAND 78",1,22,0,-,-"#),
        ("AT+QENG=\"neighbourcell\"","OK"),
        (nr,r#"+QNWCFG: "nr5g_meas_info",1,650000,22,-81,-10
+QNWCFG: "nr5g_meas_info",1,640000,11,-80,-11
+QNWCFG: "nr5g_meas_info",1,650000,11,-93,-12
+QNWCFG: "nr5g_meas_info",1,650000,11,-93,-12
+QNWCFG: "nr5g_meas_info",1,650000,1008,-83,-10
+QNWCFG: "nr5g_meas_info",1,650000,99,-32768,-10"#),
        ("AT+CGCONTRDP","+CGCONTRDP: 1,5,\"internet\"\n+CGCONTRDP: 4,1,\"ims\""),
        ("AT+CGEQOSRDP","OK"),
        ("AT+QNWCFG=\"nr5g_ambr\"","+QNWCFG: \"nr5g_ambr\",\"internet\",6,300,6,75"),
    ] {
        assert!(commands.iter().any(|s|s==cmd));
        assert!(reply_matches_query(cmd,raw));
        samples.insert(cmd.to_string(),Sample{raw:raw.into(),wall_ms:if cmd==nr {900} else {1000},mono:Instant::now()});
    }
    let unsupported=json!({"command":"AT+C5GQOSRDP","code":"AT_UNSUPPORTED"});
    let view=publish(&modem,&commands,&samples,&[unsupported],1001).unwrap();
    assert_eq!(view["neighborState"]["status"],"reported");
    assert_eq!(view["neighbors"].as_array().unwrap().len(),1);
    assert_eq!(view["neighbors"][0]["observedAtMs"],900);
    assert_eq!(view["neighbors"][0]["rsrp"],-93.);
    assert_eq!(view["neighbors"][0]["rsrq"],-12.);
    assert!(view["neighbors"][0]["sinr"].is_null());
    assert_eq!(view["qosState"],"unsupported");
    assert!(view["sessionQos"].is_null());
    assert_eq!(view["subscription"]["dlKbps"],300000.);
    let mut merged = samples.clone();
    let legacy = merged.get_mut("AT+QENG=\"neighbourcell\"").unwrap();
    legacy.raw = r#"+QENG: "neighbourcell intra","NR5G",650000,11,-105,-15,0"#.into();
    legacy.wall_ms = 100;
    let fresh = publish(&modem,&commands,&merged,&[],1001).unwrap();
    assert_eq!(fresh["neighbors"][0]["sinr"],0.0);
    assert_eq!(fresh["neighbors"][0]["metricObservedAtMs"]["sinr"],100);
    let aged = publish(&modem,&commands,&merged,&[],15101).unwrap();
    assert!(aged["neighbors"][0]["sinr"].is_null());
    assert_eq!(aged["neighbors"][0]["rsrp"],-93.0);
    let stale=publish(&modem,&commands,&samples,&[],15999).unwrap();
    assert_eq!(stale["neighborState"]["stale"],true);
    samples.get_mut(nr).unwrap().raw="+QNWCFG: \"nr5g_meas_info\",0".into();
    let qos="AT+C5GQOSRDP";
    assert!(commands.iter().any(|s|s==qos));
    samples.insert(qos.into(),Sample{raw:"+C5GQOSRDP: 4,5\n+C5GQOSRDP: 1,9".into(),wall_ms:1000,mono:Instant::now()});
    let view=publish(&modem,&commands,&samples,&[],1001).unwrap();
    assert_eq!(view["neighborState"]["status"],"disabled");
    assert_eq!(view["sessionQos"]["fiveQi"],9);
    assert!(view["sessionQos"]["qci"].is_null());
    samples.get_mut(qos).unwrap().raw.push_str("\n+C5GQOSRDP: 1,7");
    let view=publish(&modem,&commands,&samples,&[],1001).unwrap();
    assert!(view["sessionQos"].is_null());
}
