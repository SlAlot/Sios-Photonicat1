# Included directly in QModem modem_dial.sh. One worker and one dial.lock per
# instance, with no second dialer, serial port client or background daemon.
rm550_current() {
    [ -n "$QMODEM_GENERATION" ] &&
        [ "$(cat "$MODEM_RUNDIR/${modem_config}_dir/generation" 2>/dev/null)" = "$QMODEM_GENERATION" ]
}

rm550_allowed() {
    rm550_current &&
        [ ! -e /var/run/sios-flight-resume ] &&
        [ "$(uci -q get qmodem.main.enable_dial)" = 1 ] &&
        [ "$(uci -q get "qmodem.$modem_config.state")" = enabled ] &&
        [ "$(uci -q get "qmodem.$modem_config.enable_dial")" = 1 ] &&
        [ "$(uci -q get "qmodem.$modem_config.name" | tr A-Z a-z)" = rm550v-gl ]
}

# A transient UCI error is not a user request to stop a live CM.
rm550_stopped() {
    [ -e /var/run/sios-flight-resume ] ||
        [ "$(uci -q get qmodem.main.enable_dial)" = 0 ] ||
        [ "$(uci -q get "qmodem.$modem_config.enable_dial")" = 0 ] ||
        [ "$(uci -q get "qmodem.$modem_config.state")" = disabled ]
}

rm550_paused() {
    [ -e "/var/run/sios-swrt-quota-hold/$interface_name" ] ||
        [ -e "/var/run/sios-swrt-quota-hold/$interface6_name" ]
}

# Only exact READY is affirmative. Do not submit a stored PIN to a new SIM.
rm550_sim() {
    printf '%s\n' "$1" | tr -d '\r' | awk '
        /^[[:space:]]*\+CPIN:[[:space:]]*READY[[:space:]]*$/ {ready=1}
        /\+CPIN: *(NOT READY|NOT INSERTED|SIM PIN|SIM PUK)|\+CME ERROR: *(10|13|SIM not inserted|SIM failure)[[:space:]]*$/ {out=1}
        /ERROR/ {err=1}
        END {print out?"out":(ready&&!err?"ready":"unknown")}'
}

# Use QModem's serialized AT transport. Never store or log SIM identifiers.
rm550_card() {
    local cmd token
    for cmd in AT+ICCID AT+CCID; do
        token=$(QMODEM_COLLECT_TESTCASE=0 at "$at_port" "$cmd" 2>/dev/null |
            tr -d '\r' | awk '/^[[:space:]]*\+(ICCID|CCID):/ {
                sub(/^[^:]+:[[:space:]]*/, ""); sub(/[[:space:]]+$/, "")
                if ($0 ~ /^"[^"]+"$/) $0=substr($0,2,length-2)
                if ($0 ~ /^[[:alnum:]]+$/ && length>=10 && length<=64) {
                    # Keep embedded letters. Only strip the standard decimal pad.
                    if (length==20 && $0 ~ /^[0-9]+[Ff]$/) sub(/[Ff]$/,"")
                    print toupper($0); exit
                }
            }')
        if [ -n "$token" ]; then
            printf '%s' "$token" | sha256sum | cut -d' ' -f1
            return
        fi
    done
}

# Consume native IPv4 probes only. Status, source and netifd must describe
# the same CM session. Unknown/stale results cannot trigger a redial.
sios_path_sample() {
    local live="$1" now
    [ "$bridge_enabled" != 1 ] && [ "$pdp_type" != ipv6 ] || return 1
    [ -f /tmp/sios-multiwan.json ] && [ -O /tmp/sios-multiwan.json ] && [ ! -L /tmp/sios-multiwan.json ] || return 1
    read -r now _ < /proc/uptime || return 1
    jq -er --arg key "$interface_name" --arg dev "$modem_netcard" --argjson live "$live" --argjson now "$now" '
        .interfaces[$key] as $r | $r.cell_probe as $p |
        select($live.up == true and $live.autostart == true and $live.available == true
          and $live.pending != true and $live.l3_device == $dev and $dev != ""
          and $p.device == $dev and $p.source == $live["ipv4-address"][0].address
          and ($p.source | type) == "string" and $p.source != "0.0.0.0"
          and $r.up == true and ($p.stamp | type) == "number"
          and $p.stamp <= $now and ($now - $p.stamp) < 15) |
        if $p.success == true then "up"
        elif $p.timeout == true and $p.success == false and $r.status == "offline"
          and $r.reason == "probe_failed" and ($p.since|type) == "number"
          and $p.since <= $p.stamp then "\($p.source)/\($p.since) \($p.stamp)"
        else empty end' /tmp/sios-multiwan.json 2>/dev/null
}

