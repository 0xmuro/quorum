# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.ReplicaTest do
  @moduledoc "A standby's updates rebuild the room state exactly."
  use ExUnit.Case, async: true

  alias QuorumControl.Replica

  @fields [:map, :set, :log, :scalar, :maybe]

  defp random_state do
    %{
      map: Map.new(Enum.take_random(1..20, :rand.uniform(8) - 1), &{&1, {self(), make_ref()}}),
      set: MapSet.new(Enum.take_random(1..20, :rand.uniform(8) - 1)),
      log: for(e <- :rand.uniform(12)..1//-1, do: {e, :crypto.strong_rand_bytes(4)}),
      scalar: Enum.random([0, 1, 2, :a, "b"]),
      maybe: Enum.random([nil, false, 7, <<1::256>>]),
      local: make_ref()
    }
  end

  # One random room-like change of a field, or none.
  defp step(state) do
    Enum.reduce(@fields, state, fn field, acc ->
      Map.update!(acc, field, fn value -> Enum.random([& &1, &change(field, &1)]).(value) end)
    end)
  end

  defp change(:map, map) do
    case Enum.random([:put, :delete, :replace]) do
      :put -> Map.put(map, :rand.uniform(30), {self(), make_ref()})
      :delete -> Map.delete(map, Enum.random([0 | Map.keys(map)]))
      :replace -> Map.new(Enum.take_random(1..20, :rand.uniform(4)), &{&1, :x})
    end
  end

  defp change(:set, set) do
    case Enum.random([:put, :delete, :clear]) do
      :put -> MapSet.put(set, :rand.uniform(30))
      :delete -> MapSet.delete(set, Enum.random([0 | MapSet.to_list(set)]))
      :clear -> MapSet.new()
    end
  end

  defp change(:log, log) do
    case Enum.random([:commit, :trim, :keep_one, :forget, :other]) do
      :commit -> [{length(log) + 1, "new"} | log]
      :trim -> [{length(log) + 1, "new"} | Enum.drop(log, -1)]
      :keep_one -> Enum.take(log, 1)
      :forget -> []
      :other -> Enum.shuffle(log)
    end
  end

  defp change(_field, _value), do: Enum.random([nil, false, 0, 9, :b, "c", <<2::256>>])

  test "applying the changes from one state to the next gives the next, over many random steps" do
    for _ <- 1..300 do
      start = random_state()

      Enum.reduce(1..20, {start, start}, fn _, {primary, copy} ->
        next = step(primary)
        changes = Replica.diff(primary, next, @fields)
        copy = Replica.apply(copy, changes)
        assert Map.take(copy, @fields) == Map.take(next, @fields)
        {next, copy}
      end)
    end
  end

  test "an unchanged state gives no changes, and a field that is not listed is never given" do
    state = random_state()
    assert Replica.diff(state, state, @fields) == []
    assert Replica.diff(state, %{state | local: make_ref()}, @fields) == []
  end

  test "a field that becomes nil or false is given too" do
    state = %{random_state() | maybe: 7}
    assert Replica.diff(state, %{state | maybe: nil}, @fields) == [maybe: {:value, nil}]
    assert Replica.diff(%{state | maybe: nil}, state, @fields) == [maybe: {:value, 7}]
    assert Replica.diff(state, %{state | maybe: false}, @fields) == [maybe: {:value, false}]
  end

  test "a commit put in front of a long history gives only the commit, not the history" do
    log = for e <- 1000..1//-1, do: {e, :binary.copy(<<e::16>>, 512)}
    state = %{random_state() | log: log}
    next = %{state | log: [{1001, "new"} | Enum.drop(log, -1)]}
    assert [log: {:list, [{1001, "new"}], 999}] = Replica.diff(state, next, @fields)
  end

  test "the whole state is every listed field and nothing else" do
    state = random_state()
    whole = Replica.whole(state, @fields)
    assert Keyword.keys(whole) == @fields

    assert Map.take(Replica.apply(%{state | map: %{}, log: [], maybe: nil}, whole), @fields) ==
             Map.take(state, @fields)
  end
end
