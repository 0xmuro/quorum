# Deployment

## One command

Needs a Linux host, Docker with Compose and Buildx, a DNS name pointing to the host and its public
IPv4 address.

```sh
deploy/install.sh call.example.org 203.0.113.10
```

- Images are built from the sources. The first build takes long and needs about 3.5 GB of memory
  and 5 GB of disk.
- Secrets are made once and kept in `deploy/.env` (mode 0600). Keep that file.
- **Update:** get the new sources and run the same command. Running calls are interrupted.
- **Logs:** `docker compose -f deploy/compose.yaml logs`.
- If port 80 or 443 is taken on **another** address of the host (a VPN, say), Caddy listens on the
  public address only. This does not work behind 1:1 NAT, and the script says so.
- The script changes neither the firewall nor the network. It names the ports at the end, and if
  the public address is on no interface it says which command to run.
- On `ufw`, `sudo deploy/firewall-ufw.sh 203.0.113.10` opens the ports on the public address and
  limits TURN per source address.

## Who may open a room

Only the holder of a **host key** opens a new room; guests join by link without one. Right after
installation there are no keys.

```sh
deploy/founder-key.sh add alice      # prints the key once
deploy/founder-key.sh list
deploy/founder-key.sh remove alice   # open rooms keep working
```

No restart is needed. The host keeps only hashes (`deploy/founders/keys`). A key is entered on the
page before joining ("I am the host") and stays in that browser until it is forgotten in the
settings.

## Without containers, or behind your own proxy

The control plane and `quorum-edge` speak plain HTTP and listen on loopback; only the proxy faces
the network. The control plane trusts `X-Forwarded-Proto`, so nothing but the proxy may reach it.

```sh
export PHX_HOST=call.example.org SECRET_KEY_BASE=$(cd control && mix phx.gen.secret) PHX_SERVER=true
export QUORUM_FOUNDER_KEYS_FILE=$PWD/deploy/founders/keys
deploy/founder-key.sh add alice
(cd control && MIX_ENV=prod mix phx.server) &        # 127.0.0.1:4000
QUORUM_WEB_ROOT=apps/web/build quorum-edge &          # 127.0.0.1:8080
QUORUM_SITE=call.example.org caddy run --config deploy/Caddyfile --adapter caddyfile
```

Caddy gets the certificate itself, for which ports 80 and 443 must be reachable. The access log is
off; `QUORUM_ACCESS_LOG=stderr` or `file /path` turns it on with the room pass filtered out.

With another proxy, mind these: a request body limit of at least 64 MiB, a read timeout of at
least 120 seconds, the `Upgrade` and `Connection` headers for the socket, `X-Forwarded-Proto`, and
a log format that records neither `Authorization` nor `Sec-WebSocket-Protocol`.

The files in `apps/web/build` have pre-compressed copies beside them. Deploy the folder as a whole.

## TURN

Without it a call works only where browsers can reach each other or the relay directly. Only port
3478 (UDP and TCP) is open to the outside: it relays to its own address alone.

```sh
export QUORUM_TURN_SECRET=$(openssl rand -hex 32)
TURN_ADDRESS=203.0.113.10 TURN_SECRET=$QUORUM_TURN_SECRET deploy/turn.sh
# for the control plane, before it starts:
export QUORUM_TURN_URLS="stun:turn.example.org:3478,turn:turn.example.org:3478?transport=udp,turn:turn.example.org:3478?transport=tcp"
```

- Clocks of the control plane and TURN hosts must agree (NTP): a password lives two minutes.
- eturnal has no quotas. Limit connections and bandwidth per source address in the firewall
  (`firewall-ufw.sh` shows the rules).
- For networks that allow TLS only, uncomment the lines in `eturnal.yml` and add
  `turns:turn.example.org:5349` to `QUORUM_TURN_URLS`.

## Relay

Group calls go through `quorum-relay` (`cargo build --release -p quorum-relay`). The control plane
signs tickets with a secret; the relay gets only the public key.

Control plane:

```sh
export QUORUM_TICKET_SECRET=$(openssl rand -hex 32)   # keep it out of repositories and logs
export QUORUM_TICKET_KEY_ID=1                         # a new number rotates the key
export QUORUM_RELAY_ID=$(openssl rand -hex 16)        # the same value on the relay
```

Set both the secret and the relay or neither. `QUORUM_TICKET_LIFETIME` (6 to 120 seconds,
default 30) is how soon a removed member loses the media connection, and how long a call survives
without the control plane.

Relay:

```sh
export QUORUM_RELAY_ID=...                 # as above
export QUORUM_RELAY_KEYS=1:PUBLIC_KEY      # from QuorumControl.Ticket.public/1; two while rotating
export QUORUM_RELAY_ANNOUNCE=203.0.113.10  # the public address
export QUORUM_RELAY_UDP_PORT=3480          # this port and the next ones, one per thread
export QUORUM_RELAY_HTTP=127.0.0.1:8480    # for the proxy only
export QUORUM_RELAY_TRUST_PROXY=1          # take the client address from X-Forwarded-For
quorum-relay
```

The proxy sends `/relay/<id>/join` to the HTTP address. The UDP ports are open to the outside. On
Linux, set `net.core.rmem_max` and `net.core.wmem_max` to at least 4 MiB. Counters are at
`/metrics` on loopback.

## Several relays

Give the control plane a list instead of `QUORUM_RELAY_ID`:

```sh
export QUORUM_RELAYS="ID1@10.0.0.5:8480,ID2@10.0.0.6:8480"
```

A room gets the least loaded relay that answers. The proxy needs one route per relay:
`handle_path /relay/ID1/* { reverse_proxy 10.0.0.5:8480 }`.

## Control plane cluster

Nodes hold rooms together: a room lives on one with a copy on another. Erlang distribution gives a
peer the power to run code, so it is **TLS only, with certificates of your own CA**, and its ports
(and `epmd`, 4369) stay on a private network. A node that is given peers without TLS does not start.

```sh
cat > /etc/quorum/dist.conf <<'CONF'
[{server, [{certfile, "/etc/quorum/node.pem"}, {keyfile, "/etc/quorum/node.key"}, {cacertfile, "/etc/quorum/ca.pem"},
           {verify, verify_peer}, {fail_if_no_peer_cert, true}, {secure_renegotiate, true}]},
 {client, [{certfile, "/etc/quorum/node.pem"}, {keyfile, "/etc/quorum/node.key"}, {cacertfile, "/etc/quorum/ca.pem"},
           {verify, verify_peer}, {secure_renegotiate, true}, {server_name_indication, disable}]}].
CONF
QUORUM_CLUSTER_NODES=quorum@10.0.0.8 MIX_ENV=prod elixir --name quorum@10.0.0.7 \
  --erl "-proto_dist inet_tls -ssl_dist_optfile /etc/quorum/dist.conf -kernel net_ticktime 15" -S mix phx.server
```

Trust rests on the CA: node names are not matched against certificates. Keep the cookie in
`~/.erlang.cookie` with mode 400. The proxy may send to any live node. A network split gives two
rooms until it heals. This has been tested with several nodes on one machine only.
