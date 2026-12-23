#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Every source file of ours has its licence line.
set -eu
cd "$(dirname "$0")/.."

missing=0
files=$( { ls control/mix.exs control/.formatter.exs control/.credo.exs apps/web/vite.config.ts \
    apps/web/eslint.config.js apps/web/prettier.config.js; find crates fuzz control/lib control/test \
    control/config apps/web/src scripts spec proto deploy \
    \( -name '*.rs' -o -name '*.ex' -o -name '*.exs' -o -name '*.ts' -o -name '*.svelte' \
       -o -name '*.sh' -o -name '*.py' -o -name '*.proto' -o -name '*.mjs' \) \
    -not -path '*/target/*' -not -path '*/node_modules/*' -not -path '*/.svelte-kit/*' \
    -not -path 'apps/web/src/lib/core/pkg/*' -not -path 'apps/web/src/lib/core/room-pkg/*'; } | sort)
for file in $files; do
    if ! head -3 "$file" | grep -q 'SPDX-License-Identifier: AGPL-3.0-only'; then
        echo "no licence line: $file" >&2
        missing=$((missing + 1))
    fi
done
[ "$missing" -eq 0 ] || exit 1
echo "licence lines ok: $(echo "$files" | wc -l | tr -d ' ') file(s)"
