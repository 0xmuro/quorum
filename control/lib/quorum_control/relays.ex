# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Relays do
  @moduledoc """
  The call relays and which one a room gets.

  Relays come from `config :quorum_control, QuorumControl.Relays, [%{id: <<16 bytes>>, door:
  {host, port} | nil}]` (`QUORUM_RELAYS` or `QUORUM_RELAY_ID`). This process probes each door with
  a TCP connect every `Limits.relay_check_ms/0` and records how long it is unreachable; a relay
  without a door counts as present.

  Load is the number of rooms holding a relay across the cluster, counted with `:pg` groups. A
  room gets the least loaded reachable relay, ties broken by hash with the room, so rooms spread
  without coordination.
  """

  use GenServer

  alias QuorumControl.Limits

  @table :quorum_relays
  @scope QuorumControl.RelayScope

  @type relay :: %{id: <<_::128>>, door: {charlist(), :inet.port_number()} | nil}

  @doc "Configured relays."
  @spec configured() :: [relay()]
  def configured, do: Application.get_env(:quorum_control, __MODULE__, [])

  @doc """
  Whether relay `id` is configured and reachable, or unreachable for less than
  `Limits.relay_down_ms/0`.
  """
  @spec alive?(binary()) :: boolean()
  def alive?(id) do
    Enum.any?(configured(), &(&1.id == id)) and
      case :ets.lookup(@table, id) do
        [{^id, since}] when is_integer(since) -> now() - since < Limits.relay_down_ms()
        _ -> true
      end
  end

  @doc "A relay for a room without one or whose `except` is down, or nil."
  @spec choose(binary(), binary() | nil) :: binary() | nil
  def choose(room_id, except \\ nil) do
    configured()
    |> Enum.map(& &1.id)
    |> Enum.filter(&(&1 != except and alive?(&1)))
    |> Enum.min_by(&{rooms(&1), -:erlang.phash2({room_id, &1}, 4_294_967_296)}, fn -> nil end)
  end

  @doc "Rooms in the cluster holding relay `id`."
  @spec rooms(binary()) :: non_neg_integer()
  def rooms(id), do: length(:pg.get_members(@scope, {:relay, id}))

  @doc "The calling room takes relay `id`."
  @spec join(binary()) :: :ok
  def join(id), do: :pg.join(@scope, {:relay, id}, self())

  @doc "The calling room releases relay `id`."
  @spec leave(binary()) :: :ok | :not_joined
  def leave(id), do: :pg.leave(@scope, {:relay, id}, self())

  @doc false
  def start_link(opts), do: GenServer.start_link(__MODULE__, opts, name: __MODULE__)

  @impl true
  def init(_opts) do
    :ets.new(@table, [:named_table, :protected, read_concurrency: true])
    {:ok, nil, {:continue, :check}}
  end

  @impl true
  def handle_continue(:check, state) do
    check()
    Process.send_after(self(), :check, Limits.relay_check_ms())
    {:noreply, state}
  end

  @impl true
  def handle_info(:check, state), do: handle_continue(:check, state)

  defp check do
    timeout = div(Limits.relay_check_ms(), 2)

    configured()
    |> Enum.filter(& &1.door)
    |> Task.async_stream(fn relay -> {relay.id, open?(relay.door, timeout)} end,
      max_concurrency: 8,
      timeout: timeout * 2,
      on_timeout: :kill_task
    )
    |> Enum.each(fn
      {:ok, {id, true}} -> :ets.insert(@table, {id, nil})
      {:ok, {id, false}} -> mark_down(id)
      {:exit, _} -> :ok
    end)
  end

  defp mark_down(id) do
    case :ets.lookup(@table, id) do
      [{^id, since}] when is_integer(since) -> :ok
      _ -> :ets.insert(@table, {id, now()})
    end
  end

  defp open?({host, port}, timeout) do
    case :gen_tcp.connect(host, port, [:binary, active: false], timeout) do
      {:ok, socket} ->
        :gen_tcp.close(socket)
        true

      {:error, _} ->
        false
    end
  end

  defp now, do: System.monotonic_time(:millisecond)
end
