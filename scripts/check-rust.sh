#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Rust gate: format, clippy (all targets, warnings denied), browser WebAssembly build, tests,
# rustdoc. Mirrors the `rust` CI job.
set -eu
cd "$(dirname "$0")/.."

cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
# The browser crate must build for wasm.
cargo clippy --locked -p quorum-wasm -p quorum-wasm-room --target wasm32-unknown-unknown -- -D warnings
cargo test --locked --workspace --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --all-features --no-deps

# Removes stale build output; KEEP_BUILDS=1 skips it.
./scripts/clean-builds.sh --quiet
