# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControl.Rooms do
  @moduledoc """
  Finds or starts rooms; the only place that turns an external id into a room.
  """

  alias QuorumControl.{Budget, Room, RoomId}

  @supervisor QuorumControl.RoomSupervisor

  @doc """
  The room for an id in text form, started if it runs nowhere in the cluster. A room whose node is
  gone is taken over by its standby now, never started again beside it.

  `may_start:` is asked only before starting a *new* room; `false` gives `{:error, :not_founded}`.
  Other options are those of `QuorumControl.Room`.

  `{:error, :too_many_rooms}` at the node's room limit, `{:error, :node_busy}` for a new room when
  the memory budget is nearly used.
  """
  @spec ensure(term(), keyword()) ::
          {:ok, RoomId.t()}
          | {:error, RoomId.error() | :not_founded | :too_many_rooms | :node_busy | :no_room}
  def ensure(text, opts \\ []) do
    with {:ok, room_id} <- RoomId.parse(text) do
      find(room_id, opts)
    end
  end

  # The fast path first. Otherwise, under the room's lock (the one its standby takes over with): a
  # found standby is asked to take over after releasing the lock, which it takes itself; with
  # neither, start the room. `:global` names are synchronised first, since a newly connected node
  # may not know where rooms are.
  defp find(room_id, opts) do
    cond do
      Room.whereis(room_id) -> {:ok, room_id}
      Node.list() != [] and QuorumControl.Cluster.sync() != :ok -> {:error, :no_room}
      true -> locked(room_id, opts)
    end
  end

  defp locked(room_id, opts) do
    case Room.locked(room_id, fn -> look(room_id, opts) end, 5) do
      {:standby, standby} -> taken_over(room_id, standby)
      :aborted -> {:error, :no_room}
      other -> other
    end
  end

  defp look(room_id, opts) do
    cond do
      Room.whereis(room_id) -> {:ok, room_id}
      standby = Room.standby(room_id) -> {:standby, standby}
      true -> start(room_id, opts)
    end
  end

  defp taken_over(room_id, standby) do
    case Room.promote(standby) do
      :ok -> {:ok, room_id}
      {:error, _} -> {:error, :no_room}
    end
  end

  defp start(room_id, opts) do
    {may_start, opts} = Keyword.pop(opts, :may_start, fn -> true end)

    cond do
      not may_start.() -> {:error, :not_founded}
      not Budget.admit_room?() -> {:error, :node_busy}
      true -> started(room_id, opts)
    end
  end

  defp started(room_id, opts) do
    case DynamicSupervisor.start_child(@supervisor, {Room, {room_id, opts}}) do
      {:ok, _pid} -> {:ok, room_id}
      {:error, {:already_started, _pid}} -> {:ok, room_id}
      {:error, :max_children} -> {:error, :too_many_rooms}
    end
  end
end
