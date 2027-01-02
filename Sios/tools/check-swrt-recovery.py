"""Run installed QModem functions in the target BusyBox ash with fake I/O.
No hardware, live UCI, processes, or SIM identifiers are used as inputs.
"""
from pathlib import Path
import subprocess, sys, tempfile

root, qemu = (Path(s).resolve() for s in sys.argv[1:3])
home=root/'usr/share/qmodem'
source=Path(sys.argv[3]) if len(sys.argv)>3 else home/'modem_dial.sh'
dial=source.read_text()

def part(text,begin,end):
    start=text.index('\n'+begin)
    return text[start:text.index('\n'+end,start)]

script=part(dial,'update_config()','check_ip()')
script+=part(dial,'dial(){','wwan_hang()')
script+=part(dial,'qmi_dial()','at_dial()')
script+=part((home/'generic.sh').read_text(),'get_sim_status()','get_rssi()')
util=(home/'modem_util.sh').read_text()
start=util.index('\nat_get_slot()')
script+=util[start:util.index('\n}',start)+2]
script+=r'''
MODEM_RUNDIR="$PWD/run"
SCRIPT_DIR="$PWD"
modem_config=slot
log_file="$PWD/run/log"
mkdir -p run/slot_dir sys/wwan1 sys/wwan2 tmp hold
: > quectel-CM-M
chmod +x quectel-CM-M
printf '#!/bin/sh\ncat nic\n' >modem_netdev.sh
chmod +x modem_netdev.sh
echo wwan1 > nic
config_load(){ :; }
config_foreach(){ :; }
config_get(){
    local val
    case "$3" in
        name) val="$model";;
        manufacturer) val=quectel;;
        platform) val=qualcomm;;
        at_port) val=/dev/fake;;
        state) val=enabled;;
        use_ubus|enable_dial) val=1;;
        auth|auth2) val=none;;
        pdp_type) val=ipv4v6;;
        metric) val=30;;
        path) val=/fake/slot;;
        apn2) val="$manual2";;
        *) val="$4";;
    esac
    export "$1=$val"
}
uci(){
    [ "$scenario" != uci_error ] || [ "$ticks" -eq 0 ] || return 1
    case "$3" in
        qmodem.slot.sios_nr_measurements) [ "$scenario" = optout ] && echo 0 || return 1;;
        qmodem.slot.name) echo "$model";;
        qmodem.slot.state) echo enabled;;
        qmodem.main.enable_dial|qmodem.slot.enable_dial) echo "$enabled";;
        network.slot.modem_config|network.slotv6.modem_config) echo slot;;
        *) return 1;;
    esac
}
ubus(){
    case "$4" in
        network.interface.slot|network.interface.slotv6)
            case "$health" in
                empty) echo '{"up":false,"available":true,"autostart":true}';;
                ifdown) echo '{"up":false,"available":true,"autostart":false}';;
                unknown) return 1;;
                *) echo '{"up":true,"l3_device":"wwan1","available":true,"autostart":true,"ipv4-address":[{"address":"192.0.2.1"}]}';;
            esac;;
        mwan3) printf '{"interfaces":{"slot":{"up":true,"enabled":true,"running":true,"status":"%s"}}}\n' "$health";;
        *) return 1;;
    esac
}
get_platform_suggest_pdp_index(){ echo 1; }
get_driver(){ echo qmi; }
update_sim_slot(){ at_get_slot; }
cmd_util_quimslot_query(){ [ "$use_ubus_flag" = -u ] && echo "+QUIMSLOT: $slot_input"; }
cmd_dial_cpin_query(){ echo "+CPIN: $sim_input"; }
qmodem_port_owned(){ return 0; }
at(){
    case "$2" in
        'AT+QNWCFG="nr5g_meas_info"')
            echo query >> nr
            case "$scenario" in
                already) echo '+QNWCFG: "nr5g_meas_info",1,640000,1,-90,-10';;
                busy) return 1;;
                invalid) echo '+QNWCFG: "nr5g_meas_info",0'; echo ERROR;;
                *) printf '%s\r\n' "$2" '+QNWCFG: "nr5g_meas_info",0' OK;;
            esac
            return 0;;
        'AT+QNWCFG="nr5g_meas_info",1')
            echo enable >> nr
            [ "$scenario" != timeout ]
            return $?;;
    esac
    if [ "$2" = AT+CIMI ]; then
        case "$card_input" in
            1) echo 460010000000000;;
            2) echo 460000000000000;;
        esac
        return
    fi
    [ "$2" = AT+ICCID ] || return 1
    [ "$QMODEM_COLLECT_TESTCASE" = 0 ] || exit 1
    printf '+ICCID: %018d\n' "$card_input"
}
cmd_dial_cfun_enable(){ [ "$sim_input" = READY ] || exit 86; }
m_debug(){ :; }
set_led(){ :; }
exec_pre_dial(){ :; }
set_if(){ proto=dhcp; echo "$modem_netcard $sim_slot" >>attempts; }
kill(){ [ "$1" = -0 ] && [ "$alive" = 1 ]; }
wwan_hang(){ alive=0; }
quectel-CM-M(){ echo "${QMODEM_RM550_SESSION_APN-manual}" >>chosen; echo "$*" >>args; /bin/sleep 0.1; }
sleep(){
    case "$1" in
        5)
            prep=$((prep+1))
            [ "$prep" -le 12 ] || exit 81
            if [ "$prep" = 1 ]; then sim_input='NOT READY'; elif [ "$prep" = 2 ]; then sim_input='SIM PIN'; else sim_input=READY; fi
            alive=1;;
        10)
            ticks=$((ticks+1))
            [ "$ticks" -le 36 ] || exit 82
            if [ "$scenario" = path_cooldown ]; then
                [ "$ticks" -lt 32 ] || rm -f run/slot_dir/generation
            elif [ "$(wc -l <attempts)" -ge 2 ]; then
                rm -f run/slot_dir/generation
                return
            fi
            case "$scenario" in
                path_*)
                    stamp=$((ticks*10)); echo "$stamp.00 0" > uptime
                    since=1; reason=probe_failed; dev=wwan1; addr=192.0.2.1; success=false; timeout=true
                    case "$scenario" in
                        path_recovered) [ "$ticks" != 9 ] || success=true;;
                        path_old) stamp=$((stamp-32));;
                        path_unknown) timeout=false;;
                        path_wired) dev=eth0;;
                        path_renumber) [ "$ticks" -lt 8 ] || addr=192.0.2.5;;
                        path_switch) [ "$ticks" != 12 ] || echo wwan2 > nic;;
                        path_hold) [ "$ticks" != 12 ] || : > hold/slot;;
                        path_no_route) reason=no_route;;
                        path_interrupted) [ "$ticks" -lt 6 ] || since=55;;
                        path_cooldown) :;;
                    esac
                    printf '{"interfaces":{"slot":{"up":true,"status":"offline","reason":"%s","cell_probe":{"since":%d,"device":"%s","source":"%s","stamp":%d,"timeout":%s,"success":%s}}}}' "$reason" "$since" "$dev" "$addr" "$stamp" "$timeout" "$success" > multiwan.json;;
                same_slot) card_input=2;;
                change|manual) card_input=2; slot_input=2; echo wwan2 >nic;;
                removed) sim_input='NOT INSERTED'; card_input=2; slot_input=2; echo wwan2 >nic;;
                exit) alive=0; echo wwan2 >nic;;
                lost) health=empty;;
                offline) health=offline;;
                paused) : > hold/slot; health=empty;;
                brief) if [ "$ticks" -le 8 ]; then health=empty; else health=online; fi;;
                transient) [ "$ticks" -gt 3 ] && card_input=1 || card_input=2;;
                unknown|ifdown) health=$scenario;;
                disable) enabled=0;;
                flight) : > flight;;
                stale) rm -f run/slot_dir/generation;;
            esac
            if [ "$scenario" != path_cooldown ] && [ "$ticks" -ge 16 ]; then rm -f run/slot_dir/generation; fi;;
    esac
}
model=RM550V-GL
if [ "$scenario" = path_other ]; then model=RM520N-GL; fi
ticks=0 prep=0 alive=1 enabled=1 card_input=1 slot_input=1 health=online sim_input=READY
[ "$scenario" != manual ] || manual2=private.example
dial
wait
[ "$prep" -ge 3 ] || exit 83
echo "$ticks" >ticks
'''
with tempfile.TemporaryDirectory() as td:
    work=Path(td)
    for old,new in [('/sys/class/net/', 'sys/'),('/tmp/sios-multiwan.json','multiwan.json'),('/proc/uptime','uptime'),('/etc/init.d/sios-multiwan','./quectel-CM-M'),('/tmp/cache_', 'tmp/cache_'),
                    ('/var/run/sios-flight-resume','flight'),('/var/run/sios-swrt-quota-hold/','hold/'),
                    ('/usr/bin/quectel-CM-M','./quectel-CM-M'),
                    ('/usr/libexec/qmodem-host-ipv4-owner','./no-owner')]:
        script=script.replace(old,new)
    (work/'check').write_text(script)
    for case in ['path_lost','path_no_route','path_interrupted','path_cooldown','path_other','path_old','path_unknown','path_wired','path_renumber','path_switch','path_hold','path_recovered','healthy','already','busy','invalid','optout','timeout','change','manual','same_slot','removed','exit','lost','offline','paused','brief','transient','unknown','uci_error','ifdown','disable','flight','stale']:
        wd=work/case
        wd.mkdir()
        (wd/'apns.json').symlink_to(home/'apns.json')
        run=subprocess.run([qemu,'-L',root,root/'bin/busybox','ash',work/'check'],
            cwd=wd,env={'PATH':'/usr/bin:/bin','scenario':case},timeout=30,capture_output=True,text=True)
        assert run.returncode==0,(case,run.returncode,run.stderr[:180])
        if 'rm550_nr_measurements()' in dial:
            ops=(wd/'nr').read_text().splitlines() if (wd/'nr').exists() else []
            if case in ('healthy','timeout'): assert ops==['query','enable'],(case,ops)
            if case in ('already','busy','invalid'): assert ops==['query'],(case,ops)
            if case in ('flight','disable','stale','optout','paused'): assert not ops,(case,ops)
        calls=(wd/'attempts').read_text().splitlines()
        args=(wd/'args').read_text().splitlines()
        expected=['wwan1 1']
        if case in ('change','manual','removed'):expected.append('wwan2 2')
        if case=='same_slot':expected.append('wwan1 1')
        if case=='exit':expected.append('wwan2 1')
        if case=='offline':
            assert 'call mwan3 status' not in dial and calls==['wwan1 1'],calls
        if case=='path_cooldown':
            expected.append('wwan1 1')
            assert int((wd/'ticks').read_text())==32,case
        if case in ('lost','path_lost','path_other'):
            expected.append('wwan1 1')
            assert int((wd/'ticks').read_text())==13,case
        assert calls==expected and len(calls)==len(args),(case,calls,len(args))
        selected=(wd/'chosen').read_text().splitlines()
        if case=='path_other':
            assert selected==['manual','manual'],selected
            print('PASS ARM64 ash',case)
            continue
        assert selected[0]=='3gnet',case
        if len(calls)>1:
            assert selected[1]==('manual' if case=='manual' else 'cmnet' if case in ('removed','change','same_slot') else '3gnet'),case
        for idx,line in enumerate(args):
            assert ('-s private.example' in line)==(case=='manual' and idx==1),case
            assert '-F' not in line and '-i '+calls[idx].split()[0] in line,case
        print('PASS ARM64 ash',case)
