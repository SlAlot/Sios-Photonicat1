// Recover both physical roles even while the Ethernet devices are dedicated
// to TV or isolated switching. Reject other people's bridges and port users.
pub fn endpoints(s: &Snapshot) -> Result<[&str; 2]> {
    let n = s.get("network").ok_or_else(unavailable)?;
    if n["lan"]["device"] != "br-lan"
        || n["lan"]["proto"] != "static"
        || s.get("swrt_uplink")
            .is_some_and(|v| v["main"]["port_mode"] != "wan")
    {
        return Err(unavailable());
    }
    let mut projection = n.clone();
    let mut keys = projection
        .as_object()
        .ok_or_else(unavailable)?
        .iter()
        .filter(|(_, v)| v[".type"] == "device" && v["name"] == "br-lan");
    let key = keys.next().ok_or_else(unavailable)?.0.clone();
    if keys.next().is_some() {
        return Err(unavailable());
    }
    let vl = n.get("sios_vl_bridge");
    let tv = n.get("sios_tv_bridge");
    if let Some(row) = vl.or(tv) {
        if vl.is_some() && tv.is_some() || row["sios_managed"] != "1" || !n[&key]["ports"].is_null()
        {
            return Err(unavailable());
        }
        projection[&key]["ports"] = row["sios_original_ports"].clone();
        projection.as_object_mut().unwrap().retain(|k, _| {
            !matches!(
                k.as_str(),
                "sios_tv_bridge" | "sios_tv_tag" | "sios_tv" | "sios_vl_bridge" | "sios_vl"
            ) && !k.starts_with("sios_vl_id_")
        });
    }
    let up = if let Some(tag) = n.get("sios_wan_vlan") {
        if vl.is_some() { return Err(unavailable()); }
        projection = wan_projection(&projection)?;
        name(&tag["ifname"])?
    } else {
        name(&n["wan"]["device"])?
    };
    let (_, _, wan, lan) = layout(&projection)?;
    let pair = if let Some(row) = vl.or(tv) {
        if row["sios_original_ports"][0] != lan {
            return Err(unavailable());
        }
        [
            name(&row["sios_original_ports"][0])?,
            up,
        ]
    } else {
        [name(&n[&key]["ports"][0])?, up]
    };
    if pair != [lan, wan] || projection["wan6"]["device"] != wan && projection["wan6"]["device"] != "@wan" {
        return Err(unavailable());
    }
    for id in ["wan", "wan6"] {
        if vl.is_some() && n[id]["auto"] != "0" || vl.is_none() && n[id].get("auto").is_some() {
            return Err(unavailable());
        }
    }
    Ok(pair)
}
pub fn physical_pair(s: &Snapshot) -> Result<[&str; 2]> {
    let p = endpoints(s)?;
    if !p.iter().all(|id| physical(id)) {
        return Err(unavailable());
    }
    Ok(p)
}
pub fn wan_name(s: &Snapshot) -> Result<&str> {
    let wan = name(&s.get("network").ok_or_else(unavailable)?["wan"]["device"])?;
    if !physical(wan) {
        return Err(unavailable());
    }
    Ok(wan)
}
#[cfg(test)]
pub fn swrt_fixture() -> Snapshot {
    serde_json::from_value(json!({"network":{"loopback":{".type":"interface","device":"lo"},"wan":{".type":"interface","device":"portX","proto":"dhcp"},"wan6":{".type":"interface","device":"portX","proto":"dhcpv6"},"lan":{".type":"interface","device":"br-lan","proto":"static","ipaddr":["192.0.2.1/24"],"multipath":"off"},"br":{".type":"device","name":"br-lan","type":"bridge","ports":["portY"]}},"swrt_uplink":{"main":{".type":"uplink","port_mode":"wan"}},"wireless":{},"dhcp":{"lan":{".type":"dhcp","interface":"lan"}},"firewall":{"def":{".type":"defaults"}}})).unwrap()
}
