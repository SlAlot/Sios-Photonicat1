"""Only use on an isolated copy of the generic 1.1.5 engine."""
from pathlib import Path
import shutil

def install(src):
    def edit(module,old,new):
        p=src/(module+'.rs')
        data=p.read_text()
        if data.count(old)!=1:
            raise ValueError('Review native LAN integration: '+module+' '+old[:44])
        p.write_text(data.replace(old,new))
    edit('clients/fingerprints','fn read_ufp(now: u64) -> UfpCache {',
         'fn read_ufp(now: u64) -> UfpCache {\n    if !Path::new("/usr/sbin/ufpd").is_file(){return UfpCache::default()}')
    edit('clients/names','    super::fingerprints::sample_cached(Path::new("/var/run/sios-client-mdns.json"),',
         '    if !Path::new("/usr/sbin/umdns").is_file(){return HashMap::new()}\n    super::fingerprints::sample_cached(Path::new("/var/run/sios-client-mdns.json"),')
    edit('main','"devices": clients::observed(lan, lan_bridge)', '"devices": native_clients.as_ref().map(|v|v["devices"].clone()).unwrap_or_else(|_|json!([]))')
    edit('main','let lan_bridge = wan','let native_clients = air6::lan_clients();\n    let _lan_bridge = wan')
    edit('main','"stale": lan["stale"], "wireless": wireless','"stale": native_clients.is_err(), "wireless": wireless')
    edit('main','"overview" if args["clients_only"] == "1" && air6::firmware() => air6::lan_clients(),',
         '"overview" if args["clients_only"] == "1" => Ok(json!({"lan":air6::lan_clients()?})),')
    edit('air6','for (section, band) in ap_interfaces() {\n            let reply', '''for (section, band) in ap_interfaces() {
            if !bridge.is_some_and(|lan|fs::read_link(format!("/sys/class/net/{section}/master")).is_ok_and(|p|p.ends_with(lan))) {continue;}
            let reply''')
    edit('air6','clients::observed(\n        &json!({"devices":rows.', 'clients::native_observed(\n        &json!({"devices":rows.')
    p=src/'air6.rs'
    text=p.read_text()
    start=text.index('    if !uses_mac80211()',text.index('pub(crate) fn ap_interfaces()'))
    end=text.index('    let status = call("network.wireless"',start)
    if 'return RADIOS' not in text[start:end] or end-start>220:
        raise ValueError('Review wireless enumeration')
    p.write_text(text[:start]+text[end:])
    p=src/'clients.rs'
    text=p.read_text()
    start=text.index('pub fn observed(')
    end=text.index('\n#[cfg(test)]',start)
    part=text[start:end]
    if part.count('crate::air6::firmware()')!=7:raise ValueError('Review LAN capability guards')
    part=part.replace('crate::air6::firmware()','native').replace('let usb = if native {','let usb = if crate::air6::firmware() {')
    part=part.replace('native && bridge == Some("br-lan")','native && bridge.is_some_and(|s| !s.is_empty())').replace('names::dhcpv6_names("br-lan", now)','names::dhcpv6_names(bridge.unwrap_or_default(), now)')
    part=part.replace('pub fn observed(lan:', '''pub fn observed(lan:&Value,bridge:Option<&str>)->Value {
    resolve(lan,bridge,crate::air6::firmware())
}
pub fn native_observed(lan:&Value,bridge:Option<&str>)->Value {
    resolve(lan,bridge,true)
}
fn resolve(lan:''').replace('fn resolve(lan: &Value, bridge: Option<&str>)','fn resolve(lan: &Value, bridge: Option<&str>,native:bool)')
    p.write_text(text[:start]+part+text[end:])
    edit('routing','crate::air6::firmware() && v == "script-on-renewal"','v == "script-on-renewal"')
    edit('routing','if !crate::air6::firmware()\n                    || entry.file_name()', 'if entry.file_name()')

def stage(out):
    for rel in ('etc/hotplug.d/dhcp/95-sios-client-platform','etc/uci-defaults/zz-sios-client-fingerprints'):
        dst=out/rel
        dst.parent.mkdir(parents=True,exist_ok=True)
        shutil.copyfile(Path(__file__).with_name(dst.name),dst)
        dst.chmod(0o755)
