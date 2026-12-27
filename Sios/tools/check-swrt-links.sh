#!/bin/bash
# Run only against a disposable copy of the generated transaction engine.
set -eu
root=$(realpath "$1")
export SWRT_LINK_FIXTURE=$(realpath "$2")
src=$(realpath "$3")
export SIOS_USB_HOST_BOARD=$(cat "$4"|jq -r '.supported_devices[0]')
test -f "$src/pcat.rs"
test ! -e "$src/test_links.rs"
export SWRT_WIFI_FIXTURE=$(mktemp)
tmp=$(mktemp -d)
trap 'rm -f "$SWRT_WIFI_FIXTURE"; rm -rf -- "$tmp"' EXIT
# Boot with simulated AP capabilities and the image's ARM64 UCI parser.
export R="$root" Q="${QEMU_AARCH64:-qemu-aarch64-static}" F="$tmp/fixture"
mkdir -p "$F/etc/config" "$F/sys/class/ieee80211/phy0" "$F/sys/class/ieee80211/phy1"
cp "$R/etc/config/wireless" "$F/etc/config/"
cmp "$R/usr/share/sios/wireless.factory" "$F/etc/config/wireless"
board=$("$Q" -L "$R" "$R/sbin/uci" -c "$F/etc/config" get 'wireless.@wifi-device[0].path')
jq -n --arg board "$board" '{wlan:{phy1:{path:$board},phy0:{path:"bus/test.pcie/slot"}}}' >"$F/etc/board.json"
cat >"$F/boot" <<'MOCK'
uci() {
 if [ "$1" = -c ];then "$Q" -L "$R" "$R/sbin/uci" "$@"
 else "$Q" -L "$R" "$R/sbin/uci" -c "$F/etc/config" "$@";fi
}
iw() {
 if [ "$1" = reg ];then test "$3" = CN;return;fi
 printf ' * AP\nBand 1:\nHT20/HT40\n * 2412.0 MHz [1]\nBand 2:\nHT20/HT40\nVHT Capabilities (0x123):\n'
 if [ "$2" = phy0 ];then echo 'HE Iftypes: AP';fi
 for n in 36 40 44 48;do echo " * $((5000+n*5)).0 MHz [$n]";done
}
logger(){ echo "$@"; }
MOCK
sed -e "s@/etc/config/wireless@$F/etc/config/wireless@g;s@/usr/share/sios/@$R/usr/share/sios/@g;s@/etc/board.json@$F/etc/board.json@g;s@/sys/class/ieee80211/@$F/sys/class/ieee80211/@g" "$R/usr/libexec/sios-wifi-factory" >>"$F/boot"
sh "$F/boot"
grep -q HE80 "$F/etc/config/wireless"
sha256sum "$F/etc/config/wireless" >"$F/first.sha"
sh "$F/boot"
sha256sum -c "$F/first.sha"
python3 - "$F" <<'PY'
import sys,os,shlex,json
from pathlib import Path
s={}
for l in (Path(sys.argv[1])/'etc/config/wireless').read_text().splitlines():
    if not l.strip():continue
    typ,k,val=shlex.split(l)
    if typ=='config':
        row=s[val]={'.type':k}
    elif k in ['mode','network','band','device','disabled','htmode']:row[k]=val
Path(os.environ['SWRT_WIFI_FIXTURE']).write_text(json.dumps(s))
PY
cp -r "$src" "$tmp/src"
cp "$src/../Cargo.toml" "$src/../Cargo.lock" "$tmp/"
cat >>"$tmp/src/multiwan.rs" <<'RS'

#[cfg(test)]
pub fn verify_swrt_test_usb(s:&Snapshot){
    let rows=order::lines(s,&pair(s).unwrap()).unwrap();
    let reordered=requested(&json!({"order":["usb_tether","cellular","wired"]}),&rows).unwrap().expected(s).unwrap();
    assert_eq!(primary(&reordered).unwrap(),"usb_tether");
    let live=json!({"interfaces":{"wan":{"up":false,"status":"offline"},"6_1":{"up":true,"status":"online"},"sios_usb":{"up":true,"status":"online"}}});
    let agg=aggregate::build(&json!({"enabled":true,"lines":["cellular","usb_tether"]}),&reordered,Some(&live)).unwrap().expected(&reordered).unwrap();
    let off=aggregate::build(&json!({"enabled":false}),&agg,Some(&live)).unwrap().expected(&agg).unwrap();
    // Save backup order and aggregation atomically, including edits while active.
    let keys=json!(["cellular","wired","usb_tether"]);
    let combined=json!({"enabled":true,"lines":["cellular","usb_tether"],"order":keys});
    let sorted=aggregate::build(&combined,s,Some(&live)).unwrap().expected(s).unwrap();
    let edited=aggregate::build(&combined,&agg,Some(&live)).unwrap().expected(&agg).unwrap();
    assert_eq!(sorted,edited);
    assert_eq!(sorted["network"],s["network"]);
    assert_eq!(sorted["mwan3"]["sios_agg_wan"]["metric"],"3");
    for id in ["sios_agg_cell","sios_agg_usb"] {assert_eq!(sorted["mwan3"][id]["metric"],"1");}
    let restored=aggregate::build(&json!({"enabled":false}),&sorted,None).unwrap().expected(&sorted).unwrap();
    assert_eq!(primary(&restored).unwrap(),"cellular");
    assert_eq!(restored,aggregate::build(&json!({"enabled":false,"order":keys}),s,None).unwrap().expected(s).unwrap());
    for bad in [json!(null),json!(["wired"]),json!(["wired","wired","cellular"]),json!(["cellular","fake","wired"])] {
        let mut invalid=combined.clone();
        invalid["order"]=bad;
        assert!(aggregate::build(&invalid,s,Some(&live)).is_err());
    }
    assert!(aggregate::build(&combined,s,Some(&json!({}))).is_err());
    assert_eq!(off,reordered);
}
RS
cat >>"$tmp/src/extra_links.rs"  <<'RS'

