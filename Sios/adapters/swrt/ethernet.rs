use super::*;
// Discover only on-board Ethernet PHY links. Ignore modem and USB NICs.
pub fn ports(uplink: &Value) -> Option<Vec<Value>> {
    let mut out = vec![];
    for item in fs::read_dir("/sys/class/net").ok()?.flatten() {
        let path = item.path();
        let read = |key: &str| {
            fs::read_to_string(path.join(key))
                .ok()
                .map(|s| s.trim().to_owned())
        };
        if !path.join("phydev").is_dir()
            || !path.join("device/of_node").is_dir()
            || read("type").as_deref() != Some("1")
            || path.join("wireless").exists()
        {
            continue;
        }
        let name = item.file_name().into_string().ok()?;
        let master = fs::read_link(path.join("master")).ok();
        let on = |bridge: &str| master.as_ref().is_some_and(|m| m.ends_with(bridge));
        let role = if on("br-lan") {
            "LAN"
        } else if on("br-sios-tv") {
            "IPTV"
        } else if on("br-sios-vl") {
            "VLAN"
        } else if uplink["wan_device"] == name {
            "WAN"
        } else {
            ""
        };
        let label = if uplink["wan_device"] == name {
            "WAN/LAN"
        } else if role.is_empty() {
            "网口"
        } else {
            role
        };
        let carrier = match read("carrier").as_deref() {
            Some("1") => Some(true),
            Some("0") => Some(false),
            _ => None,
        };
        let speed = read("speed")
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|v| *v > 0 && carrier == Some(true));
        out.push(json!({"name":name,"label":label,"speedMbps":speed,"carrier":carrier,"iptv":on("br-sios-tv"),"lan_vlan":on("br-sios-vl")}));
    }
    out.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    (out.len() == 2).then_some(out)
}
