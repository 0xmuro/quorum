#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Removes stale build output so target/ stays bounded; everything removed can be rebuilt.
#
#   - Older hashed builds of a crate next to the newest (libclient_ffi-<hash>.a is 250 MB each).
#   - Incremental sessions unused for two days, then the oldest until at most MAX_INCREMENTAL_MB
#     (default 4096) remain.
#
# Run by hand or by check-rust.sh. `--dry-run` only lists, `--quiet` prints only removals,
# KEEP_BUILDS=1 disables it.
set -eu
cd "$(dirname "$0")/.."

dry_run=0
quiet=0
for argument in "$@"; do
    case "$argument" in
        --dry-run) dry_run=1 ;;
        --quiet) quiet=1 ;;
        *) echo "usage: $0 [--dry-run] [--quiet]" >&2; exit 2 ;;
    esac
done
if [ "${KEEP_BUILDS:-0}" = 1 ] || [ ! -d target ]; then
    exit 0
fi

list=$(mktemp)
trap 'rm -f "$list"' EXIT

# Older duplicates per deps directory: same name and extension, other hash.
for deps in target/*/deps target/*/*/deps; do
    [ -d "$deps" ] || continue
    # Newest first; the first of each name is kept.
    (cd "$deps" && ls -t) |
        sed -E -n 's/^(.*)-[0-9a-f]{16}(\.[A-Za-z0-9]+)?$/&\t\1\2/p' |
        awk -F'\t' -v dir="$deps" 'seen[$2]++ { print dir "/" $1 }' >>"$list"
done
# Sessions unused for two days.
limit=$(( ${MAX_INCREMENTAL_MB:-4096} * 1024 ))
for incremental in target/*/incremental target/*/*/incremental; do
    [ -d "$incremental" ] || continue
    find "$incremental" -mindepth 1 -maxdepth 1 -type d -mtime +2 >>"$list"
    # Then the oldest of the rest, if still too large.
    total=$(du -sk "$incremental" | cut -f1)
    removed=$(find "$incremental" -mindepth 1 -maxdepth 1 -type d -mtime +2 -print0 |
        xargs -0 du -sk 2>/dev/null | awk '{ sum += $1 } END { print sum + 0 }')
    total=$((total - removed))
    if [ "$total" -gt "$limit" ]; then
        (cd "$incremental" && ls -tr) | while IFS= read -r name; do
            [ "$total" -gt "$limit" ] || break
            [ -n "$(find "$incremental/$name" -maxdepth 0 -mtime +2 2>/dev/null)" ] && continue
            size=$(du -sk "$incremental/$name" | cut -f1)
            echo "$incremental/$name" >>"$list"
            total=$((total - size))
        done
    fi
done

count=$(wc -l <"$list" | tr -d ' ')
if [ "$count" -eq 0 ]; then
    [ "$quiet" = 1 ] || echo "Nothing to remove."
    exit 0
fi
kilobytes=$(tr '\n' '\0' <"$list" | xargs -0 du -sk 2>/dev/null | awk '{ sum += $1 } END { print sum + 0 }')
if [ "$dry_run" = 1 ]; then
    echo "Would remove $count items, about $((kilobytes / 1024)) MiB."
    exit 0
fi
tr '\n' '\0' <"$list" | xargs -0 rm -rf
echo "Removed $count old build items, about $((kilobytes / 1024)) MiB."
