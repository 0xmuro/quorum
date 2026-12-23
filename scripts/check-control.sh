#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Elixir gate: format, compile with warnings as errors, Credo strict, tests. Dialyzer (slow first
# run): `scripts/check-control.sh --dialyzer`.
set -eu
cd "$(dirname "$0")/../control"

export MIX_ENV=test
mix deps.get --check-locked
mix quality
if [ "${1:-}" = "--dialyzer" ]; then
    mix dialyzer
fi
