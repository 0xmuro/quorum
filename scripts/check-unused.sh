#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Unused dependencies. Needs `cargo install --locked cargo-machete`; a missing tool is an error.
set -eu
cd "$(dirname "$0")/.."

command -v cargo-machete >/dev/null || { echo "cargo-machete is not installed" >&2; exit 1; }
cargo machete
