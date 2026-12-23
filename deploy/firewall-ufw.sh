#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Opens the ports of deploy/install.sh on the public address in ufw and limits TURN use per address
# (eturnal has no quotas). Run as root; repeatable.
#
# sudo deploy/firewall-ufw.sh 203.0.113.10
#
# Limits go into /etc/ufw/before.rules between marker lines, so they survive reboots; the original
# is kept. ufw is not enabled, as that could lock out a remote owner.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
# A test overrides the file.
rules=${QUORUM_UFW_RULES:-/etc/ufw/before.rules}

die() {
    echo "firewall: $*" >&2
    exit 1
}

[ "$#" -eq 1 ] || die "usage: sudo deploy/firewall-ufw.sh <public IPv4 address>"
address=$1
echo "$address" | awk -F. 'NF != 4 { exit 1 } { for (i = 1; i <= 4; i++) if ($i !~ /^[0-9]+$/ || $i > 255) exit 1 }' ||
    die "$address is not an IPv4 address"
command -v ufw >/dev/null 2>&1 || die "ufw is not installed"
status=$(ufw status) || die "ufw does not answer: run this with sudo"
echo "$status" | grep -q '^Status: active' || die "ufw is not active; nothing is changed"

# One media port per relay thread, as configured or as it will be.
shards=
[ ! -f "$here/.env" ] || shards=$(sed -n 's/^QUORUM_RELAY_SHARDS=//p' "$here/.env" | head -n 1)
if [ -z "$shards" ]; then
    shards=$(getconf _NPROCESSORS_ONLN)
    [ "$shards" -le 8 ] || shards=8
fi
last=$((3480 + shards - 1))
media=3480
[ "$last" -eq 3480 ] || media=3480:$last

begin="# quorum: limits of TURN (deploy/firewall-ufw.sh)"
end="# quorum: end"
if ! grep -qxF "$begin" "$rules"; then
    grep -qx '# End required lines' "$rules" || die "$rules has no line '# End required lines'; nothing is changed"
    cp -p "$rules" "$rules.before-quorum"
    awk -v begin="$begin" -v end="$end" '
        { print }
        $0 == "# End required lines" {
            print begin
            print "-A ufw-before-input -p udp --dport 3478 -m connlimit --connlimit-above 40 --connlimit-mask 32 -j DROP"
            print "-A ufw-before-input -p udp --dport 3478 -m hashlimit --hashlimit-name quorum-turn --hashlimit-mode srcip --hashlimit-above 2mb/s --hashlimit-burst 4mb -j DROP"
            print end
        }' "$rules.before-quorum" >"$rules"
    if ! ufw reload >/dev/null; then
        cp -p "$rules.before-quorum" "$rules"
        ufw reload >/dev/null || true
        die "ufw did not take the limits; $rules is as it was"
    fi
fi

for port in 80 443 3478; do
    ufw allow proto tcp to "$address" port "$port" comment quorum >/dev/null
done
ufw allow proto udp to "$address" port 3478 comment quorum >/dev/null
ufw allow proto udp to "$address" port "$media" comment quorum >/dev/null

echo "Open on $address: TCP 80, 443, 3478; UDP 3478, $media. TURN is limited per address."
