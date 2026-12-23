# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControlWeb.CallChannelTest do
  @moduledoc "Call membership and signals."
  use ExUnit.Case, async: true

  import Phoenix.ChannelTest

  alias QuorumControl.Limits
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint

  # A new room: pass and topic.
  defp topic do
    {pass, text} = Pass.new()
    {pass, "room:" <> text}
  end

  defp enter({pass, topic}, params \\ %{}) do
    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    subscribe_and_join(socket, RoomChannel, topic, params)
  end

  # Two members whose channels push to the test.
  defp call do
    topic = topic()
    {:ok, %{member: first, others: []}, a} = enter(topic)
    {:ok, %{member: second, others: [^first]}, b} = enter(topic)
    assert_push "peers_joined", %{members: [^second]}
    {topic, {first, a}, {second, b}}
  end

  # Bytes for a member, as a client sends them.
  defp passing(to, data \\ "AQE="), do: %{"to" => to, "data" => data}

  # A waiting newcomer gets no member-only messages.
  test "one who waits its turn gets no commits until the room releases it" do
    {topic, {_first, a}, {second, b}} = call()
    {_pass, "room:" <> text} = topic
    {:ok, room} = QuorumControl.RoomId.parse(text)

    ref = push(a, "claim", QuorumControl.Signer.claim_fields(room))
    assert_reply ref, :ok
    # Released at once; the next waits in this window.
    ref = push(b, "queue", %{})
    assert_reply ref, :ok, %{position: 0}
    assert_push "queue", %{position: 0, others: [_]}
    assert_push "admit", %{members: [^second]}

    ref = push(b, "queue", %{})
    assert_reply ref, :ok, %{position: 1}
    ref = push(a, "commit", QuorumControl.Signer.commit_fields(room, 0, "unreadable"))
    assert_reply ref, :ok
    refute_push "commit", _, 200

    # After the window it is released and gets commits again.
    pid = QuorumControl.Room.whereis(room)
    :sys.replace_state(pid, &%{&1 | released_at: &1.released_at - Limits.admit_window_ms()})
    send(pid, :release)
    assert_push "queue", %{position: 0}
    ref = push(a, "commit", QuorumControl.Signer.commit_fields(room, 1, "readable"))
    assert_reply ref, :ok
    assert_push "commit", %{epoch: 2}
  end

  test "one who joins to wait is told of nobody until the room releases it" do
    {_pass, "room:" <> text} = room = topic()
    {:ok, id} = QuorumControl.RoomId.parse(text)
    {:ok, %{member: first}, a} = enter(room)
    {:ok, %{member: second, others: []}, _b} = enter(room, %{"wait" => true})
    assert_push "queue", %{position: 1}
    refute_push "peers_joined", _, 100

    ref = push(a, "claim", QuorumControl.Signer.claim_fields(id))
    assert_reply ref, :ok
    assert_push "queue", %{position: 0, others: [^first]}
    assert_push "peers_joined", %{members: [^second]}
  end

  test "one who joined to wait gets no commits while it waits" do
    {_pass, "room:" <> text} = room = topic()
    {:ok, id} = QuorumControl.RoomId.parse(text)
    {:ok, _, a} = enter(room)
    pid = QuorumControl.Room.whereis(id)
    :sys.replace_state(pid, &put_in(&1.limits.max_members, 3))
    ref = push(a, "claim", QuorumControl.Signer.claim_fields(id))
    assert_reply ref, :ok

    # The first is released at once; the second waits for it to get in.
    {:ok, _, _} = enter(room, %{"wait" => true})
    assert_push "queue", %{position: 0}
    {:ok, _, _} = enter(room, %{"wait" => true})
    assert_push "queue", %{position: 1}

    ref = push(a, "commit", QuorumControl.Signer.commit_fields(id, 0, "unreadable"))
    assert_reply ref, :ok
    # Only to the released one.
    assert_push "commit", %{epoch: 1}
    refute_push "commit", _, 200
  end

  test "a member can have newcomers wait: the join says so, and the member is asked" do
    {_pass, "room:" <> text} = room = topic()
    {:ok, id} = QuorumControl.RoomId.parse(text)
    {:ok, %{gated: false}, a} = enter(room)
    ref = push(a, "claim", QuorumControl.Signer.claim_fields(id))
    assert_reply ref, :ok
    ref = push(a, "gate", QuorumControl.Signer.gate_fields(id))
    assert_reply ref, :ok
    {:ok, %{member: second, others: [], gated: true}, _b} = enter(room)
    assert_push "knock", %{member: ^second}
    refute_push "peers_joined", _, 100
    # Nor other member-only messages.
    ref = push(a, "commit", QuorumControl.Signer.commit_fields(id, 0, "unreadable"))
    assert_reply ref, :ok
    refute_push "commit", _, 200
  end

  test "a closed room takes the organizer by its signature and has the others wait" do
    {pass, text, proof} = Pass.closed()
    room = {pass, "room:" <> text}
    {:ok, id} = QuorumControl.RoomId.parse(text)

    {:ok, %{member: early, others: [], gated: true}, b} = enter(room)

    for wrong <- [Base.encode64(:binary.copy(<<1>>, 64)), "not base64", 7] do
      assert {:error, %{reason: "not_admitted"}} = enter(room, %{"host" => wrong})
    end

    ref = push(b, "claim", QuorumControl.Signer.claim_fields(id))
    assert_reply ref, :error, %{reason: "not_host"}

    {:ok, %{others: [], gated: false}, a} = enter(room, %{"host" => proof})
    ref = push(a, "claim", QuorumControl.Signer.claim_fields(id))
    assert_reply ref, :ok
    assert_push "knock", %{member: ^early}

    {:ok, %{gated: false}, _again} = enter(room, %{"host" => proof})
    assert_push "replaced", %{}
    assert_push "held", %{}
  end

  test "an open room has no organizer to be" do
    {_pass, _topic, proof} = Pass.closed()
    assert {:error, %{reason: "not_admitted"}} = enter(topic(), %{"host" => proof})
  end

  test "members are numbered and a third finds the room full" do
    {topic, {1, _}, {2, _}} = call()
    assert {:error, %{reason: "room_full"}} = enter(topic)
  end

  test "a signal reaches the other member, from whoever sent it, with the known fields only" do
    {_topic, {first, a}, {second, _b}} = call()

    forged = Map.merge(passing(second), %{"from" => 999, "extra" => "dropped"})
    ref = push(a, "signal", forged)
    assert_reply ref, :ok

    assert_push "signal", received
    assert received == %{"from" => first, "data" => "AQE="}
  end

  test "a signal to oneself or to nobody is refused" do
    {_topic, {first, a}, {_second, _b}} = call()

    for to <- [first, 77] do
      ref = push(a, "signal", passing(to))
      assert_reply ref, :error, %{reason: "unknown_member"}
    end

    refute_push "signal", _
  end

  test "malformed signals get an error reply, not a crash" do
    {_topic, {_first, a}, {to, _b}} = call()

    bad = [
      %{},
      %{"to" => to},
      Map.delete(passing(to), "to"),
      %{passing(to) | "to" => "2"},
      %{passing(to) | "to" => 0},
      %{passing(to) | "data" => ""},
      %{passing(to) | "data" => 5},
      %{passing(to) | "data" => "AQE"},
      %{passing(to) | "data" => "not base64!"},
      %{"to" => to, "negotiation" => 1, "kind" => "offer", "sdp" => "v=0"}
    ]

    for message <- bad do
      ref = push(a, "signal", message)
      assert_reply ref, :error, %{reason: "bad_request"}
    end

    refute_push "signal", _
  end

  test "sizes: exactly the limit passes, one byte more does not" do
    {_topic, {_first, a}, {to, _b}} = call()
    of = fn size -> passing(to, Base.encode64(:binary.copy(<<1>>, size))) end

    ref = push(a, "signal", of.(Limits.max_signal_bytes()))
    assert_reply ref, :ok
    assert_push "signal", _

    ref = push(a, "signal", of.(Limits.max_signal_bytes() + 1))
    assert_reply ref, :error, %{reason: "payload_too_large"}
    refute_push "signal", _
  end

  test "a member who leaves is announced, and the place is free again" do
    {topic, {_first, _a}, {second, b}} = call()
    Process.unlink(b.channel_pid)
    ref = leave(b)
    assert_reply ref, :ok
    assert_push "peers_left", %{members: [^second]}

    assert {:ok, %{member: 3, others: [1]}, _} = enter(topic)
  end

  test "a member whose connection dies is announced too" do
    {_topic, {_first, _a}, {second, b}} = call()
    Process.unlink(b.channel_pid)
    Process.exit(b.channel_pid, :kill)
    assert_push "peers_left", %{members: [^second]}
  end
end
