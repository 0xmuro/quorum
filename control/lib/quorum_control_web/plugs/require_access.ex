# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControlWeb.RequireAccess do
  @moduledoc """
  Admits a request only with its room's pass (`QuorumControl.Access`): `Authorization: Quorum
  <pass>`.
  """

  import Plug.Conn

  alias QuorumControl.{Access, RoomId}

  @behaviour Plug

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    with ["Quorum " <> pass] <- get_req_header(conn, "authorization"),
         {:ok, room, _organizer} <- Access.room_for(pass),
         {:ok, ^room} <- RoomId.parse(conn.path_params["room_id"]) do
      conn
    else
      _ ->
        conn
        |> put_resp_content_type("application/json")
        |> send_resp(401, ~s({"error":"unauthorized"}))
        |> halt()
    end
  end
end
