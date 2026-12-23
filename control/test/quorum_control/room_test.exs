# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.RoomTest do
  use ExUnit.Case, async: true

  alias QuorumControl.{Limits, Room, RoomId, Rooms, Signer}

  defp new_room(opts \\ []) do
    text = RoomId.generate() |> RoomId.to_text()
    {:ok, id} = Rooms.ensure(text, opts)
    {:ok, 0} = Signer.claim(id)
    {id, text}
  end

  defp welcome_id, do: RoomId.generate()

  # A clock the test moves, so the room never sleeps.
  defp manual_clock do
    counter = :counters.new(1, [])
    {fn -> :counters.get(counter, 1) end, fn ms -> :counters.add(counter, 1, ms) end}
  end

  describe "commits" do
    test "are put in order and move the epoch forward" do
      {id, _} = new_room()
      assert {:ok, 1} = Signer.commit(id, 0, "a")
      assert {:ok, 2} = Signer.commit(id, 1, "b")
      assert {:ok, [{1, "a"}, {2, "b"}]} = Room.commits_since(id, 0)
      assert {:ok, [{2, "b"}]} = Room.commits_since(id, 1)
      assert {:ok, []} = Room.commits_since(id, 2)
    end

    test "from an old epoch are refused with the epoch to rebase on" do
      {id, _} = new_room()
      assert {:ok, 1} = Signer.commit(id, 0, "winner")
      assert {:error, {:stale_epoch, 1}} = Signer.commit(id, 0, "loser")
      assert {:error, {:stale_epoch, 1}} = Signer.commit(id, 5, "from the future")
      assert {:ok, [{1, "winner"}]} = Room.commits_since(id, 0)
    end

    test "made from the same epoch at once: exactly one wins" do
      {id, _} = new_room()

      results =
        1..50
        |> Task.async_stream(fn i -> Signer.commit(id, 0, <<i>>) end,
          max_concurrency: 50,
          timeout: :infinity
        )
        |> Enum.map(fn {:ok, result} -> result end)

      assert Enum.count(results, &match?({:ok, 1}, &1)) == 1
      assert Enum.count(results, &match?({:error, {:stale_epoch, 1}}, &1)) == 49
    end

    test "over the limit are refused before they reach the room; exactly the limit is accepted" do
      {id, _} = new_room()
      max = Limits.max_commit_bytes()
      assert {:error, :payload_too_large} = Signer.commit(id, 0, :binary.copy("x", max + 1))
      assert {:ok, 1} = Signer.commit(id, 0, :binary.copy("x", max))
    end

    test "a commit for a group of 3000 in a tree nobody refreshed (about 3 MiB) fits" do
      {id, _} = new_room()
      assert {:ok, 1} = Signer.commit(id, 0, :binary.copy("x", 3_300_000))
    end
  end

  describe "the Welcome of a batch" do
    test "is handed out as many times as it has newcomers, and then it is gone" do
      {id, _} = new_room()
      welcome = welcome_id()
      assert :ok = Signer.welcome(id, welcome, "tree", 0, Signer.key(), 3)

      for _ <- 1..3, do: assert({:ok, "tree"} = Room.take_welcome(id, welcome))
      assert {:error, :not_found} = Room.take_welcome(id, welcome)
    end

    test "serves no more than a batch holds, and one by default" do
      {id, _} = new_room()
      most = Limits.max_batch_members()

      for readers <- [0, -1, most + 1, "2", nil] do
        assert {:error, :bad_readers} =
                 Signer.welcome(id, welcome_id(), "x", 0, Signer.key(), readers)
      end

      assert :ok = Signer.welcome(id, welcome_id(), "x", 0, Signer.key(), most)
      welcome = welcome_id()
      assert :ok = Signer.welcome(id, welcome, "x")
      assert {:ok, "x"} = Room.take_welcome(id, welcome)
      assert {:error, :not_found} = Room.take_welcome(id, welcome)
    end

    test "counts against the room until the last of them has taken it" do
      {id, _} = new_room(welcome_max_bytes: 100)
      welcome = welcome_id()
      assert :ok = Signer.welcome(id, welcome, :binary.copy("x", 80), 0, Signer.key(), 2)
      assert {:error, :budget} = Signer.welcome(id, welcome_id(), :binary.copy("y", 40))
      assert {:ok, _} = Room.take_welcome(id, welcome)
      assert {:error, :budget} = Signer.welcome(id, welcome_id(), :binary.copy("y", 40))
      assert {:ok, _} = Room.take_welcome(id, welcome)
      assert :ok = Signer.welcome(id, welcome_id(), :binary.copy("y", 40))
    end
  end

  describe "the retained history" do
    test "is bounded by entries" do
      {id, _} = new_room(log_max_entries: 8)
      for epoch <- 0..11, do: {:ok, _} = Signer.commit(id, epoch, <<0>>)
      assert {:ok, entries} = Room.commits_since(id, 4)
      assert length(entries) == 8
      assert {:error, :too_old} = Room.commits_since(id, 3)
      assert {:error, :future} = Room.commits_since(id, 13)
    end

    test "is bounded by bytes, whichever bound is hit first" do
      {id, _} = new_room(log_max_entries: 1_000, log_max_bytes: 100)
      for epoch <- 0..9, do: {:ok, _} = Signer.commit(id, epoch, :binary.copy("x", 30))
      # 100 bytes hold the three 30-byte commits of epochs 8, 9 and 10.
      assert {:ok, entries} = Room.commits_since(id, 7)
      assert Enum.map(entries, &elem(&1, 0)) == [8, 9, 10]
      assert {:error, :too_old} = Room.commits_since(id, 6)
    end

    test "always keeps the newest commit, even one larger than the byte budget" do
      {id, _} = new_room(log_max_bytes: 10)
      assert {:ok, 1} = Signer.commit(id, 0, :binary.copy("x", 50))
      assert {:ok, [{1, big}]} = Room.commits_since(id, 0)
      assert byte_size(big) == 50
      assert {:ok, 2} = Signer.commit(id, 1, "y")
      assert {:ok, [{2, "y"}]} = Room.commits_since(id, 1)
    end
  end

  describe "Welcome messages" do
    test "are handed over once" do
      {id, _} = new_room()
      welcome = welcome_id()
      assert :ok = Signer.welcome(id, welcome, "welcome bytes")
      assert {:ok, "welcome bytes"} = Room.take_welcome(id, welcome)
      assert {:error, :not_found} = Room.take_welcome(id, welcome)
    end

    test "up to the limit are accepted and over it are refused" do
      {id, _} = new_room(welcome_max_bytes: Limits.max_welcome_bytes() + 10)
      max = Limits.max_welcome_bytes()
      assert {:error, :too_large} = Signer.welcome(id, welcome_id(), :binary.copy("w", max + 1))
      assert :ok = Signer.welcome(id, welcome_id(), :binary.copy("w", max))
    end

    test "a Welcome for 10 000 members with ML-DSA-44 (about 50 MB) fits" do
      {id, _} = new_room()
      assert :ok = Signer.welcome(id, welcome_id(), :binary.copy("w", 50_000_000))
    end

    test "an id that waits cannot be overwritten" do
      {id, _} = new_room()
      welcome = welcome_id()
      assert :ok = Signer.welcome(id, welcome, "first")
      assert {:error, :exists} = Signer.welcome(id, welcome, "second")
      assert {:ok, "first"} = Room.take_welcome(id, welcome)
    end

    test "are bounded in count and in bytes per room" do
      {id, _} = new_room(welcome_max_count: 2, welcome_max_bytes: 10)
      assert :ok = Signer.welcome(id, welcome_id(), "1234")
      assert {:error, :budget} = Signer.welcome(id, welcome_id(), "1234567")
      assert :ok = Signer.welcome(id, welcome_id(), "12")
      assert {:error, :too_many} = Signer.welcome(id, welcome_id(), "1")
    end

    test "taking one frees its place in the budget" do
      {id, _} = new_room(welcome_max_count: 1, welcome_max_bytes: 4)
      first = welcome_id()
      assert :ok = Signer.welcome(id, first, "1234")
      assert {:error, :too_many} = Signer.welcome(id, welcome_id(), "1")
      assert {:ok, _} = Room.take_welcome(id, first)
      assert :ok = Signer.welcome(id, welcome_id(), "1234")
    end

    test "expire, and an expired one is gone and frees its budget" do
      {clock, advance} = manual_clock()
      {id, _} = new_room(clock: clock, welcome_ttl: 1_000, welcome_max_count: 1)
      welcome = welcome_id()
      assert :ok = Signer.welcome(id, welcome, "soon gone")

      advance.(999)
      assert {:error, :too_many} = Signer.welcome(id, welcome_id(), "x")

      advance.(1)
      assert {:error, :not_found} = Room.take_welcome(id, welcome)
      assert :ok = Signer.welcome(id, welcome_id(), "room again")
    end

    test "that wait share one sweep timer, however many there are" do
      {id, _} = new_room(welcome_ttl: 600_000)
      pid = QuorumControl.Room.whereis(id)
      assert :ok = Signer.welcome(id, welcome_id(), "a")
      ref = :sys.get_state(pid).sweep_ref
      assert is_reference(ref)
      assert :ok = Signer.welcome(id, welcome_id(), "b")
      assert :ok = Signer.welcome(id, welcome_id(), "c")
      assert :sys.get_state(pid).sweep_ref == ref
    end

    test "the room goes idle once nothing waits, and not before" do
      {id, _} = new_room(idle_timeout: 50, welcome_ttl: 10_000)
      pid = QuorumControl.Room.whereis(id)
      welcome = welcome_id()
      assert :ok = Signer.welcome(id, welcome, "w")
      assert {:ok, "w"} = Room.take_welcome(id, welcome)
      ref = Process.monitor(pid)
      assert_receive {:DOWN, ^ref, :process, ^pid, :normal}, 5_000
    end
  end

  test "a room that does not run answers :no_room instead of crashing the caller" do
    id = RoomId.generate()
    assert {:error, :no_room} = Signer.commit(id, 0, "a")
    assert {:error, :no_room} = Room.commits_since(id, 0)
    assert {:error, :no_room} = Signer.welcome(id, welcome_id(), "w")
    assert {:error, :no_room} = Room.take_welcome(id, welcome_id())
  end

  test "ensure refuses what is not a room id" do
    assert {:error, :length} = Rooms.ensure("abc")
    assert {:error, :character} = Rooms.ensure(String.duplicate("G", 32))
    assert {:error, :not_text} = Rooms.ensure(nil)
  end

  test "ensure on a running room returns the same room and keeps its state" do
    {id, text} = new_room()
    assert {:ok, 1} = Signer.commit(id, 0, "a")
    assert {:ok, ^id} = Rooms.ensure(text)
    assert {:ok, [{1, "a"}]} = Room.commits_since(id, 0)
  end

  test "an idle room ends by itself" do
    {id, _} = new_room(idle_timeout: 20)
    pid = QuorumControl.Room.whereis(id)
    ref = Process.monitor(pid)
    assert_receive {:DOWN, ^ref, :process, ^pid, :normal}, 5_000
    assert {:error, :no_room} = Room.commits_since(id, 0)
  end

  describe "members of a call" do
    # A process that stays in the room and runs requests, as the service's answer depends on the
    # caller.
    defp occupant(id) do
      test = self()

      pid =
        spawn_link(fn ->
          send(test, {:entered, self(), Room.enter(id)})
          keep()
        end)

      assert_receive {:entered, ^pid, result}
      {pid, result}
    end

    defp keep do
      receive do
        :stop ->
          :ok

        {:run, fun, from} ->
          send(from, {:ran, self(), fun.()})
          keep()
      end
    end

    defp as(pid, fun) do
      send(pid, {:run, fun, self()})
      assert_receive {:ran, ^pid, result}
      result
    end

    test "a room with somebody inside does not go idle; once empty it does" do
      {id, _} = new_room(idle_timeout: 20)
      {pid, {:ok, 1, [], room}} = occupant(id)
      ref = Process.monitor(room)
      refute_receive {:DOWN, ^ref, :process, ^room, _}, 100
      send(pid, :stop)
      assert_receive {:DOWN, ^ref, :process, ^room, :normal}, 5_000
    end

    test "who is not inside cannot send, and one process enters once" do
      {id, _} = new_room()
      {_pid, {:ok, member, [], _}} = occupant(id)
      assert {:error, :not_inside} = Room.relay(id, member, %{})
      assert {:ok, 2, [^member], _} = Room.enter(id)
      assert {:error, :already_inside} = Room.enter(id)
      assert :ok = Room.relay(id, member, %{})
    end

    defp stop(pid, member) do
      send(pid, :stop)
      assert_receive {:room_peers_left, [^member]}
    end

    # An unclaimed room.
    defp unclaimed(opts \\ []) do
      {:ok, id} = RoomId.generate() |> RoomId.to_text() |> Rooms.ensure(opts)
      id
    end

    test "a room is freed when who held its key has gone, although somebody is inside" do
      id = unclaimed()
      {first, {:ok, 1, [], _}} = occupant(id)
      assert {:ok, 0} = as(first, fn -> Signer.claim(id) end)
      # Joined after the key was set, so has none of it.
      assert {:ok, 2, [1], _} = Room.enter(id)
      other = Signer.key("another")
      assert {:error, {:claimed, 0}} = Signer.claim(id, 0, other)
      stop(first, 1)
      assert {:ok, 0} = Signer.claim(id, 0, other)
    end

    test "while one of those who were there at the last commit stays, the room keeps its key" do
      id = unclaimed(max_members: 3)
      {first, {:ok, 1, [], _}} = occupant(id)
      assert {:ok, 0} = as(first, fn -> Signer.claim(id) end)
      {second, {:ok, 2, [1], _}} = occupant(id)
      assert {:ok, 1} = as(first, fn -> Signer.commit(id, 0, "adds the second") end)
      # The second shows the new epoch's key.
      assert {:ok, 1} = as(second, fn -> Signer.claim(id, 1) end)
      assert {:ok, 3, [1, 2], _} = Room.enter(id)
      other = Signer.key("another")

      stop(first, 1)
      assert {:error, {:claimed, 1}} = Signer.claim(id, 0, other)
      assert {:ok, [{1, "adds the second"}]} = Room.commits_since(id, 0)

      stop(second, 2)
      assert {:error, :unclaimed} = Signer.commit(id, 1, "late")
      assert {:ok, []} = Room.commits_since(id, 0)
      assert {:ok, 0} = Signer.claim(id, 0, other)
    end

    test "who was in the room when the key was set but never showed it does not keep the room" do
      id = unclaimed(max_members: 3)
      {first, {:ok, 1, [], _}} = occupant(id)

      # Inside when the founder claimed, but not a group member: it asked for admission.
      {_second, {:ok, 2, [1], _}} = occupant(id)
      assert {:ok, 0} = as(first, fn -> Signer.claim(id) end)
      assert {:ok, 3, [1, 2], _} = Room.enter(id)
      other = Signer.key("another")
      assert {:error, {:claimed, 0}} = Signer.claim(id, 0, other)

      stop(first, 1)
      # No key holder remains, so the refused one takes the room.
      assert {:ok, 0} = Signer.claim(id, 0, other)
    end

    test "who shows the key of the epoch keeps the room until it too has gone" do
      id = unclaimed(max_members: 3)
      {first, {:ok, 1, [], _}} = occupant(id)
      {second, {:ok, 2, [1], _}} = occupant(id)
      assert {:ok, 0} = as(first, fn -> Signer.claim(id) end)
      assert {:ok, 0} = as(second, fn -> Signer.claim(id) end)
      assert {:ok, 3, [1, 2], _} = Room.enter(id)
      other = Signer.key("another")

      stop(first, 1)
      assert {:error, {:claimed, 0}} = Signer.claim(id, 0, other)
      stop(second, 2)
      assert {:ok, 0} = Signer.claim(id, 0, other)
    end

    test "a commit leaves only the committer as a holder until the others show the new key" do
      id = unclaimed(max_members: 3)
      {first, {:ok, 1, [], _}} = occupant(id)
      {second, {:ok, 2, [1], _}} = occupant(id)
      assert {:ok, 0} = as(first, fn -> Signer.claim(id) end)
      assert {:ok, 0} = as(second, fn -> Signer.claim(id) end)
      assert {:ok, 3, [1, 2], _} = Room.enter(id)
      assert {:ok, 1} = as(first, fn -> Signer.commit(id, 0, "refreshes") end)
      other = Signer.key("another")

      # The second never showed the epoch 1 key: without the committer the room is free.
      stop(first, 1)
      assert {:ok, 0} = Signer.claim(id, 0, other)
    end

    test "the size of a call is bounded" do
      {id, _} = new_room(max_members: 1)
      {_pid, {:ok, 1, [], _}} = occupant(id)
      assert {:error, :room_full} = Room.enter(id)
    end
  end
end
