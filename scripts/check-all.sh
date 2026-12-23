#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# All gates by cost, stopping at the first failure; `--offline` skips dependency audits.
set -eu
cd "$(dirname "$0")/.."

step() { printf '\n==> %s\n' "$1"; }

step "licence lines";   ./scripts/check-headers.sh
step "wire contracts";  ./scripts/check-proto.sh
step "rust";            ./scripts/check-rust.sh
step "size budgets";    ./scripts/check-size.sh
step "unused deps";     ./scripts/check-unused.sh
step "control (elixir)"; ./scripts/check-control.sh
step "web";             ./scripts/check-web.sh
if [ "${1:-}" != "--offline" ]; then
    step "dependencies"; ./scripts/check-deps.sh
fi
printf '\nAll gates passed.\n'
