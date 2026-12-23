# SPDX-License-Identifier: AGPL-3.0-only

import Config

# Runtime configuration, evaluated at boot in every environment, releases included. Compile-time
# settings do not apply here.

# A release starts the server only with `PHX_SERVER=true`.
if System.get_env("PHX_SERVER") do
  config :quorum_control, QuorumControlWeb.Endpoint, server: true
end

config :quorum_control, QuorumControlWeb.Endpoint,
  http: [port: String.to_integer(System.get_env("PORT", "4000"))]

# The operator's STUN and TURN server: comma separated addresses given to browsers, and the secret
# shared with it (its `ETURNAL_SECRET`). Without them browsers connect only if they can reach each
# other.
turn_urls = "QUORUM_TURN_URLS" |> System.get_env("") |> String.split(",", trim: true)

if turn_urls != [] do
  if not Enum.all?(turn_urls, &String.match?(&1, ~r/\A(stun|turns?):[^\s,]+\z/)),
    do: raise("environment variable QUORUM_TURN_URLS must hold stun:, turn: or turns: addresses")

  turn_secret = System.get_env("QUORUM_TURN_SECRET", "")

  if Enum.any?(turn_urls, &String.starts_with?(&1, "turn")) and byte_size(turn_secret) < 32,
    do: raise("environment variable QUORUM_TURN_SECRET must be 32 characters or more")

  config :quorum_control, QuorumControl.Turn, urls: turn_urls, secret: turn_secret
end

# Who may start a room: holders of a key whose hash is in `QUORUM_FOUNDER_KEYS_FILE`
# (`deploy/founder-key.sh`). In production without the file nobody can, unless
# `QUORUM_FOUNDING=open`.
founder_keys = System.get_env("QUORUM_FOUNDER_KEYS_FILE", "")

case System.get_env("QUORUM_FOUNDING", "") do
  "open" ->
    if founder_keys != "",
      do: raise("set environment variable QUORUM_FOUNDING or QUORUM_FOUNDER_KEYS_FILE, not both")

    config :quorum_control, :founding, :open

  "" ->
    cond do
      founder_keys != "" -> config :quorum_control, :founding, {:file, founder_keys}
      config_env() == :prod -> config :quorum_control, :founding, :closed
      true -> :ok
    end

  _ ->
    raise "environment variable QUORUM_FOUNDING must be open or not set"
end

# Relay ticket settings. `QUORUM_TICKET_SECRET`: the signing secret as 64 hex digits, with the key
# number. `QUORUM_RELAYS`: comma separated relays, each 32 hex digits of id and, after `@`, the
# `host:port` probed for liveness; `QUORUM_RELAY_ID` is one relay without it. Set the secret and the
# relays together. Without tickets calls stay between browsers. `QUORUM_TICKET_LIFETIME` is the
# ticket term in seconds, 6 to 120, default 30: pages renew at half the term, and a removed member
# keeps its connection at most that long.
ticket_secret = System.get_env("QUORUM_TICKET_SECRET", "")
relay_id = System.get_env("QUORUM_RELAY_ID", "")
relay_list = System.get_env("QUORUM_RELAYS", "")

if relay_id != "" and relay_list != "",
  do: raise("set environment variable QUORUM_RELAYS or QUORUM_RELAY_ID, not both")

