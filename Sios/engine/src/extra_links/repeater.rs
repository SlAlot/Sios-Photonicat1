use super::{WIFI, repeater_preferred, reserved_radio};
use crate::{config::Snapshot, platform::call};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::net::Ipv4Addr;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Unavailable,
    WaitingForLease,
    MissingGateway,
    SubnetConflict,
    AddressReady,
    CheckingInternet,
    InternetUnreachable,
    WaitingForRoute,
    WaitingForRadio,
    Online,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct RepeaterStatus {
    phase: Phase,
    ipv4: Option<Ipv4Addr>,
    gateway: Option<Ipv4Addr>,
    upstream_subnet: Option<String>,
    local_subnet: Option<String>,
    conflict_interface: Option<String>,
    #[serde(default)]
    suggested_address: Option<Ipv4Addr>,
    allocation: Option<u64>,
}

impl RepeaterStatus {
    fn new(phase: Phase) -> Self {
        Self {
            phase,
            ipv4: None,
            gateway: None,
            upstream_subnet: None,
            local_subnet: None,
            conflict_interface: None,
            suggested_address: None,
            allocation: None,
        }
    }

    pub(crate) fn can_confirm(&self) -> bool {
        matches!(self.phase, Phase::AddressReady | Phase::Online)
    }

    pub(crate) fn verified_online(&self) -> bool {
        self.phase == Phase::Online
    }

    pub(crate) fn subnet_conflict(&self) -> bool {
        self.phase == Phase::SubnetConflict
    }

    pub(super) fn has_lease(&self) -> bool {
        self.ipv4.is_some()
    }

    pub(crate) fn message(&self) -> String {
        match self.phase {
            Phase::Unavailable => "正在等待读取中继和本机网络状态。",
            Phase::WaitingForLease => {
                "正在连接上游 Wi-Fi 并等待分配 IP。若一直停在这里，请核对密码、信号和上游 DHCP。"
            }
            Phase::MissingGateway => {
                "中继已取得 IP，但上游没有提供 IPv4 网关。请检查上游网络设置。"
            }
            Phase::SubnetConflict => {
                let upstream = self.upstream_subnet.as_deref().unwrap_or("未知");
                let local = self.local_subnet.as_deref().unwrap_or("未知");
                let name = if self.conflict_interface.as_deref() == Some("sios_guest") {
                    "访客网络"
                } else {
                    "LAN"
                };
                return format!(
                    "上游 Wi-Fi 的网段或网关与本机 {name} 冲突（上游 {upstream}，本机 {local}）。"
                );
            }
            Phase::AddressReady => "中继已取得 IP 和网关，尚未核实上网。",
            Phase::CheckingInternet => "中继已取得 IP，正在验证上游互联网。",
            Phase::InternetUnreachable => {
                "中继已取得 IP，但互联网探测未通过。请检查上游是否能上网或需要网页认证。"
            }
            Phase::WaitingForRoute => "上游互联网检测通过，正在等候多 WAN 将 IPv4 出口切换到中继。",
            Phase::WaitingForRadio => "正在等待所选频段停止本机 Wi-Fi 并切换为中继。",
            Phase::Online if self.allocation == Some(0) => {
                "中继已通过互联网检测，当前作为备用线路。"
            }
            Phase::Online => "中继已通过互联网检测。",
        }
        .into()
    }

    pub(crate) fn public(&self) -> Value {
        json!({"phase": self.phase, "ipv4": self.ipv4, "gateway": self.gateway,
            "conflict_interface": self.conflict_interface, "allocation": self.allocation,
            "suggested_address": self.suggested_address,
            "can_confirm": self.can_confirm(), "message": self.message()})
    }

    fn check_internet(mut self, mwan: &Value, preferred: bool) -> Self {
        let tracked = &mwan["interfaces"][WIFI];
        let probes = tracked["track_ip"].as_array();
        // MWAN3 can initially report online before executing a single probe.
        let passed = probes.is_some_and(|rows| rows.iter().any(|row| row["status"] == "up"));
        let attempted = probes.is_some_and(|rows| rows.iter().any(|row| row["status"] == "down"));
        self.phase = match tracked["status"].as_str() {
            Some("online") if passed => Phase::Online,
            Some("offline" | "disconnecting") if attempted => Phase::InternetUnreachable,
            _ => Phase::CheckingInternet,
        };
        if self.phase == Phase::Online {
            self.allocation = crate::multiwan::allocation(mwan, WIFI);
            if preferred && self.allocation != Some(100) {
                self.phase = Phase::WaitingForRoute;
            }
        }
        self
    }
}

#[derive(Clone, Copy)]
struct Subnet {
    address: Ipv4Addr,
    prefix: u32,
}

impl Subnet {
    fn read(entry: &Value) -> Option<Self> {
        Some(Self {
            address: entry["address"].as_str()?.parse().ok()?,
            prefix: entry["mask"].as_u64().filter(|value| *value <= 32)? as u32,
        })
        .filter(|subnet| !subnet.address.is_unspecified())
    }

