#!/usr/bin/env bash
# Exercise the actual native rules with 1000 independent IPv4 flows, offline.
set -euo pipefail
engine=$(realpath "${1:?pass the generated transaction engine directory}")
tmp=$(mktemp -d)
trap 'rm -f "$tmp/primary" "$tmp/agg" "$tmp/backup"; rmdir "$tmp"' EXIT
rules=$(cd "$engine" && cargo test --locked emit_proxy_policy -- --ignored --nocapture)
for mode in AGG NFT PRIMARY; do
    output=agg
    if [ "$mode" = PRIMARY ]; then output=primary; fi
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
# Check actual nft marks after policy changes, using independent connections.
nft 'add chain inet verify before { type filter hook output priority -151; policy accept; }'
nft 'add rule inet verify before udp dport 21003 ct mark set 0x00340000'
nft 'add rule inet verify before udp dport 21004 meta mark set 0x51'
nft 'add rule inet verify before udp dport 21005 ct mark set 0x40000001'
nft 'add rule inet verify before udp dport 21006 ct mark set 0xa20000'
nft 'add rule inet verify before udp dport 21007 ct mark set 0xa10000'
nft 'add rule inet verify before udp dport 21008 meta mark set 0x51 ct mark set 0xa10000'
nft 'add rule inet verify out udp dport 21006 meta mark 0xa20000 ct mark 0xa20000 counter'
nft 'add rule inet verify out udp dport 21007 meta mark 0xa20000 ct mark 0xa20000 counter'
nft 'add rule inet verify out udp dport 21008 meta mark 0x51 ct mark 0xa10000 counter'
for pair in 21000:0xa10000 21001:0xa20000 21002:0xa10000;do
    nft "add rule inet verify out udp dport ${pair%:*} meta mark ${pair#*:} counter"
done
nft 'add rule inet verify out udp dport 21003 meta mark 0 ct mark 0x00340000 counter'
nft 'add rule inet verify out udp dport 21004 meta mark 0x51 ct mark 0 counter'
nft 'add rule inet verify out udp dport 21005 meta mark 0 ct mark 0x40000001 counter'
send(){ python3 -c 'import socket,sys;socket.socket(socket.AF_INET,socket.SOCK_DGRAM).sendto(b"x",("198.51.100.1",int(sys.argv[1])))' "$1"; }
send 21003;send 21004;send 21005;send 21006;send 21008
nft -f "$1/primary";send 21000
nft -f "$1/backup";send 21001;send 21007
nft -f "$1/primary";send 21002
nft list chain inet verify out | awk '/dport 2100[0-8] .*counter packets 1 bytes/{n++}END{exit n!=9}'
echo 'PASS primary, backup, restored primary and sticky path, lost path and four proxy mark cases'
NS
