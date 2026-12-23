# SPDX-License-Identifier: AGPL-3.0-only

defmodule QuorumControl.Application do
  @moduledoc false

  use Application

  # A node refuses new rooms above this.
  @max_rooms 100_000

  @impl true
  def start(_type, _args) do
    # A node with peers requires TLS distribution.
    alias QuorumControl.Cluster
    production = Application.get_env(:quorum_control, :distribution_tls, false)
    needed = Cluster.tls_needed?(Node.alive?(), Cluster.peers?(), production)
    Cluster.check!(needed, :init.get_argument(:proto_dist))

    children = [
      QuorumControlWeb.Telemetry,
      {DNSCluster, query: Application.get_env(:quorum_control, :dns_cluster_query) || :ignore},
      QuorumControl.Cluster,
      {Phoenix.PubSub, name: QuorumControl.PubSub},
      # The budget owns the counter rooms charge, so it starts first; with `:rest_for_one` its crash
      # restarts everything after it and the count cannot drift.
      QuorumControl.Budget,
      # Which rooms hold which relay across the cluster (`QuorumControl.Relays`).
      %{id: QuorumControl.RelayScope, start: {:pg, :start_link, [QuorumControl.RelayScope]}},
      QuorumControl.Relays,
      {DynamicSupervisor,
       strategy: :one_for_one, name: QuorumControl.RoomSupervisor, max_children: @max_rooms},
      # Standbys of other nodes' rooms. Stopped before this node's rooms (children stop in reverse):
      # those move elsewhere, these are taken over elsewhere.
      {DynamicSupervisor,
       strategy: :one_for_one, name: QuorumControl.StandbySupervisor, max_children: @max_rooms},
      QuorumControlWeb.Endpoint
    ]

    Supervisor.start_link(children, strategy: :rest_for_one, name: QuorumControl.Supervisor)
  end

  @impl true
  def config_change(changed, _new, removed) do
    QuorumControlWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end
