"""Changes for SWRT 2.3's QModem. Reject drift of the pinned upstream scripts."""
def once(s,old,new):
    assert s.count(old)==1,old[:75]
    return s.replace(old,new)
def network(s):
    # Do not call rc_procd again from start_service. That loses the surrounding
    # service JSON. Late scanner events use the independent reload path.
    s=once(s,'    mkdir -p $MODEM_RUNDIR\n    update_modem', '''    mkdir -p "$MODEM_RUNDIR"
    config_load qmodem
    config_get g_enabled main enable_dial
    [ "$g_enabled" = 1 ] || return 0
    config_foreach _boot_modem modem-device''')
    i=s.index('_update_modem()')
    j=s.index('    procd_open_instance "modem_$1"',i)
    s=s[:i]+'''_wanted()
{
    [ "$force_stop" != 1 ] && [ "$g_enabled" = 1 ] || return 1
    /usr/libexec/sios-rm550-init "$1" || return 2
    [ "$(uci -q get "qmodem.$1.state")" = enabled ] &&
        [ "$(uci -q get "qmodem.$1.enable_dial")" = 1 ] || return 1
}

_boot_modem()
{
    _wanted "$1" || return 0
    _dial "$1"
}

_update_modem()
{
    local target=1 current_status data
    _wanted "$1" || { [ "$?" = 1 ] || return 1; target=0; }
    data=$(ubus call service list '{"name":"qmodem_network"}') || return 1
    current_status=$(printf '%s' "$data" | jq -er --arg inst "modem_$1" '
        select(type=="object") | .qmodem_network.instances[$inst] |
        if .running == true then 1 elif . == null then 0 else 2 end') || return 1
    if [ "$target" = 1 ]; then
        [ "$current_status" = 1 ] || dial "$1"
    elif [ "$current_status" != 0 ]; then
        hang "$1"
    fi
}

_dial()
{
    qmodem_valid_instance "$1" || return 2
    mkdir -p "$MODEM_RUNDIR/${1}_dir" || return 1
'''+s[j:]
    # rpcd can request a dial independently of boot or reload.
    s=once(s,'\trc_procd _dial $1','''    /usr/libexec/sios-rm550-init "$1" || return 1
    [ "$(uci -q get qmodem.main.enable_dial)" = 1 ] &&
        [ "$(uci -q get "qmodem.$1.enable_dial")" = 1 ] &&
        [ "$(uci -q get "qmodem.$1.state")" = enabled ] || return 1
    rc_procd _dial "$1"''')
    return s

