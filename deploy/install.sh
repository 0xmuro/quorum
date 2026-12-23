#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Installs or updates a self-hosted Quorum on this host.
#
# deploy/install.sh call.example.org 203.0.113.10
#
# Arguments: the site name and the host's public IPv4 address. The first run creates secrets in
# deploy/.env; later runs keep them, rebuild from the current sources and restart what changed. The
# host's firewall and network are not changed.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
env_file=$here/.env
# Source of the host's addresses; a test overrides it.
fib_trie=${QUORUM_FIB_TRIE:-/proc/net/fib_trie}

die() {
    echo "install: $*" >&2
    exit 1
}

[ "$#" -eq 2 ] || die "usage: deploy/install.sh <name of the site> <public IPv4 address>"
site=$1
address=$2
case $site in
*[!a-z0-9.-]* | .* | -* | *.) die "the name of the site is a DNS name in lower case, without a scheme or a port" ;;
*.*) ;;
*) die "the name of the site has no dot: a certificate is made for a public DNS name" ;;
esac
echo "$address" | awk -F. 'NF != 4 { exit 1 } { for (i = 1; i <= 4; i++) if ($i !~ /^[0-9]+$/ || $i > 255) exit 1 }' ||
    die "$address is not an IPv4 address"

for tool in docker ss ip od awk; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is not installed"
done
docker compose version >/dev/null 2>&1 || die "Docker Compose (docker compose) is not installed"
# The legacy builder skips download checksums and ignores Dockerfile.dockerignore, which would send
# deploy/.env into the build, so BuildKit is required.
docker buildx version >/dev/null 2>&1 || die "Docker Buildx (docker buildx) is not installed"
docker info >/dev/null 2>&1 || die "Docker does not answer: is it running, and may this user use it?"

# The TURN server sends only to its own address, which must be on an interface.
awk -v address="$address" '
    $1 == "|--" { last = $2 }
    /\/32 host LOCAL/ && last == address { found = 1 }
    END { exit !found }' "$fib_trie" ||
    die "$address is on no interface of this host. If it is translated to the host (NAT 1:1):
    ip addr add $address/32 dev lo
and keep that at boot. Then run this again."

kept() { # name: the value deploy/.env holds, or nothing
    [ -f "$env_file" ] || return 0
    sed -n "s/^$1=//p" "$env_file" | head -n 1
}
random() { # bytes, as hexadecimal digits
    od -An -v -N"$1" -tx1 /dev/urandom | tr -d ' \n'
}

cores=$(getconf _NPROCESSORS_ONLN)
[ "$cores" -le 8 ] || cores=8
shards=$(kept QUORUM_RELAY_SHARDS)
shards=${shards:-$cores}

# Caddy's listen address: all (empty), or only the public one where something else holds 80 or 443
# on another address. Later runs keep the choice.
bind=$(kept QUORUM_BIND)

