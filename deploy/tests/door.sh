#!/usr/bin/env sh
# SPDX-License-Identifier: AGPL-3.0-only
# Through deploy/Caddyfile only the door of the relay is reached: its counters stay
# on the host. Caddy (fetched by fetch-caddy.sh) listens on loopback only; a stand-in for the
# relay answers with the path it was asked for.
#
#   deploy/tests/door.sh [Caddyfile]        exit status 0 only if every check holds
set -u
root=$(cd "$(dirname "$0")/../.." && pwd)
work=$(mktemp -d)
pids=""
trap 'for p in $pids; do kill "$p" 2>/dev/null; done; rm -rf "$work"' EXIT
caddy=$("$root/deploy/tests/fetch-caddy.sh") || exit 2
id=00112233445566778899aabbccddeeff

cat >"$work/upstream.py" <<'PY'
import http.server, sys
class Handler(http.server.BaseHTTPRequestHandler):
    def answer(self):
        body = f"{sys.argv[2]} {self.path}".encode()
        self.send_response(200)
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    do_GET = do_POST = answer
    def log_message(self, *args): pass
http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Handler).serve_forever()
PY
python3 -I "$work/upstream.py" 28480 relay & pids="$pids $!"
python3 -I "$work/upstream.py" 28081 edge & pids="$pids $!"
# A test opens no port to the world: the file listens on the address QUORUM_BIND names. One that
# knows no such setting (an old one, to see the test fail) is given it here.
file=${1:-$root/deploy/Caddyfile}
if grep -q QUORUM_BIND "$file"; then cp "$file" "$work/Caddyfile"; else
    sed '0,/^{$/s//{\n\tdefault_bind 127.0.0.1/' "$file" >"$work/Caddyfile"
fi
XDG_DATA_HOME=$work/data XDG_CONFIG_HOME=$work/config QUORUM_SITE=quorum.localhost QUORUM_BIND=127.0.0.1 \
    QUORUM_HTTP_PORT=28082 QUORUM_HTTPS_PORT=28443 QUORUM_RELAY_ID=$id \
    QUORUM_RELAY_UPSTREAM=127.0.0.1:28480 QUORUM_WEB_UPSTREAM=127.0.0.1:28081 \
    "$caddy" run --config "$work/Caddyfile" --adapter caddyfile >"$work/caddy.log" 2>&1 &
pids="$pids $!"

ask() { # method, path: what answered
    curl -sk --max-time 5 -X "$1" --resolve quorum.localhost:28443:127.0.0.1 "https://quorum.localhost:28443$2"
}
i=0
until ask GET / >/dev/null; do
    i=$((i + 1))
    [ "$i" -lt 100 ] || { echo "caddy did not start"; tail -5 "$work/caddy.log"; exit 2; }
    sleep 0.2
done

failed=0
expect() { # name, answer expected, method, path
    got=$(ask "$3" "$4")
    if [ "$got" = "$2" ]; then
        echo "ok       $1"
    else
        echo "FAILED   $1: $got"
        failed=1
    fi
}
expect "the door reaches the relay as /join" "relay /join" POST "/relay/$id/join"
expect "the counters are not reached" "edge /relay/$id/metrics" GET "/relay/$id/metrics"
expect "nor by a way around" "edge /relay/$id/join/%2e%2e/metrics" GET "/relay/$id/join/%2e%2e/metrics"
only_loopback=$(ss -tlnH | awk '$4 ~ /:(28443|28082)$/ && $4 !~ /^127\.0\.0\.1:/' | wc -l)
if [ "$only_loopback" -eq 0 ]; then echo "ok       Caddy listens on QUORUM_BIND alone"; else
    echo "FAILED   Caddy listens beyond QUORUM_BIND"; failed=1
fi
expect "another relay's door is not this one" "edge /relay/x/join" POST "/relay/x/join"
exit $failed
