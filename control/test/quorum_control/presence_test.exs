# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.PresenceTest do
  @moduledoc """
  Arrivals and departures are reported as lists, one message per member for a batch: 3000 members
  joining in batches of 100 take about 45 000 messages instead of 4.5 million.
  """
  use ExUnit.Case, async: true

  alias QuorumControl.{Room, RoomId, Rooms, Signer}

  defp new_room do
    text = RoomId.generate() |> RoomId.to_text()
    {:ok, id} = Rooms.ensure(text, max_batch: 5, crowd_from: 1_000, max_members: 100)
    id
  end

  # A member process forwarding room messages.
  defp member(id, asks \\ []) do
    test = self()

    pid =
      spawn(fn ->
        {:ok, number, _others, _room} = Room.enter(id, asks)
        send(test, {:entered, self(), number})
        loop(test, id)
      end)

    assert_receive {:entered, ^pid, number}
    {pid, number}
  end

  defp loop(test, id) do
    receive do
      {:run, fun} ->
        send(test, {:ran, fun.(id)})
        loop(test, id)

      message ->
        send(test, {:heard, self(), message})
        loop(test, id)
    end
  end

  defp run({pid, _number}, fun) do
    send(pid, {:run, fun})
    assert_receive {:ran, result}
    result
  end

  test "a batch let in at once is told in one message to each who is inside" do
    id = new_room()
    {inside, _} = insider = member(id)
    # Nobody holds the keys yet, so all waiting are held.
    waiting = for _ <- 1..5, do: member(id, wait: true) |> elem(1)
    assert {:ok, 0} = run(insider, &Signer.claim/1)

    assert_receive {:heard, ^inside, {:room_peers_joined, told}}
    assert Enum.sort(told) == Enum.sort(waiting)
    refute_receive {:heard, ^inside, {:room_peers_joined, _}}, 200
  end

  test "many who went at once are told in one message to each who stays" do
    id = new_room()
    {inside, _} = insider = member(id)
    assert {:ok, 0} = run(insider, &Signer.claim/1)
    gone = for _ <- 1..5, do: member(id)

    for {_pid, number} <- gone,
        do: assert_receive({:heard, ^inside, {:room_peers_joined, [^number]}})

    # All leave while the room is busy, as when their node goes.
    room = Room.whereis(id)
    :sys.suspend(room)

    for {pid, _} <- gone do
      ref = Process.monitor(pid)
      Process.exit(pid, :kill)
      assert_receive {:DOWN, ^ref, :process, ^pid, :killed}
    end

    :sys.resume(room)
    assert_receive {:heard, ^inside, {:room_peers_left, told}}
    assert Enum.sort(told) == gone |> Enum.map(&elem(&1, 1)) |> Enum.sort()
    refute_receive {:heard, ^inside, {:room_peers_left, _}}, 200
  end
end
