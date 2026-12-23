#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Licences, advisories, bans and sources of all stacks; needs the network. Mirrors the
# `dependencies` CI job.
set -eu
cd "$(dirname "$0")/.."

echo "== cargo deny"
cargo deny --locked --all-features check
echo "== cargo audit"
cargo audit
echo "== mix hex.audit"
(cd control && mix deps.get --check-locked >/dev/null && mix hex.audit)
echo "== npm audit"
(cd apps/web && npm audit --audit-level=high)
