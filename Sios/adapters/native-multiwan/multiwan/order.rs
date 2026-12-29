use super::*;

#[derive(Clone, Copy)]
pub(super) struct Line<'a> {
    pub key: &'static str,
    pub title: &'static str,
    pub member: &'a str,
    pub interface: &'a str,
    metric: u16,
}
pub(super) fn lines<'a>(s: &'a Snapshot, p: &Pair<'a>) -> Result<Vec<Line<'a>>> {
    let m = &s["mwan3"];
    let mut rows = vec![
        Line {
            key: "wired",
            title: "有线 WAN",
            member: "wired",
            interface: "wan",
            metric: p.wired_metric,
        },
        Line {
            key: "cellular",
            title: "蜂窝网络",
            member: p.member,
            interface: p.cell,
            metric: p.cell_metric,
        },
    ];
    for v in m[POLICY]["use_member"].as_array().ok_or_else(unsupported)? {
        let member = v.as_str().ok_or_else(unsupported)?;
        if member == "wired" || member == p.member {
            continue;
        }
        let interface = m[member]["interface"].as_str().ok_or_else(unsupported)?;
        let (key, title) = match interface {
            "sios_sta" => ("repeater", "Wi-Fi 中继"),
            "sios_usb" => ("usb_tether", "USB 共享上网"),
            _ => return Err(unsupported()),
        };
        let tracker = &m[interface];
        if !crate::extra_links::owned_member(s, v)
            || tracker[".type"] != "interface"
            || tracker["sios_managed"] != "1"
            || tracker["family"] != "ipv4"
            || tracker["enabled"] != "1"
            || rows.iter().any(|r| r.interface == interface)
            || m.as_object().unwrap().iter().any(|(n, policy)| {
                n != POLICY
                    && policy[".type"] == "policy"
                    && policy["use_member"]
                        .as_array()
                        .map(Vec::as_slice)
                        .unwrap_or(std::slice::from_ref(&policy["use_member"]))
                        .contains(v)
            })
        {
            return Err(unsupported());
        }
        let metric = m[member]["metric"]
            .as_str()
            .and_then(|x| x.parse().ok())
            .ok_or_else(unsupported)?;
        rows.push(Line {
            key,
            title,
            member,
            interface,
            metric,
        });
    }
    rows.sort_by_key(|r| r.metric);
    if rows.iter().any(|r| !(1..=255).contains(&r.metric)) {
        return Err(unsupported());
    }
    if rows.windows(2).any(|w| w[0].metric == w[1].metric) {
        return Err(Error::new(
            "unsupported",
            "已有线路共用优先级；保留现有负载均衡策略。",
        ));
    }
    Ok(rows)
}
pub(super) fn ordered_plan(rows: &[Line], order: &[&str]) -> Result<Plan> {
    if order.len() != rows.len()
        || rows
            .iter()
            .any(|r| order.iter().filter(|&&key| key == r.key).count() != 1)
    {
        return Err(Error::new(
            "invalid_input",
            "顺序须完整包含当前线路，每条仅一次。请重新核对。",
        ));
    }
    let mut plan = Plan::default();
    let mut titles = Vec::new();
    for (slot, key) in rows.iter().zip(order) {
        let line = rows.iter().find(|r| r.key == *key).unwrap();
        if slot.metric != line.metric {
            plan.set(
                "mwan3",
                line.member,
                json!({"metric":slot.metric.to_string()}),
            );
        }
        titles.push(line.title);
    }
    plan.summary.push(format!(
        "IPv4 主备顺序：{}。线路切换时，已有连接可能需要重新建立。",
        titles.join(" → ")
    ));
    Ok(plan)
}
pub(crate) fn primary(s: &Snapshot) -> Result<&'static str> {
    Ok(lines(s, &pair(s)?)?[0].key)
}
// Reserve a free slot for a new link. Preserve the order of unrelated members,
// including when an explicit promotion has no lower metric available.
pub(crate) fn link_metric(
    plan: &mut Plan,
    s: &Snapshot,
    key: &str,
    prefer: Option<bool>,
) -> Result<u16> {
    let rows = lines(s, &pair(s)?)?;
    let mut keys: Vec<_> = rows.iter().map(|r| r.key).collect();
    let mut slots: Vec<_> = rows.iter().map(|r| r.metric).collect();
    if let Some(index) = keys.iter().position(|k| *k == key) {
        if prefer.is_none() || prefer == Some(index == 0) {
            return Ok(slots[index]);
        }
        keys.remove(index);
    } else {
        let slot = if prefer == Some(true) && slots[0] > 1 {
            slots[0] - 1
        } else if *slots.last().unwrap() < 255 {
            slots.last().unwrap() + 1
        } else {
            (1..=255)
                .find(|i| !slots.contains(i))
                .ok_or_else(unsupported)?
        };
        slots.push(slot);
        slots.sort_unstable();
    }
    if prefer == Some(true) {
        keys.insert(0, key);
    } else {
        keys.push(key);
    }
    let mut selected = None;
    for (k, metric) in keys.into_iter().zip(slots) {
        if k == key {
            selected = Some(metric);
        } else if let Some(r) = rows.iter().find(|r| r.key == k && r.metric != metric) {
            plan.set("mwan3", r.member, json!({"metric":metric.to_string()}));
        }
    }
    selected.ok_or_else(unsupported)
}
