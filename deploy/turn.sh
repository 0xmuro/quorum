#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Runs the deployment's STUN and TURN server: eturnal with deploy/eturnal.yml in a container without
# capabilities that can write only to a temporary directory.
#
# TURN_ADDRESS=203.0.113.10 TURN_SECRET=... deploy/turn.sh [docker run options]
#
# TURN_ADDRESS  IPv4 address browsers reach this host at TURN_SECRET   the control plane's
# QUORUM_TURN_SECRET, 32 characters or more TURN_NAME     container name (quorum-turn)
#
# Without options the container uses the host network (Linux). Open only 3478, UDP and TCP.
# STUN_SERVICE=false stops the image asking a third party for its address.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
: "${TURN_ADDRESS:?is not set}"
: "${TURN_SECRET:?is not set}"
case $TURN_ADDRESS in
*[!0-9.]*)
    echo "TURN_ADDRESS is not an IPv4 address" >&2
    exit 1
    ;;
esac
if [ "${#TURN_SECRET}" -lt 32 ]; then
    echo "TURN_SECRET must be 32 characters or more" >&2
    exit 1
fi
[ "$#" -gt 0 ] || set -- --network host
image=ghcr.io/processone/eturnal@sha256:88258657ba5e82bd52e58ad3735899ee1b4bddcec08a33aa73dee1671eb2c949

name=${TURN_NAME:-quorum-turn}
export ETURNAL_SECRET="$TURN_SECRET" TURN_ADDRESS
docker run -d --name "$name" --restart unless-stopped \
    --read-only --cap-drop ALL --security-opt no-new-privileges \
    --tmpfs /opt/eturnal/run:uid=9000,gid=9000 \
    -e ETURNAL_SECRET -e TURN_ADDRESS -e STUN_SERVICE=false \
    -v "$here/eturnal.yml:/opt/eturnal/template.yml:ro" \
    -v "$here/turn-start.sh:/opt/eturnal/start.sh:ro" \
    "$@" --entrypoint /sbin/tini "$image" -- /bin/sh /opt/eturnal/start.sh >/dev/null

# Fail unless it comes up and answers, so no server restarts unseen.
i=0
until [ "$(docker inspect -f '{{.State.Health.Status}}' "$name" 2>/dev/null)" = healthy ]; do
    i=$((i + 1))
    if [ "$i" -gt 60 ] || [ "$(docker inspect -f '{{.RestartCount}}' "$name")" -gt 0 ]; then
        docker logs "$name" 2>&1 | grep -v '^run.sh:' | tail -6 >&2
        docker rm -f "$name" >/dev/null
        echo "the TURN server did not start" >&2
        exit 1
    fi
    sleep 1
done
echo "$name is up"
