"""Build the owner's existing generic Sios 1.1.5 transaction engine in isolation."""
import os,sys,shutil,subprocess,json
from pathlib import Path
source,work,stage,meta=map(Path,sys.argv[1:])
here=Path(__file__).resolve().parent
work.mkdir(exist_ok=False)
for name in ['Cargo.toml','Cargo.lock']:
    shutil.copyfile(source/name,work/name)
shutil.copytree(source/'src',work/'src')
shutil.copyfile(here/'ports.rs',work/'src/pcat.rs')
def edit(name,old,new,count=1):
    path=work/'src'/(name+'.rs')
    text=path.read_text()
    if text.count(old)<count: raise ValueError('Incompatible engine '+name+' '+old[:40])
    path.write_text(text.replace(old,new,count))
def section(name,start,end,new):
    text=(work/'src'/(name+'.rs')).read_text()
    i=text.index(start)
    edit(name,text[i:text.index(end,i)],new)
edit('wired','p.set("swrt_uplink", "main", json!({"port_mode":"wan"}));','if config.0["wan"]["auto"]=="0" {p.changes.extend(crate::pcat::changes(s,"wan")?.changes);} else {p.set("swrt_uplink","main",json!({"port_mode":"wan"}));}')
edit('main','mod wired;', 'mod pcat;\nmod wired;')
edit('main','call("luci.swrt_advanced", "uplink", json!({}))','pcat::uplink()')
edit('routing','"port" if crate::air6::firmware() => crate::wired::air6_port_plan(args, s),','"port" => crate::pcat::plan(args,s),')
section('routing','        "port" => {\n            let mode','        _ => Err(invalid("未知配置业务。"))','')
section('wired','fn supported(config:', 'fn revision(config:', 'fn supported(config: &Config)->bool {crate::pcat::wan_projection(&config.0).is_ok_and(|n|crate::pcat::supported(&n))}\n')
section('wired','pub(crate) fn verify_port(', 'pub fn status()', 'pub(crate) fn verify_port(s:&crate::config::Snapshot)->Result<()> { crate::pcat::verify(s) }\n')
edit('wired','call("luci.swrt_advanced", "uplink", json!({}))','crate::pcat::uplink()',2)
# The external DWC3 is marked explicitly (legacy host uses extcon). The modem's
# separate host and the on-board BT device must never enter the rename hook.
edit('usb_ports','"rndis_host" | "cdc_ether" | "cdc_ncm"','"rndis_host" | "cdc_ether" | "cdc_ncm" | "cdc_eem" | "r8152" | "asix" | "ax88179_178a"')
edit('usb_ports','    let event = fs::read_to_string(net.join("uevent")).ok()?;', '''    if !device.ancestors().any(|p| p.join("of_node/sios,external-usb").is_file() || p.join("of_node/extcon").is_file() &&
        fs::read(p.join("of_node/dr_mode")).is_ok_and(|v|v.starts_with(b"host"))) { return None; }
    let event = fs::read_to_string(net.join("uevent")).ok()?;''')
edit('extra_links','        _ => "5",','        (USB,true) => "241",\n        _ => "5",')
edit('extra_links/usb_backup','row["metric"] != "5"','row["metric"] != (if s.contains_key("mwan3") {"241"} else {"5"})')
edit('multiwan','14-swrt-qmodem-mwan','95-swrt-qmodem-mwan')
edit('multiwan','swrt-mwan3.lock','swrt-qmodem-mwan.lock')
edit('multiwan','uci("qmodem", owner, Some("data_interface")).as_deref() == Some("usb")',
     'matches!(uci("qmodem", owner, Some("data_interface")).as_deref(),Some("usb"|"pcie"))')
