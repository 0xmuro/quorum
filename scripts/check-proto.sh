#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# The contracts in proto/ compile. `protoc` cannot detect breaking changes; add `buf lint` and `buf
# breaking` when buf is available.
set -eu
cd "$(dirname "$0")/.."

command -v protoc >/dev/null || { echo "protoc is not installed" >&2; exit 1; }
files=$(find proto -name '*.proto' | sort)
[ -n "$files" ] || { echo "no .proto files found" >&2; exit 1; }
# shellcheck disable=SC2086
protoc -I proto --descriptor_set_out=/dev/null $files
echo "proto ok: $(echo "$files" | wc -l | tr -d ' ') file(s)"
if command -v buf >/dev/null; then
    (cd proto && buf lint)
fi
