#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Runs the fuzz targets (fuzz/fuzz_targets). Needs nightly Rust and `cargo install cargo-fuzz`. The
# nightly must be at least `rust-version` of Cargo.toml; name one with QUORUM_FUZZ_TOOLCHAIN (for
# example nightly-2026-11-30).
#
# scripts/fuzz.sh [seconds] [target...]    fuzz each target that long (default 60) scripts/fuzz.sh
# --replay [target...]     run only the saved corpus and crashes
#
# Crashes go to fuzz/artifacts/<target>/. Every target runs even after a crash; the exit status
# reports any.
set -eu
cd "$(dirname "$0")/../fuzz"
toolchain=${QUORUM_FUZZ_TOOLCHAIN:-nightly}

mode=fuzz
seconds=60
case "${1:-}" in
    --replay) mode=replay; shift ;;
    [0-9]*) seconds=$1; shift ;;
esac
targets=${*:-$(cargo "+$toolchain" fuzz list)}

failed=""
for target in $targets; do
    echo "== $target"
    mkdir -p "corpus/$target"
    if [ "$mode" = replay ]; then
        inputs="corpus/$target"
        [ -d "artifacts/$target" ] && inputs="$inputs artifacts/$target"
        # shellcheck disable=SC2086
        cargo "+$toolchain" fuzz run "$target" $inputs -- -runs=0 -timeout=20 -rss_limit_mb=4096 \
            || failed="$failed $target"
    else
        cargo "+$toolchain" fuzz run "$target" -- -max_total_time="$seconds" -timeout=20 \
            -rss_limit_mb=4096 || failed="$failed $target"
    fi
done
if [ -n "$failed" ]; then
    echo "crashed:$failed (see fuzz/artifacts)"
    exit 1
fi