# Ports are checked only while nothing of ours runs, since it holds them.
running=
[ ! -f "$env_file" ] || running=$(docker compose -f "$here/compose.yaml" ps -q)
if [ -z "$running" ]; then
    media=3480
    last=$((media + shards - 1))
    # "proto/port" of conflicts, and "elsewhere" for 80 or 443 taken on another address.
    found=$(ss -tulnH | awk -v media="$media" -v last="$last" -v address="$address" '
        { proto = $1; port = $5; sub(/.*:/, "", port); port += 0; at = $5; sub(/:[0-9]+$/, "", at); sub(/%.*/, "", at) }
        proto == "tcp" && (port == 80 || port == 443) {
            if (at == "0.0.0.0" || at == "*" || at == "[::]" || at == address) print proto "/" port
            else print "elsewhere"
        }
        proto == "tcp" && (port == 3478 || port == 4000 || port == 8080 || port == 8480) { print proto "/" port }
        proto == "udp" && (port == 3478 || (port >= media && port <= last)) { print proto "/" port }' | sort -u)
    busy=$(echo "$found" | grep -v '^elsewhere$' | tr '\n' ' ' | sed 's/^ *$//')
    [ -z "$busy" ] || die "these ports are in use: $busy"
    bind=
    if echo "$found" | grep -qx elsewhere; then
        # Behind NAT, packets arrive at the private address and binding would miss them.
        ! ip -o -4 addr show dev lo | grep -qF " $address/" ||
            die "port 80 or 443 is taken on another address, and $address is translated to this host (NAT):
Caddy cannot listen on it alone. Free the ports and run this again."
        bind=$address
    fi
fi

# Secrets are created once. A missing one is not regenerated, which would silently change a key in
# use.
if [ -f "$env_file" ]; then
    for name in SECRET_KEY_BASE QUORUM_TICKET_SECRET QUORUM_TURN_SECRET QUORUM_RELAY_ID; do
        [ -n "$(kept "$name")" ] || die "$env_file has no $name; restore it, or remove the file to start anew"
    done
fi
value() { # name, bytes: the kept one, or a new one
    have=$(kept "$1")
    if [ -n "$have" ]; then echo "$have"; else random "$2"; fi
}
secret_key_base=$(value SECRET_KEY_BASE 64)
ticket_secret=$(value QUORUM_TICKET_SECRET 32)
turn_secret=$(value QUORUM_TURN_SECRET 32)
relay_id=$(value QUORUM_RELAY_ID 16)

umask 077
next=$env_file.new
trap 'rm -f "$next"' EXIT
write_env() { # the public key of the relay's tickets
    {
        echo "# Written by deploy/install.sh. The secrets of this installation: keep them private."
        echo "QUORUM_SITE=$site"
        echo "QUORUM_ADDRESS=$address"
        echo "QUORUM_BIND=$bind"
        echo "QUORUM_RELAY_ID=$relay_id"
        echo "QUORUM_RELAY_SHARDS=$shards"
        echo "QUORUM_RELAY_KEY=$1"
        echo "SECRET_KEY_BASE=$secret_key_base"
        echo "QUORUM_TICKET_SECRET=$ticket_secret"
        echo "QUORUM_TURN_SECRET=$turn_secret"
    } >"$next"
}
compose() {
    docker compose --env-file "$next" -f "$here/compose.yaml" "$@"
}

# Founder key hashes (deploy/founder-key.sh), read by the control plane as another container user.
# Later runs keep them.
founders=$here/founders
mkdir -p "$founders"
[ -f "$founders/keys" ] || : >"$founders/keys"
chmod 755 "$founders"
chmod 644 "$founders/keys"

echo "Building the images from the sources. The first time takes long."
write_env pending
compose build

# The relay gets the public half of the control plane's ticket key. The secret enters the container
# by environment, not command line.
relay_key=$(QUORUM_TICKET_SECRET=$ticket_secret docker run --rm --network none \
    -e QUORUM_TICKET_SECRET -e QUORUM_RELAY_ID="$relay_id" -e SECRET_KEY_BASE="$(random 64)" \
    -e PHX_HOST="$site" -e PHX_SERVER= quorum-control:local \
    /opt/quorum_control/bin/quorum_control eval \
    '"QUORUM_TICKET_SECRET" |> System.fetch_env!() |> Base.decode16!(case: :mixed) |> QuorumControl.Ticket.public() |> Base.encode16(case: :lower) |> IO.puts()')
case $relay_key in
*[!0-9a-f]* | "") die "the control plane gave no public key for the tickets" ;;
esac
[ "${#relay_key}" -eq 64 ] || die "the control plane gave no public key for the tickets"

write_env "$relay_key"
mv "$next" "$env_file"

docker compose -f "$here/compose.yaml" up -d --wait --wait-timeout 180 ||
    die "a service did not come up; see: docker compose -f $here/compose.yaml logs"

cat <<END

Quorum is running: https://$site
Open in the firewall:
    TCP 80, 443      the site (80 also for the certificate)
    UDP and TCP 3478 TURN
    UDP 3480-$((3480 + shards - 1))    the media of group calls
END
if ! grep -q . "$founders/keys"; then
    cat <<END

Nobody can open a room yet. Make a key for each person who may:
    $here/founder-key.sh add <name>
END
fi
