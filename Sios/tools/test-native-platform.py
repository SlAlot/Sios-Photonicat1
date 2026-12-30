"""Offline regression for owned RFS state. No host sysctl or gateway writes."""
import tempfile, subprocess
from pathlib import Path
here=Path(__file__).resolve().parents[1]/'adapters/native-platform'
with tempfile.TemporaryDirectory() as tmp:
    d=Path(tmp)
    cmd=(here/'steering').read_text().split("trap 'release")[0]
    for path in ('/var/run','/sys/class/net','/proc/sys/net/core'):
        (d/path[1:]).mkdir(parents=True)
        cmd=cmd.replace(path,tmp+path)
    subprocess.run(['sh','-ec',cmd+'''
uci(){ if [ "$2" = get ];then echo "$manual";else echo "$config";fi; }
config=default
pidof(){ [ "$running" = yes ]; }
a=$base/sys/class/net/eth0/queues/rx-0
b=$base/sys/class/net/lan1/queues/rx-0
usb=$base/sys/class/net/eth8
child=$base/sys/class/net/wwan9
mkdir -p "$a" "$b" "$base/platform/usb4/4-1"
ln -s "$base/platform" "$a/../../device"
ln -s "$base/platform" "$b/../../device"
for dev in "$usb" "$child";do
    mkdir -p "$dev/queues/rx-0"
    echo 9 > "$dev/ifindex"
    echo 0 > "$dev/queues/rx-0/rps_flow_cnt"
done
ln -s "$base/platform/usb4/4-1" "$usb/device"
echo 3 > "$a/../../ifindex";echo 4 > "$b/../../ifindex"
echo 0 > "$global";echo 0 > "$a/rps_flow_cnt";echo 128 > "$b/rps_flow_cnt"
running=yes
step;step
test "$(cat "$usb/queues/rx-0/rps_flow_cnt")" = 0
test "$(cat "$child/queues/rx-0/rps_flow_cnt")" = 0
test "$(cat "$global")" = 8192
test "$(cat "$a/rps_flow_cnt")" = 512
test "$(cat "$b/rps_flow_cnt")" = 128
running=no
step
test "$(cat "$global")" = 0
test "$(cat "$a/rps_flow_cnt")" = 0
# Do not take ownership back after observing an administrator change.
running=yes;step
echo 0 > "$a/rps_flow_cnt";echo 4096 > "$global";step
test "$(cat "$a/rps_flow_cnt")" = 0
echo 512 > "$a/rps_flow_cnt";echo 8192 > "$global";step
running=no;step
test "$(cat "$a/rps_flow_cnt")" = 512
test "$(cat "$global")" = 8192
echo 0 > "$a/rps_flow_cnt"
echo 4096 > "$global"
running=yes;step
echo 64 > "$a/rps_flow_cnt"
running=no;step
test "$(cat "$global")" = 4096
test "$(cat "$a/rps_flow_cnt")" = 64
echo 0 > "$a/rps_flow_cnt"
running=yes;step
echo 5 > "$a/../../ifindex"
running=no;step
test "$(cat "$a/rps_flow_cnt")" = 512
echo 0 > "$a/rps_flow_cnt"
running=yes;config=".packet_steering='0'";step
test "$(cat "$a/rps_flow_cnt")" = 0
config=default;echo 0 > "$global";step
manual=512;config=".steering_flows='512'";step
running=no;manual=;config=default;step
test "$(cat "$a/rps_flow_cnt")" = 512
test "$(cat "$global")" = 8192
'''],env={'base':tmp,'PATH':'/usr/bin:/bin'},check=True)
print('RFS idle, active, reuse and restore passed')
