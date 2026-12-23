#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Fetches a Caddy release for door.sh, checks the archive against the checksum list of the same
# release and unpacks only the binary into ~/.cache/quorum/tools (nothing is installed system-wide).
# The checksum list comes from the same host as the archive, so this catches a damaged download, not
# a compromised release: the release is also signed (cosign), which this script does not check.
#
#   ./fetch-caddy.sh [version]      prints the path of the binary
set -eu
version=${1:-2.11.9}
case "$(uname -s)-$(uname -m)" in
Darwin-arm64) os=mac_arm64 ;;
Darwin-x86_64) os=mac_amd64 ;;
Linux-x86_64) os=linux_amd64 ;;
Linux-aarch64) os=linux_arm64 ;;
*) echo "no Caddy release known for this system" >&2; exit 1 ;;
esac
dir=${QUORUM_TOOLS:-$HOME/.cache/quorum/tools}/caddy-$version
if [ -x "$dir/caddy" ]; then
    echo "$dir/caddy"
    exit 0
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
base=https://github.com/caddyserver/caddy/releases/download/v$version
archive=caddy_${version}_$os.tar.gz
curl -fsSL "$base/$archive" -o "$work/$archive"
curl -fsSL "$base/caddy_${version}_checksums.txt" -o "$work/sums"
want=$(grep " $archive\$" "$work/sums" | cut -d' ' -f1)
have=$(shasum -a 512 "$work/$archive" | cut -d' ' -f1)
if [ -z "$want" ] || [ "$want" != "$have" ]; then
    echo "the checksum of $archive does not match the release's list" >&2
    exit 1
fi
mkdir -p "$dir"
tar -xzf "$work/$archive" -C "$dir" caddy
echo "$dir/caddy"