sios_cm_allowed() {
    rm550_current && ! rm550_paused && [ ! -e /var/run/sios-flight-resume ] &&
        [ "$(uci -q get qmodem.main.enable_dial)" = 1 ] &&
        [ "$(uci -q get "qmodem.$modem_config.state")" = enabled ] &&
        [ "$(uci -q get "qmodem.$modem_config.enable_dial")" = 1 ] &&
        [ "$(uci -q get "qmodem.$modem_config.name" | tr A-Z a-z)" = "$(printf '%s' "$rm550_model" | tr A-Z a-z)" ] &&
        [ -n "$rm550_model" ] &&
        [ "$(uci -q get "network.$interface_name.modem_config")" = "$modem_config" ]
}

sios_path_due() {
    local sample stamp src live
    sample=$(sios_path_sample "$1") || sample=""
    case "$sample" in
        up) path_losses=0; path_good=$((path_good+1))
            [ "$path_good" -lt 3 ] || path_limit=12
            return 1;;
        "") path_losses=0; path_good=0; return 1;;
    esac
    path_good=0
    stamp=${sample##* }
    src=${sample% *}
    case "$stamp" in ''|*[!0-9]*) path_losses=0; return 1;; esac
    if [ "$src" != "$path_src" ] || [ "$stamp" -le "$path_stamp" ] ||
        [ $((stamp-path_stamp)) -gt 22 ]; then path_losses=0; fi
    path_stamp=$stamp; path_src=$src
    path_losses=$((path_losses+1))
    [ "$path_losses" -ge "$path_limit" ] || return 1
    path_losses=0
    # Re-read after the timeout window. Do not interrupt manual stop, SIM
    # replacement, quota hold, a changed port or a recovered path.
    live=$(ubus -t 4 call "network.interface.$interface_name" status 2>/dev/null) || return 1
    [ "$(sios_path_sample "$live")" = "$sample" ] &&
        sios_cm_allowed && qmodem_port_owned "$modem_config" "$at_port" &&
        [ "$("$SCRIPT_DIR/modem_netdev.sh" "$modem_config")" = "$modem_netcard" ] || return 1
    path_limit=90
    m_debug "persistent cellular IPv4 outage, retrying this data call"
    return 0
}

# Other QModem CM models keep their own SIM, APN and AT behavior.
sios_cm_watch() {
    local pid="$1" live path_losses=0 path_good=0 path_src="" path_stamp=0
    while kill -0 "$pid" 2>/dev/null; do
        sleep 10
        rm550_current || return 0
        kill -0 "$pid" 2>/dev/null || break
        if ! sios_cm_allowed || ! qmodem_port_owned "$modem_config" "$at_port"; then
            path_losses=0; path_good=0; continue
        fi
        live=$(ubus -t 4 call "network.interface.$interface_name" status 2>/dev/null) || live=""
        if sios_path_due "$live"; then
            rm550_current && wwan_hang || return 0
            wait "$pid" 2>/dev/null || :
            return 75
        fi
    done
    wait "$pid" 2>/dev/null || :
    return 0
}

# 0 healthy, 1 definite outage, 2 unavailable, unknown or administratively down.
# Only the modem's IPv4 path is relevant for dual stack. Do not require
# a v6 lease from a v4-only network or judge health via the wired default route.
rm550_link() {
    local key="$interface_name" family=ipv4 status result
    if [ "$pdp_type" = ipv6 ]; then key=$interface6_name; family=ipv6; fi
    [ "$(uci -q get "network.$key.modem_config")" = "$modem_config" ] || return 2
    status=$(ubus -t 4 call "network.interface.$key" status 2>/dev/null) || return 2
    result=$(printf '%s' "$status" | jq -er --arg f "$family" '
        if .autostart != true or .available != true then "skip"
        elif .up == false then "lost"
        elif .up != true or (.[$f+"-address"]|type)!="array" then "skip"
        elif any(.[$f+"-address"][]; (.address|type)=="string" and (.address|length)>0 and
             .address!="0.0.0.0" and .address!="::" and (.address|startswith("fe80:")|not)) then "up"
        else "lost" end' 2>/dev/null) || return 2
    case "$result" in lost) return 1;; up) ;; *) return 2;; esac
    if [ "$family" = ipv4 ] && sios_path_due "$status"; then return 3; fi
    return 0
}

rm550_clear_cache() {
    local item
    for item in sim_info info network_info cell_info sms; do
        rm -f "/tmp/cache_${item}_$modem_config"
    done
}

