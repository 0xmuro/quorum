# SPDX-License-Identifier: AGPL-3.0-only
defmodule QuorumControl.Cluster do
  @moduledoc """
  The control plane nodes as one cluster.

  Nodes find each other through `DNSCluster` (`DNS_CLUSTER_QUERY`) or this module's list
  (`QUORUM_CLUSTER_NODES`), reconnected every `Limits.cluster_connect_ms/0`. When a node joins,
  local rooms without a standby seek one.

  A node with peers serves nothing before joining them: `init/1` returns, and the endpoint
  starts, only once it is connected and `:global` names match, or after
  `Limits.cluster_join_ms/0`. Served earlier it would miss the cluster's rooms and start
  duplicates: a fresh node sees no cluster names right after connecting until `:global.sync/0`.
  After the wait it serves anyway, as it may be first.

  Cluster nodes use Erlang distribution only over mutually verified TLS, since distribution
  lets a peer run any code. `check!/2` refuses to start otherwise, for nodes with peers and in
  production any distributed node (`tls_needed?/3`): a listening node would accept any node that
  knows the cookie.
  """

  use GenServer

  alias QuorumControl.Limits

  @doc """
  Raises unless a node with peers (`peers?`) distributes over TLS (`proto_dist` as returned by
  `:init.get_argument(:proto_dist)`).
  """
  @spec check!(boolean(), {:ok, [[charlist()]]} | :error) :: :ok
  def check!(false, _proto_dist), do: :ok
  def check!(true, {:ok, [[proto]]}) when proto in [~c"inet_tls", ~c"inet6_tls"], do: :ok

  def check!(true, _proto_dist) do
    raise "a node of a cluster must run Erlang distribution over TLS " <>
            "(-proto_dist inet_tls with verify_peer and fail_if_no_peer_cert)"
  end

  @doc """
  Whether TLS distribution is required: with peers, and in production whenever distributed
  (`config :quorum_control, :distribution_tls, true`).
  """
  @spec tls_needed?(boolean(), boolean(), boolean()) :: boolean()
  def tls_needed?(alive, peers, production), do: peers or (alive and production)

  @doc "Whether peers are configured."
  @spec peers?() :: boolean()
  def peers? do
    nodes() != [] or Application.get_env(:quorum_control, :dns_cluster_query) not in [nil, :ignore]
  end

  @doc "Nodes connected by name."
  @spec nodes() :: [node()]
  def nodes, do: Application.get_env(:quorum_control, :cluster_nodes, [])

  @doc false
  def start_link(opts), do: GenServer.start_link(__MODULE__, opts, name: __MODULE__)

  @impl true
  def init(_opts) do
    state = watch(%{watching: false})

    if Node.alive?() and peers?(),
      do: join(System.monotonic_time(:millisecond) + Limits.cluster_join_ms())

    {:ok, state, {:continue, :connect}}
  end

  # Subscribes to node events once, when distribution is up, which may be after start.
  defp watch(%{watching: false} = state) do
    if Node.alive?() do
      :ok = :net_kernel.monitor_nodes(true)
      %{state | watching: true}
    else
      state
    end
  end

  defp watch(state), do: state

  @doc """
  Syncs `:global` names with connected nodes, waiting at most `timeout` ms.
  """
  @spec sync(timeout()) :: :ok | :timeout
  def sync(timeout \\ 2_000) do
    task = Task.async(fn -> :global.sync() end)

    case Task.yield(task, timeout) || Task.shutdown(task, :brutal_kill) do
      {:ok, :ok} -> :ok
      _ -> :timeout
    end
  end

  # Connects to listed nodes (DNSCluster connects its own) until one is there, then syncs names,
  # until `until`.
  defp join(until) do
    Enum.each(nodes() -- [node() | Node.list()], &Node.connect/1)

    cond do
      Node.list() != [] -> sync(max(until - System.monotonic_time(:millisecond), 0))
      System.monotonic_time(:millisecond) >= until -> :timeout
      true -> await_node(until)
    end
  end

  defp await_node(until) do
    receive do
      {:nodeup, _node} -> join(until)
    after
      200 -> join(until)
    end
  end

  @impl true
  def handle_continue(:connect, state) do
    state = watch(state)
    if Node.alive?(), do: Enum.each(nodes() -- [node() | Node.list()], &Node.connect/1)
    Process.send_after(self(), :connect, Limits.cluster_connect_ms())
    {:noreply, state}
  end

  @impl true
  def handle_info(:connect, state), do: handle_continue(:connect, state)

  # Rooms without a standby may get one now. A room that took over runs under the standby
  # supervisor; a standby ignores the message.
  def handle_info({:nodeup, _node}, state) do
    for supervisor <- [QuorumControl.RoomSupervisor, QuorumControl.StandbySupervisor],
        {_, pid, _, _} <- DynamicSupervisor.which_children(supervisor),
        is_pid(pid),
        do: send(pid, :standby_check)

    {:noreply, state}
  end

  def handle_info({:nodedown, _node}, state), do: {:noreply, state}
end