def dial(s):
    # Reuse the existing atomic runtime record. Do not issue another bus call.
    s=once(s,'--arg generation "$QMODEM_GENERATION"','--arg generation "$QMODEM_GENERATION" --arg device "$set_modem_netcard"')
    s=once(s,'{driver:$driver,ipv4_owner:$owner,generation:$generation}',
           '{driver:$driver,ipv4_owner:$owner,generation:$generation} + (if $device=="" then {} else {data_device:$device} end)')
    s=once(s,'    #check if exist\n    proto="dhcp"','''    if [ "$driver" = qmi ] && ! /usr/libexec/sios-rm550-raw "$modem_config" "$modem_netcard"; then
        qmodem_config_unlock
        return 1
    fi
    proto="dhcp"''')
    s=s.replace('m_debug "dialing: $cmd_line"','m_debug "starting data call"')
    # A stale force flag must never force an empty APN into the modem.
    s=once(s,'[ "$force_set_apn" == "1" ] && cmd_line="$cmd_line -F"',
           '[ -n "$apn" ] && [ "$force_set_apn" = 1 ] && cmd_line="$cmd_line -F"')
    # IPv6-only must not point at a nonexistent IPv4 parent. Reconcile both
    # protocols even if the old IPv4 interface happened to match.
    s=once(s,'if [ -n "$interface" ] && [ "$(uci -q get network.$interface_name.proto)" != "$proto" ]; then','if [ "$env4" = 1 ] && [ -n "$interface" ] && [ "$(uci -q get network.$interface_name.proto)" != "$proto" ]; then')
    i=s.index('    origin_netcard=',s.index('set_if()'))
    j=s.index('    [ "$bridge_qmodem_dirty"',i)
    s=s[:i]+'''    sync_link() {
        local key="$1" device="$2" protocol="$3" opt val
        [ "$(uci -q get "network.$key.modem_config")" = "$modem_config" ] || return 1
        for opt in ifname device proto metric; do
            case "$opt" in
                ifname|device) val="$device";;
                proto) val="$protocol";;
                metric) val="$metric";;
            esac
            [ "$(uci -q get "network.$key.$opt")" = "$val" ] && continue
            uci set "network.$key.$opt=$val" || return 1
            interface_update_flag=1
        done
    }
    if [ "$env4" = 1 ]; then
        sync_link "$interface_name" "$target_netcard" "$proto" || { qmodem_config_unlock; return 1; }
    fi
    if [ "$env6" = 1 ]; then
        local v6_device="@$interface_name"
        [ "$env4" = 1 ] || v6_device="$target_netcard"
        sync_link "$interface6_name" "$v6_device" "$protov6" || { qmodem_config_unlock; return 1; }
    fi
''' +s[j:]
    s=once(s,'else ifup "$interface_name"; [ "$env6" != 1 ] || ifup "$interface6_name"; fi','''else
            [ "$env4" != 1 ] || ifup "$interface_name"
            [ "$env6" != 1 ] || ifup "$interface6_name"
        fi''')
    # A failed UCI commit must not be treated as a successful data call.
    begin=s.index('    [ "$bridge_qmodem_dirty"',s.index('set_if()'))
    end=s.index('    qmodem_config_unlock',begin)
    block=s[begin:end]
    for package in ('network','firewall','dhcp','qmodem'):
        block=once(block,'uci commit '+package,'uci commit '+package+' || { qmodem_config_unlock; return 1; }')
    s=s[:begin]+block+s[end:]
    # Derive protocol ownership from the actual driver once SIM and netdev exist.
    i=s.index('    managed_ipv4=0',s.index('\ndial(){'))
    j=s.index('    m_debug "modem_path=',i)
    block=s[i:j]
    s=s[:i]+s[j:]
    return recovery(once(s,'    set_if || return 1',block+'    set_if || return 1'))

def panel_js(s):
    # Distinct channels, not just distinct band labels. Avoid implying a
    # bandwidth total for stale, duplicate or incomplete carrier inventories.
    s=once(s,"        var columns = ['类型', '频段', '频点'];","""        var carriers = rows.filter(function(r) { return r.role === 'pcc' || r.role === 'scc'; });
        var channels = Object.create(null), sum = 0;
        var complete = carriers.some(function(r) { return r.role === 'pcc'; }) &&
            carriers.some(function(r) { return r.role === 'scc'; }) &&
            carriers.every(function(r) {
                var key = r.rat + '/' + r.channel;
                if (channels[key] || !r.rat || !Number.isInteger(r.channel) || r.stale || r.active === false ||
                    (r.role === 'scc' && r.configured === true && r.active !== true) ||
                    r.dlConfigured === false || !Number.isFinite(r.dlBandwidthMHz) || r.dlBandwidthMHz <= 0) return false;
                channels[key] = true;
                sum += r.dlBandwidthMHz;
                return true;
            });
        var columns = ['类型', '频段', '频点'];""")
    return once(s,"            rows.length && !hasSignal ? E('p',","""            complete && title.indexOf('载波聚合') === 0 ?
                E('p', {'class':'np-hint'}, '已报告载波下行频宽合计 ' + text(sum, ' MHz') + ' · ' + carriers.length + ' 条载波') : E('span'),
            rows.length && !hasSignal ? E('p',""")

