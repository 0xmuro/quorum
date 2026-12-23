# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.UserSocket do
  @moduledoc """
  The signalling socket. It opens only with a pass (`QuorumControl.Access`) sent in the
  WebSocket protocol header (`authToken`), never the URL, and may join only that pass's room.
  """

  use Phoenix.Socket

  alias QuorumControl.Access

  channel "room:*", QuorumControlWeb.RoomChannel

  @impl true
  def connect(_params, socket, %{auth_token: pass}) do
    case Access.room_for(pass) do
      {:ok, room, organizer} ->
        {:ok, assign(socket, admitted_room: room, organizer: organizer)}

      :error ->
        :error
    end
  end

  def connect(_params, _socket, _connect_info), do: :error

  @impl true
  def id(_socket), do: nil
end