    fn mask(prefix: u32) -> u32 {
        u32::MAX.checked_shl(32 - prefix).unwrap_or_default()
    }

    fn same_network(self, other: Ipv4Addr, prefix: u32) -> bool {
        let mask = Self::mask(prefix);
        u32::from(self.address) & mask == u32::from(other) & mask
    }

    fn overlaps(self, other: Self) -> bool {
        self.same_network(other.address, self.prefix.min(other.prefix))
    }

    fn cidr(self) -> String {
        let network = Ipv4Addr::from(u32::from(self.address) & Self::mask(self.prefix));
        format!("{network}/{}", self.prefix)
    }
}

fn subnets(interface: &Value) -> impl Iterator<Item = Subnet> + '_ {
    interface["ipv4-address"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Subnet::read)
}

fn suggested_lan(interfaces: &[Value], lan: Subnet, gateway: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    if lan.prefix != 24 {
        return None;
    }
    let host = lan.address.octets()[3];
    for (a, b, c) in [
        (192, 168, 18),
        (192, 168, 88),
        (192, 168, 120),
        (172, 22, 17),
    ] {
        let candidate = Subnet {
            address: Ipv4Addr::new(a, b, c, host),
            prefix: lan.prefix,
        };
        if !interfaces
            .iter()
            .flat_map(subnets)
            .any(|used| candidate.overlaps(used))
            && !gateway.is_some_and(|ip| candidate.same_network(ip, candidate.prefix))
        {
            return Some(candidate.address);
        }
    }
    None
}

fn ipv4_status(dump: &Value) -> RepeaterStatus {
    let Some(interfaces) = dump["interface"].as_array() else {
        return RepeaterStatus::new(Phase::Unavailable);
    };
    let interface = |name: &str| {
        interfaces
            .iter()
            .find(|row| row["interface"] == name && row["up"] == true)
    };
    let Some((sta, upstream)) = interface(WIFI).and_then(|sta| Some((sta, subnets(sta).next()?)))
    else {
        return RepeaterStatus::new(Phase::WaitingForLease);
    };
    let gateway = sta["route"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|route| route["target"] == "0.0.0.0" && route["mask"] == 0)
        .filter_map(|route| route["nexthop"].as_str()?.parse::<Ipv4Addr>().ok())
        .find(|ip| !ip.is_unspecified());
    let mut state = RepeaterStatus::new(Phase::AddressReady);
    state.ipv4 = Some(upstream.address);
    state.gateway = gateway;
    for name in ["lan", "sios_guest"] {
        for local in interface(name).into_iter().flat_map(subnets) {
            if local.overlaps(upstream)
                || gateway.is_some_and(|ip| local.same_network(ip, local.prefix))
            {
                state.phase = Phase::SubnetConflict;
                state.conflict_interface = Some(name.into());
                state.local_subnet = Some(local.cidr());
                state.upstream_subnet = Some(upstream.cidr());
                if name == "lan" && interface(name).into_iter().flat_map(subnets).count() == 1 {
                    state.suggested_address = suggested_lan(interfaces, local, gateway);
                }
                return state;
            }
        }
    }
    if interface("lan")
        .and_then(|lan| subnets(lan).next())
        .is_none()
    {
        state.phase = Phase::Unavailable;
    } else if gateway.is_none() {
        state.phase = Phase::MissingGateway;
    }
    state
}

pub(crate) fn repeater_status(config: &Snapshot) -> RepeaterStatus {
    let dump = call("network.interface", "dump", json!({})).unwrap_or_default();
    let mut state = ipv4_status(&dump);
    if state.can_confirm()
        && let Some(radio) = config["wireless"][WIFI]["device"].as_str()
        && reserved_radio(&config["wireless"], radio)
    {
        let wireless = call("network.wireless", "status", json!({})).unwrap_or_default();
        if !radio_ready(&wireless[radio]) {
            state.phase = Phase::WaitingForRadio;
        }
    }
    if config.contains_key("mwan3") && state.can_confirm() {
        let mwan = crate::multiwan::live_status().unwrap_or_default();
        state.check_internet(&mwan, repeater_preferred(config))
    } else {
        state
    }
}

pub(crate) fn repeater_overview(db: &Value, wireless: &Value) -> Option<Value> {
    let station = &db[WIFI];
    let radio = station["device"].as_str()?;
    if !reserved_radio(db, radio) {
        return None;
    }
    let band = db[radio]["band"].as_str()?;
    let dump = call("network.interface", "dump", json!({})).unwrap_or_default();
    let state = ipv4_status(&dump);
    let role = match state.phase {
        Phase::AddressReady if radio_ready(&wireless[radio]) => {
            let live = crate::multiwan::live_status().unwrap_or_default();
            match state.check_internet(&live, false) {
                status if status.verified_online() && status.allocation == Some(0) => "backup",
                status if status.verified_online() && status.allocation.is_some() => "active",
                status if status.phase == Phase::InternetUnreachable => "unreachable",
                _ => "checking",
            }
        }
        Phase::SubnetConflict => "conflict",
        Phase::MissingGateway => "no_gateway",
        _ => "connecting",
    };
    Some(json!({"band":band,"ssid":station["ssid"],"role":role}))
}

