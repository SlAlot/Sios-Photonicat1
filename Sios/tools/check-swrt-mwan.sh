#!/usr/bin/env bash
# Test the extracted MWAN3 policy builder in a fresh, loopback-only namespace.
set -eo pipefail
root=$(realpath "${1:?pass extracted SWRT root}")
unshare -Urn bash -es "$root" <<'NS'
set -eo pipefail
ip link set lo up
MWAN3_STATUS_IPTABLES_LOG_DIR=$(mktemp -d)
trap 'rm -f "$MWAN3_STATUS_IPTABLES_LOG_DIR"/iptables-set_policy-{wired,cell}.dump; rmdir "$MWAN3_STATUS_IPTABLES_LOG_DIR"' EXIT
source <(sed -n '/^mwan3_id2mask()/,/^}/p' "$1/lib/mwan3/common.sh")
source <(sed -n '/^mwan3_push_update()/,/^}/p; /^mwan3_set_policy()/,/^}/p' "$1/lib/mwan3/mwan3.sh")
DEFAULT_LOWEST_METRIC=256
lowest_metric_v4=256
MMX_MASK=0x3F00
policy=sios_aggregate
IPT4="iptables-nft -t mangle -w"
IPT4R="iptables-nft-restore -T mangle -w -n"
LOG(){ echo "$*" >&2; exit 1; }
config_get(){
    case "$2.$3" in
        wired.interface) iface=wan;;
        cell.interface) iface=6_1;;
        *) printf -v "$1" '%s' "$4";;
    esac
}
network_get_device(){ device=lo; }
mwan3_get_iface_id(){ if [[ $2 == wan ]];then id=1;else id=3;fi; }
mwan3_get_iface_hotplug_state(){ echo online; }
$IPT4 -N mwan3_policy_sios_aggregate
$IPT4 -N mwan3_rules
$IPT4 -A mwan3_rules -j mwan3_policy_sios_aggregate
$IPT4 -A OUTPUT -p udp --dport 20999 -j mwan3_rules
mwan3_set_policy wired
mwan3_set_policy cell
$IPT4 -S mwan3_policy_sios_aggregate
python3 - <<'PY'
import socket
with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as peer:
    peer.bind(('127.0.0.1',20999))
    peer.settimeout(1)
    for i in range(1000):
        with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as client:
            client.sendto(b'1',peer.getsockname())
            assert peer.recv(1)==b'1'
PY
$IPT4 -L mwan3_policy_sios_aggregate -vxn |awk '$3=="MARK"{n++;p+=$1;print "rule",n,"packets",$1;if ($1<350||$1>650) bad=1}END{exit bad||n!=2||p!=1000}'
NS
