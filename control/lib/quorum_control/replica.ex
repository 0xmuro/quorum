# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Replica do
  @moduledoc """
  The difference between two room states and how a standby applies it.

  A change holds the differing fields with the least needed to rebuild them: maps and `MapSet`s as
  additions and removals, the commit history as new head entries, others whole. `apply/2` of
  `diff/3` gives the new state exactly (`QuorumControl.ReplicaTest`). The caller chooses the
  fields: a room omits node-local ones (clock, timers, budget counts, own standby).
  """

  @typedoc "One field and what rebuilds it."
  @type change ::
          {atom(), {:value, term()}}
          | {atom(), {:map, map(), [term()]}}
          | {atom(), {:set, [term()], [term()]}}
          | {atom(), {:list, [term()], non_neg_integer()}}

  @doc "Changes from `old` to `new` in `fields`; `[]` if equal."
  @spec diff(map(), map(), [atom()]) :: [change()]
  def diff(old, new, _fields) when old === new, do: []

  def diff(old, new, fields) do
    Enum.flat_map(fields, fn field ->
      before = Map.fetch!(old, field)
      now = Map.fetch!(new, field)
      if before === now, do: [], else: [{field, change(before, now)}]
    end)
  end

  @doc "The state `changes` lead to."
  @spec apply(map(), [change()]) :: map()
  def apply(state, changes) do
    Enum.reduce(changes, state, fn {field, change}, acc ->
      Map.put(acc, field, rebuild(Map.fetch!(acc, field), change))
    end)
  end

  @doc "All `fields` whole, for a new standby."
  @spec whole(map(), [atom()]) :: [change()]
  def whole(state, fields),
    do: for(field <- fields, do: {field, {:value, Map.fetch!(state, field)}})

  defp change(%MapSet{} = before, %MapSet{} = now) do
    {:set, MapSet.to_list(MapSet.difference(now, before)),
     MapSet.to_list(MapSet.difference(before, now))}
  end

  defp change(before, now) when is_map(before) and is_map(now) and not is_struct(now) do
    puts =
      for {key, value} <- now,
          not match?({:ok, ^value}, Map.fetch(before, key)),
          into: %{},
          do: {key, value}

    {:map, puts, for(key <- Map.keys(before), not is_map_key(now, key), do: key)}
  end

  # A list grown at the head and trimmed at the tail: send the new head and the kept count.
  defp change(before, now) when is_list(before) and is_list(now) do
    case kept(before, now) do
      {added, count} -> {:list, added, count}
      nil -> {:value, now}
    end
  end

  defp change(_before, now), do: {:value, now}

  defp rebuild(_value, {:value, now}), do: now

  defp rebuild(map, {:map, puts, deletes}), do: map |> Map.drop(deletes) |> Map.merge(puts)

  defp rebuild(set, {:set, added, removed}),
    do: set |> MapSet.difference(MapSet.new(removed)) |> MapSet.union(MapSet.new(added))

  defp rebuild(list, {:list, added, count}), do: added ++ Enum.take(list, count)

  # `{added, count}` when `now == added ++ Enum.take(before, count)` with fewer added than kept;
  # otherwise the whole list is as cheap.
  defp kept(before, now) do
    length_now = length(now)

    Enum.find_value(0..min(length_now, 8), fn added ->
      count = length_now - added
      {head, tail} = Enum.split(now, added)
      if count > added and tail === Enum.take(before, count), do: {head, count}
    end)
  end
end
