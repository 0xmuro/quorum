#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Web gate: builds the WebAssembly module, installs the lockfile, type checks, lints, tests, builds
# and checks the output.
set -eu
cd "$(dirname "$0")/.."

./scripts/build-wasm.sh
cd apps/web

npm ci
npm run check
npm run lint
npm test
npm run build

# The output quorum-edge serves must exist and load nothing from other hosts.
[ -f build/index.html ] || { echo "build/index.html is missing" >&2; exit 1; }
if grep -E -q '(src|href)="https?://' build/index.html; then
    echo "build/index.html loads something from another host" >&2
    exit 1
fi
# The old fixed test key must be absent from source and build; call keys come only from the room
# group.
if grep -r -q -F 'quorum test key!' src build; then
    echo "the test key that everybody knows is back" >&2
    exit 1
fi
room_module=$(find build -name 'quorum_room_bg*.wasm' | wc -l | tr -d ' ')
[ "$room_module" = 1 ] || { echo "the build should carry the room module once, found $room_module" >&2; exit 1; }
find build -path '*workers*' -name 'quorum_room_bg*.wasm' | grep -q . ||
    { echo "the room module belongs to the worker, not to the page" >&2; exit 1; }
if grep -r -q -F 'installEpoch' src/lib/core/pkg src/lib/core/room-pkg; then
    echo "a module offers the page to install a key" >&2
    exit 1
fi
# quorum-edge's policy allows nothing inline: the start script is a file, with no inline script,
# style, handler or `javascript:` address.
boot=$(find build/_app/immutable -maxdepth 1 -name 'boot.*.js' | wc -l | tr -d ' ')
[ "$boot" = 1 ] || { echo "the build should carry the start script as a file once, found $boot" >&2; exit 1; }
node --input-type=module -e "
import { markupProblems } from './tools/externalize-boot.mjs';
import { readFileSync } from 'node:fs';
const problems = markupProblems(readFileSync('build/index.html', 'utf8'));
if (problems.length > 0) { console.error('build/index.html has ' + problems.join(', ')); process.exit(1); }
"
# Every compressible file has a matching brotli, built after the start script split.
node tools/precompress.mjs --check build
for module in $(find build -name '*.wasm'); do
    [ -f "$module.br" ] || { echo "no brotli beside $module" >&2; exit 1; }
done
echo "web build ok: $(find build -type f | wc -l | tr -d ' ') files"
