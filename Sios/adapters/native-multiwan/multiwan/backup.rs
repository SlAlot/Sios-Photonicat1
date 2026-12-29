use super::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoutingPolicy {
    order: Vec<Role>,
    aggregate: Vec<Role>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Wired,
    Cellular,
    Repeater,
    UsbTether,
}

impl Role {
    fn parse(key: &str) -> Result<Self> {
        match key {
            "wired" => Ok(Self::Wired),
            "cellular" => Ok(Self::Cellular),
            "repeater" => Ok(Self::Repeater),
            "usb_tether" => Ok(Self::UsbTether),
            _ => Err(unsupported()),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Wired => "wired",
            Self::Cellular => "cellular",
            Self::Repeater => "repeater",
            Self::UsbTether => "usb_tether",
        }
    }
}

fn project(snapshot: &Snapshot) -> Result<RoutingPolicy> {
    let pair = backup_pair(snapshot)?;
    let members = aggregate::owned(snapshot)?;
    let rows = order::lines(snapshot, &pair)?;
    let mwan = &snapshot["mwan3"];
    if !matches!(
        mwan["default_v4"]["use_policy"].as_str(),
        Some(POLICY | aggregate::POLICY)
    ) || (!members.is_empty()
        && (members.len() != rows.len()
            || rows.iter().any(|line| {
                members
                    .iter()
                    .filter(|member| mwan[**member]["interface"] == line.interface)
                    .count()
                    != 1
            })))
    {
        return Err(unsupported());
    }
    let mut order = Vec::new();
    let mut aggregate = Vec::new();
    for line in rows {
        let role = Role::parse(line.key)?;
        order.push(role);
        if members.iter().any(|member| {
            mwan[*member]["interface"] == line.interface
                && aggregate::metric(&mwan[*member]) == Some(1)
        }) {
            aggregate.push(role);
        }
    }
    Ok(RoutingPolicy { order, aggregate })
}

pub(crate) fn backup(snapshot: &Snapshot) -> Option<RoutingPolicy> {
    let pair = backup_pair(snapshot).ok()?;
    if !installed() || !ownership(snapshot, &pair) {
        return None;
    }
    project(snapshot).ok()
}

pub(crate) fn validate_restore(snapshot: &Snapshot) -> Result<()> {
    aggregate::ready(snapshot)?;
    project(snapshot)?;
    Ok(())
}

pub(crate) fn prepare_link_change(snapshot: &Snapshot, with_policy: bool) -> Result<Plan> {
    if !aggregate::active(snapshot) {
        return Ok(Plan::default());
    }
    if !with_policy {
        return Err(Error::new(
            "unsupported",
            "更改聚合中的上联需要同时恢复网络备份与聚合设置。",
        ));
    }
    project(snapshot)?;
    aggregate::build(&json!({"enabled":false}), snapshot, None)
}

fn restore_policy(snapshot: &Snapshot, policy: RoutingPolicy) -> Result<Plan> {
    let original = project(snapshot)?;
    if policy.aggregate.len() == 1
        || policy.aggregate.iter().enumerate().any(|(index, role)| {
            !policy.order.contains(role) || policy.aggregate[..index].contains(role)
        })
    {
        return Err(Error::new("invalid_backup", "备份中的聚合线路配置无效。"));
    }
    let rows = order::lines(snapshot, &backup_pair(snapshot)?)?;
    let requested: Vec<_> = policy.order.iter().map(|role| role.key()).collect();
    let mut plan = order::ordered_plan(&rows, &requested)?;
    let enabled = !policy.aggregate.is_empty();
    let selection_changed = original.aggregate.len() != policy.aggregate.len()
        || !policy
            .aggregate
            .iter()
            .all(|role| original.aggregate.contains(role));
    if selection_changed || (enabled && original.order != policy.order) {
        let staged = plan.expected(snapshot)?;
        let aggregate = aggregate::build(
            &json!({"enabled":enabled,"lines":policy.aggregate}),
            &staged,
            None,
        )?;
        plan.changes.extend(aggregate.changes);
        plan.summary.extend(aggregate.summary);
    }
    Ok(plan)
}

