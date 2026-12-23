# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.RuntimeConfigTest do
  # Production endpoint settings as a release reads them, which protect the service behind the TLS
  # terminator.
  use ExUnit.Case, async: false

  @runtime Path.expand("../../config/runtime.exs", __DIR__)
  @base %{"SECRET_KEY_BASE" => String.duplicate("k", 64), "PHX_HOST" => "call.example.org"}

  @names ~w(SECRET_KEY_BASE PHX_HOST PHX_IP PORT PHX_SERVER DNS_CLUSTER_QUERY
            QUORUM_TURN_URLS QUORUM_TURN_SECRET QUORUM_TICKET_SECRET QUORUM_TICKET_KEY_ID
            QUORUM_TICKET_LIFETIME
            QUORUM_RELAY_ID QUORUM_RELAYS QUORUM_CLUSTER_NODES
            QUORUM_FOUNDING QUORUM_FOUNDER_KEYS_FILE)

  defp endpoint(env \\ %{}), do: read(env) |> Keyword.fetch!(QuorumControlWeb.Endpoint)

  defp read(env) do
    wanted = Map.merge(@base, env)
    names = @names
    before = Map.new(names, &{&1, System.get_env(&1)})

    try do
      Enum.each(names, &System.delete_env/1)
      Enum.each(wanted, fn {name, value} -> System.put_env(name, value) end)

      @runtime
      |> Config.Reader.read!(env: :prod)
      |> Keyword.fetch!(:quorum_control)
    after
      Enum.each(before, fn
        {name, nil} -> System.delete_env(name)
        {name, value} -> System.put_env(name, value)
      end)
    end
  end

  test "the service listens on the loopback address unless told otherwise" do
    assert endpoint()[:http][:ip] == {127, 0, 0, 1}
  end

  test "a private network address is taken from PHX_IP, in both families" do
    assert endpoint(%{"PHX_IP" => "10.0.0.7"})[:http][:ip] == {10, 0, 0, 7}
    assert endpoint(%{"PHX_IP" => "::1"})[:http][:ip] == {0, 0, 0, 0, 0, 0, 0, 1}
  end

  test "an address that is no address is refused, not turned into something wider" do
    for bad <- ["", "localhost", "0.0.0.0.0", "999.1.1.1"] do
      assert_raise RuntimeError, ~r/PHX_IP/, fn -> endpoint(%{"PHX_IP" => bad}) end
    end
  end

  test "the host browsers reach the service at must be named, and sockets are checked against it" do
    config = endpoint()
    assert config[:check_origin] == ["https://call.example.org"]
    assert config[:url] == [host: "call.example.org", port: 443, scheme: "https"]

    names = ["PHX_HOST"]
    saved = Map.new(names, &{&1, System.get_env(&1)})

    try do
      assert_raise RuntimeError, ~r/PHX_HOST/, fn -> endpoint_without_host() end
    after
      Enum.each(saved, fn
        {name, nil} -> System.delete_env(name)
        {name, value} -> System.put_env(name, value)
      end)
    end
  end

  test "a port other than 443 is part of the host the origin is checked against" do
    assert endpoint(%{"PHX_HOST" => "localhost:8443"})[:check_origin] == ["https://localhost:8443"]
  end

  test "the TURN server is named by the operator, with a secret that is not a short one" do
    secret = String.duplicate("s", 32)
    urls = "stun:t.example:3478,turn:t.example:3478?transport=udp,turns:t.example:5349"

    config = read(%{"QUORUM_TURN_URLS" => urls, "QUORUM_TURN_SECRET" => secret})
    assert config[QuorumControl.Turn] == [urls: String.split(urls, ","), secret: secret]
    assert read(%{})[QuorumControl.Turn] == nil
    assert read(%{"QUORUM_TURN_URLS" => "stun:t.example"})[QuorumControl.Turn][:secret] == ""

    for bad <- ["http://t.example", "t.example:3478", "turn: t.example", "stun:a,nonsense"] do
      assert_raise RuntimeError, ~r/QUORUM_TURN_URLS/, fn ->
        read(%{"QUORUM_TURN_URLS" => bad, "QUORUM_TURN_SECRET" => secret})
      end
    end

    for short <- [nil, "", String.duplicate("s", 31)] do
      env = %{"QUORUM_TURN_URLS" => "turn:t.example"}
      env = if short, do: Map.put(env, "QUORUM_TURN_SECRET", short), else: env
      assert_raise RuntimeError, ~r/QUORUM_TURN_SECRET/, fn -> read(env) end
    end
  end

  test "several relays are read with the doors they are tried at, each once, and never with the one relay" do
    secret = String.duplicate("ab", 32)
    a = String.duplicate("01", 16)
    b = String.duplicate("02", 16)
    c = String.duplicate("03", 16)
    list = "#{a}@10.0.0.5:8480, #{b}@[::1]:9000,#{c}"

    relays =
      read(%{"QUORUM_TICKET_SECRET" => secret, "QUORUM_RELAYS" => list})[QuorumControl.Relays]

    assert relays == [
             %{id: Base.decode16!(a), door: {~c"10.0.0.5", 8480}},
             %{id: Base.decode16!(b), door: {~c"::1", 9000}},
             %{id: Base.decode16!(c), door: nil}
           ]

    for bad <- ["#{a}@host", "#{a}@host:0", "#{a}@host:70000", "#{a}@a b:1"] do
      assert_raise RuntimeError, ~r/QUORUM_RELAYS: a door/, fn ->
        read(%{"QUORUM_TICKET_SECRET" => secret, "QUORUM_RELAYS" => bad})
      end
    end

    assert_raise RuntimeError, ~r/twice/, fn ->
      read(%{"QUORUM_TICKET_SECRET" => secret, "QUORUM_RELAYS" => "#{a},#{a}@h:1"})
    end

    assert_raise RuntimeError, ~r/not both/, fn ->
      read(%{"QUORUM_TICKET_SECRET" => secret, "QUORUM_RELAYS" => a, "QUORUM_RELAY_ID" => a})
    end

    assert_raise RuntimeError, ~r/QUORUM_TICKET_SECRET/, fn -> read(%{"QUORUM_RELAYS" => a}) end
  end

  test "a production node that is distributed at all must speak distribution over TLS" do
    assert read(%{})[:distribution_tls] == true
  end

  test "the other nodes of a cluster are read by name, and nothing else is taken for one" do
    nodes = read(%{"QUORUM_CLUSTER_NODES" => "quorum@10.0.0.7,quorum@node-b.internal"})
    assert nodes[:cluster_nodes] == [:"quorum@10.0.0.7", :"quorum@node-b.internal"]
    assert read(%{})[:cluster_nodes] == nil

    for bad <- ["quorum", "quorum@", "a b@c", "quorum@host;rm"] do
      assert_raise RuntimeError, ~r/QUORUM_CLUSTER_NODES/, fn ->
        read(%{"QUORUM_CLUSTER_NODES" => bad})
      end
    end
  end

  test "the key of the tickets and the relay they are for are read, together or not at all" do
    secret = String.duplicate("ab", 32)
    relay = String.duplicate("01", 16)
    env = %{"QUORUM_TICKET_SECRET" => secret, "QUORUM_RELAY_ID" => relay}

    config = read(env)[QuorumControl.Ticket]
    assert config[:key_id] == 1
    assert config[:secret] == Base.decode16!(secret, case: :lower)
    assert read(env)[QuorumControl.Relays] == [%{id: Base.decode16!(relay), door: nil}]

    assert read(Map.put(env, "QUORUM_TICKET_KEY_ID", "4294967295"))[QuorumControl.Ticket][:key_id] ==
             4_294_967_295

    assert read(%{})[QuorumControl.Ticket] == nil

    assert_raise RuntimeError, ~r/QUORUM_RELAY_ID/, fn ->
      read(%{"QUORUM_TICKET_SECRET" => secret})
    end

    assert_raise RuntimeError, ~r/QUORUM_TICKET_SECRET/, fn ->
      read(%{"QUORUM_RELAY_ID" => relay})
    end

    for bad <- [
          "",
          "ab",
          String.duplicate("z", 64),
          String.duplicate("ab", 31),
          String.duplicate("ab", 33)
        ] do
      assert_raise RuntimeError, ~r/QUORUM_TICKET_SECRET/, fn ->
        read(%{env | "QUORUM_TICKET_SECRET" => bad})
      end
    end

    for bad <- ["", "x", "-1", "4294967296", "1.5"] do
      assert_raise RuntimeError, ~r/QUORUM_TICKET_KEY_ID/, fn ->
        read(Map.put(env, "QUORUM_TICKET_KEY_ID", bad))
      end
    end

    # Ticket term: the longest a removed member keeps its relay connection.
    assert config[:lifetime] == 30
    assert read(Map.put(env, "QUORUM_TICKET_LIFETIME", "6"))[QuorumControl.Ticket][:lifetime] == 6

    assert read(Map.put(env, "QUORUM_TICKET_LIFETIME", "120"))[QuorumControl.Ticket][:lifetime] ==
             120

    for bad <- ["", "x", "5", "121", "0", "-1", "30s"] do
      assert_raise RuntimeError, ~r/QUORUM_TICKET_LIFETIME/, fn ->
        read(Map.put(env, "QUORUM_TICKET_LIFETIME", bad))
      end
    end
  end

  defp endpoint_without_host do
    System.delete_env("PHX_HOST")
    System.put_env("SECRET_KEY_BASE", @base["SECRET_KEY_BASE"])
    Config.Reader.read!(@runtime, env: :prod)
  end

  test "in production nobody starts a room unless the operator says who may" do
    assert read(%{})[:founding] == :closed
    assert read(%{"QUORUM_FOUNDING" => ""})[:founding] == :closed

    assert read(%{"QUORUM_FOUNDER_KEYS_FILE" => "/etc/quorum/founders"})[:founding] ==
             {:file, "/etc/quorum/founders"}

    assert read(%{"QUORUM_FOUNDING" => "open"})[:founding] == :open

    for env <- [
          %{"QUORUM_FOUNDING" => "Open"},
          %{"QUORUM_FOUNDING" => "closed"},
          %{"QUORUM_FOUNDING" => "open", "QUORUM_FOUNDER_KEYS_FILE" => "/x"}
        ] do
      assert_raise RuntimeError, ~r/QUORUM_FOUNDING/, fn -> read(env) end
    end
  end
end
