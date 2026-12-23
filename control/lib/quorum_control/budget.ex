# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Budget do
  @moduledoc """
  Memory budget of a node: a ceiling on what all rooms keep (retained commits and unfetched
  Welcomes).

  Per-room limits (`QuorumControl.Limits`) summed over up to 100 000 rooms do not bound the node;
  this does:

    * Welcomes are reserved strictly: over budget the sender gets `:node_busy` and retries.
    * Commits are charged without refusal, since groups must advance. Over budget, a room
      drops
      history down to the newest commit.
    * New rooms are admitted only below 90 % of the budget.

  ## Size

  Default: 25 % of the node's memory (cgroup limit or RAM), from 64 MiB to 16 GiB. No standard
  fixes it. Retained data is mostly large binaries, freed only after every referencing process is
  collected, so real use can be a multiple of the count; a socket may hold a 12 MiB frame per
  connection; other software needs memory too. Not measured under load. Override with `config
  :quorum_control, :memory_budget, bytes`.

  The counter is exact while rooms live; a dead room's amount is released through a monitor
  (`:telemetry` event `[:quorum_control, :budget, :released]`).
  """

  use GenServer

  @table :quorum_budget_rows
  @counter {__MODULE__, :counter}
  @default {__MODULE__, :default_limit}

  @fraction 0.25
  @admission_fraction 0.9
  @min_limit 64 * 1_048_576
  @max_limit 16 * 1_073_741_824
  @fallback_total 4 * 1_073_741_824
  # Values from 2^60 up mean no cgroup limit.
  @no_limit 1_152_921_504_606_846_976

  # ## Reading

  @doc "Budget in bytes."
  @spec limit() :: pos_integer()
  def limit do
    case Application.get_env(:quorum_control, :memory_budget) do
      bytes when is_integer(bytes) and bytes > 0 -> bytes
      _ -> :persistent_term.get(@default, limit_for(@fallback_total))
    end
  end

  @doc "Bytes counted now."
  @spec used() :: non_neg_integer()
  def used, do: @counter |> :persistent_term.get() |> :counters.get(1)

  @doc "Whether a new room may start (below 90 %)."
  @spec admit_room?() :: boolean()
  def admit_room?, do: used() < trunc(limit() * @admission_fraction)

  # ## Accounting, called by rooms

  @doc "Counts `bytes` if they fit, else returns `:node_busy`."
  @spec reserve(non_neg_integer()) :: :ok | {:error, :node_busy}
  def reserve(bytes) when is_integer(bytes) and bytes >= 0 do
    counter = :persistent_term.get(@counter)
    :counters.add(counter, 1, bytes)

    if :counters.get(counter, 1) > limit() do
      :counters.sub(counter, 1, bytes)
      :telemetry.execute([:quorum_control, :budget, :refused], %{bytes: bytes}, %{})
      {:error, :node_busy}
    else
      :ok
    end
  end

  @doc "Counts `bytes` even over budget, for commits."
  @spec charge(non_neg_integer()) :: :ok
  def charge(bytes) when is_integer(bytes) and bytes >= 0 do
    @counter |> :persistent_term.get() |> :counters.add(1, bytes)
  end

  @doc "Uncounts `bytes`."
  @spec release(non_neg_integer()) :: :ok
  def release(bytes) when is_integer(bytes) and bytes >= 0 do
    @counter |> :persistent_term.get() |> :counters.sub(1, bytes)
  end

  @doc "Whether the node is over budget."
  @spec over_budget?() :: boolean()
  def over_budget?, do: used() > limit()

  @doc "Monitors a room and releases its bytes when it dies."
  @spec watch(pid()) :: :ok
  def watch(pid), do: GenServer.cast(__MODULE__, {:watch, pid})

  @doc "Records the bytes a room holds."
  @spec record(pid(), non_neg_integer()) :: true
  def record(pid, bytes), do: :ets.insert(@table, {pid, bytes})

  # ## Default size

  @doc "A quarter of `total`, clamped to 64 MiB..16 GiB."
  @spec limit_for(pos_integer()) :: pos_integer()
  def limit_for(total) when is_integer(total) and total > 0 do
    (total * @fraction) |> trunc() |> max(@min_limit) |> min(@max_limit)
  end

  @doc "Memory of the node: cgroup limit, else RAM."
  @spec detect_total() :: pos_integer()
  def detect_total do
    sources = [
      fn ->
        cgroup_limit(["/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory/memory.limit_in_bytes"])
      end,
      fn -> meminfo_total("/proc/meminfo") end,
      &sysctl_total/0
    ]

    Enum.find_value(sources, @fallback_total, fn source ->
      case source.() do
        bytes when is_integer(bytes) -> bytes
        _ -> nil
      end
    end)
  end

  @doc "Parses a cgroup memory limit; `:none` for `max` or an absurd value."
  @spec parse_cgroup(String.t()) :: pos_integer() | :none
  def parse_cgroup(text) do
    case Integer.parse(String.trim(text)) do
      {bytes, ""} when bytes > 0 and bytes < @no_limit -> bytes
      _ -> :none
    end
  end

  @doc "Parses `MemTotal` of `/proc/meminfo` in bytes, or `:none`."
  @spec parse_meminfo(String.t()) :: pos_integer() | :none
  def parse_meminfo(text) do
    case Regex.run(~r/^MemTotal:\s+(\d+)\s+kB$/m, text) do
      [_, kb] -> String.to_integer(kb) * 1024
      _ -> :none
    end
  end

  defp cgroup_limit(paths) do
    Enum.find_value(paths, :none, fn path ->
      with {:ok, text} <- File.read(path), bytes when is_integer(bytes) <- parse_cgroup(text) do
        bytes
      else
        _ -> nil
      end
    end)
  end

  defp meminfo_total(path) do
    case File.read(path) do
      {:ok, text} -> parse_meminfo(text)
      {:error, _} -> :none
    end
  end

  # macOS has no /proc. A missing or failing `sysctl` means unknown.
  defp sysctl_total do
    with {out, 0} <- System.cmd("sysctl", ["-n", "hw.memsize"], stderr_to_stdout: true),
         {bytes, ""} when bytes > 0 <- out |> String.trim() |> Integer.parse() do
      bytes
    else
      _ -> :none
    end
  rescue
    ErlangError -> :none
  end

  # ## Table owner and room monitor

  @doc false
  def start_link(opts), do: GenServer.start_link(__MODULE__, opts, name: __MODULE__)

  @impl true
  def init(_opts) do
    :ets.new(@table, [:named_table, :public, :set, write_concurrency: true])
    :persistent_term.put(@counter, :counters.new(1, [:write_concurrency]))
    :persistent_term.put(@default, detect_total() |> limit_for())
    {:ok, %{}}
  end

  @impl true
  def handle_cast({:watch, pid}, state) do
    Process.monitor(pid)
    {:noreply, state}
  end

  @impl true
  def handle_info({:DOWN, _ref, :process, pid, _reason}, state) do
    case :ets.take(@table, pid) do
      [{^pid, bytes}] ->
        release(bytes)
        :telemetry.execute([:quorum_control, :budget, :released], %{bytes: bytes}, %{pid: pid})

      [] ->
        :ok
    end

    {:noreply, state}
  end
end