if ticket_secret != "" or relay_id != "" or relay_list != "" do
  hex = fn name, text, size ->
    case Base.decode16(text, case: :mixed) do
      {:ok, bytes} when byte_size(bytes) == size -> bytes
      _ -> raise("environment variable #{name} must be #{size * 2} hexadecimal digits")
    end
  end

  door = fn text ->
    with [_, host, port] <- Regex.run(~r/\A\[?([^\[\]\s@]+?)\]?:(\d{1,5})\z/, text),
         {port, ""} when port in 1..65_535 <- Integer.parse(port) do
      {String.to_charlist(host), port}
    else
      _ -> raise("environment variable QUORUM_RELAYS: a door is host:port, not #{inspect(text)}")
    end
  end

  relays =
    if relay_list != "" do
      relay_list
      |> String.split(",", trim: true)
      |> Enum.map(fn item ->
        case String.split(String.trim(item), "@", parts: 2) do
          [id] -> %{id: hex.("QUORUM_RELAYS", id, 16), door: nil}
          [id, address] -> %{id: hex.("QUORUM_RELAYS", id, 16), door: door.(address)}
        end
      end)
    else
      [%{id: hex.("QUORUM_RELAY_ID", relay_id, 16), door: nil}]
    end

  if relays |> Enum.uniq_by(& &1.id) |> length() != length(relays),
    do: raise("environment variable QUORUM_RELAYS names a relay twice")

  key_id =
    case Integer.parse(System.get_env("QUORUM_TICKET_KEY_ID", "1")) do
      {number, ""} when number in 0..4_294_967_295 ->
        number

      _ ->
        raise("environment variable QUORUM_TICKET_KEY_ID must be a number below 4294967296")
    end

  lifetime =
    case Integer.parse(System.get_env("QUORUM_TICKET_LIFETIME", "30")) do
      {seconds, ""} when seconds in 6..120 ->
        seconds

      _ ->
        raise("environment variable QUORUM_TICKET_LIFETIME must be a number of seconds, 6 to 120")
    end

  config :quorum_control, QuorumControl.Ticket,
    key_id: key_id,
    secret: hex.("QUORUM_TICKET_SECRET", ticket_secret, 32),
    lifetime: lifetime

  config :quorum_control, QuorumControl.Relays, relays
end

# Other cluster nodes as comma separated `name@host`. A node with peers must use TLS distribution
# (`QuorumControl.Cluster.check!/2`).
cluster_nodes = "QUORUM_CLUSTER_NODES" |> System.get_env("") |> String.split(",", trim: true)

if cluster_nodes != [] do
  if not Enum.all?(cluster_nodes, &String.match?(&1, ~r/\A[A-Za-z0-9_.-]+@[A-Za-z0-9_.:-]+\z/)),
    do: raise("environment variable QUORUM_CLUSTER_NODES must hold names such as quorum@10.0.0.7")

  config :quorum_control, :cluster_nodes, Enum.map(cluster_nodes, &String.to_atom(String.trim(&1)))
end

if config_env() == :prod do
  # Signs and encrypts cookies and other secrets. Production reads it from the environment so that
  # it is never committed.
  secret_key_base =
    System.get_env("SECRET_KEY_BASE") ||
      raise """
      environment variable SECRET_KEY_BASE is missing.
      You can generate one by calling: mix phx.gen.secret
      """

  # Host (with port unless 443) that browsers use, behind the TLS terminator. Socket origins are
  # checked against it, so there is no default.
  host =
    System.get_env("PHX_HOST") ||
      raise """
      environment variable PHX_HOST is missing.
      Name the host browsers use to reach the service, for example call.example.org
      (call.example.org:8443 when the port is not 443).
      """

  # The service speaks plain HTTP and trusts `X-Forwarded-Proto` (config/prod.exs), so only the TLS
  # terminator may reach it. Loopback unless configured otherwise.
  listen_ip =
    case "PHX_IP" |> System.get_env("127.0.0.1") |> String.to_charlist() |> :inet.parse_address() do
      {:ok, ip} ->
        ip

      {:error, _} ->
        raise "environment variable PHX_IP is not an IP address (for example 127.0.0.1, 10.0.0.7 or ::1)"
    end

  config :quorum_control, :dns_cluster_query, System.get_env("DNS_CLUSTER_QUERY")

  # A distributed production node uses TLS distribution only, or any node with the cookie could
  # join.
  config :quorum_control, :distribution_tls, true

  config :quorum_control, QuorumControlWeb.Endpoint,
    url: [host: host, port: 443, scheme: "https"],
    check_origin: ["https://#{host}"],
    http: [ip: listen_ip],
    secret_key_base: secret_key_base

  # TLS is terminated in front of the service.
end
