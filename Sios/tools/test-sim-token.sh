#!/bin/sh
set -eu
. "$(dirname "$0")/../adapters/swrt/rm550-dial.sh"
at_port=fixture
at() { printf '+ICCID: "%s"\r\nOK\r\n' "$fixture"; }
token() { fixture=$1; rm550_card; }
a=$(token 8901d2345f678Z90)
[ -n "$a" ] && [ "$a" = "$(token 8901D2345F678z90)" ] || exit 1
[ "$a" != "$(token 8901D2345678Z90)" ]
[ "$(token 8901234567890123456F)" = "$(token 8901234567890123456)" ]
[ -z "$(token 'ERROR' || true)" ]
echo 'PASS mixed SIM identities, padding and missing values'