def recovery(s):
    from pathlib import Path
    # Share the native per-instance lock, QModem config/AT functions and child.
    functions=Path(__file__).with_name('rm550-dial.sh').read_text()
    s=once(s,'check_dial_prepare()\n{',functions+'\ncheck_dial_prepare()\n{')
    s=once(s,'    update_sim_slot\n', '''    config_get rm550_model "$modem_config" name
    rm550_managed=0
    if [ "$(printf '%s' "$rm550_model" | tr A-Z a-z)" = rm550v-gl ]; then
        rm550_managed=1
    fi
    if [ "$manufacturer" = quectel ]; then
        # at_get_slot dispatches on vendor, not manufacturer. Use the shared
        # transport on the first slot query too.
        vendor=quectel
        if [ "$use_ubus" = 1 ]; then use_ubus_flag=-u; else use_ubus_flag=""; fi
    fi
    update_sim_slot
''')
    s=once(s,'    get_sim_status "$cpin"', '''    # generic.sh uses *READY*, which also matches NOT READY.
    case "$cpin" in *"NOT READY"*) return 0;; esac
    if [ "$rm550_managed" = 1 ]; then
        [ "$(rm550_sim "$cpin")" = ready ] || return 0
        case "$driver" in ""|unknown) return 0;; esac
    fi
    get_sim_status "$cpin"''')
    s=once(s,'        cmd_dial_cfun_enable "$at_port"', '''        if [ "$rm550_managed" = 1 ]; then
            rm550_allowed && ! rm550_paused || return 0
        fi
        cmd_dial_cfun_enable "$at_port"''')
    s=once(s,'    flock -n 7 || return 1\n    update_config', '''    flock -n 7 || return 1
    local rm550_limit=12 rm550_managed=0 path_limit=12 result
    while :; do
        dial_once
        result=$?
        case "$result" in
            75) [ "$rm550_managed" = 1 ] && rm550_allowed || return 0;;
            76) sios_cm_allowed || return 0;;
            *) return "$result";;
        esac
        sleep 5
        if [ "$result" = 76 ]; then sios_cm_allowed || return 0
        else rm550_allowed || return 0; fi
        m_debug "rechecking SIM, driver and data interface before retry"
    done
}

dial_once(){
    local dial_prepare=0
    update_config''')
    s=once(s,'        check_dial_prepare\n', '''        if [ "$rm550_managed" = 1 ]; then
            rm550_current || return 0
            [ ! -e /var/run/sios-flight-resume ] && ! rm550_paused || continue
        fi
        check_dial_prepare
''')
    s=once(s,'    set_if || return 1', '''    if [ "$rm550_managed" = 1 ]; then
        rm550_allowed || return 0
        set_if || return 75
    else
        set_if || return 1
    fi''')
    s=once(s,'    cmd_line="$cmd_line -f $log_file"\n    while true; do', '''    cmd_line="$cmd_line -f $log_file"
    local rm550_card_before=""
    if [ "$rm550_managed" = 1 ] && [ "$driver" = qmi ]; then
        export SIOS_QOS_SLOT="$modem_config" SIOS_QOS_GEN="$QMODEM_GENERATION"
    fi
    if [ "$rm550_managed" = 1 ]; then
        rm550_card_before=$(rm550_card)
        rm550_allowed || return 0
    fi
    while true; do''')
    s=once(s,'        $cmd_line &', '''        if [ "$rm550_managed" = 1 ] && [ -z "$apn" ] &&
            { [ "$driver" = qmi ] || [ "$driver" = mhi ]; }; then
            local chosen now
            chosen=$(rm550_session_apn) || chosen=""
            now=$(rm550_card)
            if [ -n "$rm550_card_before" ] && [ -n "$now" ] && [ "$now" != "$rm550_card_before" ]; then
                rm550_clear_cache
                return 75
            fi
            rm550_allowed || return 0
            QMODEM_RM550_SESSION_APN="$chosen" $cmd_line &
        else
            $cmd_line &
        fi''')
    s=once(s,'        wait "$cm_pid"', '''        if [ "$rm550_managed" = 1 ]; then
            rm550_watch "$cm_pid" "$rm550_card_before"
            return $?
        elif [ "$bridge_enabled" != 1 ] && [ "$pdp_type" != ipv6 ] &&
            [ -x /usr/bin/quectel-CM-M ] && [ -x /etc/init.d/sios-multiwan ]; then
            sios_cm_watch "$cm_pid"
            [ "$?" != 75 ] || return 76
        else
            wait "$cm_pid"
        fi''')
    return s

def skip_external_events(script):
    # The controller survives removal of its xHCI children. The USB device
    # itself can already be gone by the time hotplug handles "remove".
    return once(script, '#!/bin/sh\n', '''#!/bin/sh
case "${DEVPATH:-}" in
    /devices/*)
        sios_parent="/sys$DEVPATH"
        while [ "$sios_parent" != /sys/devices ]; do
            [ ! -f "$sios_parent/of_node/sios,external-usb" ] || exit 0
            sios_parent=${sios_parent%/*}
        done
        unset sios_parent
        ;;
esac
''')