#[test]
fn swrt_usb_lan_fixture() {
    let mut s:Snapshot=serde_json::from_str(&std::fs::read_to_string(std::env::var("SWRT_LINK_FIXTURE").unwrap()).unwrap()).unwrap();
    s.insert("firewall".into(),json!({"zone":{".type":"zone","name":"wan","input":"REJECT","forward":"DROP","masq":"1","network":["wan","wan6","6_1","6_1v6"]},"lanwan":{".type":"forwarding","src":"lan","dest":"wan"}}));
    let choices=vec!["st0123abcd".to_owned()];
    let request=|policy:&str|json!({"enabled":true,"policy":policy,"protocol":"auto"});
    let apply=|base:&Snapshot,policy:&str|usb_uplink::plan(&request(policy),base,&choices).unwrap().expected(base).unwrap();
    assert!(usb_uplink::plan(&request("direct"),&s,&[]).is_err());
    assert!(usb_uplink::plan(&request("unknown"),&s,&choices).is_err());
    assert!(usb_uplink::plan(&request("backup"),&s,&[choices[0].clone(),"st0123abce".into()]).is_err());
    let direct=apply(&s,"direct");
    assert_eq!(crate::multiwan::primary(&direct).unwrap(),"usb_tether");
    let backup=apply(&direct,"backup");
    assert_ne!(crate::multiwan::primary(&backup).unwrap(),"usb_tether");
    let join=|base:&Snapshot,live:&Value|usb_uplink::plan_with_status(&request("aggregate"),base,&choices,live).and_then(|p|p.expected(base));
    let mut live=json!({"interfaces":{"wan":{"status":"disabled","up":false},"6_1":{"status":"online","up":true}}});
    let agg=join(&backup,&live).unwrap();
    assert_eq!(agg["mwan3"]["sios_agg_cell"]["metric"],"1");
    assert_ne!(agg["mwan3"]["sios_agg_wan"]["metric"],"1");
    for key in ["6_1","6_1v6"] {assert_eq!(agg["network"][key],s["network"][key]);}
    assert_eq!(join(&s,&live).unwrap()["mwan3"]["sios_agg_cell"]["metric"],"1");
    live["interfaces"]["6_1"]["status"]=json!("offline");
    assert!(join(&s,&live).is_err());
    assert!(join(&s,&Value::Null).is_err());
    live["interfaces"]["wan"]=json!({"status":"online","up":true});
    live["interfaces"]["6_1"]["status"]=json!("online");
    assert_eq!(join(&s,&live).unwrap()["mwan3"]["sios_agg_wan"]["metric"],"1");
    live["interfaces"]["wan"]["up"]=json!(false);
    assert_eq!(join(&s,&live).unwrap()["mwan3"]["sios_agg_cell"]["metric"],"1");
    assert_eq!(agg["mwan3"]["sios_agg_usb"]["metric"],"1");
    assert_eq!(apply(&agg,"backup"),backup);
    let off=usb_uplink::plan(&json!({"enabled":false}),&agg,&[]).unwrap().expected(&agg).unwrap();
    assert!(off["network"].get("sios_usb").is_none());
    assert_eq!(off["mwan3"]["default_v4"]["use_policy"],s["mwan3"]["default_v4"]["use_policy"]);
    let u=build("usb_tether",&json!({"enabled":true,"device":"st0123abcd"}),&s,&choices).unwrap().expected(&s).unwrap();
    assert_eq!(u["network"]["sios_usb"]["metric"],"241");
    assert!(crate::multiwan::primary(&u).is_ok());
    crate::multiwan::verify_swrt_test_usb(&u);
    assert!(owned_member(&u,&json!("swrt_sios_usb_m")));
    let back=build("usb_tether",&json!({"enabled":false}),&u,&choices).unwrap().expected(&u).unwrap();
    assert_eq!(back,s);
    let w:Value=serde_json::from_str(&std::fs::read_to_string(std::env::var("SWRT_WIFI_FIXTURE").unwrap()).unwrap()).unwrap();
    let aps=crate::wireless::aps(&w).unwrap();
    assert_eq!(aps.len(),2);
    for b in ["2g","5g"]{
        assert!(aps.iter().any(|ap|w[w[*ap]["device"].as_str().unwrap()]["band"]==b && crate::wireless::enabled(&w,&w[*ap])==Some(true)));
    }
}
RS
cargo test --locked --offline --features usb-tether --manifest-path "$tmp/Cargo.toml" swrt_