# UCI removes empty strings. Use the same absence in the expected snapshot
# and return an empty string to the UI for automatic APN.
edit('modem','fn set_profile(plan: &mut Plan, section: &str, apn: &str, pdp: &str) {','''fn set_profile(plan: &mut Plan, section: &str, apn: &str, pdp: &str, row:&Value) {
    if row["name"].as_str().is_some_and(|n|n.eq_ignore_ascii_case("rm550v-gl")) {
        plan.set("qmodem",section,json!({"force_set_apn":if apn.is_empty(){"0"}else{"1"}}));
    }
    if apn.is_empty(){
        if row.get("apn").is_some(){plan.delete("qmodem",section,Some("apn"));}
        plan.set("qmodem",section,json!({"pdp_type":pdp}));
        return;
    }''')
edit('modem','set_profile(&mut plan, id, &profile.apn, &profile.pdp);','set_profile(&mut plan,id,&profile.apn,&profile.pdp,&s["qmodem"][id]);')
# A DHCP-backed QMI device cannot produce the newer event-format netifd proof.
# Preserve this distinction when reporting settings as saved vs applied.
edit('modem','"apn":row["apn"],','"dial_enabled":row["enable_dial"]=="1","apn":row["apn"].as_str().unwrap_or(""),')
for op in ['packages_list','packages_action','packages_status','plugin_service','plugins_list','reboot_schedule','reboot_schedule_save','system_reboot','client_alias_set']:
    edit('main',f'"{op}" if air6::firmware() =>', f'"{op}" =>')
edit('flow_acceleration','fn sqm_enabled(snapshot: &Snapshot) -> Result<bool> {','''fn sqm_enabled(snapshot: &Snapshot) -> Result<bool> {
    if !std::path::Path::new("/etc/init.d/sqm").exists(){return Ok(false)}''')
# SWRT provides the same local service. Keep the session and action ACL checks.
edit('agent','if !crate::air6::firmware() || !crate::air6::active() {',
     'if !std::path::Path::new("/etc/init.d/sios-agent").is_file() {')
edit('air6_packages','if Path::new("/rom/lib/apk/packages")',
     'if !matches!(pkg.name.as_str(),"luci-app-openclash"|"luci-app-passwall") && Path::new("/rom/lib/apk/packages")')
edit('maintenance','"/usr/bin/ping"','"/bin/ping"',3)
# BusyBox ping on SWRT accepts integer intervals only.
edit('maintenance','"0.3"','"1"',3)
edit('maintenance','"5",','"3",',3)
edit('wifi_radio','&& row["path"] == path && row["radio"].as_str().is_some_and(|n| n.parse::<u8>().is_ok());',
     '&& row["path"] == path && (row["radio"].as_str().is_some_and(|n| n.parse::<u8>().is_ok()) || (row.get("radio").is_none() && matches!(row["band"].as_str(),Some("2g"|"5g"|"6g"))));')
edit('wifi_radio','let country = phy["reg"]["reg_alpha2"].as_str()',
     'let country = phy["reg"]["reg_alpha2"].as_str().or_else(||kernel["global_country"].as_str())')
edit('wifi_radio','let mut row = air6_radio(id, row, r, k);',
     'let mut row = air6_radio(id, row, r, k); if shared_region(id,db,status,k).is_some(){ row["regions"]=country_choices(id); }')
edit('wifi_radio','if !crate::air6::firmware() { return row; }',
     'if !crate::air6::uses_mac80211() { return row; }')
