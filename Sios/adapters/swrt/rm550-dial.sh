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
                sub(/^[^:]+:[[:space:]]*/, ""); gsub(/["[:space:]]/,"")
                if ($0 ~ /^[0-9]+[Ff]?$/ && length>=18 && length<=22) {sub(/[Ff]$/,""); print;exit}
            }')
        if [ -n "$token" ]; then
            printf '%s' "$token" | sha256sum | cut -d' ' -f1
            return
        fi
    done
}

# 0 healthy, 1 definite outage, 2 unavailable, unknown or administratively down.
# Only the modem's IPv4 path is relevant for dual stack MWAN3. Do not require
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
    [ "$family" = ipv4 ] || return 0
    status=$(ubus -t 4 call mwan3 status '{"section":"interfaces"}' 2>/dev/null) || return 2
    result=$(printf '%s' "$status" | jq -er --arg k "$key" '
        .interfaces[$k] | select(.running==true and .enabled==true and .up==true) | .status' 2>/dev/null) || return 2
    case "$result" in online) return 0;; offline) return 1;; *) return 2;; esac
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
    local pid="$1" card="$2" sim token pending="" missing=0 losses=0 healthy=0 rc tick=0 measured=0
    while kill -0 "$pid" 2>/dev/null; do
        sleep 10
        rm550_current || return 0
        kill -0 "$pid" 2>/dev/null || break
        if rm550_stopped; then
            wwan_hang
            return 0
        fi
        if rm550_paused; then losses=0; healthy=0; continue; fi
        if ! qmodem_port_owned "$modem_config" "$at_port"; then
            losses=0; missing=0; pending=""
            continue
        fi
        sim=$(rm550_sim "$(cmd_dial_cpin_query "$at_port")")
        if [ "$sim" = out ]; then
            missing=$((missing+1))
            [ "$missing" -ge 2 ] && break
        else
            missing=0
        fi
        if [ "$sim" != ready ]; then losses=0; healthy=0; pending=""; continue; fi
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
        rm550_link
        rc=$?
        case "$rc" in
            0) if [ "$measured" = 0 ]; then
                   measured=1
                   rm550_nr_measurements
               fi
               losses=0; healthy=$((healthy+1)); [ "$healthy" -lt 3 ] || rm550_limit=12;;
            1) healthy=0; losses=$((losses+1))
               if [ "$losses" -ge "$rm550_limit" ]; then
                   rm550_limit=90
                   break
               fi;;
            *) healthy=0; losses=0;;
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
