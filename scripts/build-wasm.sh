#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Builds the two wasm32 browser modules and their JavaScript glue (not committed): quorum-wasm into
# apps/web/src/lib/core/pkg and quorum-wasm-room into apps/web/src/lib/core/room-pkg. Needs the
# lockfile's exact wasm-bindgen from $WASM_BINDGEN, target/tools or PATH.
#
# scripts/build-wasm.sh                   build scripts/build-wasm.sh --install-tool    install the
# tool into target/tools first if missing
set -eu
cd "$(dirname "$0")/.."

wanted=$(awk '$0 == "name = \"wasm-bindgen\"" { getline; gsub(/[^0-9.]/, "", $3); print $3; exit }' Cargo.lock)
[ -n "$wanted" ] || { echo "no wasm-bindgen in Cargo.lock" >&2; exit 1; }

tool=${WASM_BINDGEN:-}
[ -n "$tool" ] || { [ -x target/tools/bin/wasm-bindgen ] && tool=target/tools/bin/wasm-bindgen; } || true
[ -n "$tool" ] || tool=$(command -v wasm-bindgen || true)
if [ -z "$tool" ] || [ "$("$tool" --version)" != "wasm-bindgen $wanted" ]; then
    if [ "${1:-}" != "--install-tool" ]; then
        echo "wasm-bindgen $wanted is needed. Install it into this project with:" >&2
        echo "    scripts/build-wasm.sh --install-tool" >&2
        exit 1
    fi
    cargo install --locked --root target/tools wasm-bindgen-cli --version "$wanted"
    tool=target/tools/bin/wasm-bindgen
fi

# The release profile strips the section wasm-bindgen reads module features from, so strip nothing
# here and let wasm-bindgen drop names. The room module has its own profile (Cargo.toml).
CARGO_PROFILE_RELEASE_STRIP=none \
    cargo build --locked --release -q -p quorum-wasm --target wasm32-unknown-unknown
CARGO_PROFILE_ROOM_STRIP=none \
    cargo build --locked --profile room -q -p quorum-wasm-room --target wasm32-unknown-unknown

module() { # profile, crate (underscored), directory under apps/web/src/lib/core, name
    out=apps/web/src/lib/core/$3
    rm -rf "$out"
    "$tool" --target web --out-dir "$out" --out-name "$4" --remove-name-section --remove-producers-section \
        "target/wasm32-unknown-unknown/$1/$2.wasm"
    echo "$4: $(wc -c <"$out/$4_bg.wasm" | tr -d ' ') bytes, $(gzip -9 -c "$out/$4_bg.wasm" | wc -c | tr -d ' ') gzipped"
}
module release quorum_wasm pkg quorum
module room quorum_wasm_room room-pkg quorum_room
