# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.PresentingTest do
  @moduledoc """
  Presenting: one member at a time, in a closed room only the organizer; all members are told,
  newcomers at once.
  """
  use ExUnit.Case, async: true

  alias QuorumControl.{Room, RoomId, Rooms, Signer}

  defp new_room(opts \\ []) do
    {:ok, id} = Rooms.ensure(RoomId.generate() |> RoomId.to_text(), opts)
    id
  end

  defp arrive(id, opts \\ []) do
    test = self()
    pid = spawn_link(fn -> member(test, id, opts) end)
    assert_receive {^pid, {:entered, number}}
    {pid, number}
  end

  defp member(test, id, opts) do
    number =
      case Room.enter(id, opts) do
        {:ok, number, _others, _room} -> number
        {:gated, number, _room} -> number
      end

    send(test, {self(), {:entered, number}})
    serve(test, id)
  end

  defp serve(test, id) do
    receive do
      {:call, from, fun} -> send(from, {self(), {:done, fun.(id)}})
      :leave -> exit(:normal)
      {:room_presenter, who} -> send(test, {self(), :presenter, who})
      _other -> :ok
    end

    serve(test, id)
  end

  defp run({pid, _}, fun) do
    send(pid, {:call, self(), fun})
    assert_receive {^pid, {:done, result}}
    result
  end

  defp present(member), do: run(member, &Room.present(&1, true))
  defp stop(member), do: run(member, &Room.present(&1, false))

  # Presenter messages a member received, in order.
  defp told({pid, _} = member) do
    receive do
      {^pid, :presenter, who} -> [who | told(member)]
    after
      100 -> []
    end
  end

  defp founded(opts \\ []) do
    id = new_room(opts)
    founder = arrive(id)
    assert {:ok, 0} = run(founder, &Signer.claim/1)
    {id, founder}
  end

  test "one presents at a time: another is refused until the first stops, and all are told" do
    {id, a} = founded()
    b = arrive(id)
    assert present(a) == :ok
    assert told(a) == [elem(a, 1)]
    assert told(b) == [elem(a, 1)]
    assert present(b) == {:error, :busy}
    assert told(b) == []
    assert present(a) == :ok, "the presenter asking again keeps the floor"
    assert told(a) == []
    assert stop(b) == :ok, "one who does not present stops nothing"
    assert told(a) == []
    assert stop(a) == :ok
    assert told(a) == [nil]
    assert told(b) == [nil]
    assert present(b) == :ok
    assert told(a) == [elem(b, 1)]
  end

  test "the floor is free again when the presenter goes" do
    {id, a} = founded()
    b = arrive(id)
    assert present(b) == :ok
    assert told(a) == [elem(b, 1)]
    send(elem(b, 0), :leave)
    assert told(a) == [nil]
    assert present(a) == :ok
  end

  test "one who comes while somebody presents is told who" do
    {id, a} = founded()
    assert present(a) == :ok
    later = arrive(id)
    assert told(later) == [elem(a, 1)]
  end

  test "in a closed room only the organizer presents" do
    id = new_room()
    host = arrive(id, closed: true, host: true)
    assert {:ok, 0} = run(host, &Signer.claim/1)
    guest = arrive(id, closed: true)
    assert present(guest) == {:error, :not_inside}, "it waits to be let in"
    # Admitted, so it has the group keys.
    assert {:ok, 0} = run(guest, &Signer.claim/1)
    assert present(guest) == {:error, :not_organizer}
    assert present(host) == :ok
    assert told(host) == [elem(host, 1)]
  end

  test "one who waits to be let in neither presents nor is told" do
    {id, a} = founded()
    assert :ok = run(a, &Signer.gate/1)
    waiting = arrive(id)
    assert present(waiting) == {:error, :not_inside}
    assert present(a) == :ok
    assert told(waiting) == []
  end
end