fn radio_ready(radio: &Value) -> bool {
    radio["up"] == true
        && radio["pending"] != true
        && radio["interfaces"].as_array().is_some_and(|interfaces| {
            let running =
                |row: &&Value| row["ifname"].as_str().is_some_and(|name| !name.is_empty());
            interfaces
                .iter()
                .filter(running)
                .all(|row| row["section"] == WIFI && row["config"]["mode"] == "sta")
                && interfaces
                    .iter()
                    .any(|row| row["section"] == WIFI && running(&row))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extra_links::POLICY;

    #[test]
    fn confirmations_require_the_reservation_to_be_live() {
        let sta = json!({"section":"sios_sta","ifname":"phy1-sta0","config":{"mode":"sta"}});
        let ap = json!({"section":"main","ifname":"phy1-ap0","config":{"mode":"ap"}});
        assert!(radio_ready(&json!({"up":true,"interfaces":[sta]})));
        assert!(!radio_ready(
            &json!({"up":true,"pending":true,"interfaces":[sta]})
        ));
        assert!(!radio_ready(&json!({"up":true,"interfaces":[sta,ap]})));
        assert!(!radio_ready(&json!({"up":true,"interfaces":[ap]})));
    }

    fn interfaces(address: &str, prefix: u8, gateway: &str) -> Value {
        json!({"interface":[
            {"interface":"lan","up":true,"ipv4-address":[{"address":"192.168.17.1","mask":24}]},
            {"interface":"sios_sta","up":true,"ipv4-address":[{"address":address,"mask":prefix}],
             "route":[{"target":"0.0.0.0","mask":0,"nexthop":gateway}]}
        ]})
    }

    #[test]
    fn rejects_overlapping_lan_even_after_association_and_dhcp() {
        for (ip, prefix, gw) in [
            ("192.168.17.178", 24, "192.168.17.1"),
            ("192.168.16.178", 23, "192.168.16.1"),
            ("192.168.18.178", 32, "192.168.17.1"),
        ] {
            let status = ipv4_status(&interfaces(ip, prefix, gw));
            assert_eq!(status.phase, Phase::SubnetConflict);
            assert_eq!(status.public()["conflict_interface"], "lan");
            assert!(status.has_lease());
            assert!(!status.can_confirm());
        }
        let status = ipv4_status(&interfaces("192.168.17.178", 24, "192.168.17.1"));
        assert_eq!(status.public()["suggested_address"], "192.168.18.1");
        let status = ipv4_status(&interfaces("192.168.17.178", 16, "192.168.17.1"));
        assert_eq!(status.public()["suggested_address"], "172.22.17.1");
    }

    #[test]
    fn checks_only_active_guest_and_requires_a_gateway() {
        let mut dump = interfaces("192.168.50.5", 24, "192.168.50.1");
        dump["interface"].as_array_mut().unwrap().push(json!({
            "interface":"sios_guest","up":false,"ipv4-address":[{"address":"192.168.50.1","mask":24}]
        }));
        let ready = ipv4_status(&dump);
        assert_eq!(ready.phase, Phase::AddressReady);
        assert!(!ready.verified_online());
        dump["interface"][2]["up"] = json!(true);
        assert_eq!(
            ipv4_status(&dump).public()["conflict_interface"],
            "sios_guest"
        );
        assert_eq!(
            ipv4_status(&interfaces("192.168.50.5", 24, "0.0.0.0")).phase,
            Phase::MissingGateway
        );
    }

    #[test]
    fn requires_a_real_probe_and_reports_active_policy() {
        let ready = ipv4_status(&interfaces("192.168.18.15", 24, "192.168.18.1"));
        let mut mwan = json!({"interfaces":{WIFI:{"status":"online","track_ip":[]}},
            "policies":{"ipv4":{POLICY:[{"interface":"wan","percent":100}]}}
        });
        assert!(!ready.clone().check_internet(&mwan, false).can_confirm());
        mwan["interfaces"][WIFI]["track_ip"] = json!([{"status":"up"}]);
        let backup = ready.clone().check_internet(&mwan, false);
        assert!(backup.verified_online());
        assert_eq!(backup.allocation, Some(0));
        assert_eq!(
            ready.clone().check_internet(&mwan, true).phase,
            Phase::WaitingForRoute
        );
        mwan["policies"]["ipv4"][POLICY] = json!([{"interface":WIFI,"percent":100}]);
        let active = ready.clone().check_internet(&mwan, true);
        assert!(active.verified_online());
        assert_eq!(active.allocation, Some(100));
        mwan["interfaces"][WIFI]["status"] = json!("offline");
        mwan["interfaces"][WIFI]["track_ip"] = json!([{"status":"down"}]);
        assert_eq!(
            ready.check_internet(&mwan, true).phase,
            Phase::InternetUnreachable
        );
    }
}
