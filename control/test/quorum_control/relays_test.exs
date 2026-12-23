# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.RelaysTest do
  @moduledoc "Which relay a room gets and when a relay is gone."
  # Changes application environment and limits, so not async.
  use ExUnit.Case, async: false

  alias QuorumControl.{Cluster, Relays, RoomId}

  @a :binary.copy(<<0xA>>, 16)
  @b :binary.copy(<<0xB>>, 16)

  setup do
    on_exit(fn ->
      Application.delete_env(:quorum_control, Relays)
      Application.delete_env(:quorum_control, :limits)
    end)
  end

  defp relays(list), do: Application.put_env(:quorum_control, Relays, list)

  # A process holding relay `id`, like a room.
  defp holder(id) do
    test = self()

    pid =
      spawn_link(fn ->
        Relays.join(id)
        send(test, :joined)

        receive do
          :stop -> :ok
        end
      end)

    assert_receive :joined
    pid
  end

  test "a room is given the relay that fewer rooms hold, and with none configured no relay" do
    relays([])
    assert Relays.choose(RoomId.generate()) == nil

    relays([%{id: @a, door: nil}, %{id: @b, door: nil}])
    base_a = Relays.rooms(@a)
    base_b = Relays.rooms(@b)
    extra = if base_a <= base_b, do: @a, else: @b
    for _ <- 0..abs(base_a - base_b), do: holder(extra)

    other = if extra == @a, do: @b, else: @a
    for _ <- 1..10, do: assert(Relays.choose(RoomId.generate()) == other)
  end

  test "among relays that hold as many rooms, rooms spread by their hash" do
    relays([
      %{id: :binary.copy(<<0x21>>, 16), door: nil},
      %{id: :binary.copy(<<0x22>>, 16), door: nil}
    ])

    chosen = for _ <- 1..200, do: Relays.choose(RoomId.generate())
    counts = Enum.frequencies(chosen)
    assert map_size(counts) == 2
    assert Enum.all?(Map.values(counts), &(&1 > 60))
  end

  test "a relay asked to be passed over is passed over, and an unknown relay is never alive" do
    relays([%{id: @a, door: nil}, %{id: @b, door: nil}])
    for _ <- 1..20, do: assert(Relays.choose(RoomId.generate(), @a) == @b)
    refute Relays.alive?(:binary.copy(<<0xC>>, 16))
    assert Relays.alive?(@a)
  end

  test "a relay whose door does not answer is gone once it has been so for long enough" do
    {:ok, listener} = :gen_tcp.listen(0, [:binary, active: false, ip: {127, 0, 0, 1}])
    {:ok, open} = :inet.port(listener)
    {:ok, closed_socket} = :gen_tcp.listen(0, [:binary, active: false, ip: {127, 0, 0, 1}])
    {:ok, closed} = :inet.port(closed_socket)
    :gen_tcp.close(closed_socket)

    relays([%{id: @a, door: {~c"127.0.0.1", open}}, %{id: @b, door: {~c"127.0.0.1", closed}}])

    check = fn ->
      send(Relays, :check)
      _ = :sys.get_state(Relays)
    end

    # Briefly unreachable: still given.
    Application.put_env(:quorum_control, :limits, relay_down_ms: 60_000)
    check.()
    assert Relays.alive?(@b)

    # Unreachable past the limit: skipped.
    Application.put_env(:quorum_control, :limits, relay_down_ms: 0)
    check.()
    refute Relays.alive?(@b)
    assert Relays.alive?(@a)
    for _ <- 1..10, do: assert(Relays.choose(RoomId.generate()) == @a)

    # Reachable again: given.
    {:ok, again} = :gen_tcp.listen(closed, [:binary, active: false, ip: {127, 0, 0, 1}])
    check.()
    assert Relays.alive?(@b)
    :gen_tcp.close(again)
    :gen_tcp.close(listener)
  end

  test "a node told of others refuses to start without distribution over TLS" do
    assert Cluster.check!(false, :error) == :ok
    assert Cluster.check!(true, {:ok, [[~c"inet_tls"]]}) == :ok
    assert Cluster.check!(true, {:ok, [[~c"inet6_tls"]]}) == :ok
    assert_raise RuntimeError, ~r/over TLS/, fn -> Cluster.check!(true, :error) end
    assert_raise RuntimeError, ~r/over TLS/, fn -> Cluster.check!(true, {:ok, [[~c"inet_tcp"]]}) end

    # With peers: always; in production: when distributed; otherwise not.
    assert Cluster.tls_needed?(false, true, false)
    assert Cluster.tls_needed?(true, false, true)
    refute Cluster.tls_needed?(false, false, true)
    refute Cluster.tls_needed?(true, false, false)
  end
end
