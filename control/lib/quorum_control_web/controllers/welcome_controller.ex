# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControlWeb.WelcomeController do
  @moduledoc """
  Welcome messages as opaque binary bodies, outside the signalling socket: with the ratchet tree
  they cost 1.4 to 5 KiB per member.

  `PUT` stores one for its recipients and `GET` hands it over. A batch shares one Welcome, with
  the header `quorum-readers` giving the count (default 1, at most a batch). The server never
  reads it. Storing needs, besides the room pass, `quorum-signature`: a base64 signature by the
  delivery key of the current epoch (`QuorumControl.Delivery`).
  """

  use QuorumControlWeb, :controller

  alias QuorumControl.{Limits, Room, RoomId}

  @read_chunk 1_048_576
  @read_timeout 15_000

  @doc "`PUT /rooms/:room_id/welcomes/:welcome_id`, raw body."
  def put(conn, %{"room_id" => room_text, "welcome_id" => id_text}) do
    with {:ok, room} <- RoomId.parse(room_text),
         {:ok, id} <- RoomId.parse(id_text) do
      store(conn, room, id)
    else
      {:error, _} -> fail(conn, 400, :bad_id)
    end
  end

  @doc "`GET /rooms/:room_id/welcomes/:welcome_id`."
  def take(conn, %{"room_id" => room_text, "welcome_id" => id_text}) do
    with {:ok, room} <- RoomId.parse(room_text),
         {:ok, id} <- RoomId.parse(id_text) do
      hand_over(conn, Room.take_welcome(room, id))
    else
      {:error, _} -> fail(conn, 400, :bad_id)
    end
  end

  defp hand_over(conn, {:ok, blob}) do
    conn
    |> put_resp_header("cache-control", "no-store")
    # `nil`: a binary body has no charset, which Plug would otherwise add.
    |> put_resp_content_type("application/octet-stream", nil)
    |> send_resp(200, blob)
  end

  defp hand_over(conn, {:error, reason}), do: fail(conn, 404, reason)

  defp store(conn, room, id) do
    case read_blob(conn) do
      {:ok, blob, conn} ->
        put = Room.put_welcome(room, id, blob, signature(conn), readers(conn))
        reply_for(conn, put)

      {:too_large, conn} ->
        fail(conn, 413, :too_large)

      {:error, conn} ->
        fail(conn, 400, :unreadable_body)
    end
  end

  # Non-integers become 0, which the room refuses.
  defp readers(conn) do
    case get_req_header(conn, "quorum-readers") do
      [] ->
        1

      [text] ->
        case Integer.parse(text) do
          {number, ""} -> number
          _ -> 0
        end

      _ ->
        0
    end
  end

  defp reply_for(conn, :ok), do: send_resp(conn, 201, "")
  defp reply_for(conn, {:error, :too_large}), do: fail(conn, 413, :too_large)
  defp reply_for(conn, {:error, :exists}), do: fail(conn, 409, :exists)
  defp reply_for(conn, {:error, :no_room}), do: fail(conn, 404, :no_room)
  defp reply_for(conn, {:error, :bad_signature}), do: fail(conn, 403, :bad_signature)
  defp reply_for(conn, {:error, :unclaimed}), do: fail(conn, 409, :unclaimed)
  defp reply_for(conn, {:error, :bad_readers}), do: fail(conn, 400, :bad_readers)

  defp reply_for(conn, {:error, reason}) when reason in [:too_many, :budget],
    do: fail(conn, 429, reason)

  # Memory budget full: say when to retry.
  defp reply_for(conn, {:error, :node_busy}) do
    conn |> put_resp_header("retry-after", "5") |> fail(503, :node_busy)
  end

  # A missing or malformed signature is empty, which the room refuses.
  defp signature(conn) do
    with [text] <- get_req_header(conn, "quorum-signature"),
         {:ok, bytes} <- Base.decode64(text) do
      bytes
    else
      _ -> ""
    end
  end

  # Reads one byte past the limit to tell "at" from "over".
  defp read_blob(conn) do
    max = Limits.max_welcome_bytes()
    opts = [length: max + 1, read_length: @read_chunk, read_timeout: @read_timeout]

    case Plug.Conn.read_body(conn, opts) do
      {:ok, body, conn} when byte_size(body) <= max -> {:ok, body, conn}
      {:ok, _body, conn} -> {:too_large, conn}
      {:more, _partial, conn} -> {:too_large, conn}
      {:error, _reason} -> {:error, conn}
    end
  end

  defp fail(conn, status, reason) do
    conn |> put_status(status) |> json(%{error: reason})
  end
end