# Native SWRT radios expose the driver's per-standard channel matrix.
edit('wifi_radio','if crate::air6::firmware() { air6_width(mode) }','if crate::air6::uses_mac80211() { air6_width(mode) }')
edit('wifi_radio','if crate::air6::firmware() { &row["modes"][mode] }','if crate::air6::uses_mac80211() { &row["modes"][mode] }')
edit('agent','/usr/libexec/rpcd/sios','/usr/libexec/sios-engine')
edit('main','if air6::firmware() && air6::active() {\n            agent::run_chat_job();','{\n            agent::run_chat_job();')
edit('main','if air6::firmware() && air6::active() {\n            if let Err(error) = agent::run()','{\n            if let Err(error) = agent::run()')
# Constrain job recovery to the submitting RPC session instead of a shared login.
edit('config','owner(session)?','task_owner(session)?',4)
edit('config','fn valid_id(','''fn task_owner(session:&str)->Result<String>{
    crate::platform::access(session,"config_status")?;
    Ok(format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(session.as_bytes())))
}
fn valid_id(''')
edit('main','fn main() {','''fn main() {
    if std::env::args().nth(1).as_deref()==Some("swrt-scheduler"){
        let mut timer=reboot_schedule::Timer::default();
        loop {timer.tick();std::thread::sleep(std::time::Duration::from_secs(15));}
    }''')
edit('modem','    set_profile(&mut plan, section, apn, pdp);','''    set_profile(&mut plan, section, apn, pdp,&s["qmodem"][section]);
    let row=&s["qmodem"][section];
    if row["manufacturer"]=="quectel" && !row["name"].as_str().is_some_and(|n|n.eq_ignore_ascii_case("rm550v-gl")){
        plan.set("qmodem",section,json!({"force_set_apn":if apn.is_empty(){"0"}else{"1"}}));
    }
    if args.as_object().is_none_or(|o|o.keys().any(|k|!matches!(k.as_str(),"section"|"apn"|"pdp"|"dial_enabled"))){
        return Err(Error::new("invalid_input","不支持的拨号参数。"))
    }
    if let Some(enabled)=args.get("dial_enabled"){
        let on=enabled.as_bool().ok_or_else(||Error::new("invalid_input","拨号开关无效。"))?;
        plan.set("qmodem",section,json!({"enable_dial":if on{"1"}else{"0"}}));
    }''')
edit('config','        || task.modem_attempt.is_some()','        || matches!(scope,Scope::ModemProfile)\n        || task.modem_attempt.is_some()')
edit('config','''        if let Some(attempt) = &task.modem_attempt {
            attempt.start();
        }''','''        if matches!(scope,Scope::ModemProfile) {
            crate::pcat::redial(&task.after,&task.before)?;
        }''')
section('config','            Scope::ModemProfile => {\n                let Some(attempt)', '            _ => return Ok(false),', '''            Scope::ModemProfile => crate::pcat::verify_modem(expected,&self.before)?,
''')
edit('air6_notify','sios_air6_hardware','sios_swrt_notify',2)
edit('air6_notify','sios-air6-notifications','sios-swrt-notifications',2)
edit('air6_notify','pub fn run() -> io::Result<()> {','pub fn swrt_watch(){events::swrt_watch()}\npub fn run() -> io::Result<()> {')
with (work/'src/air6_notify_events.rs').open('a') as f:f.write('\n'+(here/'notify.rs').read_text())
edit('main','let mut timer=reboot_schedule::Timer::default();','std::thread::spawn(air6_notify::swrt_watch);\n        let mut timer=reboot_schedule::Timer::default();')

with (work/'src/pcat.rs').open('a') as f:f.write('\n'+(here/'quota.rs').read_text())
edit('main','"cellular_quota_save" => Err(air6::unsupported()),','"cellular_quota_save" => air6_quota::configure(&args),')
# Use the same directional ledger as quota. The companion only supplies totals.
edit('main','"traffic": system["traffic"]','"traffic": air6_traffic::status()')
edit('main','Some("sample-air6-traffic")','Some("swrt-traffic")')
edit('panel','"subscription":radio["subscription"],"sessionQos":radio["sessionQos"]',
     '"subscription":radio["subscription"],"sessionQos":radio["sessionQos"],"qosState":radio["qosState"]')
edit('panel','"modem":active, "modems":devices, "profile":profile,','"modem":active, "modems":devices, "profile":profile, "quota":crate::air6_quota::status(),')
edit('air6_traffic','''    if !crate::air6::firmware() {
        return Err(io::Error::other("AIR6 firmware only"));
    }''','')
