# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.RoomChannelTest do
  use ExUnit.Case, async: true

  import Phoenix.ChannelTest

  alias QuorumControl.{RoomId, Signer}
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  defp room do
    {pass, text} = Pass.new()
    {pass, "room:" <> text}
  end

  defp join_room({pass, topic}, joined \\ nil) do
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    subscribe_and_join(socket, RoomChannel, joined || topic)
  end

  test "joining a well-formed room works" do
    assert {:ok, _reply, _socket} = join_room(room())
  end

  test "a channel whose room went watches the room that took it over only if that one knows it" do
    {_pass, "room:" <> text} = made = room()
    {:ok, _, socket} = join_room(made)
    Process.unlink(socket.channel_pid)
    channel = Process.monitor(socket.channel_pid)
    room = QuorumControl.Room.whereis(room_id(made))

    # The room crashes without a standby and a new empty one starts at once; it does not know the
    # member, so the channel ends and the client rejoins.
    gone = Process.monitor(room)
    Process.exit(room, :kill)
    assert_receive {:DOWN, ^gone, :process, ^room, :killed}
    fresh = start_again(text, room)
    assert fresh != room
    # Well before the 3 s successor wait ends.
    assert_receive {:DOWN, ^channel, :process, _, :shutdown}, 1_500
  end

  # Starts the room of `text` again once `old` is gone.
  defp start_again(text, old) do
    {:ok, id} = QuorumControl.Rooms.ensure(text)

    case QuorumControl.Room.whereis(id) do
      pid when is_pid(pid) and pid != old -> pid
      _ -> start_again(text, old)
    end
  end

  test "a malformed room id is refused" do
    assert {:error, %{reason: "invalid_room"}} = join_room(room(), "room:not-a-room")

    assert {:error, %{reason: "invalid_room"}} =
             join_room(room(), "room:" <> String.upcase(String.duplicate("ab", 16)))
  end

  defp room_id({_pass, "room:" <> text}) do
    {:ok, id} = RoomId.parse(text)
    id
  end

  # A room with a member whose group claimed it.
  defp claimed do
    made = room()
    {:ok, _, socket} = join_room(made)
    ref = push(socket, "claim", Signer.claim_fields(room_id(made)))
    assert_reply ref, :ok, %{epoch: 0}
    {made, room_id(made), socket}
  end

  test "a commit is ordered, answered and passed to the others" do
    {made, id, socket} = claimed()
    {:ok, _, _other} = join_room(made)
    commit = Signer.commit_fields(id, 0, "opaque mls commit")

    ref = push(socket, "commit", commit)
    assert_reply ref, :ok, %{epoch: 1}
    payload = commit["payload"]
    assert_push "commit", %{epoch: 1, payload: ^payload}

    ref = push(socket, "commit", commit)
    assert_reply ref, :error, %{reason: "stale_epoch", epoch: 1}
  end

  test "one member presents at a time, and every member hears who" do
    {made, _id, socket} = claimed()
    {:ok, _, other} = join_room(made)
    ref = push(socket, "present", %{"on" => true})
    assert_reply ref, :ok
    assert_push "presenter", %{member: presenter} when is_integer(presenter)
    ref = push(other, "present", %{"on" => true})
    assert_reply ref, :error, %{reason: "busy"}
    ref = push(socket, "present", %{"on" => false})
    assert_reply ref, :ok
    assert_push "presenter", %{member: nil}
    ref = push(other, "present", %{"on" => "yes"})
    assert_reply ref, :error, %{reason: "bad_request"}
  end

  test "someone with the link who is not a member of the group moves nothing" do
    {made, id, member} = claimed()
    {:ok, _, stranger} = join_room(made)
    theirs = Signer.key("someone with the link")

    ref = push(stranger, "claim", Signer.claim_fields(id, 0, theirs))
    assert_reply ref, :error, %{reason: "claimed", epoch: 0}

    ref = push(stranger, "commit", Signer.commit_fields(id, 0, "junk", theirs))
    assert_reply ref, :error, %{reason: "bad_signature"}

    unsigned = %{Signer.commit_fields(id, 0, "junk") | "signature" => Base.encode64(<<0::512>>)}
    ref = push(stranger, "commit", unsigned)
    assert_reply ref, :error, %{reason: "bad_signature"}

    ref = push(member, "commit", Signer.commit_fields(id, 0, "the members' own"))
    assert_reply ref, :ok, %{epoch: 1}
  end

  test "malformed requests get an error reply, not a crash" do
    {_, id, socket} = claimed()
    commit = Signer.commit_fields(id, 0, "commit")
    claim = Signer.claim_fields(id)

    for {event, message, reason} <- [
          {"commit", %{commit | "payload" => "***not base64***"}, "bad_payload"},
          {"commit", %{commit | "next_key" => 5}, "bad_payload"},
          {"commit", %{commit | "from_epoch" => -1}, "bad_request"},
          {"commit", %{commit | "from_epoch" => 18_446_744_073_709_551_616}, "bad_request"},
          {"commit", Map.delete(commit, "signature"), "bad_request"},
          {"commit", %{commit | "signature" => Base.encode64("short")}, "bad_signature"},
          {"claim", %{claim | "epoch" => "0"}, "bad_request"},
          {"claim", %{claim | "key" => Base.encode64("short")}, "bad_signature"},
          {"unknown", %{}, "bad_request"}
        ] do
      ref = push(socket, event, message)
      assert_reply ref, :error, %{reason: ^reason}
    end
  end
end
