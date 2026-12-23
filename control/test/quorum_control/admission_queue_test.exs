# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.AdmissionQueueTest do
  @moduledoc "Newcomers of a large group are admitted one batch per window."
  use ExUnit.Case, async: true

  alias QuorumControl.{Room, RoomId, Rooms, Signer}

  # A room with a test clock and batches of three.
  defp new_room(opts \\ []) do
    counter = :counters.new(1, [])
    :counters.add(counter, 1, 1_000_000)
    clock = fn -> :counters.get(counter, 1) end
    text = RoomId.generate() |> RoomId.to_text()

    {:ok, id} =
      Rooms.ensure(
        text,
        [clock: clock, max_batch: 3, admit_window: 10_000, max_members: 100] ++ opts
      )

    room = QuorumControl.Room.whereis(id)

    # Fires the room's timer at a chosen time.
    tick = fn ms ->
      :counters.add(counter, 1, ms)
      send(room, :release)
      # Synchronises with the room.
      _ = :sys.get_state(room)
    end

    {id, tick}
  end

  # A member process that forwards room messages to the test.
  defp enter(id, opts \\ []) do
    {member, _others} = arrive(id, opts)
    member
  end

  # A waiting newcomer and the others it is told of.
  defp enter_waiting(id), do: arrive(id, wait: true)

  defp arrive(id, opts) do
    test = self()
    pid = spawn_link(fn -> member(test, id, opts) end)
    assert_receive {^pid, {:entered, number, others}}
    {{pid, number}, others}
  end

  defp member(test, id, opts) do
    {number, others} =
      case Room.enter(id, opts) do
        {:ok, number, others, _room} -> {number, others}
        {:gated, number, _room} -> {number, []}
      end

    send(test, {self(), {:entered, number, others}})
    serve(test, id)
  end

  # Arrivals and departures are kept apart; `news/1` returns them.
  defp serve(test, id) do
    receive do
      {:call, from, fun} -> send(from, {self(), {:done, fun.(id)}})
      :leave -> exit(:normal)
      {:room_peers_joined, others} -> Enum.each(others, &send(test, {self(), :peer, {:joined, &1}}))
      {:room_peers_left, others} -> Enum.each(others, &send(test, {self(), :peer, {:left, &1}}))
      message -> send(test, {self(), message})
    end

    serve(test, id)
  end

  defp news({pid, _} = member) do
    receive do
      {^pid, :peer, what} -> [what | news(member)]
    after
      100 -> []
    end
  end

  defp run({pid, _}, fun) do
    send(pid, {:call, self(), fun})
    assert_receive {^pid, {:done, result}}
    result
  end

  defp queue(member), do: run(member, &Room.queue/1)

  defp got({pid, _}) do
    receive do
      {^pid, message} -> message
    after
      100 -> :nothing
    end
  end

  # The founder holds the room's keys.
  defp founded(opts \\ []) do
    {id, tick} = new_room(opts)
    founder = enter(id)
    assert {:ok, 0} = run(founder, &Signer.claim/1)
    {id, tick, founder}
  end

  test "in a crowd the first batch goes at once and the next only a window later, by threes" do
    {id, tick, founder} = founded(crowd_from: 1)
    newcomers = for _ <- 1..8, do: enter(id)
    [first | rest] = newcomers

    assert queue(first) == {:ok, 0}
    assert {:room_released, _} = got(first)
    assert got(founder) == {:room_admit, [elem(first, 1)]}

    positions = Enum.map(rest, &queue/1)
    assert positions == Enum.map(1..7, &{:ok, &1})

    # Not a millisecond early, however often the timer fires.
    tick.(9_999)
    assert got(founder) == :nothing

    tick.(1)
    batch = rest |> Enum.take(3) |> Enum.map(&elem(&1, 1))
    assert got(founder) == {:room_admit, batch}
    assert got(founder) == :nothing
    for member <- Enum.take(rest, 3), do: assert({:room_released, _} = got(member))

    # Those still waiting get new places.
    waiting = Enum.drop(rest, 3)

    for {member, place} <- Enum.with_index(waiting, 1) do
      assert got(member) == {:room_position, place}
    end

    tick.(10_000)
    assert got(founder) == {:room_admit, waiting |> Enum.take(3) |> Enum.map(&elem(&1, 1))}
  end

  test "nobody is released while nobody holds the keys of the room" do
    {id, tick} = new_room()
    one = enter(id)
    two = enter(id)
    assert queue(two) == {:ok, 1}
    tick.(60_000)
    assert got(two) == :nothing

    assert {:ok, 0} = run(one, &Signer.claim/1)
    assert got(one) == {:room_admit, [elem(two, 1)]}
    assert got(two) == {:room_released, [elem(one, 1)]}
  end

  test "one that was released and asks again goes to the front, and nobody is queued twice" do
    {id, tick, founder} = founded()
    early = enter(id)
    assert queue(early) == {:ok, 0}
    assert got(founder) == {:room_admit, [elem(early, 1)]}
    assert {:room_released, _} = got(early)

    late = for _ <- 1..4, do: enter(id)
    Enum.each(late, &queue/1)
    assert queue(hd(late)) == {:ok, 1}
    assert queue(early) == {:ok, 1}

    tick.(10_000)
    assert {:room_admit, [first | _]} = got(founder)
    assert first == elem(early, 1)
  end

  test "who leaves leaves the queue" do
    {id, tick, founder} = founded()
    assert queue(enter(id)) == {:ok, 0}
    assert {:room_admit, _} = got(founder)

    gone = enter(id)
    stays = enter(id)
    queue(gone)
    queue(stays)
    send(elem(gone, 0), :leave)
    # The room hears of it before the window ends.
    Process.sleep(20)
    tick.(10_000)
    assert got(founder) == {:room_admit, [elem(stays, 1)]}
  end

  test "in a room that is no crowd nobody waits for the window, only for those going in" do
    {id, _tick, founder} = founded()
    {first, []} = enter_waiting(id)
    assert {:room_released, _} = got(first)
    assert got(founder) == {:room_admit, [elem(first, 1)]}

    # Newcomers wait for the admission in progress, not the clock.
    {second, []} = enter_waiting(id)
    {third, []} = enter_waiting(id)
    assert got(second) == {:room_position, 1}
    assert got(third) == {:room_position, 2}

    assert {:ok, 0} = run(first, &Signer.claim/1)
    assert {:room_released, _} = got(second)
    assert {:room_released, _} = got(third)
    assert got(founder) == {:room_admit, [elem(second, 1), elem(third, 1)]}

    # With none in progress the next goes at once.
    for member <- [second, third], do: assert({:ok, 0} = run(member, &Signer.claim/1))
    {fourth, []} = enter_waiting(id)
    assert {:room_released, _} = got(fourth)
  end

  test "from the size of a crowd on, the window holds even with nobody on the way in" do
    # Two members make a crowd here; the founder alone does not.
    {id, tick, _founder} = founded(crowd_from: 2)
    {first, []} = enter_waiting(id)
    assert {:room_released, _} = got(first)
    assert {:ok, 0} = run(first, &Signer.claim/1)

    {next, []} = enter_waiting(id)
    assert got(next) == {:room_position, 1}
    tick.(9_999)
    assert got(next) == :nothing
    tick.(1)
    assert {:room_released, _} = got(next)
  end

  test "one who is released and does not get in holds the next no longer than a window" do
    {id, tick, _founder} = founded()
    {silent, []} = enter_waiting(id)
    assert {:room_released, _} = got(silent)
    {next, []} = enter_waiting(id)
    assert got(next) == {:room_position, 1}

    tick.(9_999)
    assert got(next) == :nothing
    tick.(1)
    assert {:room_released, _} = got(next)

    # Only the last released are waited for.
    {last, []} = enter_waiting(id)
    assert got(last) == {:room_position, 1}
    assert {:ok, 0} = run(next, &Signer.claim/1)
    assert {:room_released, _} = got(last)
  end

  test "one who is released and leaves lets the next go at once" do
    {id, _tick, _founder} = founded()
    {leaver, []} = enter_waiting(id)
    assert {:room_released, _} = got(leaver)
    {next, []} = enter_waiting(id)
    assert got(next) == {:room_position, 1}
    send(elem(leaver, 0), :leave)
    assert {:room_released, _} = got(next)
  end

  test "who waits hears of nobody and nobody of it, until it is released" do
    {id, _tick} = new_room()
    one = enter(id)
    # Nobody holds the keys yet, so it waits.
    {newcomer, others} = enter_waiting(id)
    assert others == []
    assert got(newcomer) == {:room_position, 1}
    assert news(one) == []

    two = enter(id)
    assert news(one) == [joined: elem(two, 1)]
    assert news(newcomer) == []

    assert {:ok, 0} = run(one, &Signer.claim/1)
    assert got(newcomer) == {:room_released, [elem(one, 1), elem(two, 1)]}
    for member <- [one, two], do: assert(news(member) == [joined: elem(newcomer, 1)])

    # It is told like others from now on.
    three = enter(id)
    assert news(newcomer) == [joined: elem(three, 1)]
  end

  test "who leaves while waiting was never there for the others" do
    {id, _tick} = new_room()
    one = enter(id)
    {gone, []} = enter_waiting(id)
    send(elem(gone, 0), :leave)
    assert news(one) == []
    # A member entering is not told of one only waiting.
    {_waits, []} = enter_waiting(id)
    {_two, others} = arrive(id, [])
    assert others == [elem(one, 1)]
  end

  describe "a room that was told to keep newcomers waiting" do
    # Two seats, as a call has.
    defp gated do
      {id, tick} = new_room(max_members: 2)
      founder = enter(id)
      assert {:ok, 0} = run(founder, &Signer.claim/1)
      assert :ok = run(founder, &Signer.gate/1)
      {id, tick, founder}
    end

    test "tells a newcomer nothing and the members that somebody knocks" do
      {id, tick, founder} = gated()
      {newcomer, others} = arrive(id, [])
      assert others == []
      assert got(founder) == {:room_knock, elem(newcomer, 1)}
      assert news(founder) == []
      assert news(newcomer) == []
      tick.(60_000)
      assert got(newcomer) == :nothing
    end

    test "lets those who wait keep no seat of the call, but only so many" do
      {id, _tick, _founder} = gated()
      waiting = for _ <- 1..4, do: enter(id)
      assert length(waiting) == 4
      test = self()
      spawn(fn -> send(test, {:refused, Room.enter(id)}) end)
      assert_receive {:refused, {:error, :room_full}}
    end

    test "shows the one who shows the key of the epoch, which only a member gave it" do
      {id, _tick, founder} = gated()
      newcomer = enter(id)
      assert {:room_knock, _} = got(founder)
      assert {:ok, 0} = run(newcomer, &Signer.claim/1)
      assert got(newcomer) == {:room_released, [elem(founder, 1)]}
      assert news(founder) == [joined: elem(newcomer, 1)]
    end

    test "takes the word only of the key of the epoch" do
      {id, _tick} = new_room()
      one = enter(id)
      assert run(one, &Signer.gate/1) == {:error, :unclaimed}
      assert {:ok, 0} = run(one, &Signer.claim/1)
      assert run(one, &Signer.gate(&1, 0, Signer.key("a stranger"))) == {:error, :bad_signature}
      assert run(one, &Signer.gate(&1, 1)) == {:error, :bad_signature}
      two = enter(id)
      assert news(one) == [joined: elem(two, 1)]
    end

    test "is not got past by asking for a turn" do
      {id, tick, founder} = gated()
      newcomer = enter(id)
      assert {:room_knock, _} = got(founder)
      assert queue(newcomer) == {:error, :not_inside}
      tick.(60_000)
      assert got(newcomer) == :nothing
      assert news(founder) == []
    end

    test "tells the members when one who knocked has gone" do
      {id, _tick, founder} = gated()
      newcomer = enter(id)
      assert {:room_knock, _} = got(founder)
      send(elem(newcomer, 0), :leave)
      assert news(founder) == [left: elem(newcomer, 1)]
    end

    test "is open again once all who held its keys have gone" do
      {id, _tick, founder} = gated()
      second = enter(id)
      send(elem(founder, 0), :leave)
      Process.sleep(20)
      third = enter(id)
      assert news(second) == [joined: elem(third, 1)]
    end
  end

  describe "a closed room" do
    # Two seats, as a call has.
    defp closed do
      {id, _tick} = new_room(max_members: 2)
      id
    end

    defp organizer(id), do: enter(id, closed: true, host: true)
    defp guest(id), do: enter(id, closed: true)

    # The organizer in its claimed room.
    defp hosted do
      id = closed()
      host = organizer(id)
      assert {:ok, 0} = run(host, &Signer.claim/1)
      {id, host}
    end

    test "keeps who comes first waiting, lets nobody else take it, then says who waits" do
      id = closed()
      {early, others} = arrive(id, closed: true)
      assert others == []
      assert run(early, &Signer.claim/1) == {:error, :not_host}
      {host, others} = arrive(id, closed: true, host: true)
      assert others == []
      assert got(host) == :nothing
      assert {:ok, 0} = run(host, &Signer.claim/1)
      assert got(host) == {:room_knock, elem(early, 1)}
      assert news(host) == []
      assert news(early) == []
    end

    test "has a place for the organizer however many wait" do
      id = closed()
      for _ <- 1..4, do: guest(id)
      test = self()
      spawn(fn -> send(test, {:refused, Room.enter(id, closed: true)}) end)
      assert_receive {:refused, {:error, :room_full}}
      assert {_pid, _} = organizer(id)
    end

    test "has everybody wait again when the organizer goes, and forgets the keys" do
      {id, host} = hosted()
      inside = guest(id)
      assert {:ok, 0} = run(inside, &Signer.claim/1)
      assert {:room_released, _} = got(inside)
      still = guest(id)
      assert got(inside) == {:room_knock, elem(still, 1)}
      send(elem(host, 0), :leave)
      assert got(inside) == :room_held
      assert news(inside) == [left: elem(host, 1)]
      assert got(still) == :room_held
      assert news(still) == []
      assert run(inside, &Signer.claim/1) == {:error, :not_host}
      again = organizer(id)
      assert {:ok, 0} = run(again, &Signer.claim(&1, 0, Signer.key("a new group")))
      waiting = for _ <- 1..2, do: got(again)
      assert Enum.sort(waiting) == Enum.sort(for {_, n} <- [inside, still], do: {:room_knock, n})
    end

    test "takes the organizer's new connection for the organizer and drops the old one" do
      {id, host} = hosted()
      again = organizer(id)
      assert got(host) == :room_replaced
      assert run(host, &Signer.claim/1) == {:error, :not_host}
      assert {:ok, 0} = run(again, &Signer.claim(&1, 0, Signer.key("a new group")))
      assert run(host, &Room.queue/1) == {:error, :not_inside}
    end

    test "stays closed when whoever showed its keys last has gone" do
      {id, host} = hosted()
      inside = guest(id)
      assert {:ok, 0} = run(inside, &Signer.claim/1)
      still = guest(id)
      # A commit precedes the organizer showing its key.
      assert {:ok, 1} = run(inside, &Signer.commit(&1, 0, "new keys"))
      send(elem(inside, 0), :leave)
      Process.sleep(20)
      assert got(still) == :nothing
      assert {:ok, 1} = run(host, &Signer.claim(&1, 1))
    end

    test "carries nothing from one who waits to another who waits" do
      {id, host} = hosted()
      {one, two} = {guest(id), guest(id)}
      assert run(one, &Room.relay(&1, elem(two, 1), "x")) == {:error, :unknown_member}
      assert run(one, &Room.relay(&1, elem(host, 1), "x")) == :ok
    end
  end

  test "only somebody in the room can wait for it" do
    {id, _tick} = new_room()
    assert Room.queue(id) == {:error, :not_inside}
  end
end