edit('air6_traffic','/run/sios-air6-traffic','/var/run/sios-swrt-traffic',2)
edit('air6_traffic','/etc/sios-air6-traffic','/etc/sios-swrt-traffic')
section('air6_traffic','fn counters()', 'pub(super) fn device_counters', '''fn counters()->Option<Counters>{
    device_counters(&crate::pcat::quota_target()?.0)
}
''')
edit('air6_quota','const INTERFACE: &str = "network.interface.modem5g";','')
edit('air6_quota','/etc/sios-air6-quota','/etc/sios-swrt-quota')
edit('air6_quota','/run/sios-air6-quota-hold','/var/run/sios-swrt-quota-hold')
edit('air6_quota','    save(CONFIG, &parse_limits(args, previous)?, true)','''    let _guard=crate::config::lock()?;
    let expected=parse_limits(args,previous)?;
    if crate::pcat::quota_target().is_none() || status()["usage"]["stale"]!=false {
        return Err(Error::unavailable("蜂窝计量"));
    }
    save(CONFIG, &expected, true)''')
edit('air6_quota','    Ok(status())','''    let actual=status();
    if actual["limits"] != json!(expected) {return Err(Error::unavailable("限额回读"))}
    Ok(actual)''')
section('air6_quota','        call(INTERFACE,','    } else if valid {','''        reconcile_all(hold).unwrap_or("netifd_error")
''')
edit('air6_quota','fn reconcile(interface: &Value, hold: bool)', '''fn reconcile_all(hold:bool)->Option<&'static str>{
    let (_,links)=crate::pcat::quota_target()?;
    if hold {fs::create_dir_all(OWNED).ok()?;}
    let mut state=if hold {"paused"} else {"monitoring"};
    for link in links {
        let object=format!("network.interface.{link}");
        let status=call(&object,"status",json!({})).ok()?;
        let marker=Path::new(OWNED).join(&link);
        let result=reconcile(&object,&marker,&status,hold).ok()?;
        if result=="pausing"{state="pausing"}
    }
    if !hold && Path::new(OWNED).exists(){fs::remove_dir(OWNED).ok()?;}
    Some(state)
}
fn reconcile(object:&str, marker:&Path, interface: &Value, hold: bool)''')
edit('air6_quota','    let owned = Path::new(OWNED).exists();\n    let set_available','    let owned = marker.is_file();\n    let set_available')
edit('air6_quota','            INTERFACE,','            object,')
edit('air6_quota','fs::write(OWNED, b"modem5g\\n")?;', 'fs::write(marker, b"1")?;')
edit('air6_quota','fs::remove_file(OWNED)?;', 'fs::remove_file(marker)?;')

edit('panel','        "lock_status" => json!', '''        "network_mode_status" => json!({"modem":modem()?}),
        "lock_status" => json!''')
edit('panel','        "lock_prepare" | "lock_execute" => {','''        "network_mode_prepare" | "network_mode_execute" => {
            let mode=string(&values,"mode")?;
            let revision=string(&values,"revision")?;
            let execute=method=="network_mode_execute";
            if !matches!(mode,"auto"|"5g"|"4g"|"3g"|"2g")
                || revision.len()!=64 || !revision.bytes().all(|c| c.is_ascii_hexdigit())
                || values.as_object().is_none_or(|m|m.len()!=if execute {4}else{3})
                || !crate::platform::valid_section(modem()?) {
                return Err(Error::new("invalid_input","无效的驻网策略或模组。"));
            }
            let mut body=json!({"modem":modem()?,"mode":mode,"revision":revision});
            if execute {
                body["confirmation"]=json!(string(&values,"confirmation")?);
            }
            body
        }
        "lock_prepare" | "lock_execute" => {''')

