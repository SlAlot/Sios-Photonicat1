"""Retarget the local engine's existing guarded switch plans to the two discovered NICs."""
def adapt(here,work,edit,section):
    with (work/'src/pcat.rs').open('a') as f:
        f.write('\n'+(here/'segments.rs').read_text())
    def add(name,text):
        with (work/'src'/(name+'.rs')).open('a') as f:f.write('\n'+text+'\n')
    def replace(name,old,new):
        p=work/'src'/(name+'.rs')
        t=p.read_text()
        assert old in t,old
        p.write_text(t.replace(old,new))
    # TV uses a validated VLAN subinterface of the current, untagged WAN.
    section('iptv','fn ports()', 'fn custom()', '')
    edit('iptv','fn tag(id: u16)','fn tag(id: u16, wan:&str)')
    edit('iptv','"ifname":"wan"','"ifname":wan')
    section('iptv','    let mut base = n.clone();','    let active = if', '''    let [lan,wan]=crate::pcat::endpoints(s)?;
    let internet_tag=if n.get("sios_wan_vlan").is_some(){Some(vid(&n["sios_wan_vlan"]["vid"]).ok_or_else(custom)?)}else{None};
''')
    edit('iptv','tv_ports().contains(p)','*p==lan')
    edit('iptv','tv_ports().contains(v)','t.original_ports.contains(v)')
    edit('iptv','&tag(id)','&tag(id,wan)')
    edit('iptv','    let t = topology(s)?;','    let t = topology(s)?;\n    let wan=crate::pcat::endpoints(s)?[1];')
    replace('iptv',', tag(id))',', tag(id,wan))')
    edit('iptv','original_ports.len() != ports().len() || !ports().iter().all(|p| original_ports.contains(p))','original_ports != [lan]')
    replace('iptv','"lan2", "lan3"','lan')
    edit('iptv','if crate::air6::firmware() && !crate::air6::lan_ap_active()', 'if !cfg!(test) && !crate::air6::lan_ap_active()')
    edit('iptv','            if crate::air6::firmware() {','            if t.active.is_none() {')
    edit('iptv','                p.set("network", t.main, json!({"ports":t.original_ports.iter().copied().filter(|v|*v!=port).collect::<Vec<_>>()}));','                // Already assigned to the TV bridge.')
    edit('iptv','管理连接请使用未分配的 LAN 口或主 Wi-Fi','管理连接请使用主 Wi-Fi')
    section('iptv','    if !crate::air6::firmware() && fs::read_to_string','        || !Path::new("/sbin/fw4")','    let [lan,wan]=crate::pcat::physical_pair(s)?;\n    if !Path::new("/proc/net/vlan/config").exists()\n')
    edit('iptv','for &port in ports()','for port in [lan]')
    edit('iptv','let mut actual = crate::wan_vlan::running_tags(&tags)?;', '''let mut actual=Vec::new();
    if !tags.starts_with("VLAN Dev name"){return Err(unknown())}
    for row in tags.lines().skip(2).filter(|v|!v.trim().is_empty()){
        let cols:Vec<_>=row.split('|').map(str::trim).collect();
        if cols.len()!=3 || cols[2]!=wan || !matches!(cols[0],LINK|"sios-wan"){return Err(unknown())}
        actual.push((cols[0].to_string(),vid(&json!(cols[1])).ok_or_else(unknown)?));
    }''')
    edit('iptv','if tv != [a.port, LINK]', 'let mut pair=[a.port,LINK];pair.sort(); if tv != pair')
    edit('iptv','for port in ["wan", active.port]', 'for port in [crate::pcat::physical_pair(s)?[1], active.port]')
    edit('iptv','"ports":tv_ports()', '"ports":crate::pcat::endpoints(s).ok().map(|p|[p[0]])')
    edit('iptv','Some(port @ ("lan2" | "lan3"))','Some(port)')
    add('iptv','''#[test] fn swrt_tv_roundtrip(){
        let s=crate::pcat::swrt_fixture();
        let a=json!({"enabled":true,"vid":"123","port":"portY"});
        let t=change(&a,&s).unwrap().expected(&s).unwrap();
        assert_eq!(t["network"][TAG]["ifname"],"portX");
        assert_eq!(change(&json!({"enabled":false}),&t).unwrap().expected(&t).unwrap(),s);
        assert!(change(&json!({"enabled":true,"port":"portX","vid":"123"}),&s).is_err());
    }''')
    section('lan_vlan','fn ports()', 'const LIMIT:', '')
    edit('lan_vlan','fn row(&self, n: u16)', 'fn row(&self, n:u16, ports:[&str;2])')
    edit('lan_vlan','fn bridge(original: &Value)', 'fn bridge(original:&Value, ports:[&str;2])')
    edit('lan_vlan','"ports":ports(),','"ports":ports,')
    section('lan_vlan','    let is_air6 =','    if active\n', '''    let ports=crate::pcat::endpoints(s)?;
    if original!=&json!([ports[0]]) || (!active && b.get("bridge_empty").is_some()){return Err(custom())}
''')
    edit('lan_vlan','(if is_air6 { !b["ports"].is_null() || b["bridge_empty"] != "1" } else { b["ports"] != json!(["lan1"]) })','(!b["ports"].is_null() || b["bridge_empty"] != "1")')
    edit('lan_vlan','&bridge(original)','&bridge(original,ports)')
    section('lan_vlan','    if is_air6 &&','    let mut group','')
    edit('lan_vlan','&group.row(v)','&group.row(v,ports)')
    edit('lan_vlan','let to = Group::parse(a)?;', 'let ports=crate::pcat::endpoints(s)?;\n    let to = Group::parse(a)?;')
    section('lan_vlan','        if crate::air6::firmware() {', '        p.add("network", NET', '''        p.delete("network",t.main,Some("ports"));
        p.set("network",t.main,json!({"bridge_empty":"1"}));
        for id in ["wan","wan6"] {p.set("network",id,json!({"auto":"0"}));}
        p.add("network",DEV,"device",bridge(&t.original,ports));
''')
    replace('lan_vlan','.row(*v)', '.row(*v,ports)')
    section('lan_vlan','        if crate::air6::firmware() {','        for v in &to.ids', '''        p.delete("network",t.main,Some("bridge_empty"));
        for id in ["wan","wan6"] {p.delete("network",id,Some("auto"));}
        p.summary.push("移除端口 VLAN，恢复原 WAN 和 LAN 分配。".into())
    } else {
        p.summary.push("两个网口只做 VLAN 交换，有线 WAN 暂停。请使用主 Wi-Fi 管理。".into());
''')
    edit('lan_vlan','fn verify_table(g: &Group, table: &Value)','fn verify_table(g:&Group, table:&Value, ports:[&str;2])')
    edit('lan_vlan','fn verify_baseline(table: &Value, active: bool)','fn verify_baseline(table:&Value,active:bool,ports:[&str;2])')
    edit('lan_vlan',""" if(index(['br-lan','lan1','lan2','lan3','lan','wan','br-sios-vl'],n.ifname)<0) continue;""",""" if(n.ifname!='br-lan' && n.ifname!='br-sios-vl' && !exists(n,'af_spec')) continue;""")
    section('lan_vlan','    if table["br-lan"] != stock','    {\n        return Err(unknown());','''    if table["br-lan"]!=stock || !active && (table.get(BR).is_some() || table[ports[0]]!=stock)
''')
    section('lan_vlan','    if !crate::air6::firmware() && !fs::read_to_string','    let active = !t.group','    let ports=crate::pcat::physical_pair(s)?;\n')
    section('lan_vlan','    if (!crate::air6::firmware()', '    if fs::read_to_string("/sys/class/net/br-lan', '''    if active {
        if !ports.iter().all(|p|master(p).is_some_and(|v|v.ends_with(BR))){return Err(unknown())}
        for id in ["network.interface.wan","network.interface.wan6"]{
            if crate::platform::call(id,"status",json!({}))?["up"]!=false{return Err(unknown())}
        }
    }else if !main(ports[0]) || master(ports[1]).is_some(){return Err(unknown())}
''')
    replace('lan_vlan','ports().iter()', 'ports.iter()')
    replace('lan_vlan','for p in ports()', 'for p in ports')
    edit('lan_vlan','verify_baseline(&table, active)?','verify_baseline(&table,active,ports)?')
    edit('lan_vlan','if members != ports()', 'let mut sorted=ports;sorted.sort(); if members!=sorted')
    edit('lan_vlan','verify_table(&t.group, &table)','verify_table(&t.group,&table,ports)')
    edit('lan_vlan','if crate::air6::firmware() && a["enabled"] == true', 'if a["enabled"] == true')
    edit('lan_vlan','"wifi_management":crate::air6::firmware()', '"wifi_management":true')
    section('lan_vlan','fn port_labels()', 'pub fn read(', '''fn port_labels()->[&'static str;2]{["原 LAN","原 WAN"]}\n''')
    replace('lan_vlan','verify_table(&g, &ok)', 'verify_table(&g,&ok,["lan2","lan3"])')
    replace('lan_vlan','verify_table(&g, &bad)', 'verify_table(&g,&bad,["lan2","lan3"])')
    replace('lan_vlan','verify_baseline(&stock, false)', 'verify_baseline(&stock,false,["lan2","lan3"])')
    add('lan_vlan','''#[test] fn swrt_vlan_roundtrip(){
        let s=crate::pcat::swrt_fixture();
        let a=json!({"enabled":true,"vids":"10,15","native2":"10","native3":"15"});
        let t=change(&a,&s).unwrap().expected(&s).unwrap();
        assert_eq!(t["network"]["sios_vl_id_10"]["ports"],json!(["portY:u*","portX:t"]));
        assert_eq!(t["network"]["wan6"]["auto"],"0");
        assert_eq!(change(&json!({"enabled":false}),&t).unwrap().expected(&t).unwrap(),s);
        let mut conflict=t.clone();
        conflict.get_mut("network").unwrap()["wan"]["device"]=json!("portZ");
        assert!(topology(&conflict).is_err());
        assert!(change(&json!({"enabled":true,"vids":"4095","native2":"","native3":""}),&s).is_err());
    }''')
    section('multicast','    let air6 = crate::air6::firmware();','    let snoop =', '''    if !bridge["ports"].as_array().is_some_and(|a|a.len()==1 && a[0].as_str().is_some_and(crate::platform::valid_section))
        && !(bridge["ports"].is_null() && (network.contains_key("sios_tv_tag") || network.contains_key("sios_vl_bridge"))){
        return Err(unsupported())
    }
''')
    section('multicast','    if !crate::air6::firmware() && fs::read_to_string','    let read =','')
    # Keep the engine's reversible AP record, MAC binding and route guards.
    section('air6','pub(crate) fn uses_mac80211()', 'pub(crate) fn ap_interfaces()', 'pub(crate) fn uses_mac80211()->bool {std::fs::read_dir("/sys/class/ieee80211").is_ok_and(|mut d|d.any(|e|e.is_ok()))}\n')
    section('ap_bridge','    let expected_ports =','    if n.as_object()', '''    let (_,_,wan,lan)=crate::pcat::layout(n).map_err(|_|"invalid dual ports")?;
    if ports!=[json!(lan)] {return Err("custom bridge members")}
''')
    replace('ap_bridge','json!("wan")','json!(wan)')
    edit('ap_bridge','n[id]["device"] != "wan"','n[id]["device"] != wan')
    edit('ap_bridge','| "delegate"', '| "delegate" | "multipath"')
    edit('ap_bridge','board["main"][".type"] != "settings"','board["main"][".type"] != "uplink"')
    edit('ap_mode','管理三个 LAN 口','管理独立 LAN 口')
    edit('ap_mode','&& row["modem_config"].as_str().is_none()', '&& row["modem_config"].as_str().is_none() && !(name=="sios_sta" && row["sios_managed"]=="1")')
    edit('ap_mode','if row["mode"] != "ap"', 'if row["disabled"]=="1"{continue}\n        if row["mode"] != "ap"')
    edit('ap_mode','if carrier("wan") != Some(true)', 'if carrier(crate::pcat::wan_name(after)?) != Some(true)')
    edit('ap_mode','|| carrier("wan") != Some(true)', '|| carrier(crate::pcat::wan_name(s)?) != Some(true)')
    edit('ap_mode','!Path::new("/sys/class/net/br-lan/brif/wan").exists()', '!Path::new("/sys/class/net/br-lan/brif").join(crate::pcat::wan_name(s)?).exists()')
    section('ap_mode','        let port = s\n','    }\n    Ok(())\n}', '        crate::wired::verify_port(s)?;\n')
    replace('ap_mode','四个网口','两个网口')
    replace('ap_mode','第四口','有线口')
    for name in ['ap_mode','config','network_mode']:
        replace(name,'/sios/','/')
    edit('network_mode','ap_mode::carrier("wan")','crate::pcat::wan_name(&profile).ok().and_then(ap_mode::carrier)')
    edit('network_mode','/etc/init.d/swrt-uplink','/etc/init.d/sios-ports')
    edit('network_mode','14-swrt-qmodem-mwan','95-swrt-qmodem-mwan')
    add('ap_mode','''#[test] fn swrt_ap_roundtrip(){
        let s=crate::pcat::swrt_fixture();
        let ap=make_plan(&s,"ap","02:00:00:00:00:01").unwrap().expected(&s).unwrap();
        assert_eq!(ap["network"]["br"]["ports"],json!(["portY","portX"]));
        assert_eq!(ap["network"]["lan"]["proto"],"dhcp");
        assert_eq!(make_plan(&ap,"router","").unwrap().expected(&ap).unwrap(),s);
    }''')
    edit('wireless','if crate::air6::uses_mac80211() {\n        let db = call','if crate::air6::firmware() && crate::air6::uses_mac80211() {\n        let db = call')
    edit('config','if crate::air6::firmware() && packages.contains("wireless")','if packages.contains("wireless")')
    # Bind both UCI and kernel checks to the same physical upstream.
    add('wan_vlan','''
fn parent(n:&Value)->Result<&str>{
    let dev=if let Some(tag)=n.get(SECTION){&tag["ifname"]}else{&n["wan"]["device"]};
    dev.as_str().filter(|v|*v!=DEVICE && crate::platform::valid_ifname(v) && !v.contains('.')).ok_or_else(unsupported)
}
#[test]
fn swrt_isp_tag_roundtrip(){
    let s=crate::pcat::swrt_fixture();
    let mut p=Plan::default();
    crate::wired::wan_devices(&mut p,&s,Some(&json!("35")),"dhcp").unwrap();
    let t=p.expected(&s).unwrap();
    let n=&t["network"];
    assert_eq!(parent(n).unwrap(),"portX");
    assert_eq!(configured(n).unwrap(),Some(35));
    assert_eq!(n["wan6"]["device"],DEVICE);
    assert_eq!(crate::pcat::wan_projection(n).unwrap(),s["network"]);
    let mut p=Plan::default();
    crate::wired::wan_devices(&mut p,&t,Some(&json!("")),"dhcp").unwrap();
    assert_eq!(p.expected(&t).unwrap(),s);
}
''')
    def tag(old,new):edit("wan_vlan",old,new)
    tag('r["ifname"] != BASE','!r["ifname"].as_str().is_some_and(crate::platform::valid_ifname)')
    tag('fn lower(v: &Value)', 'fn lower(v: &Value,base:&str)')
    tag('n == BASE || n == DEVICE || n.starts_with("wan.")','n == base || n == DEVICE || n.strip_prefix(base).is_some_and(|v|v.starts_with("."))')
    tag('a.iter().any(lower)','a.iter().any(|v|lower(v,base))')
    tag('lower(&r[k])','lower(&r[k],base)')
    tag('let dev = if tagged.is_some() { DEVICE } else { BASE };','let base=parent(n)?;let dev = if tagged.is_some() { DEVICE } else { base };')
    tag(' || n["wan"]["device"] != BASE','')
    tag('    let mut rows = text.lines();','    running_on(text,BASE)\n}\nfn running_on(text:&str,base:&str)->Result<Vec<(String,u16)>>{\n    let mut rows = text.lines();')
    tag('parent == BASE','parent == base')
    tag('parent != BASE','parent != base')
    tag('fn live_tags()', 'fn live_tags(base:&str)')
    tag('    running_tags(\n        &fs','    running_on(\n        &fs')
    tag('内核状态"))?,','内核状态"))?,base,')
    tag('inspect_before(old: Option<u16>)','inspect_before(old: Option<u16>,base:&str)')
    tag('&live_tags()?', '&live_tags(base)?')
    section('wan_vlan','fn compatible_board()', 'pub fn info(', 'fn compatible_board()->bool{Path::new("/proc/net/vlan/config").is_file()}\n')
    tag('inspect_before(old)?','inspect_before(old,parent(n)?)?')
    tag('"ifname":BASE','"ifname":parent(n)?')
    tag('let dev = if wanted.is_some() { DEVICE } else { BASE };','let dev = if wanted.is_some() { DEVICE } else { parent(n)? };')
    tag('inspect_before(configured(&before["network"])?)','inspect_before(configured(&before["network"])?,parent(&before["network"])?)')
    tag('let tags = live_tags()?;', 'let base=parent(&target["network"])?;let tags=live_tags(base)?;')
    tag('check_runtime(expected, restoring, &tags, device_exists()?, &status)', 'runtime_on(expected, restoring, &tags, device_exists()?, &status,base)')
    tag('    let device = if let Some(id) = expected {','''    runtime_on(expected,restoring,tags,exists,status,BASE)
}
fn runtime_on(expected:Option<u16>,restoring:bool,tags:&[(String,u16)],exists:bool,status:&Value,base:&str)->Result<()> {
    let device = if let Some(id) = expected {''')
    tag('        BASE\n    };','        base\n    };')
    # The stock RPC can omit empty policies. Trust only the effective
    # default jump and the matching, fully decoded MARK chain.
    section('multiwan/aggregate','    let Some(policies) = live["policies"]','    match rules("mwan3_rules")', '''    if !live["interfaces"].is_object(){return;}
    if live["policies"].is_null(){live["policies"]=json!({});}
    if !live["policies"].is_object(){return;}
    if live["policies"]["ipv4"].is_null(){live["policies"]["ipv4"]=json!({});}
    let Some(policies)=live["policies"]["ipv4"].as_object_mut() else{return;};
''')
    add('multiwan/aggregate','''
#[test]
fn swrt_qmodem_aggregate(){
    let fixture=std::env::var_os("SWRT_LINK_FIXTURE").map(|p|std::fs::read_to_string(p).unwrap())
        .unwrap_or_else(||r#"%s"#.into());
    let s:Snapshot=serde_json::from_str(&fixture).unwrap();
    let mut live=json!({"interfaces":{"wan":{"up":true,"status":"online"},"6_1":{"up":true,"status":"offline"},"sios_sta":{"up":false,"status":"offline"}}});
    let on=json!({"enabled":true,"lines":["wired","cellular"]});
    assert!(build(&on,&s,Some(&live)).is_err());
    live["interfaces"]["6_1"]["status"]=json!("online");
    let a=build(&on,&s,Some(&live)).unwrap().expected(&s).unwrap();
    assert!(active(&a));
    assert!(owned(&a).is_ok());
    let chain=r#"-N mwan3_policy_sios_aggregate
-A mwan3_policy_sios_aggregate -m mark --mark 0x0/0x3f00 -m statistic --mode random --probability 0.50000000000 -m comment --comment "6_1 1 2" -j MARK --set-xmark 0x300/0x3f00
-A mwan3_policy_sios_aggregate -m mark --mark 0x0/0x3f00 -m comment --comment "wan 1 1" -j MARK --set-xmark 0x100/0x3f00"#;
    let shares=kernel_allocations(chain).unwrap();
    assert_eq!((shares["wan"],shares["6_1"]),(50,50));
    live["policies"]["ipv4"][POLICY]=Value::Array(shares.into_iter().map(|(id,p)|json!({"interface":id,"percent":p})).collect());
    assert_eq!(participants(&a,&live),2);
    live["interfaces"]["wan"]["up"]=json!(false);
    assert_eq!(participants(&a,&live),1);
    assert_eq!(build(&json!({"enabled":false}),&a,Some(&live)).unwrap().expected(&a).unwrap(),s);
}
'''%(here/'mwan-test.json').read_text())
    # Port the old three-LAN test inputs to a single LAN. Keep rollback,
    # cross-owner, invalid VID, kernel, and changed-layout checks.
    edit('ap_mode/tests','"ports":["lan3","lan1","lan2"]','"ports":["lan3"]')
    edit('ap_mode/tests','".type":"settings"','".type":"uplink"')
    edit('multicast','"ports":["lan2","lan1","lan3"]','"ports":["lan2"]')
    edit('lan_vlan','"ports":["lan3","lan1","lan2"]','"ports":["lan2"]')
    edit('lan_vlan','"lan":{".type":"interface","device":"br-lan"},"wan":{".type":"interface","device":"wan"}','"lan":{".type":"interface","device":"br-lan","proto":"static"},"wan":{".type":"interface","device":"lan3","proto":"dhcp"},"wan6":{".type":"interface","device":"lan3","proto":"dhcpv6"}')
    edit('lan_vlan','        s.insert("network".into(),json!({"base":','        s.insert("swrt_uplink".into(),json!({"main":{"port_mode":"wan"}}));\n        s.insert("network".into(),json!({"base":')
    edit('lan_vlan','for p in ["lan1", "lan2", "lan3", "br-lan"]','for p in ["lan2", "br-lan"]')
    edit('lan_vlan','stock["lan3"] = json!([]);','stock["lan2"] = json!([]);')
    edit('iptv','"ports":ports()','"ports":["lan3"]')
    edit('iptv','"lan":{".type":"interface","device":"br-lan"}','"lan":{".type":"interface","device":"br-lan","proto":"static"},"wan6":{".type":"interface","device":"@wan","proto":"dhcpv6"}')
    edit('iptv','json!(["lan1", "lan2"])','Value::Null')
    edit('iptv','json!(["lan1", "lan3"])','Value::Null')
    edit('iptv','let second = change(&json!({"enabled":true,"vid":"86","port":"lan2"}), &first)','''assert!(change(&json!({"enabled":true,"vid":"86","port":"lan2"}), &first).is_err());
        let second = change(&json!({"enabled":true,"vid":"86","port":"lan3"}), &first)''')
    edit('iptv','n["mainbridge"]["ports"] = json!(["lan3", "lan1", "lan2"]);','n["mainbridge"]["ports"] = json!(["lan3"]);')
    edit('iptv','"port":"lan2","vid":"100"','"port":"lan3","vid":"100"')
    edit('wan_vlan','let mut s = net();\n        s.insert(', 'let mut s = crate::pcat::swrt_fixture();\n        s.insert(')
    edit('wan_vlan','crate::routing::plan("port", &args, &s).is_ok()', 'crate::pcat::changes(&s,mode).is_ok()')
    edit('wan_vlan','assert!(crate::routing::plan("port", &args, &t).is_err());','assert!(crate::pcat::changes(&t,mode).is_err());\n            assert!(crate::routing::plan("port", &args, &t).is_err());')
    edit('ap_mode/tests','http://192.0.2.1/sios/','http://192.0.2.1/')
    # Guard actual physical ports including foreign subinterfaces. Only
    # netifd's own wan and wan6 rows may point at the ordinary WAN device.
    edit('lan_vlan','fn reserved(v: &Value)', 'fn reserved(v: &Value,ports:[&str;2])')
    edit('lan_vlan','Some("lan2" | "lan3" | "br-sios-vl" | "sios_vl")', 'Some(x) if ports.contains(&x) || matches!(x,"br-sios-vl"|"sios_vl")')
    edit('lan_vlan','a.iter().any(reserved)','a.iter().any(|v|reserved(v,ports))')
    edit('lan_vlan','reserved(&r[k]) || main_vlan(&r[k])','!(matches!(id.as_str(),"wan"|"wan6") && *k=="device" && r[k]==ports[1]) && (reserved(&r[k],ports) || main_vlan(&r[k]))')
    edit('lan_vlan','reserved(&r[k])','reserved(&r[k],ports)')
