#!/usr/bin/env bash
# Compile only pinned client modules against the checked SWRT target libraries.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
archives=$(realpath -e "$1")
base=$(realpath -e "$2")
work=$(realpath -m "$3")
mkdir "$work"
cd "$work"
(cd "$archives"; sha256sum -c "$here/clients.sha256")
while read -r digest name; do
    dir=${name%%[-.]*}
    mkdir "$dir"
    tar xf "$archives/$name" --strip-components=1 -C "$dir"
done < "$here/clients.sha256"
source "$here/swrt-platform/kenv"
sdk=$(echo "$STAGING_DIR"/target-aarch64_*)
host=$STAGING_DIR/hostpkg
out=$work/payload
mkdir -p "$out"/{etc/{hotplug.d/net,init.d,seccomp},usr/{sbin,lib/ucode,share/ufp,share/ucode/cli/modules}}
cp "$base/etc/openwrt_release" "$out/etc/"
includes=(-I. -Iubus -Iudebug -Iucode/include -I"$sdk/usr/include")
cc=("${CROSS_COMPILE}gcc" -Os -s -fstack-protector-strong -D_FORTIFY_SOURCE=2 -Wl,-z,now,-z,relro,--as-needed -Wl,-rpath-link,"$base/lib:$base/usr/lib" "${includes[@]}")
# Firmware libraries lack ELF section headers. Rebuild link inputs only,
# using pinned headers and ABI versions. Do not ship replacement libraries.
boxabi=$(sed -n 's/^PKG_ABI_VERSION:=//p' source/package/libs/libubox/Makefile)
busabi=$(sed -n 's/^PKG_ABI_VERSION:=//p' source/package/system/ubus/Makefile)
box=("./libubox.so.$boxabi")
bus=("./libubus.so.$busabi")
test -f "$base/lib/libubox.so.$boxabi"
test -f "$base/lib/libubus.so.$busabi"
dll(){ local name=$1; shift; "${cc[@]}" -fPIC -shared -o "$name" -Wl,-soname,"$name" "$@"; }
dll "libubox.so.$boxabi" libubox/{avl,avl-cmp,blob,blobmsg,uloop,usock,ustream,ustream-fd,vlist,utils,safe_list,runqueue,md5,kvlist,ulog,base64,udebug,udebug-remote}.c
dll "libubus.so.$busabi" '-DUBUS_UNIX_SOCKET="/var/run/ubus/ubus.sock"' -DUBUS_MAX_MSGLEN=1048576 ubus/libubus*.c "${box[@]}"
dll "libblobmsg_json.so.$boxabi" libubox/blobmsg_json.c -I"$sdk/usr/include/json-c" "${box[@]}" -L"$sdk/usr/lib" -ljson-c
dll libudebug.so udebug/{lib,lib-pcap}.c "${box[@]}" "${bus[@]}"
dhcp=packages/net/udhcpsnoop
"${cc[@]}" -o "$out/usr/sbin/udhcpsnoop" "$dhcp"/src/{main,ubus,dev,dhcp,cache}.c "${bus[@]}" "${box[@]}"
"${cc[@]}" -o "$out/usr/sbin/umdns" umdns/{main,dns,announce,cache,service,util,ubus,interface}.c "${bus[@]}" "${box[@]}" "./libblobmsg_json.so.$boxabi" ./libudebug.so -L"$sdk/usr/lib" -ljson-c -lresolv
"${cc[@]}" -shared -fPIC -D_GNU_SOURCE -o "$out/usr/lib/ucode/uht.so" ufp/src/{ucode,uht,xxhash32}.c "${box[@]}"
"${cc[@]}" -shared -fPIC -D_GNU_SOURCE -o "$out/usr/lib/ucode/struct.so" ucode/lib/struct.c -lm
cp -R source/package/network/services/unetmsg/files/* packages/utils/ufp/files/* "$out/"
cp "$dhcp/files/dhcpsnoop.init" "$out/etc/init.d/dhcpsnoop"
cp "$dhcp/files/dhcpsnoop.hotplug" "$out/etc/hotplug.d/net/10-dhcpsnoop"
mdns=source/package/network/services/umdns/files
cp "$mdns/umdns.init" "$out/etc/init.d/umdns"
cp "$mdns/umdns.json" "$out/etc/seccomp/"
cp "$mdns/mdns.uc" "$out/usr/share/ucode/cli/modules/"
cp ufp/ufpd "$out/usr/sbin/"
cp ufp/plugins/* "$out/usr/share/ufp/"
LD_LIBRARY_PATH="$host/lib:$STAGING_DIR/host/lib" "$host/bin/ucode" ufp/scripts/convert-devices.uc "$out/usr/share/ufp/devices.bin" ufp/data/*.json
test -s "$out/usr/share/ufp/devices.bin"
echo "SIOS_CLIENT_ROOT=$out"
