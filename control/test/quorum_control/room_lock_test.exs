# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.RoomLockTest do
  @moduledoc """
  A room is started and taken over under the lock of its name; a lock that is not
  let go makes the one who asks for the room hear "busy", not wait for ever.
  """
  use ExUnit.Case, async: true

  alias QuorumControl.{Room, RoomId, Rooms}

  test "asking for a room whose lock is held answers busy instead of waiting for ever" do
    text = RoomId.to_text(RoomId.generate())
    {:ok, id} = RoomId.parse(text)
    test = self()

    holder =
      spawn_link(fn ->
        true = :global.set_lock({{Room, id}, self()}, [node()])
        send(test, :held)

        receive do
          :let_go -> :ok
        end
      end)

    assert_receive :held
    asking = Task.async(fn -> Rooms.ensure(text) end)
    assert {:ok, {:error, :no_room}} = Task.yield(asking, 15_000) || Task.shutdown(asking)
    send(holder, :let_go)
  end
end