pub(crate) fn restore(snapshot: &Snapshot, policy: RoutingPolicy) -> Result<Plan> {
    validate_restore(snapshot)?;
    restore_policy(snapshot, policy)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{add_link, fixture};
    use super::*;

    #[test]
    fn cross_version_policy_restore_uses_current_interface_names() {
        let mut source = fixture();
        add_link(&mut source, "sios_sta", 4);
        let wanted =
            json!({"order":["repeater","cellular","wired"],"aggregate":["repeater","cellular"]});
        let active = restore_policy(&source, serde_json::from_value(wanted.clone()).unwrap())
            .unwrap()
            .expected(&source)
            .unwrap();
        assert_eq!(
            serde_json::to_value(project(&active).unwrap()).unwrap(),
            wanted
        );

        let mut destination = source.clone();
        let renamed = destination
            .get_mut("network")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("cell")
            .unwrap();
        destination.get_mut("network").unwrap()["bar"] = renamed;
        let mwan = destination
            .get_mut("mwan3")
            .unwrap()
            .as_object_mut()
            .unwrap();
        let tracker = mwan.remove("cell").unwrap();
        mwan.insert("bar".into(), tracker);
        let mut renamed = mwan.remove("swrt_cell").unwrap();
        renamed["interface"] = json!("bar");
        mwan.insert("swrt_bar".into(), renamed);
        mwan.get_mut(POLICY).unwrap()["use_member"] =
            json!(["wired", "swrt_bar", "swrt_sios_sta_m"]);
        let foreign = json!({".type":"globals","mmx_mask":"0x3F00"});
        mwan.insert("globals".into(), foreign.clone());
        let restored = restore_policy(&destination, project(&active).unwrap())
            .unwrap()
            .expected(&destination)
            .unwrap();
        assert_eq!(restored["mwan3"]["sios_agg_cell"]["interface"], "bar");
        assert_eq!(restored["mwan3"]["globals"], foreign);
        assert_eq!(
            serde_json::to_value(project(&restored).unwrap()).unwrap(),
            wanted
        );
        assert!(
            restore_policy(&restored, project(&restored).unwrap())
                .unwrap()
                .changes
                .is_empty()
        );
        assert_eq!(
            restore_policy(&restored, project(&destination).unwrap())
                .unwrap()
                .expected(&restored)
                .unwrap(),
            destination
        );
    }

    #[test]
    fn link_membership_changes_can_rebuild_only_an_owned_aggregation() {
        let configured = fixture();
        let target = json!({"order":["wired","cellular"],"aggregate":["wired","cellular"]});
        let aggregated =
            restore_policy(&configured, serde_json::from_value(target.clone()).unwrap())
                .unwrap()
                .expected(&configured)
                .unwrap();
        assert!(prepare_link_change(&aggregated, false).is_err());
        let mut staged = prepare_link_change(&aggregated, true)
            .unwrap()
            .expected(&aggregated)
            .unwrap();
        assert_eq!(staged["network"], configured["network"]);
        assert_eq!(
            serde_json::to_value(project(&staged).unwrap()).unwrap(),
            json!({"order":["wired","cellular"],"aggregate":[]})
        );
        add_link(&mut staged, "sios_sta", 4);
        let wanted =
            json!({"order":["cellular","repeater","wired"],"aggregate":["cellular","repeater"]});
        let restored = restore_policy(&staged, serde_json::from_value(wanted.clone()).unwrap())
            .unwrap()
            .expected(&staged)
            .unwrap();
        assert_eq!(
            serde_json::to_value(project(&restored).unwrap()).unwrap(),
            wanted
        );
        assert_eq!(restored["mwan3"]["sios_agg_sta"]["interface"], "sios_sta");
        let mut foreign = restored;
        foreign.get_mut("mwan3").unwrap()["foreign"] =
            json!({".type":"policy","use_member":["sios_agg_sta"]});
        assert!(prepare_link_change(&foreign, true).is_err());
    }

    #[test]
    fn foreign_policy_or_missing_role_does_not_produce_a_plan() {
        let mut source = fixture();
        add_link(&mut source, "sios_sta", 4);
        let backup = project(&source).unwrap();
        assert!(restore_policy(&fixture(), backup).is_err());
        for aggregate in [
            json!(["wired"]),
            json!(["wired", "wired"]),
            json!(["wired", "usb_tether"]),
        ] {
            let policy =
                serde_json::from_value(json!({"order":["wired","cellular"],"aggregate":aggregate}))
                    .unwrap();
            assert!(restore_policy(&fixture(), policy).is_err());
        }
        source.get_mut("mwan3").unwrap()["sios_aggregate"] =
            json!({".type":"policy","use_member":["wired"]});
        assert!(project(&source).is_err());
        assert!(restore_policy(&source, project(&fixture()).unwrap()).is_err());
    }
}