# One best-effort setup per healthy QModem session. Never retry writes on
# timeout. The read-only sampler reports the actual state independently.
rm550_nr_measurements() {
    local reply
    [ "$(uci -q get "qmodem.$modem_config.sios_nr_measurements")" != 0 ] || return 0
    rm550_allowed && qmodem_port_owned "$modem_config" "$at_port" || return 0
    reply=$(QMODEM_COLLECT_TESTCASE=0 at "$at_port" 'AT+QNWCFG="nr5g_meas_info"' 2>/dev/null) || return 0
    [ "$(printf '%s\n' "$reply" | tr -d '\r' | sed '/^$/d;/^OK$/d;/^AT+QNWCFG="nr5g_meas_info"$/d')" = '+QNWCFG: "nr5g_meas_info",0' ] || return 0
    rm550_allowed && ! rm550_paused && qmodem_port_owned "$modem_config" "$at_port" || return 0
    QMODEM_COLLECT_TESTCASE=0 at "$at_port" 'AT+QNWCFG="nr5g_meas_info",1' >/dev/null 2>&1 || return 0
}

# The native CM handles normal disconnects. Intervene only after persistent
# failures. Two successive observations guard against transient SIM errors.
rm550_watch() {
    local path_losses=0 path_good=0 path_src="" path_stamp=0
    local pid="$1" card="$2" sim token pending="" missing=0 losses=0 healthy=0 rc tick=0 measured=0
    while kill -0 "$pid" 2>/dev/null; do
        sleep 10
        rm550_current || return 0
        kill -0 "$pid" 2>/dev/null || break
        if rm550_stopped; then
            wwan_hang
            return 0
        fi
        if rm550_paused; then path_losses=0; path_good=0; losses=0; healthy=0; continue; fi
        if ! qmodem_port_owned "$modem_config" "$at_port"; then
            path_losses=0; path_good=0; losses=0; missing=0; pending=""
            continue
        fi
        sim=$(rm550_sim "$(cmd_dial_cpin_query "$at_port")")
        if [ "$sim" = out ]; then
            missing=$((missing+1))
            [ "$missing" -ge 2 ] && break
        else
            missing=0
        fi
        if [ "$sim" != ready ]; then path_losses=0; path_good=0; losses=0; healthy=0; pending=""; continue; fi
        tick=$((tick+1))
        if [ -n "$pending" ] || [ $((tick%3)) = 0 ]; then
            token=$(rm550_card)
            if [ -n "$token" ] && [ -n "$card" ] && [ "$token" != "$card" ]; then
                [ "$token" = "$pending" ] && break
                pending=$token
            else
                pending=""
                [ -z "$token" ] || card=$token
            fi
        fi
        if [ -n "$pending" ]; then path_losses=0; path_good=0; losses=0; continue; fi
        rm550_link
        rc=$?
        case "$rc" in
            3) break;;
            0) if [ "$measured" = 0 ]; then
                   measured=1
                   rm550_nr_measurements
               fi
               losses=0; healthy=$((healthy+1)); [ "$healthy" -lt 3 ] || rm550_limit=12;;
            1) path_losses=0; path_good=0; healthy=0; losses=$((losses+1))
               if [ "$losses" -ge "$rm550_limit" ]; then
                   rm550_limit=90
                   break
               fi;;
            *) path_losses=0; path_good=0; healthy=0; losses=0;;
        esac
    done
    rm550_current || return 0
    if kill -0 "$pid" 2>/dev/null; then
        wwan_hang || return 1
    fi
    wait "$pid" 2>/dev/null || :
    rm550_clear_cache
    # Return to the preparation stage, never reuse CM arguments after a swap.
    return 75
}

# Only pass the operator prefix to jq. The SIM identifier is neither logged
# nor placed in argv. Never choose a private, ambiguous or credentialed APN.
rm550_session_apn() {
    local prefix
    prefix=$(QMODEM_COLLECT_TESTCASE=0 at "$at_port" 'AT+CIMI' 2>/dev/null |
        tr -d '\r' | awk '{
            sub(/^[[:space:]]*(\+CIMI:[[:space:]]*)?/,"");sub(/[[:space:]]+$/,"")
            if ($0 ~ /^[0-9]+$/ && length>=10 && length<=15) {n++;p=substr($0,1,6)}
            if (/ERROR/) bad=1
        } END {if (n==1 && !bad) print p}')
    [ "${#prefix}" = 6 ] || return 0
    jq -r --arg p "$prefix" '
        [.apns.apn[] | select((._mcc|type)=="string" and (._mnc|type)=="string")
        | select((._mcc|length)==3 and (._mnc|length|.==2 or .==3))
        | select((._mcc+._mnc)==$p[0:(3+(._mnc|length))])
        | select(((._type//"")|split(",")|index("default"))!=null)
        | select((._mvno_type//"")=="" and (._mvno_match_data//"")=="" and
                 (._user//"")=="" and (._password//"")=="" and
                 (._carrier_enabled|tostring)!="false")
        | ._apn | select(type=="string" and length<=100 and
                 test("^[A-Za-z0-9][A-Za-z0-9.-]*$")) | ascii_downcase]
        | unique | if length==1 then .[0] else empty end
    ' "$SCRIPT_DIR/apns.json" 2>/dev/null
}