# SWRT creates a DHCP IPv4 link with an explicit owner and default route.
# Exclude management subnets, IPv6 companions and unowned DHCP interfaces.
edit('sqm','"qmodem_runtime" if cfg["modem_config"]','"dhcp" if id!="lan" && cfg["defaultroute"]=="1" && cfg["modem_config"].as_str().is_some_and(valid_section)=>Some(Role::Cellular),\n        "qmodem_runtime" if cfg["modem_config"]')
edit('ddns','|| n["modem_config"].as_str().is_some_and(valid_section)','|| n["proto"]!="dhcpv6" && n["defaultroute"]!="0" && n["modem_config"].as_str().is_some_and(valid_section)')
edit("routing","http://{}/sios/","http://{}/")
edit('extra_links/usb_backup','".type" | "sios_managed" | "proto"', '".type" | "sios_managed" | "sios_protocol" | "proto"')
# Keep routing order and membership in one revision, one apply and one rollback.
edit('multiwan/aggregate','"supported":true,"enabled":enabled,"lines":lines',
     '"supported":true,"order_supported":true,"enabled":enabled,"lines":lines')
edit('multiwan/aggregate','    let p = backup_pair(s)?;\n    let old = owned(s)?;', '''    let p = backup_pair(s)?;
    let old = owned(s)?;
    let mut rows = order::lines(s, &p)?;
    let mut plan = Plan::default();
    if let Some(value) = args.get("order") {
        let keys = list(value).ok_or_else(|| invalid("请提交完整的线路顺序。"))?;
        plan = order::ordered_plan(&rows, &keys)?;
        rows.sort_by_key(|row| keys.iter().position(|key| *key == row.key));
    }''')
edit('multiwan/aggregate','    let mut plan = Plan::default();\n    if !enabled {\n        if !active(s) {',
     '''    if !enabled {
        if !active(s) {
            if !plan.changes.is_empty() { return Ok(plan); }''')
edit('multiwan/aggregate','    let rows = order::lines(s, &p)?;\n    let wanted', '    let wanted')
from segments import adapt
shutil.copyfile(here/'usb_uplink.rs',work/'src/extra_links/usb_uplink.rs')
edit('multiwan','mod aggregate;', 'pub(crate) mod aggregate;')
edit('multiwan','fn selected_primary(', """pub(crate) fn usb_peer(s: &Snapshot, live: &Value) -> Result<&'static str> {
    let rows = order::lines(s, &pair(s)?)?;
    rows.iter().find(|row| {
        let state = &live["interfaces"][row.interface];
        row.key != "usb_tether" && state["up"] == true && state["status"] == "online"
    }).map(|row| row.key).ok_or_else(|| Error::new(
        "invalid_input", "请先接通另一条上网线路，等待健康检测通过后再启用 USB 聚合。"
    ))
}
fn selected_primary(""")
for fn in ('active','ready','build'):
    edit('multiwan/aggregate','pub(super) fn '+fn+'(', 'pub(crate) fn '+fn+'(')
edit('extra_links','mod radio;', 'mod usb_uplink;\nmod radio;')
edit('extra_links','(id == WIFI).then_some(preferred)', 'Some(preferred)')
edit('extra_links','let preferred = if kind == "repeater" && on {','''let preferred = if id == USB && on {
        match a.get("policy") {
            None => false,
            Some(v) if v=="direct" => true,
            Some(v) if v=="aggregate" || v=="backup" => false,
            _=>return Err(invalid("线路策略无效。"))
        }
    } else if kind == "repeater" && on {''')
edit('extra_links','iface["device"] = json!(device);','''iface["device"] = json!(device);
        iface["sios_protocol"]=json!(a["protocol"].as_str().unwrap_or("auto"));''')
edit('extra_links','"增加 IPv4 备用上联并允许主 LAN 转发。请检查 USB 上游与客户端上网。"','''if preferred {"优先使用 USB 上联，离线时切换到其他线路。"} else {"接入 USB 上联并允许主 LAN 转发。"}''')
edit('extra_links','let p = build(k, args, s, &choices(k, s))?;', '''let p = if k=="usb_tether" {usb_uplink::plan(args,s,&choices(k,s))?}
      else {build(k, args, s, &choices(k, s))?};''')
