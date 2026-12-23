#!/bin/sh
# SPDX-License-Identifier: AGPL-3.0-only
# Runs in the container of deploy/turn.sh: rejects an address the host lacks, writes the
# configuration to the temporary directory and starts eturnal.
set -eu
# The relay sends only to its own address (eturnal.yml). With a NAT-translated public address, as in
# most clouds, those packets never return and every relayed call is silent.
if ! awk -v address="$TURN_ADDRESS" '
    $1 == "|--" { last = $2 }
    /\/32 host LOCAL/ && last == address { found = 1 }
    END { exit !found }' /proc/net/fib_trie; then
    echo "TURN_ADDRESS $TURN_ADDRESS is on no interface of this host." >&2
    echo "If it is translated to the host: ip addr add $TURN_ADDRESS/32 dev lo (and keep it at boot)." >&2
    exit 1
fi
sed "s/TURN_ADDRESS/$TURN_ADDRESS/g" /opt/eturnal/template.yml >/opt/eturnal/run/eturnal.yml
ETURNAL_ETC_DIR=/opt/eturnal/run exec run.sh
