#!/usr/bin/env bash
# Exercise the actual native rules with 1000 independent IPv4 flows, offline.
set -euo pipefail
engine=$(realpath "${1:?pass the generated transaction engine directory}")
tmp=$(mktemp -d)
trap 'rm -f "$tmp/agg" "$tmp/backup"; rmdir "$tmp"' EXIT
rules=$(cd "$engine" && cargo test --locked emit_proxy_policy -- --ignored --nocapture)
for mode in AGG NFT; do
    output=agg
    if [ "$mode" = NFT ]; then output=backup; fi
    printf '%s\n' "$rules" | sed -n "/^START_$mode$/,/^END_$mode$/p" | sed '1d;$d' > "$tmp/$output"
    test -s "$tmp/$output"
done
unshare -Urn bash -es "$tmp" <<'NS'
set -euo pipefail
ip link set lo up
ip link add wan0 type dummy
ip link set wan0 up
ip addr add 192.0.2.1/24 dev wan0
ip route add default dev wan0
nft -f "$1/backup"
nft -f "$1/agg"
nft 'add table inet verify'
nft 'add chain inet verify out {type filter hook output priority -140; policy accept;}'
for mark in 0xa10000 0xa20000; do
    nft "add rule inet verify out udp dport 20999 meta mark $mark counter"
done
python3 - <<'PY'
import socket
for i in range(1000):
    with socket.socket(socket.AF_INET,socket.SOCK_DGRAM) as client:
        client.bind(('192.0.2.1',30000+i))
        assert client.sendto(b'1',('198.51.100.1',20999))==1
PY
nft list chain inet verify out | awk '/counter packets/{for(i=1;i<=NF;i++) if ($i=="packets"){v=$(i+1);n++;p+=v;print "path",n,"packets",v;if(v<350||v>650)bad=1}}END{exit bad||n!=2||p!=1000}'
NS
