# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControlWeb.WelcomeControllerTest do
  # Changes the application environment (limits), so not async.
  use QuorumControlWeb.ConnCase, async: false

  alias QuorumControl.{Delivery, RoomId, Rooms, Signer}
  alias QuorumControlWeb.Pass

  setup do
    previous = Application.get_env(:quorum_control, :limits)

    on_exit(fn ->
      if previous == nil,
        do: Application.delete_env(:quorum_control, :limits),
        else: Application.put_env(:quorum_control, :limits, previous)
    end)

    {pass, text} = Pass.new()
    {:ok, id} = Rooms.ensure(text)
    {:ok, 0} = Signer.claim(id)

    %{
      conn: admitted(pass),
      pass: pass,
      room: text,
      welcome: RoomId.generate() |> RoomId.to_text()
    }
  end

  # A new request with a room pass.
  defp admitted(pass), do: put_req_header(build_conn(), "authorization", "Quorum " <> pass)

  # Stores a Welcome as a first-epoch member does.
  defp put_blob(conn, room, welcome, body, key \\ Signer.key()) do
    conn
    |> signed(room, welcome, body, key)
    |> put_req_header("content-type", "application/octet-stream")
    |> put("/rooms/#{room}/welcomes/#{welcome}", body)
  end

  defp signed(conn, room, welcome, body, key) do
    with {:ok, room} <- RoomId.parse(room),
         {:ok, id} <- RoomId.parse(welcome) do
      message = Delivery.welcome_message(room, 0, id, Delivery.digest(body))
      put_req_header(conn, "quorum-signature", Base.encode64(Signer.sign(key, message)))
    else
      _ -> conn
    end
  end

  test "the Welcome of a batch says how many it is for", %{
    pass: pass,
    conn: conn,
    room: room,
    welcome: welcome
  } do
    two = put_req_header(conn, "quorum-readers", "2")
    assert response(put_blob(two, room, welcome, "tree"), 201)
    assert response(get(admitted(pass), "/rooms/#{room}/welcomes/#{welcome}"), 200) == "tree"
    assert response(get(admitted(pass), "/rooms/#{room}/welcomes/#{welcome}"), 200) == "tree"
    assert response(get(admitted(pass), "/rooms/#{room}/welcomes/#{welcome}"), 404)

    for readers <- ["0", "101", "two", "1.5", ""] do
      other = RoomId.generate() |> RoomId.to_text()
      many = put_req_header(admitted(pass), "quorum-readers", readers)
      assert json_response(put_blob(many, room, other, "x"), 400) == %{"error" => "bad_readers"}
    end
  end

  test "a Welcome is stored and handed over once, byte for byte", %{
    pass: pass,
    conn: conn,
    room: room,
    welcome: welcome
  } do
    blob = :crypto.strong_rand_bytes(300_000)
    assert response(put_blob(conn, room, welcome, blob), 201)

    taken = get(admitted(pass), "/rooms/#{room}/welcomes/#{welcome}")
    assert response(taken, 200) == blob
    assert get_resp_header(taken, "content-type") == ["application/octet-stream"]
    assert get_resp_header(taken, "cache-control") == ["no-store"]

    assert json_response(get(admitted(pass), "/rooms/#{room}/welcomes/#{welcome}"), 404) == %{
             "error" => "not_found"
           }
  end

  test "exactly the limit is accepted and one byte more is refused", %{
    pass: pass,
    conn: conn,
    room: room
  } do
    Application.put_env(:quorum_control, :limits,
      max_welcome_bytes: 1_000,
      welcome_max_bytes_per_room: 2_000
    )

    assert response(
             put_blob(conn, room, RoomId.to_text(RoomId.generate()), :binary.copy("w", 1_000)),
             201
           )

    too_big =
      put_blob(admitted(pass), room, RoomId.to_text(RoomId.generate()), :binary.copy("w", 1_001))

    assert json_response(too_big, 413) == %{"error" => "too_large"}
  end

  test "a second Welcome under the same id is a conflict", %{
    pass: pass,
    conn: conn,
    room: room,
    welcome: welcome
  } do
    assert response(put_blob(conn, room, welcome, "one"), 201)

    assert json_response(put_blob(admitted(pass), room, welcome, "two"), 409) == %{
             "error" => "exists"
           }
  end

  test "a room that is not running is 404 and a malformed Welcome id is 400", %{
    conn: conn,
    pass: pass,
    room: room,
    welcome: welcome
  } do
    {other_pass, other} = Pass.new()

    assert json_response(put_blob(admitted(other_pass), other, welcome, "x"), 404) == %{
             "error" => "no_room"
           }

    assert json_response(put_blob(conn, room, "not-an-id", "x"), 400) == %{"error" => "bad_id"}

    assert json_response(get(admitted(pass), "/rooms/#{room}/welcomes/UPPERCASE"), 400) == %{
             "error" => "bad_id"
           }
  end

  test "the routes open only to the pass of the room named", %{
    pass: pass,
    room: room,
    welcome: welcome
  } do
    {another, _} = Pass.new()
    unauthorized = %{"error" => "unauthorized"}

    headers = [
      nil,
      "Quorum " <> another,
      "Bearer " <> pass,
      pass,
      "Quorum " <> pass <> "A",
      "Quorum "
    ]

    for header <- headers do
      conn =
        if header,
          do: put_req_header(build_conn(), "authorization", header),
          else: build_conn()

      assert json_response(put_blob(conn, room, welcome, "x"), 401) == unauthorized, inspect(header)
      assert json_response(get(conn, "/rooms/#{room}/welcomes/#{welcome}"), 401) == unauthorized
    end

    assert json_response(put_blob(admitted(pass), "not-a-room", welcome, "x"), 401) ==
             unauthorized

    # None of them stored anything.
    assert json_response(get(admitted(pass), "/rooms/#{room}/welcomes/#{welcome}"), 404)
  end

  test "a Welcome takes a signature by the key of the room's epoch", %{
    pass: pass,
    room: room,
    welcome: welcome
  } do
    refused = %{"error" => "bad_signature"}
    theirs = Signer.key("someone with the link")
    assert json_response(put_blob(admitted(pass), room, welcome, "w", theirs), 403) == refused

    for header <- [nil, "!!!", Base.encode64("short")] do
      conn = admitted(pass)
      conn = if header, do: put_req_header(conn, "quorum-signature", header), else: conn

      conn =
        conn
        |> put_req_header("content-type", "application/octet-stream")
        |> put("/rooms/#{room}/welcomes/#{welcome}", "w")

      assert json_response(conn, 403) == refused, inspect(header)
    end

    {other_pass, other} = Pass.new()
    {:ok, _} = Rooms.ensure(other)
    unclaimed = put_blob(admitted(other_pass), other, welcome, "w")
    assert json_response(unclaimed, 409) == %{"error" => "unclaimed"}
  end

  test "a full node answers 503 and says when to try again", %{
    conn: conn,
    room: room,
    welcome: welcome
  } do
    previous = Application.get_env(:quorum_control, :memory_budget)

    on_exit(fn ->
      if previous == nil,
        do: Application.delete_env(:quorum_control, :memory_budget),
        else: Application.put_env(:quorum_control, :memory_budget, previous)
    end)

    Application.put_env(:quorum_control, :memory_budget, QuorumControl.Budget.used() + 10)
    response = put_blob(conn, room, welcome, :binary.copy("w", 1_000))
    assert json_response(response, 503) == %{"error" => "node_busy"}
    assert get_resp_header(response, "retry-after") == ["5"]
  end
end
