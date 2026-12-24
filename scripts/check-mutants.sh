#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Mutation testing: every mutant of an important crate must fail a test. Equivalent mutants are
# listed with reasons in .cargo/mutants.toml. Needs `cargo install --locked cargo-mutants`; takes
# minutes.
#
# scripts/check-mutants.sh [crate ...]     default: the crates below
set -eu
cd "$(dirname "$0")/.."

command -v cargo-mutants >/dev/null || { echo "cargo-mutants is not installed" >&2; exit 1; }
crates=${*:-quorum-e2ee quorum-mls quorum-room quorum-invite quorum-crypto quorum-proto quorum-core quorum-edge}
# Shrinking a failing case helps nobody here and can outlast the timeout.
export PROPTEST_MAX_SHRINK_ITERS=0
# A caught mutant may still take minutes: properties go on through what it made slow. The floor
# keeps that from counting as a hang on a small runner.
failed=""
for crate in $crates; do
    echo "== $crate"
    cargo mutants --package "$crate" --profile mutants --jobs "${MUTANTS_JOBS:-3}" --timeout-multiplier 6 --minimum-test-timeout 300 --no-shuffle \
        || failed="$failed $crate"
done
if [ -n "$failed" ]; then
    echo "mutants survived or the run failed in:$failed (see mutants.out/)" >&2
    exit 1
fi
