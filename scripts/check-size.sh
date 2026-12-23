#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Size budgets of the shipped browser modules and edge binary.
#
# scripts/check-size.sh            fail if over scripts/size-budget.txt scripts/check-size.sh
# --record   print measured sizes as budget lines, to add with a reason in the
#                                    change that grows the code
set -eu
cd "$(dirname "$0")/.."

budget=scripts/size-budget.txt
record=0
[ "${1:-}" = "--record" ] && record=1
host=$(rustc -vV | sed -n 's/^host: //p')

cargo build --locked --release -q -p quorum-wasm --target wasm32-unknown-unknown
cargo build --locked --profile room -q -p quorum-wasm-room --target wasm32-unknown-unknown
cargo build --locked --release -q -p quorum-edge

wasm=target/wasm32-unknown-unknown/release/quorum_wasm.wasm
room=target/wasm32-unknown-unknown/room/quorum_wasm_room.wasm
edge=target/release/quorum-edge
size() { wc -c <"$1" | tr -d ' '; }

failed=0
check() {
    name=$1
    actual=$2
    if [ "$record" = 1 ]; then
        printf '%s %s\n' "$name" "$actual"
        return
    fi
    max=$(awk -v n="$name" '$1 == n { print $2 }' "$budget")
    if [ -z "$max" ]; then
        echo "no budget for $name (measured $actual): run with --record and add a line with the reason" >&2
        failed=1
    elif [ "$actual" -gt "$max" ]; then
        echo "OVER BUDGET $name: $actual > $max" >&2
        failed=1
    else
        echo "ok $name $actual <= $max"
    fi
}

check quorum-wasm.raw "$(size "$wasm")"
check quorum-wasm.gzip "$(gzip -9 -c "$wasm" | wc -c | tr -d ' ')"
check quorum-wasm-room.raw "$(size "$room")"
check quorum-wasm-room.gzip "$(gzip -9 -c "$room" | wc -c | tr -d ' ')"
check "quorum-edge.$host" "$(size "$edge")"
[ "$failed" -eq 0 ]
