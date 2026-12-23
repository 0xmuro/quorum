#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Manages who may open new rooms on this node.
#
# deploy/founder-key.sh add anna       creates a key, prints it once, stores only its hash
# deploy/founder-key.sh remove anna    revokes it; running calls continue deploy/founder-key.sh list
# lists names
#
# The control plane reads the file at each room start, so nothing restarts.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
dir=${QUORUM_FOUNDERS_DIR:-$here/founders}
keys=$dir/keys

die() {
    echo "founder-key: $*" >&2
    exit 1
}
usage="usage: deploy/founder-key.sh add <name> | remove <name> | list"

# Only hashes are stored, readable by the control plane's container user.
prepare() {
    mkdir -p "$dir"
    chmod 755 "$dir"
    [ -f "$keys" ] || : >"$keys"
    chmod 644 "$keys"
}
named() {
    awk -v name="$1" '$1 == name { found = 1 } END { exit !found }' "$keys"
}

command=${1:-}
if [ "$command" = list ] && [ "$#" -eq 1 ]; then
    [ ! -f "$keys" ] || awk 'NF == 2 { print $1 }' "$keys"
    exit 0
fi
[ "$#" -eq 2 ] || die "$usage"
name=$2
case $name in
"" | *[!a-z0-9_-]*) die "a name is 1 to 32 of a-z, 0-9, - and _" ;;
esac
[ "${#name}" -le 32 ] || die "a name is 1 to 32 of a-z, 0-9, - and _"

case $command in
add)
    prepare
    ! named "$name" || die "there is a key named $name already; remove it first"
    key=$(head -c 32 /dev/urandom | base64 | tr '+/' '-_' | tr -d '=\n')
    [ "${#key}" -eq 43 ] || die "could not make a key"
    hash=$(printf %s "$key" | sha256sum | awk '{ print $1 }')
    [ "${#hash}" -eq 64 ] || die "could not hash the key"
    printf '%s %s\n' "$name" "$hash" >>"$keys"
    echo "The founder key of $name. It is shown once: give it to that person over a safe channel." >&2
    echo "$key"
    ;;
remove)
    [ -f "$keys" ] && named "$name" || die "there is no key named $name"
    next=$(mktemp "$dir/keys.XXXXXX")
    awk -v name="$name" '$1 != name' "$keys" >"$next"
    chmod 644 "$next"
    mv "$next" "$keys"
    echo "The key of $name opens nothing any more. Rooms that are open stay open." >&2
    ;;
*) die "$usage" ;;
esac