edit('extra_links','    if a["network"].get(id).is_none() {','''    if id==USB {
        usb_uplink::check(&a["network"][USB])?;
        if crate::multiwan::aggregate::active(b) || crate::multiwan::aggregate::active(a) {
            crate::multiwan::aggregate::ready(b)?;
        }
    }
    if a["network"].get(id).is_none() {''')
edit('extra_links','crate::multiwan::ready(b)?;', 'if !crate::multiwan::aggregate::active(b) {crate::multiwan::ready(b)?;}')
edit('extra_links','    let Some(row) = s["network"].get(id) else {','''    if id==USB && s.contains_key("mwan3") {
        usb_uplink::check(&s["network"][USB])?;
        crate::multiwan::verify_policy(s)?;
    }
    let Some(row) = s["network"].get(id) else {''')
edit('extra_links','    if k == "repeater" {\n        if let Some(radio)', '''    if k=="usb_tether" {usb_uplink::describe(&mut result,s);}
    if k == "repeater" {
        if let Some(radio)''')
adapt(here,work,edit,section)
# The engine already has a locked dependency graph. Generate the additional
# checksum dependency using cached crates only.
edit_manifest=work/'Cargo.toml'
edit_manifest.write_text(edit_manifest.read_text().replace('[dependencies]','[dependencies]\nsha2 = "=0.10.9"'))
os.environ['SIOS_USB_HOST_BOARD']=json.loads(meta.read_text())['supported_devices'][0]
os.environ['CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER']='rust-lld'
os.environ['CARGO_TARGET_DIR']=str(work.parent/'engine-target')
def cargo(*args):
    subprocess.run(['cargo',*args,'--offline','--features','usb-tether'],cwd=work,check=True)
with (work/'src/sqm.rs').open('a') as f:
    f.write('''
#[test]
fn swrt_qmodem_sqm(){
    let mut cfg=json!({".type":"interface","proto":"dhcp","modem_config":"slot1","defaultroute":"1"});
    assert!(matches!(role("net1",&cfg),Some(Role::Cellular)));
    assert!(role("lan",&cfg).is_none());
    cfg["defaultroute"]=json!("0");
    assert!(role("net1",&cfg).is_none());
}
''')
with (work/'src/modem.rs').open('a') as f:
    f.write('''
#[test]
fn swrt_auto_manual_auto_apn(){
    let mut s:Snapshot=serde_json::from_value(json!({"qmodem":{"slot":{".type":"modem-device","manufacturer":"quectel","name":"RM550V-GL","state":"enabled","enable_dial":"1","pdp_type":"ipv4v6","force_set_apn":"0"}}})).unwrap();
    for apn in ["","private.example",""]{
        let args=json!({"section":"slot","apn":apn,"pdp":"ipv4v6","dial_enabled":true});
        s=profile_plan(&args,&s).unwrap().expected(&s).unwrap();
        let row=&s["qmodem"]["slot"];
        assert_eq!(row["apn"].as_str().unwrap_or(""),apn);
        assert_eq!(row.get("apn").is_none(),apn.is_empty());
        assert_eq!(row["force_set_apn"],if apn.is_empty(){"0"}else{"1"});
        assert_eq!(row["enable_dial"],"1");
    }
}
''')
cargo('test')
if os.environ.get('SIOS_TEST_ENGINE_ONLY')=='1': sys.exit(0)
cargo('build','--locked','--release','--target','aarch64-unknown-linux-musl')
exe=work.parent/'engine-target/aarch64-unknown-linux-musl/release/sios'
(stage/'usr/libexec').mkdir(parents=True,exist_ok=True)
shutil.copy2(exe,stage/'usr/libexec/sios-engine')
