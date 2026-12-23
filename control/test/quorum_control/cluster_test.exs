# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.ClusterTest do
  @moduledoc """
  A room on a cluster of real nodes: one process for all, a standby on another node holding every
  step, and loss or stop of the room's node unnoticed by members elsewhere. A restarted node does
  not break rooms for others.
  """
  # Starts nodes and distributes this one, so not async.
  use ExUnit.Case, async: false

  import Phoenix.ChannelTest

  alias QuorumControl.{Delivery, Peers, Relays, Room, RoomId, Rooms, Signer, Ticket}
  alias QuorumControlWeb.{Pass, RoomChannel, UserSocket}

  @endpoint QuorumControlWeb.Endpoint
  @moduletag :cluster

  setup_all do
    Peers.distributed!()
  end

  # A room running on `node`, with its id.
  defp room_on(node) do
    text = RoomId.to_text(RoomId.generate())
    {:ok, id} = :erpc.call(node, Rooms, :ensure, [text, [max_members: 8]])
    {id, text}
  end

  # Waits for a standby holding the room's state: a room retries a second after an unready node
  # (`Limits.standby_retry_ms/0`), so up to 5 s.
  defp await_standby(id, until \\ System.monotonic_time(:millisecond) + 5_000) do
    case Room.standby(id) do
      nil ->
        if System.monotonic_time(:millisecond) > until, do: raise("the room found no standby")
        :global.sync()
        _ = :sys.get_state(Room.whereis(id))
        await_standby(id, until)

      pid ->
        pid
    end
  end

  defp replicated(state), do: Map.take(state, fields())

  defp fields do
    ~w(room_id limits pacing unseen coming gated knockers organizer presenter queue
       insiders released released_at members last_member epoch delivery_key holders log log_count
       log_bytes welcomes welcome_bytes last_commit relay)a
  end

  test "a room is one process for every node, wherever it is asked for" do
    {_a, node_a} = Peers.start()
    {_b, node_b} = Peers.start()
    {id, text} = room_on(node_a)

    room = Room.whereis(id)
    assert node(room) == node_a
    assert {:ok, ^id} = Rooms.ensure(text)
    assert {:ok, ^id} = :erpc.call(node_b, Rooms, :ensure, [text])
    assert Room.whereis(id) == room
    assert :erpc.call(node_b, Room, :whereis, [id]) == room
  end

  test "the standby is on another node and holds every step the room took, before anyone heard of it" do
    {_a, node_a} = Peers.start()
    {_b, _node_b} = Peers.start()
    {id, _text} = room_on(node_a)
    standby = await_standby(id)
    assert node(standby) != node_a

    {first, one} = Peers.member(node(), id)
    {second, _two} = Peers.member(node(), id)
    assert {:ok, 0} = Peers.act(first, Signer, :claim, [id])
    assert {:ok, 0} = Peers.act(second, Signer, :claim, [id])
    assert {:ok, 1} = Peers.act(first, Signer, :commit, [id, 0, "a commit"])
    assert :ok = Peers.act(first, Signer, :welcome, [id, <<1::128>>, "a welcome", 1])
    assert :ok = Peers.act(second, Room, :present, [id, true])

    room = :sys.get_state(Room.whereis(id))
    copy = :sys.get_state(standby)
    assert replicated(copy) == replicated(room)
    assert copy.epoch == 1 and copy.last_member == 2 and copy.presenter == 2
    assert Map.has_key?(copy.members, one)
  end

  test "nobody hears of a step before the standby holds it" do
    {_a, _node_a} = Peers.start()
    {id, _text} = room_on(node())
    standby = await_standby(id)
    {inside, _} = Peers.member(node(), id)

    :sys.suspend(standby)
    coming = Task.async(fn -> Peers.member(node(), id) end)
    refute_receive {:heard, ^inside, {:room_peers_joined, _}}, 500

    :sys.resume(standby)
    assert_receive {:heard, ^inside, {:room_peers_joined, [newcomer]}}
    assert {_pid, ^newcomer} = Task.await(coming)
    assert Map.has_key?(:sys.get_state(standby).members, newcomer)
  end

  for {how, ends} <- [{"is lost", :crash}, {"is stopped", :stop}] do
    test "when the room's node #{how}, its members elsewhere keep their numbers, the epoch and its key" do
      {peer_a, node_a} = Peers.start()
      {_b, node_b} = Peers.start()
      {id, _text} = room_on(node_a)
      _ = await_standby(id)

      {here, mine} = Peers.member(node(), id)
      {there, theirs} = Peers.member(node_b, id)
      {lost, gone} = Peers.member(node_a, id)
      {lost_too, gone_too} = Peers.member(node_a, id)
      assert {:ok, 0} = Peers.act(here, Signer, :claim, [id])
      assert {:ok, 1} = Peers.act(there, Signer, :commit, [id, 0, "a commit"])
      _ = {lost, lost_too}

      room = Room.whereis(id)

      case unquote(ends) do
        :crash -> Peers.crash(node_a)
        :stop -> Peers.stop(peer_a, node_a)
      end

      successor = Room.successor(id, room)
      assert is_pid(successor) and node(successor) != node_a

      # Same numbers, epoch and key: a commit from epoch 1 is accepted.
      assert Peers.act(here, Room, :whoami, [successor]) == mine
      assert Peers.act(there, Room, :whoami, [successor]) == theirs
      assert {:ok, 2} = Peers.act(here, Signer, :commit, [id, 1, "after the node went"])

      # Members of the lost node are reported to each remaining one in one message.
      gone_both = Enum.sort([gone, gone_too])
      assert_receive {:heard, ^here, {:room_peers_left, left}}
      assert Enum.sort(left) == gone_both
      assert_receive {:heard, ^there, {:room_peers_left, left}}
      assert Enum.sort(left) == gone_both
      refute_receive {:heard, _, {:room_peers_left, _}}, 200

      # The new primary has a standby again on the remaining node.
      assert :sys.get_state(successor).pair.role == :primary
      assert node(await_standby(id)) in ([node(), node_b] -- [node(successor)])
    end
  end

  test "a room taken over when no other node was left gets a standby when one comes" do
    {_a, node_a} = Peers.start()
    {id, _text} = room_on(node_a)
    _ = await_standby(id)
    {here, mine} = Peers.member(node(), id)
    room = Room.whereis(id)
    Peers.crash(node_a)
    successor = Room.successor(id, room)
    assert node(successor) == node()
    assert Room.standby(id) == nil

    {_b, node_b} = Peers.start()
    assert node(await_standby(id)) == node_b
    assert Peers.act(here, Room, :whoami, [successor]) == mine
  end

  test "a standby cut off from a room that still runs does not take it over" do
    {_a, node_a} = Peers.start()
    {id, _text} = room_on(node_a)
    standby = await_standby(id)
    assert node(standby) == node()
    room = Room.whereis(id)
    {there, _} = Peers.member(node_a, id)
    assert {:ok, 0} = Peers.act(there, Signer, :claim, [id])
    watched = Process.monitor(standby)

    # The link between two nodes drops while both and the room run on.
    true = Node.disconnect(node_a)

    # The standby must end by itself (`:normal`) and not become a second room, which `:global` would
    # later kill.
    assert_receive {:DOWN, ^watched, :process, ^standby, :normal}, 5_000
    :global.sync()
    assert Room.whereis(id) == room
    assert {:ok, 1} = Peers.act(there, Signer, :commit, [id, 0, "after the cut"])
  end

  test "a Welcome left before the takeover keeps its time on the clock of the node that took over" do
    {_a, node_a} = Peers.start()
    # Monotonic clocks differ per node: the room's is 1000 s behind the standby's.
    text = RoomId.to_text(RoomId.generate())
    opts = [max_members: 8, welcome_ttl: 30_000, clock: &Peers.behind/0]
    {:ok, id} = :erpc.call(node_a, Rooms, :ensure, [text, opts])
    assert node(await_standby(id)) == node()
    {here, _} = Peers.member(node(), id)
    assert {:ok, 0} = Peers.act(here, Signer, :claim, [id])
    assert :ok = Peers.act(here, Signer, :welcome, [id, <<9::128>>, "a welcome"])

    room = Room.whereis(id)
    Peers.crash(node_a)
    _ = Room.successor(id, room)

    # 30 s on the room's clock stay 30 s on the successor's; read unconverted they would be 1000 s
    # past.
    assert {:ok, "a welcome"} = Room.take_welcome(id, <<9::128>>)
  end

  test "a member's channel on another node does not notice that the room's node went" do
    {_a, node_a} = Peers.start()
    {_b, _node_b} = Peers.start()
    {pass, text} = Pass.new()
    {:ok, id} = RoomId.parse(text)
    {:ok, ^id} = :erpc.call(node_a, Rooms, :ensure, [text])
    _ = await_standby(id)

    {:ok, socket} = connect(UserSocket, %{}, connect_info: %{auth_token: pass})
    {:ok, %{member: me}, channel} = subscribe_and_join(socket, RoomChannel, "room:" <> text, %{})
    Process.flag(:trap_exit, true)
    ref = push(channel, "claim", Signer.claim_fields(id))
    assert_reply ref, :ok
    {_lost, gone} = Peers.member(node_a, id)
    assert_push "peers_joined", %{members: [^gone]}

    Peers.crash(node_a)

    assert_push "peers_left", %{members: [^gone]}, 5_000
    ref = push(channel, "commit", Signer.commit_fields(id, 0, "after the node went"))
    assert_reply ref, :ok, %{epoch: 1}
    successor = :sys.get_state(Room.whereis(id))
    assert successor.pids[channel.channel_pid] == me
    pid = channel.channel_pid
    refute_received {:EXIT, ^pid, _}
  end

  test "a commit asked again of the room that took over is answered as accepted only for its author" do
    {_a, node_a} = Peers.start()
    {id, _text} = room_on(node_a)
    {author, _} = Peers.member(node(), id)
    {other, _} = Peers.member(node(), id)
    assert {:ok, 0} = Peers.act(author, Signer, :claim, [id])
    assert {:ok, 1} = Peers.act(author, Signer, :commit, [id, 0, "the commit"])

    payload = "the commit"
    key = Signer.key()
    digest = Delivery.digest(payload)
    signature = Signer.sign(key, Delivery.commit_message(id, 0, key.public, digest))
    again = {:again, {:commit, 0, payload, digest, key.public, signature}}
    room = Room.whereis(id)

    assert {:ok, 1} = Peers.act(author, GenServer, :call, [room, again])
    assert {:error, {:stale_epoch, 1}} = Peers.act(other, GenServer, :call, [room, again])
    assert {:error, {:stale_epoch, 1}} = Peers.act(author, Signer, :commit, [id, 0, payload])
  end

  test "who goes with a node is told to the others in one message, however many they were" do
    {_a, node_a} = Peers.start()
    {id, _text} = room_on(node())
    {here, _} = Peers.member(node(), id, [])
    assert {:ok, 0} = Peers.act(here, Signer, :claim, [id])
    many = for _ <- 1..6, do: Peers.member(node_a, id) |> elem(1)

    for member <- many, do: assert_receive({:heard, ^here, {:room_peers_joined, [^member]}})

    Peers.crash(node_a)
    assert_receive {:heard, ^here, {:room_peers_left, left}}
    assert Enum.sort(left) == Enum.sort(many)
    refute_receive {:heard, ^here, {:room_peers_left, _}}, 200
  end

  test "the relay of a room is kept by the room that takes over" do
    relays = [%{id: :binary.copy(<<1>>, 16), door: nil}, %{id: :binary.copy(<<2>>, 16), door: nil}]
    Application.put_env(:quorum_control, Ticket, key_id: 1, secret: :binary.copy(<<7>>, 32))
    Application.put_env(:quorum_control, Relays, relays)

    on_exit(fn ->
      Application.delete_env(:quorum_control, Ticket)
      Application.delete_env(:quorum_control, Relays)
    end)

    {_a, node_a} = Peers.start()
    {_b, _node_b} = Peers.start()
    {id, _text} = room_on(node_a)
    _ = await_standby(id)
    {here, _} = Peers.member(node(), id)
    assert {:ok, 0} = Peers.act(here, Signer, :claim, [id])
    fingerprint = :crypto.hash(:sha256, "a certificate")
    key = Signer.key()
    signature = Signer.sign(key, Delivery.ticket_request_message(id, 0, fingerprint))
    {:ok, relay} = Peers.act(here, Room, :relay_ticket, [id, 0, fingerprint, signature])
    assert Relays.rooms(relay) == 1

    room = Room.whereis(id)
    Peers.crash(node_a)
    _ = Room.successor(id, room)

    assert {:ok, ^relay} = Peers.act(here, Room, :relay_ticket, [id, 0, fingerprint, signature])
    assert Relays.rooms(relay) == 1
  end
end
