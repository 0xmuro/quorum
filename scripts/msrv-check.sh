#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Builds with exactly the `rust-version` of Cargo.toml.
set -eu
cd "$(dirname "$0")/.."

msrv=$(sed -n 's/^rust-version = "\([0-9.]*\)"$/\1/p' Cargo.toml)
[ -n "$msrv" ] || { echo "no rust-version in Cargo.toml" >&2; exit 1; }
# "1.98" means 1.98.0, not the latest patch.
case $msrv in *.*.*) ;; *) msrv=$msrv.0 ;; esac

rustup toolchain install "$msrv" --profile minimal --no-self-update
# RUSTUP_TOOLCHAIN overrides rust-toolchain.toml, which `+$msrv` would not.
RUSTUP_TOOLCHAIN="$msrv" CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target}/msrv" \
    cargo check --locked --workspace --all-targets --all-features
